//! Temporary settings authority belongs to a visible presentation or a ready
//! administration subscription. The presentation generation is correlation.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum TemporarySettingsKind {
    CaptureTest,
    BindingListen,
    SamplePlayback,
    VrPreview,
}

/// Window-scoped admission. Callers serialize this with native hide, target
/// replacement, and publication of a ready session.
pub(super) struct ViewGate<T> {
    newest: u32,
    current: Option<View<T>>,
}

struct View<T> {
    generation: u32,
    id: Uuid,
    ready: Option<T>,
}

impl<T> Default for ViewGate<T> {
    fn default() -> Self {
        Self {
            newest: 0,
            current: None,
        }
    }
}

impl<T> ViewGate<T> {
    /// Register before any asynchronous work. Replacing a view returns the
    /// previous ready attachment for retirement outside the admission gate.
    pub(super) fn open(&mut self, generation: u32) -> Option<(Uuid, Option<T>)> {
        if generation <= self.newest {
            return None;
        }
        self.newest = generation;
        let id = Uuid::new_v4();
        let previous = self.current.replace(View {
            generation,
            id,
            ready: None,
        });
        Some((id, previous.and_then(|view| view.ready)))
    }

    pub(super) fn publish(&mut self, id: Uuid, ready: T) -> Result<(), T> {
        let Some(current) = self.current.as_mut().filter(|view| view.id == id) else {
            return Err(ready);
        };
        if current.ready.is_some() {
            return Err(ready);
        }
        current.ready = Some(ready);
        Ok(())
    }

    pub(super) fn get(&self, id: Uuid) -> Option<&T> {
        self.current
            .as_ref()
            .filter(|view| view.id == id)
            .and_then(|view| view.ready.as_ref())
    }

    pub(super) fn close(&mut self, id: Uuid) -> Option<T> {
        if self.current.as_ref().is_some_and(|view| view.id == id) {
            return self.hide();
        }
        None
    }

    pub(super) fn retire(&mut self, generation: u32) -> Option<T> {
        self.newest = self.newest.max(generation);
        if self
            .current
            .as_ref()
            .is_some_and(|view| view.generation == generation)
        {
            return self.hide();
        }
        None
    }

    pub(super) fn hide(&mut self) -> Option<T> {
        self.current.take().and_then(|view| view.ready)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retirement_before_registration_or_readiness_discards_only_older_work() {
        let mut views = ViewGate::default();
        assert_eq!(views.retire(1), None);
        assert_eq!(views.open(1), None);
        let (second, _) = views.open(2).unwrap();
        assert_eq!(views.retire(1), None);
        views.publish(second, "second").unwrap();

        let (third, previous) = views.open(3).unwrap();
        assert_eq!(previous, Some("second"));
        assert_eq!(views.close(second), None);
        assert_eq!(views.retire(2), None);
        assert_eq!(views.hide(), None);
        assert_eq!(views.publish(third, "late"), Err("late"));
        assert_eq!(views.open(3), None);

        let (fourth, _) = views.open(4).unwrap();
        views.publish(fourth, "fourth").unwrap();
        assert_ne!(fourth, third);
        assert_eq!(views.get(fourth), Some(&"fourth"));
        assert_eq!(views.close(fourth), Some("fourth"));
        assert_eq!(views.close(fourth), None);
    }
}

use futures_util::future::BoxFuture;
#[cfg(any(target_os = "macos", test))]
use kiki_api::integration_admin::Identity;
use kiki_api::integration_admin::Limits;
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::{
    sync::{oneshot, watch},
    time::Instant,
};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum SettingsSessionCode {
    Unsupported,
    Unavailable,
    Busy,
    CleanupUnconfirmed,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct SettingsLease {
    pub lease_id: String,
    pub kind: TemporarySettingsKind,
    pub remaining_ms: u32,
    pub maximum_remaining_ms: u32,
}

/// Preparation allocates only an isolated cleanup handle. The handle must
/// remain sufficient to stop the operation if start is cancelled mid-poll.
pub(super) trait TemporaryDevice: Send {
    fn start(&mut self) -> BoxFuture<'_, Result<(), SettingsSessionCode>>;
    fn cleanup(&mut self) -> BoxFuture<'_, Result<(), SettingsSessionCode>>;
}

type PrepareDevice = dyn Fn(TemporarySettingsKind) -> Result<Box<dyn TemporaryDevice>, SettingsSessionCode>
    + Send
    + Sync;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SessionScope {
    Local(Uuid),
    #[cfg(any(target_os = "macos", test))]
    Remote {
        identity: Identity,
        admission: Uuid,
    },
}

struct Operation {
    scope: SessionScope,
    runtime: Option<String>,
    kind: TemporarySettingsKind,
    maximum: Instant,
    deadline: watch::Sender<Option<Instant>>,
    ready: bool,
    cleanup: watch::Receiver<Option<Result<(), SettingsSessionCode>>>,
    quarantined: bool,
}

#[derive(Default)]
struct State {
    local: ViewGate<()>,
    #[cfg(any(target_os = "macos", test))]
    remote: HashMap<String, SessionScope>,
    operations: HashMap<Uuid, Operation>,
    stopped: bool,
    application: Weak<super::DesktopApplication>,
}

pub(super) struct SettingsSessionOwner {
    state: Mutex<State>,
    prepare: Box<PrepareDevice>,
    limits: Limits,
}

impl Default for SettingsSessionOwner {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            prepare: Box::new(|_| Err(SettingsSessionCode::Unsupported)),
            limits: Limits::default(),
        }
    }
}

