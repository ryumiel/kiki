//! Selected native client state and the window-owned observation subscription.
use crate::client::{
    ClientSnapshot, NativeStateEnvelope, NativeStateIdentity, NativeStateInvalidation,
    NativeStateSubscription,
};
use crate::error::{DesktopCommandError, DesktopErrorCode};
use parking_lot::{Mutex, MutexGuard};
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{Emitter, WebviewWindow};
use tokio::sync::watch;

pub(crate) const DIRTY_EVENT: &str = "native-state-dirty";

pub(crate) fn fresh_id() -> String {
    static NEXT: Mutex<u64> = Mutex::new(1);
    let mut next = NEXT.lock();
    let id = *next;
    *next = id.checked_add(1).expect("native observation IDs exhausted");
    format!("native-{id}")
}

#[derive(Clone, PartialEq, Eq)]
struct SourceIdentity {
    target: String,
    worker: String,
    attachment: Option<String>,
    attachment_epoch: String,
}

impl SourceIdentity {
    fn bind(&self, connection: &str, subscription: &str) -> NativeStateIdentity {
        NativeStateIdentity {
            target_id: self.target.clone(),
            worker_instance_id: self.worker.clone(),
            rio_attachment_id: self.attachment.clone(),
            connection_id: format!("{connection}:{}", self.attachment_epoch),
            subscription_id: subscription.to_owned(),
        }
    }
}

struct Projection {
    source: SourceIdentity,
    revision: u32,
    snapshot: ClientSnapshot,
}

type Publisher = watch::Sender<Arc<Projection>>;

struct Source {
    identity: SourceIdentity,
    snapshot: ClientSnapshot,
    revision: u32,
    selected: Option<Publisher>,
}

impl Source {
    fn projection(&self) -> Arc<Projection> {
        Arc::new(Projection {
            source: self.identity.clone(),
            revision: self.revision,
            snapshot: self.snapshot.clone(),
        })
    }

    fn publish(&self) {
        if let Some(selected) = &self.selected {
            selected.send_replace(self.projection());
        }
    }
}

pub(crate) struct SnapshotSource(Mutex<Source>);

impl SnapshotSource {
    pub(crate) fn new(snapshot: ClientSnapshot) -> Self {
        Self(Mutex::new(Source {
            identity: SourceIdentity {
                target: fresh_id(),
                worker: fresh_id(),
                attachment: None,
                attachment_epoch: fresh_id(),
            },
            revision: 0,
            snapshot,
            selected: None,
        }))
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    pub(crate) fn set_target(&self, target: String) {
        let mut source = self.0.lock();
        source.identity.target = target;
        source.publish();
    }

    #[cfg(any(test, target_os = "macos", target_os = "ios"))]
    pub(crate) fn deselect(&self) {
        self.0.lock().selected = None;
    }

    fn select(&self, publisher: Publisher) {
        let mut source = self.0.lock();
        source.selected = Some(publisher);
        source.publish();
    }

    pub(crate) fn lock(&self) -> SnapshotGuard<'_> {
        SnapshotGuard {
            source: self.0.lock(),
            before: None,
        }
    }
}

pub(crate) struct SnapshotGuard<'a> {
    source: MutexGuard<'a, Source>,
    before: Option<ClientSnapshot>,
}

impl SnapshotGuard<'_> {
    #[cfg(any(test, target_os = "macos", target_os = "ios"))]
    pub(crate) fn revoke_attachment(&mut self) {
        self.service_ready = false;
        self.authorized = false;
        self.provider_ready = false;
        self.core_ready = false;
        self.conversation_mode = None;
        self.core_applicable = None;
        self.input_ready = false;
        self.output_ready = false;
        self.operation_active = false;
        self.ptt_pressed = false;
        self.transcript.clear();
        self.observed_actions.clear();
    }
}

impl Deref for SnapshotGuard<'_> {
    type Target = ClientSnapshot;

    fn deref(&self) -> &ClientSnapshot {
        &self.source.snapshot
    }
}

impl DerefMut for SnapshotGuard<'_> {
    fn deref_mut(&mut self) -> &mut ClientSnapshot {
        if self.before.is_none() {
            self.before = Some(self.source.snapshot.clone());
        }
        &mut self.source.snapshot
    }
}

