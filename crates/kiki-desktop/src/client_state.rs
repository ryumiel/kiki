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
use std::time::Duration;
use tauri::{Manager, Webview};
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
    #[cfg(any(windows, target_os = "macos"))]
    feedback_unsupported: bool,
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    training_owner: TrainingOwner,
    identity: SourceIdentity,
    #[cfg(any(windows, target_os = "macos"))]
    managed_instance: Option<String>,
    snapshot: ClientSnapshot,
    revision: u32,
    selected: Option<Publisher>,
}

impl Source {
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    fn authorized_epoch_matches(&self, epoch: &str) -> bool {
        self.selected.is_some()
            && self.snapshot.authorized
            && self.identity.attachment_epoch == epoch
    }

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
            #[cfg(all(test, windows))]
            if let Some(device) = crate::native_media::file_audio::device() {
                device.events.changed.notify_one();
            }
        }
    }
}

pub(crate) struct SnapshotSource(Mutex<Source>);

#[cfg(any(windows, target_os = "macos", target_os = "ios"))]
#[derive(Clone, Copy, Default)]
pub(crate) struct TrainingOwner {
    pub(crate) ready: bool,
    pub(crate) active: bool,
}

impl SnapshotSource {
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn mark_feedback_unsupported(&self) {
        self.0.lock().feedback_unsupported = true;
    }
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn feedback_unsupported(&self) -> bool {
        self.0.lock().feedback_unsupported
    }

    pub(crate) fn new(snapshot: ClientSnapshot) -> Self {
        Self(Mutex::new(Source {
            #[cfg(any(windows, target_os = "macos"))]
            feedback_unsupported: false,
            #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
            training_owner: TrainingOwner::default(),
            identity: SourceIdentity {
                target: fresh_id(),
                worker: fresh_id(),
                attachment: None,
                attachment_epoch: fresh_id(),
            },
            #[cfg(any(windows, target_os = "macos"))]
            managed_instance: None,
            revision: 0,
            snapshot,
            selected: None,
        }))
    }

    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    pub(crate) fn set_training_owner(&self, owner: TrainingOwner) {
        self.0.lock().training_owner = owner;
    }

    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    pub(crate) fn training_owner(&self) -> TrainingOwner {
        self.0.lock().training_owner
    }

    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    pub(crate) fn set_target(&self, target: String) {
        let mut source = self.0.lock();
        source.identity.target = target;
        source.publish();
    }

    #[cfg(any(test, windows, target_os = "macos", target_os = "ios"))]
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