impl State {
    fn runtime_identity(&self) -> Option<String> {
        let application = self.application.upgrade()?;
        Some(application.wiring()?.runtime_instance_id.clone())
    }

    fn active(&self, scope: &SessionScope) -> bool {
        !self.stopped
            && match scope {
                SessionScope::Local(id) => self.local.get(*id).is_some(),
                #[cfg(any(target_os = "macos", test))]
                SessionScope::Remote { identity, .. } => {
                    self.remote.get(&identity.connection_id) == Some(scope)
                }
            }
    }

    fn fence(&mut self, revoke: impl Fn(&SessionScope) -> bool) {
        for operation in self.operations.values().filter(|op| revoke(&op.scope)) {
            operation.deadline.send_replace(None);
        }
    }
}

impl SettingsSessionOwner {
    pub(super) fn bind_application(&self, application: &Arc<super::DesktopApplication>) {
        self.state.lock().application = Arc::downgrade(application);
    }

    pub(super) fn local_active(&self, id: Uuid) -> bool {
        self.state.lock().active(&SessionScope::Local(id))
    }

    pub(super) fn open_local(&self, generation: u32) -> Result<Uuid, SettingsSessionCode> {
        let mut state = self.state.lock();
        if state.stopped {
            return Err(SettingsSessionCode::Unavailable);
        }
        let (id, _) = state
            .local
            .open(generation)
            .ok_or(SettingsSessionCode::Unavailable)?;
        state.fence(|scope| matches!(scope, SessionScope::Local(_)));
        state
            .local
            .publish(id, ())
            .map_err(|_| SettingsSessionCode::Unavailable)?;
        Ok(id)
    }

    pub(super) fn retire_local(&self, generation: Option<u32>) {
        let mut state = self.state.lock();
        let retired = match generation {
            Some(generation) => state.local.retire(generation),
            None => state.local.hide(),
        };
        if retired.is_some() {
            state.fence(|scope| matches!(scope, SessionScope::Local(_)));
        }
    }

    pub(super) fn close_local(&self, id: Uuid) {
        let mut state = self.state.lock();
        state.local.close(id);
        state.fence(|scope| scope == &SessionScope::Local(id));
    }

    #[cfg(any(target_os = "macos", test))]
    pub(super) fn attach(
        &self,
        identity: &Identity,
        admission: Uuid,
    ) -> Result<(), SettingsSessionCode> {
        let mut state = self.state.lock();
        if state.stopped || state.remote.contains_key(&identity.connection_id) {
            return Err(SettingsSessionCode::Unavailable);
        }
        state.remote.insert(
            identity.connection_id.clone(),
            SessionScope::Remote {
                identity: identity.clone(),
                admission,
            },
        );
        Ok(())
    }

    #[cfg(any(target_os = "macos", test))]
    pub(super) fn detach(&self, identity: &Identity, admission: Uuid) {
        let mut state = self.state.lock();
        let retired = SessionScope::Remote {
            identity: identity.clone(),
            admission,
        };
        if state.remote.get(&identity.connection_id) == Some(&retired) {
            state.remote.remove(&identity.connection_id);
            state.fence(|scope| scope == &retired);
        }
    }