impl Drop for SnapshotGuard<'_> {
    fn drop(&mut self) {
        let source = &mut self.source;
        let Some(before) = self.before.take() else {
            return;
        };
        if before == source.snapshot {
            return;
        }
        if before.authorized != source.snapshot.authorized {
            source.identity.attachment = source.snapshot.authorized.then(fresh_id);
            // A watch can coalesce an attach and detach into a single update.
            // Keep their lifetime distinct even if both endpoints have no attachment.
            source.identity.attachment_epoch = fresh_id();
        }
        if let Some(next) = source.revision.checked_add(1) {
            source.revision = next;
        } else {
            source.identity.worker = fresh_id();
            source.revision = 0;
        }
        source.publish();
    }
}

struct Subscription {
    window: String,
    id: String,
    connection: String,
    source: SourceIdentity,
    task: tauri::async_runtime::JoinHandle<()>,
    hint_pending: Arc<AtomicBool>,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(crate) struct Observation {
    selected: Publisher,
    subscription: tokio::sync::Mutex<Option<Subscription>>,
}

impl Observation {
    pub(crate) fn new(source: &SnapshotSource) -> Self {
        let (selected, _) = watch::channel(source.0.lock().projection());
        source.select(selected.clone());
        Self {
            selected,
            subscription: Default::default(),
        }
    }

    #[cfg(any(test, target_os = "macos", target_os = "ios"))]
    pub(crate) fn select(&self, old: &SnapshotSource, next: &SnapshotSource) {
        old.deselect();
        next.select(self.selected.clone());
    }

    pub(crate) async fn subscribe(
        &self,
        window: WebviewWindow,
    ) -> Result<NativeStateSubscription, DesktopCommandError> {
        let mut slot = self.subscription.lock().await;
        if slot.is_some() {
            return Err(unavailable(
                "Native state observation is already subscribed",
            ));
        }
        let mut updates = self.selected.subscribe();
        let source = updates.borrow_and_update().source.clone();
        let id = fresh_id();
        let connection = fresh_id();
        let identity = source.bind(&connection, &id);
        let event_connection = connection.clone();
        let event_id = id.clone();
        let label = window.label().to_owned();
        let hint_pending = Arc::new(AtomicBool::new(false));
        let pending = hint_pending.clone();
        let task = tauri::async_runtime::spawn(async move {
            while updates.changed().await.is_ok() {
                let identity = updates
                    .borrow_and_update()
                    .source
                    .bind(&event_connection, &event_id);
                if pending.swap(true, Ordering::AcqRel) {
                    continue;
                }
                if window
                    .emit_to(
                        window.label(),
                        DIRTY_EVENT,
                        NativeStateInvalidation { identity },
                    )
                    .is_err()
                {
                    break;
                }
            }
        });
        *slot = Some(Subscription {
            window: label,
            id,
            connection,
            source,
            task,
            hint_pending,
        });
        Ok(NativeStateSubscription { identity })
    }

    pub(crate) async fn read(
        &self,
        window: &str,
        id: &str,
    ) -> Result<NativeStateEnvelope, DesktopCommandError> {
        let slot = self.subscription.lock().await;
        let subscription = slot
            .as_ref()
            .filter(|sub| sub.window == window && sub.id == id)
            .ok_or_else(|| unavailable("Native state subscription is unavailable"))?;
        // Clear before sampling so a concurrent publication can request a follow-up.
        subscription.hint_pending.store(false, Ordering::Release);
        let projection = self.selected.borrow().clone();
        if projection.source != subscription.source {
            return Err(unavailable("Native state source was replaced"));
        }
        Ok(NativeStateEnvelope {
            identity: projection.source.bind(&subscription.connection, id),
            revision: projection.revision,
            snapshot: projection.snapshot.clone(),
        })
    }