    #[cfg(any(target_os = "ios", all(test, target_os = "macos")))]
    pub(crate) fn owns_attachment(&self, id: &str) -> bool {
        let source = self.0.lock();
        source.selected.is_some()
            && source.snapshot.authorized
            && source.identity.attachment.as_deref() == Some(id)
    }

    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    pub(crate) fn authorized_attachment_id(&self, epoch: &str) -> Option<String> {
        let source = self.0.lock();
        if source.authorized_epoch_matches(epoch) {
            source.identity.attachment.clone()
        } else {
            None
        }
    }

    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    pub(crate) fn authorized_conversation_scope(&self) -> Option<(String, String)> {
        let source = self.0.lock();
        let epoch = &source.identity.attachment_epoch;
        if !source.authorized_epoch_matches(epoch) {
            return None;
        }
        Some((
            epoch.clone(),
            source.snapshot.shared_conversation_id.clone()?,
        ))
    }

    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    pub(crate) fn owns_authorized_attachment(&self, epoch: &str) -> bool {
        self.0.lock().authorized_epoch_matches(epoch)
    }

    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    pub(crate) fn attachment_epoch(&self) -> String {
        self.0.lock().identity.attachment_epoch.clone()
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn advance_detached_epoch(&self) {
        let mut source = self.0.lock();
        source.identity.attachment_epoch = fresh_id();
        source.publish();
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn managed_instance(&self) -> Option<String> {
        self.0.lock().managed_instance.clone()
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn pin_managed_instance(&self, instance: String) -> bool {
        let mut source = self.0.lock();
        if let Some(known) = &source.managed_instance {
            return known == &instance;
        }
        source.managed_instance = Some(instance);
        true
    }
}

pub(crate) struct SnapshotGuard<'a> {
    source: MutexGuard<'a, Source>,
    before: Option<ClientSnapshot>,
}

impl SnapshotGuard<'_> {
    #[cfg(any(test, windows, target_os = "macos", target_os = "ios"))]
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
        self.shared_conversation_id = None;
        self.shared_voice_role = None;
        self.shared_activity = None;
        self.general_definition_required = None;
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

// Lock order: subscription mutex, then this synchronous gate. Never await or
// evaluate JavaScript while holding the gate.
#[derive(Default)]
struct GateState {
    epoch: u64,
    trusted: bool,
    closed: bool,
    nonce: Option<String>,
}

pub struct DocumentGate {
    state: Mutex<GateState>,
    changed: watch::Sender<u64>,
}

impl Default for DocumentGate {
    fn default() -> Self {
        Self {
            state: Mutex::new(GateState::default()),
            changed: watch::channel(0).0,
        }
    }
}

impl DocumentGate {
    #[cfg(not(target_os = "ios"))]
    pub(crate) fn settings_epoch(&self) -> Result<u64, &'static str> {
        let state = self.state.lock();
        if state.closed || !state.trusted {
            return Err("Settings document is unavailable");
        }
        Ok(state.epoch)
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(crate) async fn verify_frontend_document(
        &self,
        window: &Webview,
        id: Option<String>,
    ) -> Result<u64, DesktopCommandError> {
        let nonce = valid_document_id(id)?;
        if window.label() != "main" {
            return Err(unavailable("Frontend document is unavailable"));
        }
        let epoch = self.current().await?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let tx = Mutex::new(Some(tx));
        window
            .eval_with_callback(
                "window === window.top ? window.__KIKI_NATIVE_STATE_DOCUMENT_ID__ : null",
                move |result| {
                    if let Some(tx) = tx.lock().take() {
                        let _ = tx.send(result);
                    }
                },
            )
            .map_err(|_| unavailable("Frontend document verification failed"))?;
        verify_callback(rx, &nonce).await?;
        check_epoch(&self.state.lock(), epoch, &nonce)?;
        Ok(epoch)
    }

    fn advance(&self, trusted: bool, close: bool) {
        let mut gate = self.state.lock();
        if gate.closed {
            return;
        }
        gate.epoch = gate
            .epoch
            .checked_add(1)
            .expect("document epochs exhausted");
        gate.trusted = trusted && !close;
        gate.closed = close;
        gate.nonce = None;
        self.changed.send_replace(gate.epoch);
        log::debug!(
            "native observation document transition epoch={} trusted={} closed={}",
            gate.epoch,
            gate.trusted,
            gate.closed
        );
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(crate) fn close(&self) {
        self.advance(false, true);
    }

    async fn current(&self) -> Result<u64, DesktopCommandError> {
        let mut changes = self.changed.subscribe();
        let wait = async {
            loop {
                {
                    let gate = self.state.lock();
                    if gate.closed || (gate.epoch != 0 && !gate.trusted) {
                        return Err(unavailable("Native document is unavailable"));
                    }
                    if gate.epoch != 0 {
                        return Ok(gate.epoch);
                    }
                }
                changes
                    .changed()
                    .await
                    .map_err(|_| unavailable("Native document is unavailable"))?;
            }
        };
        tokio::time::timeout(Duration::from_millis(500), wait)
            .await
            .map_err(|_| unavailable("Native document commit timed out"))?
    }
}

fn valid_document_id(id: Option<String>) -> Result<String, DesktopCommandError> {
    id.filter(|id| {
        id.len() == 32
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
    .ok_or_else(|| unavailable("Native document identity is unavailable"))
}

async fn verify_callback(
    rx: tokio::sync::oneshot::Receiver<String>,
    nonce: &str,
) -> Result<(), DesktopCommandError> {
    let result = tokio::time::timeout(Duration::from_millis(500), rx)
        .await
        .map_err(|_| unavailable("Native document verification timed out"))?
        .map_err(|_| unavailable("Native document verification failed"))?;
    if result != serde_json::to_string(nonce).expect("nonce is serializable") {
        return Err(unavailable("Native document verification failed"));
    }
    Ok(())
}

fn check_epoch(gate: &GateState, epoch: u64, nonce: &str) -> Result<(), DesktopCommandError> {
    if gate.closed
        || !gate.trusted
        || gate.epoch != epoch
        || gate.nonce.as_deref().is_some_and(|bound| bound != nonce)
    {
        return Err(unavailable("Native document was replaced"));
    }
    Ok(())
}

fn check_vacant(slot: &Option<Subscription>) -> Result<(), DesktopCommandError> {
    if slot.is_some() {
        return Err(unavailable(
            "Native state observation is already subscribed",
        ));
    }
    Ok(())
}

fn current_gate(gate: &GateState, epoch: u64, nonce: &str) -> bool {
    !gate.closed && gate.trusted && gate.epoch == epoch && gate.nonce.as_deref() == Some(nonce)
}

pub(crate) fn page_load(webview: &Webview, payload: &tauri::webview::PageLoadPayload<'_>) {
    if webview.label() != "main" || payload.event() != tauri::webview::PageLoadEvent::Started {
        return;
    }
    let url = payload.url();
    let app = webview.app_handle();
    let dev = if tauri::is_dev() {
        app.config()
            .build
            .dev_url
            .as_ref()
            .is_some_and(|configured| configured.origin() == url.origin())
    } else {
        false
    };
    let protocol = if cfg!(windows) {
        let https = app
            .config()
            .app
            .windows
            .iter()
            .find(|window| window.label == "main")
            .is_some_and(|window| window.use_https_scheme);
        url.scheme() == if https { "https" } else { "http" }
            && url.host_str() == Some("tauri.localhost")
            && url.port().is_none()
    } else {
        url.scheme() == "tauri" && url.host_str() == Some("localhost") && url.port().is_none()
    };
    app.state::<DocumentGate>().advance(dev || protocol, false);
    #[cfg(any(target_os = "macos", windows))]
    crate::frontend_preferences::retire_observation(app);
    #[cfg(not(target_os = "ios"))]
    crate::settings::retire_active_view(app);
    schedule_retirement(app.clone());
}

pub(crate) fn window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    if window.label() == "main" && matches!(event, tauri::WindowEvent::Destroyed) {
        let app = window.app_handle();
        app.state::<DocumentGate>().advance(false, true);
        #[cfg(target_os = "macos")]
        crate::frontend_preferences::retire_observation(app);
        #[cfg(not(target_os = "ios"))]
        crate::settings::retire_active_view(app);
        schedule_retirement(app.clone());
    }
}

fn schedule_retirement(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        if let Some(client) = app.try_state::<crate::client::ClientState>() {
            client
                .retire_stale(app.state::<DocumentGate>().inner())
                .await;
        }
    });
}

struct Subscription {
    window: String,
    epoch: u64,
    nonce: String,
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
    #[cfg(all(test, any(windows, target_os = "macos")))]
    pub(crate) async fn wait_for_snapshot(
        &self,
        predicate: impl Fn(&ClientSnapshot) -> bool,
    ) -> ClientSnapshot {
        // watch checks the currently selected projection before waiting. A
        // transition published before the command arrives is still observable.
        let mut changes = self.selected.subscribe();
        let state = changes
            .wait_for(|projection| predicate(&projection.snapshot))
            .await
            .expect("offline worker observation closed");
        state.snapshot.clone()
    }

    pub(crate) fn new(source: &SnapshotSource) -> Self {
        let (selected, _) = watch::channel(source.0.lock().projection());
        source.select(selected.clone());
        Self {
            selected,
            subscription: Default::default(),
        }
    }

    #[cfg(any(test, windows, target_os = "macos", target_os = "ios"))]
    pub(crate) fn select(&self, old: &SnapshotSource, next: &SnapshotSource) {
        old.deselect();
        next.select(self.selected.clone());
    }

    async fn retire_stale_locked(&self, slot: &mut Option<Subscription>, gate: &DocumentGate) {
        let stale = {
            let state = gate.state.lock();
            slot.as_ref()
                .is_some_and(|sub| !current_gate(&state, sub.epoch, &sub.nonce))
        };
        if stale {
            if let Some(sub) = slot.as_mut() {
                sub.task.abort();
                let _ = (&mut sub.task).await;
            }
            *slot = None;
            log::debug!("native observation retired stale relay");
        }
    }

    pub(crate) async fn retire_stale(&self, gate: &DocumentGate) {
        let mut slot = self.subscription.lock().await;
        self.retire_stale_locked(&mut slot, gate).await;
    }

    pub(crate) async fn subscribe(
        &self,
        window: Webview,
        gate: &DocumentGate,
        document_id: Option<String>,
    ) -> Result<NativeStateSubscription, DesktopCommandError> {
        let nonce = valid_document_id(document_id)?;
        if window.label() != "main" {
            return Err(unavailable("Native document is unavailable"));
        }
        let evaluation_window = window.clone();
        self.verify_and_admit(gate, &nonce, move |tx| {
            let tx = Mutex::new(Some(tx));
            evaluation_window.eval_with_callback(
                "window === window.top ? window.__KIKI_NATIVE_STATE_DOCUMENT_ID__ : null",
                move |result| {
                    if let Some(tx) = tx.lock().take() {
                        let _ = tx.send(result);
                    }
                },
            ).map_err(|_| ())
        }, |epoch| {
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
            let event_nonce = serde_json::to_string(&nonce).expect("nonce is serializable");
            let task = tauri::async_runtime::spawn(async move {
                while updates.changed().await.is_ok() {
                    let identity = updates
                        .borrow_and_update()
                        .source
                        .bind(&event_connection, &event_id);
                    if pending.swap(true, Ordering::AcqRel) {
                        continue;
                    }
                    let payload = serde_json::to_string(&NativeStateInvalidation { identity })
                        .expect("invalidation is serializable");
                    let script = format!(
                        "if (window === window.top && window.__KIKI_NATIVE_STATE_DOCUMENT_ID__ === {event_nonce}) \
                         window.dispatchEvent(new CustomEvent('{DIRTY_EVENT}', {{ detail: {payload} }}));"
                    );
                    if window.eval(script).is_err() {
                        break;
                    }
                }
            });
            let subscription = Subscription {
                window: label, epoch, nonce: nonce.clone(), id, connection, source, task, hint_pending,
            };
            (subscription, NativeStateSubscription { identity })
        }).await
    }

    async fn verify_and_admit<E, F>(
        &self,
        gate: &DocumentGate,
        nonce: &str,
        evaluate: E,
        make: F,
    ) -> Result<NativeStateSubscription, DesktopCommandError>
    where
        E: FnOnce(tokio::sync::oneshot::Sender<String>) -> Result<(), ()>,
        F: FnOnce(u64) -> (Subscription, NativeStateSubscription),
    {
        let epoch = gate.current().await?;
        log::debug!("native observation verification requested epoch={epoch}");
        let (tx, rx) = tokio::sync::oneshot::channel();
        evaluate(tx).map_err(|_| unavailable("Native document verification failed"))?;
        verify_callback(rx, nonce).await?;
        log::debug!("native observation verification returned epoch={epoch}");
        self.admit_verified(gate, epoch, nonce, || make(epoch))
            .await
    }

    async fn admit_verified<F>(
        &self,
        gate: &DocumentGate,
        epoch: u64,
        nonce: &str,
        make: F,
    ) -> Result<NativeStateSubscription, DesktopCommandError>
    where
        F: FnOnce() -> (Subscription, NativeStateSubscription),
    {
        let mut slot = self.subscription.lock().await;
        {
            let state = gate.state.lock();
            check_epoch(&state, epoch, nonce)?;
        }
        self.retire_stale_locked(&mut slot, gate).await;
        let mut state = gate.state.lock();
        check_epoch(&state, epoch, nonce)?;
        check_vacant(&slot)?;
        state.nonce = Some(nonce.to_owned());
        let (subscription, result) = make();
        *slot = Some(subscription);
        log::debug!("native observation admitted epoch={epoch}");
        Ok(result)
    }

    pub(crate) async fn read(
        &self,
        window: &str,
        gate: &DocumentGate,
        document_id: Option<String>,
        id: &str,
    ) -> Result<NativeStateEnvelope, DesktopCommandError> {
        let nonce = valid_document_id(document_id)?;
        let slot = self.subscription.lock().await;
        let state = gate.state.lock();
        let subscription = slot
            .as_ref()
            .filter(|sub| {
                sub.window == window
                    && sub.id == id
                    && sub.nonce == nonce
                    && current_gate(&state, sub.epoch, &nonce)
            })
            .ok_or_else(|| unavailable("Native state subscription is unavailable"))?;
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

    pub(crate) async fn unsubscribe(
        &self,
        window: &str,
        document_id: Option<String>,
        id: &str,
    ) -> Result<(), DesktopCommandError> {
        let nonce = valid_document_id(document_id)?;
        let mut slot = self.subscription.lock().await;
        if let Some(sub) = slot
            .as_mut()
            .filter(|sub| sub.window == window && sub.id == id && sub.nonce == nonce)
        {
            sub.task.abort();
            let _ = (&mut sub.task).await;
            *slot = None;
        }
        Ok(())
    }
}

fn unavailable(message: &str) -> DesktopCommandError {
    DesktopCommandError::state(DesktopErrorCode::ClientUnavailable, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::ClientState;

    fn fake_subscription(
        source: &SnapshotSource,
        gate: &DocumentGate,
        nonce: &str,
        id: &str,
    ) -> Subscription {
        let mut state = gate.state.lock();
        state.nonce = Some(nonce.to_owned());
        Subscription {
            window: "main".into(),
            epoch: state.epoch,
            nonce: nonce.into(),
            id: id.into(),
            connection: "connection".into(),
            source: source.0.lock().identity.clone(),
            task: tauri::async_runtime::spawn(std::future::pending()),
            hint_pending: Arc::new(AtomicBool::new(false)),
        }
    }

    fn admission_fixture(
        source: &SnapshotSource,
        epoch: u64,
        nonce: &str,
        id: &str,
    ) -> (Subscription, NativeStateSubscription) {
        let source = source.0.lock().identity.clone();
        let identity = source.bind("connection", id);
        (
            Subscription {
                window: "main".into(),
                epoch,
                nonce: nonce.into(),
                id: id.into(),
                connection: "connection".into(),
                source,
                task: tauri::async_runtime::spawn(std::future::pending()),
                hint_pending: Arc::new(AtomicBool::new(false)),
            },
            NativeStateSubscription { identity },
        )
    }

    #[tokio::test]
    async fn blocked_retirement_rechecks_epoch_before_successor_admission() {
        let source = SnapshotSource::new(ClientState::unavailable("A".into()).snapshot());
        let observation = Observation::new(&source);
        let gate = DocumentGate::default();
        let a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let c = "cccccccccccccccccccccccccccccccc";
        gate.advance(true, false);
        let mut old = fake_subscription(&source, &gate, a, "a");
        old.task.abort();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        // Dropping this sender releases the relay even if an assertion panics.
        struct Release(Option<std::sync::mpsc::Sender<()>>);
        impl Drop for Release {
            fn drop(&mut self) {
                self.0.take();
            }
        }
        let mut release = Release(Some(release_tx));
        struct HeldDrop {
            entered: Option<tokio::sync::oneshot::Sender<()>>,
            release: std::sync::mpsc::Receiver<()>,
        }
        impl Drop for HeldDrop {
            fn drop(&mut self) {
                let _ = self.entered.take().unwrap().send(());
                let _ = self.release.recv();
            }
        }
        let held = HeldDrop {
            entered: Some(entered_tx),
            release: release_rx,
        };
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        old.task = tauri::async_runtime::spawn(async move {
            let _held = held;
            let _ = ready_tx.send(());
            std::future::pending::<()>().await;
        });
        *observation.subscription.lock().await = Some(old);
        tokio::time::timeout(Duration::from_secs(2), ready_rx)
            .await
            .expect("A relay did not start")
            .unwrap();
        gate.advance(true, false);
        let b_admission =
            observation.admit_verified(&gate, 2, b, || admission_fixture(&source, 2, b, "b"));
        tokio::pin!(b_admission);
        tokio::time::timeout(Duration::from_secs(2), async {
            tokio::select! {
                result = &mut b_admission => panic!("B admitted before relay joined: {}", result.is_ok()),
                result = entered_rx => result.unwrap(),
            }
        }).await.expect("A relay was not aborted for retirement");
        gate.advance(true, false);
        release.0.take().unwrap().send(()).unwrap();
        assert!(
            tokio::time::timeout(Duration::from_secs(2), &mut b_admission)
                .await
                .expect("B admission did not finish after relay release")
                .is_err()
        );
        assert!(gate.state.lock().nonce.is_none());
        assert!(observation.subscription.lock().await.is_none());
        observation
            .admit_verified(&gate, 3, c, || admission_fixture(&source, 3, c, "c"))
            .await
            .unwrap();
        observation.retire_stale(&gate).await;
        assert!(observation
            .read("main", &gate, Some(c.into()), "c")
            .await
            .is_ok());
        observation
            .unsubscribe("main", Some(c.into()), "c")
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn evaluation_failures_and_late_results_do_not_admit_or_retire() {
        let source = SnapshotSource::new(ClientState::unavailable("A".into()).snapshot());
        let observation = Observation::new(&source);
        let gate = DocumentGate::default();
        let a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        gate.advance(true, false);
        *observation.subscription.lock().await = Some(fake_subscription(&source, &gate, a, "a"));
        let b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        gate.advance(true, false);
        let make_b = |epoch| admission_fixture(&source, epoch, b, "new");
        assert!(observation
            .verify_and_admit(&gate, b, |_| Err(()), make_b)
            .await
            .is_err());
        assert!(gate.state.lock().nonce.is_none());
        assert_eq!(
            observation.subscription.lock().await.as_ref().unwrap().id,
            "a"
        );
        let late = Mutex::new(None);
        assert!(observation
            .verify_and_admit(
                &gate,
                b,
                |tx| {
                    *late.lock() = Some(tx);
                    Ok(())
                },
                make_b
            )
            .await
            .is_err());
        assert!(late
            .lock()
            .take()
            .unwrap()
            .send(format!("\"{b}\""))
            .is_err());
        assert!(gate.state.lock().nonce.is_none());
        assert_eq!(
            observation.subscription.lock().await.as_ref().unwrap().id,
            "a"
        );
        assert!(observation
            .verify_and_admit(
                &gate,
                b,
                |tx| {
                    tx.send("\"wrong\"".into()).unwrap();
                    Ok(())
                },
                make_b
            )
            .await
            .is_err());
        assert!(gate.state.lock().nonce.is_none());
        assert_eq!(
            observation.subscription.lock().await.as_ref().unwrap().id,
            "a"
        );
        // Begin a new held verification in A, then commit B before its result.
        observation.retire_stale(&gate).await;
        gate.advance(true, false);
        *observation.subscription.lock().await = Some(fake_subscription(&source, &gate, a, "a"));
        let make = |epoch| admission_fixture(&source, epoch, a, "new");
        let (captured_tx, captured_rx) = tokio::sync::oneshot::channel();
        let held = observation.verify_and_admit(
            &gate,
            a,
            |tx| {
                captured_tx.send(tx).unwrap();
                Ok(())
            },
            make,
        );
        tokio::pin!(held);
        let callback = tokio::select! {
            result = &mut held => panic!("held verification completed: {}", result.is_ok()),
            result = captured_rx => result.unwrap(),
        };
        gate.advance(true, false);
        callback.send(format!("\"{a}\"")).unwrap();
        assert!(held.await.is_err());
        assert!(gate.state.lock().nonce.is_none());
        assert_eq!(
            observation.subscription.lock().await.as_ref().unwrap().id,
            "a"
        );
        observation.retire_stale(&gate).await;
        assert!(observation.subscription.lock().await.is_none());
    }

    #[tokio::test]
    async fn untrusted_commit_retires_then_trusted_commit_admits() {
        let source = SnapshotSource::new(ClientState::unavailable("A".into()).snapshot());
        let observation = Observation::new(&source);
        let gate = DocumentGate::default();
        let a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        gate.advance(true, false);
        *observation.subscription.lock().await = Some(fake_subscription(&source, &gate, a, "a"));
        gate.advance(false, false);
        observation.retire_stale(&gate).await;
        assert!(observation.subscription.lock().await.is_none());
        assert!(gate.current().await.is_err());
        gate.advance(true, false);
        observation
            .admit_verified(&gate, 3, b, || admission_fixture(&source, 3, b, "b"))
            .await
            .unwrap();
        assert!(observation
            .read("main", &gate, Some(b.into()), "b")
            .await
            .is_ok());
        observation
            .unsubscribe("main", Some(b.into()), "b")
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn commits_retire_only_stale_slots_and_exact_cleanup_joins() {
        let source = SnapshotSource::new(ClientState::unavailable("A".into()).snapshot());
        let observation = Observation::new(&source);
        let gate = DocumentGate::default();
        let a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let c = "cccccccccccccccccccccccccccccccc";
        gate.advance(true, false);
        *observation.subscription.lock().await = Some(fake_subscription(&source, &gate, a, "a"));
        gate.advance(true, false);
        observation
            .unsubscribe("main", Some(a.into()), "a")
            .await
            .unwrap();
        assert!(observation.subscription.lock().await.is_none());
        *observation.subscription.lock().await = Some(fake_subscription(&source, &gate, b, "b"));
        gate.advance(true, false);
        observation.retire_stale(&gate).await;
        assert!(observation.subscription.lock().await.is_none());
        let joined = Arc::new(AtomicBool::new(false));
        struct RelayDrop(Arc<AtomicBool>);
        impl Drop for RelayDrop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        let mut successor = fake_subscription(&source, &gate, c, "c");
        successor.task.abort();
        let relay_drop = RelayDrop(joined.clone());
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        successor.task = tauri::async_runtime::spawn(async move {
            let _relay_drop = relay_drop;
            let _ = ready_tx.send(());
            std::future::pending::<()>().await;
        });
        *observation.subscription.lock().await = Some(successor);
        ready_rx.await.unwrap();
        observation.retire_stale(&gate).await; // delayed A/B cleanup must retain C
        assert!(observation
            .read("main", &gate, Some(c.into()), "c")
            .await
            .is_ok());
        {
            let slot = observation.subscription.lock().await;
            assert!(check_vacant(&slot).is_err());
            assert!(check_epoch(&gate.state.lock(), 3, b).is_err());
        }
        observation
            .unsubscribe("main", Some(b.into()), "c")
            .await
            .unwrap();
        assert!(observation.subscription.lock().await.is_some());
        assert!(observation
            .read("main", &gate, Some(a.into()), "c")
            .await
            .is_err());
        observation
            .unsubscribe("main", Some(c.into()), "c")
            .await
            .unwrap();
        assert!(observation.subscription.lock().await.is_none());
        assert!(joined.load(Ordering::Acquire));
        assert_eq!(gate.state.lock().nonce.as_deref(), Some(c));
        assert!(check_epoch(&gate.state.lock(), 3, b).is_err());
        observation
            .unsubscribe("main", Some(c.into()), "c")
            .await
            .unwrap();
        *observation.subscription.lock().await = Some(fake_subscription(&source, &gate, c, "c2"));
        gate.advance(false, true);
        gate.advance(true, false);
        observation.retire_stale(&gate).await;
        assert!(observation.subscription.lock().await.is_none());
        assert!(gate.current().await.is_err());
        assert!(gate.state.lock().closed);
    }

    #[tokio::test]
    async fn simultaneous_verified_requests_have_one_admission() {
        let source = SnapshotSource::new(ClientState::unavailable("A".into()).snapshot());
        let observation = Observation::new(&source);
        let gate = DocumentGate::default();
        let nonce = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        gate.advance(true, false);
        let make = || {
            let source_identity = source.0.lock().identity.clone();
            let identity = source_identity.bind("connection", "id");
            (
                Subscription {
                    window: "main".into(),
                    epoch: 1,
                    nonce: nonce.into(),
                    id: "id".into(),
                    connection: "connection".into(),
                    source: source_identity,
                    task: tauri::async_runtime::spawn(std::future::pending()),
                    hint_pending: Arc::new(AtomicBool::new(false)),
                },
                NativeStateSubscription { identity },
            )
        };
        let (first, second) = tokio::join!(
            observation.admit_verified(&gate, 1, nonce, make),
            observation.admit_verified(&gate, 1, nonce, make),
        );
        assert_ne!(first.is_ok(), second.is_ok());
        observation
            .unsubscribe("main", Some(nonce.into()), "id")
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn verification_is_bounded_exact_and_cannot_restore_an_old_epoch() {
        let gate = DocumentGate::default();
        assert!(gate.current().await.is_err());
        gate.advance(true, false);
        let epoch = gate.current().await.unwrap();
        let nonce = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let (tx, rx) = tokio::sync::oneshot::channel();
        assert!(verify_callback(rx, nonce).await.is_err());
        assert!(tx.send(format!("\"{nonce}\"")).is_err());
        for result in ["null".to_owned(), format!("\"{}\"", "b".repeat(32))] {
            let (tx, rx) = tokio::sync::oneshot::channel();
            tx.send(result).unwrap();
            assert!(verify_callback(rx, nonce).await.is_err());
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        gate.advance(true, false);
        tx.send(format!("\"{nonce}\"")).unwrap();
        verify_callback(rx, nonce).await.unwrap();
        assert!(check_epoch(&gate.state.lock(), epoch, nonce).is_err());
        assert!(valid_document_id(None).is_err());
        assert!(valid_document_id(Some("A".repeat(32))).is_err());
    }

    #[cfg(target_os = "ios")]
    #[test]
    fn media_action_can_only_use_the_observed_attachment() {
        let snapshot = ClientState::unavailable("A".into()).snapshot();
        let old = SnapshotSource::new(snapshot.clone());
        let successor = SnapshotSource::new(snapshot);
        let _observation = Observation::new(&old);
        old.lock().authorized = true;
        let old_attachment = old.0.lock().identity.attachment.clone().unwrap();
        assert!(old.owns_attachment(&old_attachment));

        successor.lock().authorized = true;
        assert!(!successor.owns_attachment(&old_attachment));
        old.lock().revoke_attachment();
        assert!(!old.owns_attachment(&old_attachment));
        old.lock().authorized = true;
        assert!(!old.owns_attachment(&old_attachment));
    }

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