    pub(super) fn stop(&self) {
        let mut state = self.state.lock();
        state.stopped = true;
        state.local.hide();
        #[cfg(any(target_os = "macos", test))]
        state.remote.clear();
        state.fence(|_| true);
    }

    pub(super) async fn wait_for_retirement(&self) -> bool {
        let operations: Vec<_> = self
            .state
            .lock()
            .operations
            .values()
            .map(|operation| operation.cleanup.clone())
            .collect();
        let cleanup =
            futures_util::future::join_all(operations.into_iter().map(|mut result| async move {
                result
                    .wait_for(Option::is_some)
                    .await
                    .is_ok_and(|result| *result == Some(Ok(())))
            }));
        tokio::time::timeout(
            Duration::from_millis(self.limits.cleanup_timeout_ms),
            cleanup,
        )
        .await
        .is_ok_and(|results| results.into_iter().all(|confirmed| confirmed))
    }

    pub(super) fn retire_runtime<R>(&self, retire: impl FnOnce() -> R) -> R {
        let mut state = self.state.lock();
        state.fence(|_| true);
        retire()
    }

    pub(super) async fn acquire(
        self: &Arc<Self>,
        scope: SessionScope,
        kind: TemporarySettingsKind,
    ) -> Result<SettingsLease, SettingsSessionCode> {
        let (id, started) = {
            let mut state = self.state.lock();
            if !state.active(&scope) {
                return Err(SettingsSessionCode::Unavailable);
            }
            if let Some(operation) = state.operations.values().find(|op| op.kind == kind) {
                return Err(if operation.quarantined {
                    SettingsSessionCode::CleanupUnconfirmed
                } else {
                    SettingsSessionCode::Busy
                });
            }
            if state.operations.len() >= self.limits.max_retained_operations {
                return Err(SettingsSessionCode::Busy);
            }
            let device = (self.prepare)(kind)?;
            let id = Uuid::new_v4();
            let now = Instant::now();
            let (deadline, retirement) = watch::channel(Some(now + self.lease_span()));
            let (started, result) = oneshot::channel();
            let (finished, cleanup) = watch::channel(None);
            let runtime = state.runtime_identity();
            state.operations.insert(
                id,
                Operation {
                    scope,
                    runtime,
                    kind,
                    maximum: now + Duration::from_millis(self.limits.max_lease_acquisition_ms),
                    deadline,
                    ready: false,
                    cleanup,
                    quarantined: false,
                },
            );
            tokio::spawn(self.clone().run(id, device, retirement, started, finished));
            (id, result)
        };
        // The worker owns the isolated resource and its cleanup if this caller
        // is cancelled or the response is lost.
        match started.await {
            Ok(result) => result,
            Err(_) => {
                if let Some(operation) = self.state.lock().operations.get(&id) {
                    operation.deadline.send_replace(None);
                }
                Err(SettingsSessionCode::Unavailable)
            }
        }
    }

    fn lease_span(&self) -> Duration {
        Duration::from_millis(self.limits.temporary_lease_ms)
    }

    pub(super) fn renew(
        &self,
        scope: &SessionScope,
        id: Uuid,
    ) -> Result<SettingsLease, SettingsSessionCode> {
        let state = self.state.lock();
        if !state.active(scope) {
            return Err(SettingsSessionCode::Unavailable);
        }
        let operation = state
            .operations
            .get(&id)
            .filter(|op| {
                &op.scope == scope
                    && op.ready
                    && !op.quarantined
                    && op.runtime == state.runtime_identity()
            })
            .ok_or(SettingsSessionCode::Unavailable)?;
        let now = Instant::now();
        let deadline = operation
            .deadline
            .borrow()
            .filter(|deadline| *deadline > now)
            .ok_or(SettingsSessionCode::Unavailable)?;
        let deadline = deadline.max((now + self.lease_span()).min(operation.maximum));
        operation.deadline.send_replace(Some(deadline));
        Ok(lease(id, operation, deadline, now))
    }