    pub(crate) async fn unsubscribe(&self, window: &str, id: &str) {
        let mut slot = self.subscription.lock().await;
        if let Some(sub) = slot
            .as_mut()
            .filter(|sub| sub.window == window && sub.id == id)
        {
            sub.task.abort();
            let _ = (&mut sub.task).await;
            *slot = None;
        }
    }
}

fn unavailable(message: &str) -> DesktopCommandError {
    DesktopCommandError::state(DesktopErrorCode::ClientUnavailable, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::ClientState;

    #[test]
    fn publishes_each_snapshot_mutation_and_coalesces_to_latest() {
        let source = SnapshotSource::new(ClientState::unavailable("A".into()).snapshot());
        let observation = Observation::new(&source);
        let mut updates = observation.selected.subscribe();
        assert!(!updates.has_changed().unwrap());

        drop(source.lock());
        assert!(!updates.has_changed().unwrap());
        source.lock().recovery = "ready".into();
        source.lock().ptt_pressed = true;
        assert!(updates.has_changed().unwrap());
        let latest = updates.borrow_and_update();
        assert_eq!(latest.revision, 2);
        assert_eq!(latest.snapshot.recovery, "ready");
        assert!(latest.snapshot.ptt_pressed);
    }

    #[test]
    fn revocation_publishes_an_empty_attachment_before_worker_cleanup() {
        let source = SnapshotSource::new(ClientState::unavailable("A".into()).snapshot());
        let observation = Observation::new(&source);
        {
            let mut snapshot = source.lock();
            *snapshot = ClientState::ready_fixture("A".into(), true).snapshot();
            snapshot.operation_active = true;
            snapshot.ptt_pressed = true;
        }
        {
            let attached = observation.selected.borrow();
            assert!(attached.source.attachment.is_some());
            assert!(!attached.snapshot.transcript.is_empty());
            assert!(!attached.snapshot.observed_actions.is_empty());
        }

        // Sample the first public state after revocation, before any worker
        // media or connection cleanup can run.
        source.lock().revoke_attachment();
        let retired = observation.selected.borrow();
        assert!(retired.source.attachment.is_none());
        assert!(retired.snapshot.transcript.is_empty());
        assert!(retired.snapshot.observed_actions.is_empty());
        assert!(!retired.snapshot.operation_active);
        assert!(!retired.snapshot.ptt_pressed);
    }

    #[test]
    fn coalesced_attachment_changes_retire_an_unattached_subscription() {
        let source = SnapshotSource::new(ClientState::unavailable("A".into()).snapshot());
        let observation = Observation::new(&source);
        let mut updates = observation.selected.subscribe();
        let admitted = updates.borrow_and_update().source.clone();

        // The receiver can miss the accepted attachment and see only the
        // following disconnect. Neither state has a Rio attachment ID.
        source.lock().authorized = true;
        source.lock().revoke_attachment();
        let current = updates.borrow_and_update().source.clone();
        assert!(admitted.attachment.is_none() && current.attachment.is_none());
        assert_eq!(admitted.worker, current.worker);
        assert_eq!(admitted.target, current.target);
        assert!(
            admitted != current,
            "native reads must reject the retired admission"
        );

        let previous_hint = admitted.bind("connection", "subscription");
        let next_hint = current.bind("connection", "subscription");
        assert_eq!(previous_hint.subscription_id, next_hint.subscription_id);
        assert_ne!(previous_hint.connection_id, next_hint.connection_id);
    }

    #[test]
    fn retired_worker_cannot_publish_and_attachments_get_fresh_identity() {
        let a = SnapshotSource::new(ClientState::unavailable("A".into()).snapshot());
        let b = SnapshotSource::new(ClientState::unavailable("B".into()).snapshot());
        let observation = Observation::new(&a);
        a.lock().authorized = true;
        let first = observation.selected.borrow().source.clone();
        a.lock().authorized = false;
        assert!(observation.selected.borrow().source.attachment.is_none());
        a.lock().authorized = true;
        assert_ne!(
            observation.selected.borrow().source.attachment,
            first.attachment
        );

        observation.select(&a, &b);
        let revision = observation.selected.borrow().revision;
        a.lock().recovery = "late result".into();
        let latest = observation.selected.borrow();
        assert_eq!(latest.revision, revision);
        assert_eq!(latest.snapshot.endpoint, "B");
        assert_ne!(latest.source.worker, first.worker);
    }
}