    pub(super) async fn release(
        &self,
        scope: &SessionScope,
        id: Uuid,
    ) -> Result<(), SettingsSessionCode> {
        let mut cleanup = {
            let state = self.state.lock();
            if !state.active(scope) {
                return Err(SettingsSessionCode::Unavailable);
            }
            let operation = state
                .operations
                .get(&id)
                .filter(|op| &op.scope == scope)
                .ok_or(SettingsSessionCode::Unavailable)?;
            operation.deadline.send_replace(None);
            operation.cleanup.clone()
        };
        let result = cleanup
            .wait_for(Option::is_some)
            .await
            .map_err(|_| SettingsSessionCode::CleanupUnconfirmed)?;
        result.unwrap_or(Err(SettingsSessionCode::CleanupUnconfirmed))
    }

    async fn run(
        self: Arc<Self>,
        id: Uuid,
        mut device: Box<dyn TemporaryDevice>,
        mut retirement: watch::Receiver<Option<Instant>>,
        mut started: oneshot::Sender<Result<SettingsLease, SettingsSessionCode>>,
        finished: watch::Sender<Option<Result<(), SettingsSessionCode>>>,
    ) {
        let start = tokio::select! {
            biased;
            _ = expired(&mut retirement) => Err(SettingsSessionCode::Unavailable),
            _ = started.closed() => Err(SettingsSessionCode::Unavailable),
            result = device.start() => result,
        };
        let active = {
            let mut state = self.state.lock();
            let runtime = state.runtime_identity();
            let op = state
                .operations
                .get_mut(&id)
                .expect("worker owns reservation");
            let now = Instant::now();
            let published = start.and_then(|()| {
                let deadline = op
                    .deadline
                    .borrow()
                    .filter(|deadline| *deadline > now)
                    .ok_or(SettingsSessionCode::Unavailable)?;
                if op.runtime != runtime {
                    return Err(SettingsSessionCode::Unavailable);
                }
                op.ready = true;
                Ok(lease(id, op, deadline, now))
            });
            let ready = published.is_ok();
            started.send(published).is_ok() && ready
        };
        if active {
            expired(&mut retirement).await;
        }
        // Revoke before cleanup. Renewal and reacquisition must fail while
        // cleanup is in progress, even after an adapter start error.
        if let Some(operation) = self.state.lock().operations.get(&id) {
            operation.deadline.send_replace(None);
        }
        let result = tokio::time::timeout(
            Duration::from_millis(self.limits.cleanup_timeout_ms),
            device.cleanup(),
        )
        .await;
        let mut state = self.state.lock();
        if matches!(result, Ok(Ok(()))) {
            state.operations.remove(&id);
            finished.send_replace(Some(Ok(())));
        } else if let Some(operation) = state.operations.get_mut(&id) {
            operation.quarantined = true;
            finished.send_replace(Some(Err(SettingsSessionCode::CleanupUnconfirmed)));
            log::warn!(
                "Temporary settings cleanup unconfirmed for {:?}",
                operation.kind
            );
        }
    }
}

fn lease(id: Uuid, op: &Operation, deadline: Instant, now: Instant) -> SettingsLease {
    SettingsLease {
        lease_id: id.to_string(),
        kind: op.kind,
        remaining_ms: deadline.saturating_duration_since(now).as_millis() as u32,
        maximum_remaining_ms: op.maximum.saturating_duration_since(now).as_millis() as u32,
    }
}

async fn expired(deadline: &mut watch::Receiver<Option<Instant>>) {
    loop {
        let Some(until) = *deadline.borrow_and_update() else {
            return;
        };
        tokio::select! {
            _ = tokio::time::sleep_until(until) => {
                if deadline.borrow().is_none_or(|current| current <= Instant::now()) {
                    return;
                }
            }
            changed = deadline.changed() => {
                if changed.is_err() {
                    return;
                }
            }
        }
    }
}

use crate::configuration::{
    ConfigurationCommit, ConfigurationDocument, ConfigurationError, ConfigurationOwner,
    ConfigurationResource, ConfigurationSnapshot, ConfigurationUpdate, CredentialStatus,
};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum SettingsAction {
    Read {
        resource: ConfigurationResource,
    },
    Update {
        update: ConfigurationUpdate,
    },
    ApplicationState {
        resource: Option<ConfigurationResource>,
        revision: Option<String>,
    },
    CredentialStatus {
        key: String,
    },
    ReplaceCredential {
        key: String,
        expected_revision: String,
        value: String,
    },
    RemoveCredential {
        key: String,
        expected_revision: String,
    },
    Acquire {
        kind: TemporarySettingsKind,
    },
    Renew {
        lease_id: String,
    },
    Release {
        lease_id: String,
    },
}

/// A scoped settings read carries provenance only when the owner supplies it.
#[derive(Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct SettingsRead {
    pub resource: ConfigurationResource,
    pub revision: String,
    pub document: ConfigurationDocument,
    pub defaults: Option<bool>,
}

impl From<ConfigurationSnapshot> for SettingsRead {
    fn from(snapshot: ConfigurationSnapshot) -> Self {
        Self {
            resource: snapshot.resource,
            revision: snapshot.revision,
            document: snapshot.document,
            defaults: Some(snapshot.defaults),
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "result", content = "value", rename_all = "snake_case")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum SettingsOutcome {
    Read(SettingsRead),
    Commit(ConfigurationCommit),
    ApplicationState(Vec<ConfigurationCommit>),
    CredentialStatus(CredentialStatus),
    Lease(SettingsLease),
    Released,
}

#[derive(Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct SettingsSession {
    pub session_id: String,
    pub temporary: SettingsSessionCode,
}

impl SettingsSession {
    pub(super) fn production(id: Uuid) -> Self {
        Self {
            session_id: id.to_string(),
            temporary: SettingsSessionCode::Unsupported,
        }
    }
}

fn session_error(code: SettingsSessionCode) -> ConfigurationError {
    ConfigurationError {
        code: match code {
            SettingsSessionCode::Unsupported => "unsupported",
            SettingsSessionCode::Unavailable => "unavailable",
            SettingsSessionCode::Busy => "busy",
            SettingsSessionCode::CleanupUnconfirmed => "cleanup_unconfirmed",
        }
        .into(),
    }
}

pub(super) fn unavailable() -> ConfigurationError {
    session_error(SettingsSessionCode::Unavailable)
}

pub(super) fn parse_id(id: &str) -> Result<Uuid, ConfigurationError> {
    Uuid::parse_str(id).map_err(|_| unavailable())
}

impl SettingsSessionOwner {
    pub(super) async fn local_request(
        self: &Arc<Self>,
        session: Uuid,
        config: &ConfigurationOwner,
        action: SettingsAction,
    ) -> Result<SettingsOutcome, ConfigurationError> {
        use SettingsAction as Action;
        use SettingsOutcome as Outcome;
        if !self.local_active(session) {
            return Err(unavailable());
        }
        let scope = SessionScope::Local(session);
        Ok(match action {
            Action::Read { resource } => Outcome::Read(config.read(resource)?.into()),
            Action::Update { update } => Outcome::Commit(config.update(update)),
            Action::ApplicationState { resource, revision } => {
                let commits = config
                    .application_state()
                    .into_iter()
                    .filter(|commit| {
                        resource
                            .as_ref()
                            .is_none_or(|resource| &commit.resource == resource)
                            && revision
                                .as_ref()
                                .is_none_or(|revision| commit.revision.as_ref() == Some(revision))
                    })
                    .collect();
                Outcome::ApplicationState(commits)
            }
            Action::CredentialStatus { key } => {
                Outcome::CredentialStatus(config.credential_status(&key)?)
            }
            Action::ReplaceCredential {
                key,
                expected_revision,
                value,
            } => Outcome::Commit(config.credential(&key, expected_revision, Some(&value))),
            Action::RemoveCredential {
                key,
                expected_revision,
            } => Outcome::Commit(config.credential(&key, expected_revision, None)),
            Action::Acquire { kind } => {
                Outcome::Lease(self.acquire(scope, kind).await.map_err(session_error)?)
            }
            Action::Renew { lease_id } => Outcome::Lease(
                self.renew(&scope, parse_id(&lease_id)?)
                    .map_err(session_error)?,
            ),
            Action::Release { lease_id } => {
                self.release(&scope, parse_id(&lease_id)?)
                    .await
                    .map_err(session_error)?;
                Outcome::Released
            }
        })
    }
}

#[cfg(test)]
mod lease_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::Notify;

    #[derive(Default)]
    struct Probe {
        entered: Notify,
        proceed: Notify,
        started: AtomicUsize,
        cleaned: AtomicUsize,
        cleanup_fails: bool,
    }

    struct Device(Arc<Probe>);

    impl TemporaryDevice for Device {
        fn start(&mut self) -> BoxFuture<'_, Result<(), SettingsSessionCode>> {
            Box::pin(async {
                self.0.entered.notify_one();
                self.0.proceed.notified().await;
                self.0.started.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
        }

        fn cleanup(&mut self) -> BoxFuture<'_, Result<(), SettingsSessionCode>> {
            Box::pin(async {
                self.0.cleaned.fetch_add(1, Ordering::SeqCst);
                if self.0.cleanup_fails {
                    Err(SettingsSessionCode::CleanupUnconfirmed)
                } else {
                    Ok(())
                }
            })
        }
    }

    fn fixture(probe: Arc<Probe>) -> Arc<SettingsSessionOwner> {
        Arc::new(SettingsSessionOwner {
            prepare: Box::new(move |_| Ok(Box::new(Device(probe.clone())))),
            ..SettingsSessionOwner::default()
        })
    }

    async fn cleaned(probe: &Probe, count: usize) {
        tokio::time::timeout(Duration::from_secs(3), async {
            while probe.cleaned.load(Ordering::SeqCst) < count {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn hide_fences_pending_work_and_old_close_cannot_affect_successor() {
        let probe = Arc::new(Probe::default());
        let owner = fixture(probe.clone());
        let first = owner.open_local(1).unwrap();
        let kind = TemporarySettingsKind::CaptureTest;
        let pending = tokio::spawn({
            let owner = owner.clone();
            async move { owner.acquire(SessionScope::Local(first), kind).await }
        });
        probe.entered.notified().await;
        owner.retire_local(None);
        owner.close_local(first);

        assert_eq!(
            pending.await.unwrap().unwrap_err(),
            SettingsSessionCode::Unavailable
        );
        cleaned(&probe, 1).await;
        assert_eq!(probe.started.load(Ordering::SeqCst), 0);

        let successor = owner.open_local(2).unwrap();
        owner.retire_local(Some(1));
        owner.close_local(first);
        probe.proceed.notify_one();
        let scope = SessionScope::Local(successor);
        let granted = owner.acquire(scope.clone(), kind).await.unwrap();
        let id = Uuid::parse_str(&granted.lease_id).unwrap();
        assert!(owner.renew(&scope, id).is_ok());
        owner.close_local(successor);
        owner.close_local(successor);
        assert!(owner.renew(&scope, id).is_err());
        cleaned(&probe, 2).await;
        assert_eq!(probe.started.load(Ordering::SeqCst), 1);
        assert_eq!(probe.cleaned.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn disconnect_quarantines_failed_cleanup_across_sessions() {
        let probe = Arc::new(Probe {
            cleanup_fails: true,
            ..Probe::default()
        });
        let owner = fixture(probe.clone());
        let remote = Identity {
            target_id: "target".into(),
            instance_id: "admin".into(),
            connection_id: "connection".into(),
            subscription_id: "first".into(),
        };
        let admission = Uuid::new_v4();
        owner.attach(&remote, admission).unwrap();
        let kind = TemporarySettingsKind::VrPreview;
        probe.proceed.notify_one();
        let scope = SessionScope::Remote {
            identity: remote.clone(),
            admission,
        };
        let lease = owner.acquire(scope.clone(), kind).await.unwrap();
        let id = Uuid::parse_str(&lease.lease_id).unwrap();

        let successor = Uuid::new_v4();
        owner.detach(&remote, successor);
        assert!(owner.renew(&scope, id).is_ok());
        owner.detach(&remote, admission);
        assert!(owner.renew(&scope, id).is_err());
        cleaned(&probe, 1).await;
        owner.attach(&remote, successor).unwrap();
        assert_eq!(
            owner.acquire(scope, kind).await.unwrap_err(),
            SettingsSessionCode::Unavailable
        );
        assert_eq!(
            owner
                .acquire(
                    SessionScope::Remote {
                        identity: remote,
                        admission: successor
                    },
                    kind
                )
                .await
                .unwrap_err(),
            SettingsSessionCode::CleanupUnconfirmed
        );
    }

    #[tokio::test(start_paused = true)]
    async fn renewal_never_outlives_the_acquisition_span() {
        let probe = Arc::new(Probe::default());
        let owner = fixture(probe.clone());
        let scope = SessionScope::Local(owner.open_local(1).unwrap());
        probe.proceed.notify_one();
        let lease = owner
            .acquire(scope.clone(), TemporarySettingsKind::SamplePlayback)
            .await
            .unwrap();
        let id = Uuid::parse_str(&lease.lease_id).unwrap();
        assert_eq!(lease.remaining_ms, 30_000);
        assert_eq!(lease.maximum_remaining_ms, 300_000);
        for step in 1..=11 {
            tokio::time::advance(Duration::from_secs(25)).await;
            let renewed = owner.renew(&scope, id).unwrap();
            assert_eq!(renewed.maximum_remaining_ms, 300_000 - step * 25_000);
            assert!(renewed.remaining_ms <= 30_000);
        }
        tokio::time::advance(Duration::from_secs(25)).await;
        assert!(owner.renew(&scope, id).is_err());
        cleaned(&probe, 1).await;
    }

    #[tokio::test]
    async fn release_reports_real_cleanup_and_leaves_ordinary_flight_running() {
        let probe = Arc::new(Probe::default());
        let flight = Arc::new(AtomicUsize::new(1));
        let owner = Arc::new(SettingsSessionOwner {
            prepare: Box::new({
                let probe = probe.clone();
                let flight = flight.clone();
                move |kind| {
                    if kind == TemporarySettingsKind::CaptureTest
                        && flight.load(Ordering::SeqCst) > 0
                    {
                        return Err(SettingsSessionCode::Busy);
                    }
                    Ok(Box::new(Device(probe.clone())))
                }
            }),
            ..SettingsSessionOwner::default()
        });
        let scope = SessionScope::Local(owner.open_local(1).unwrap());
        assert_eq!(
            owner
                .acquire(scope.clone(), TemporarySettingsKind::CaptureTest)
                .await
                .unwrap_err(),
            SettingsSessionCode::Busy
        );
        probe.proceed.notify_one();
        let lease = owner
            .acquire(scope.clone(), TemporarySettingsKind::VrPreview)
            .await
            .unwrap();
        owner
            .release(&scope, Uuid::parse_str(&lease.lease_id).unwrap())
            .await
            .unwrap();
        assert_eq!(probe.cleaned.load(Ordering::SeqCst), 1);
        assert_eq!(flight.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn hide_retires_the_isolated_binding_listener_without_touching_flight_ptt() {
        let listener = Arc::new(Probe::default());
        use crate::ptt::handler::{PttHandler, PttTxSlot};
        let flight_ptt = PttHandler::new();
        flight_ptt.simulate_press(PttTxSlot::TX1).unwrap();
        let owner = Arc::new(SettingsSessionOwner {
            prepare: Box::new({
                let listener = listener.clone();
                move |kind| {
                    assert_eq!(kind, TemporarySettingsKind::BindingListen);
                    Ok(Box::new(Device(listener.clone())))
                }
            }),
            ..SettingsSessionOwner::default()
        });
        let scope = SessionScope::Local(owner.open_local(1).unwrap());
        listener.proceed.notify_one();
        let lease = owner
            .acquire(scope.clone(), TemporarySettingsKind::BindingListen)
            .await
            .unwrap();
        assert_eq!(listener.started.load(Ordering::SeqCst), 1);
        owner.retire_local(Some(1));
        assert!(owner
            .renew(&scope, Uuid::parse_str(&lease.lease_id).unwrap())
            .is_err());
        cleaned(&listener, 1).await;
        assert_eq!(flight_ptt.active_channel(), Some(PttTxSlot::TX1));
        assert!(flight_ptt.is_pressed());
    }

    #[tokio::test]
    async fn production_has_no_temporary_device_adapters() {
        let owner = Arc::new(SettingsSessionOwner::default());
        let session = SessionScope::Local(owner.open_local(1).unwrap());
        for kind in [
            TemporarySettingsKind::CaptureTest,
            TemporarySettingsKind::BindingListen,
            TemporarySettingsKind::SamplePlayback,
            TemporarySettingsKind::VrPreview,
        ] {
            assert_eq!(
                owner.acquire(session.clone(), kind).await.unwrap_err(),
                SettingsSessionCode::Unsupported,
            );
        }
        assert!(owner.state.lock().operations.is_empty());
    }
}
