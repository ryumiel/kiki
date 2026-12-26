use log::{debug, error, warn};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc, Mutex as TokioMutex};

pub use kiki_desktop_contracts::ptt::{JoystickButton, PttBinding, PttTxSlot};

/// Channel-aware PTT events.
#[derive(Debug, Clone)]
pub enum PttEvent {
    Pressed(PttTxSlot),
    Released(PttTxSlot),
}

#[cfg(all(feature = "audio-hardware", any(windows, target_os = "macos", test)))]
#[derive(Clone, Debug)]
pub(crate) struct DirectEdge {
    button: Option<JoystickButton>,
    pub(crate) slot: PttTxSlot,
    pub(crate) id: u64,
    pub(crate) release: bool,
    pub(crate) forced: bool,
    pub(crate) radio: Option<super::event_loop::context::PttPressContext>,
}

#[cfg(all(feature = "audio-hardware", any(windows, target_os = "macos", test)))]
impl DirectEdge {
    pub(crate) fn control(&self) -> String {
        match &self.button {
            Some(button) => format!("{button:?}"),
            None => "Dev TX4".into(),
        }
    }
}

#[cfg(all(feature = "audio-hardware", any(windows, target_os = "macos", test)))]
struct DirectAdmission {
    epochs: Arc<crate::audio::capture::direct_input::Epochs>,
    edges: mpsc::Sender<DirectEdge>,
    snapshot_radio: Option<DirectRadioSnapshot>,
}

#[cfg(all(feature = "audio-hardware", any(windows, target_os = "macos", test)))]
type DirectRadioSnapshot =
    Box<dyn Fn(PttTxSlot) -> Option<super::event_loop::context::PttPressContext> + Send + Sync>;

#[cfg(test)]
#[derive(Clone)]
pub(crate) struct TestEdge {
    pub(crate) button: JoystickButton,
    pub(crate) slot: PttTxSlot,
    pub(crate) id: u64,
    pub(crate) release: bool,
    pub(crate) forced: bool,
}

#[cfg(test)]
type TestObserver = Box<dyn Fn(&mut TestEdge) + Send + Sync>;

/// Serializable snapshot of the PTT subsystem state.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PttState {
    pub active_channel: Option<PttTxSlot>,
    pub bindings: HashMap<PttTxSlot, PttBinding>,
    pub is_listening: bool,
    pub listening_channel: Option<PttTxSlot>,
}

/// A captured binding paired with the channel it was captured for.
/// Self-describing so the frontend doesn't need to track listening_channel
/// independently (the backend clears it before the frontend can poll).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapturedBinding {
    pub channel: PttTxSlot,
    pub binding: PttBinding,
}

/// Consolidated PTT state behind a single mutex for atomic snapshots.
struct PttInnerState {
    active_channel: Option<PttTxSlot>,
    active_button: Option<JoystickButton>,
    bindings: HashMap<PttTxSlot, PttBinding>,
    listening_channel: Option<PttTxSlot>,
    #[cfg(all(feature = "audio-hardware", any(windows, target_os = "macos", test)))]
    direct: Option<DirectAdmission>,
    #[cfg(all(feature = "audio-hardware", any(windows, target_os = "macos", test)))]
    direct_next: u64,
    #[cfg(all(feature = "audio-hardware", any(windows, target_os = "macos", test)))]
    direct_active: Option<u64>,
    #[cfg(test)]
    next_edge: u64,
    #[cfg(test)]
    active_edge: Option<u64>,
}

pub struct PttHandler {
    state: Arc<Mutex<PttInnerState>>,
    event_tx: mpsc::Sender<PttEvent>,
    event_rx: Arc<TokioMutex<mpsc::Receiver<PttEvent>>>,
    captured_binding_tx: mpsc::Sender<CapturedBinding>,
    captured_binding_rx: Arc<Mutex<mpsc::Receiver<CapturedBinding>>>,
    state_notify_tx: broadcast::Sender<PttState>,
    captured_notify_tx: broadcast::Sender<CapturedBinding>,
    #[cfg(test)]
    test_edges: Mutex<Option<std::sync::mpsc::SyncSender<TestEdge>>>,
    #[cfg(test)]
    test_observer: Mutex<Option<TestObserver>>,
    #[cfg(test)]
    test_edges_lost: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    test_invalid_edges: [std::sync::atomic::AtomicU64; 64],
    #[cfg(test)]
    activation_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

#[allow(clippy::new_without_default)]
impl PttHandler {
    #[cfg(all(feature = "audio-hardware", any(windows, target_os = "macos", test)))]
    pub(crate) fn install_direct_admission(
        &self,
        epochs: Arc<crate::audio::capture::direct_input::Epochs>,
        snapshot_radio: Option<DirectRadioSnapshot>,
    ) -> Option<mpsc::Receiver<DirectEdge>> {
        let mut state = self.state.lock();
        if state.direct.is_some() || state.active_channel.is_some() {
            return None;
        }
        let (edges, receiver) = mpsc::channel(64);
        state.direct = Some(DirectAdmission {
            epochs,
            edges,
            snapshot_radio,
        });
        Some(receiver)
    }

    /// Serialize input retirement with the direct owner's one try_write.
    #[cfg(all(feature = "audio-hardware", any(windows, target_os = "macos", test)))]
    pub(crate) fn direct_write_fence<T>(&self, ids: &[u64], write: impl FnOnce(bool) -> T) -> T {
        let state = self.state.lock();
        match &state.direct {
            Some(direct) => direct.epochs.with_write_permit(ids, write),
            None => write(true),
        }
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn latest_direct_epoch(&self) -> u64 {
        self.state.lock().direct_next
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn publish_local_start(&self, epoch: u64, start: impl FnOnce()) {
        let state = self.state.lock();
        if state.direct_next == epoch {
            if let Some(direct) = &state.direct {
                direct.epochs.with_write_permit(&[epoch], |retired| {
                    if !retired {
                        start();
                    }
                });
            }
        }
    }

    #[cfg(all(feature = "audio-hardware", any(windows, target_os = "macos", test)))]
    fn direct_edge(
        state: &mut PttInnerState,
        button: Option<&JoystickButton>,
        slot: PttTxSlot,
        release: bool,
        forced: bool,
    ) {
        if state.direct.is_none() {
            return;
        }
        let id = if release || forced {
            let Some(id) = state.direct_active.take() else {
                return;
            };
            id
        } else {
            let Some(id) = state.direct_next.checked_add(1) else {
                return;
            };
            state.direct_next = id;
            state.direct_active = Some(id);
            id
        };
        let direct = state.direct.as_ref().expect("checked direct admission");
        if !release && !forced {
            direct
                .epochs
                .latest
                .store(id, std::sync::atomic::Ordering::Release);
        }
        if forced {
            direct.epochs.publish_retirement(id);
        }
        let queued = direct
            .edges
            .try_send(DirectEdge {
                button: button.cloned(),
                slot,
                id,
                release,
                forced,
                radio: if !release && !forced && slot != PttTxSlot::TX4 {
                    direct
                        .snapshot_radio
                        .as_ref()
                        .and_then(|snapshot| snapshot(slot))
                } else {
                    None
                },
            })
            .is_ok();
        if !queued {
            direct.epochs.publish_retirement(id);
        }
        // A producer can see the epoch only after the corresponding edge is queued.
        direct.epochs.desired.store(
            if queued && !release && !forced { id } else { 0 },
            std::sync::atomic::Ordering::Release,
        );
    }

    fn has_direct_admission(state: &PttInnerState) -> bool {
        #[cfg(all(feature = "audio-hardware", any(windows, target_os = "macos", test)))]
        return state.direct.is_some();
        #[cfg(not(all(feature = "audio-hardware", any(windows, target_os = "macos", test))))]
        {
            let _ = state;
            false
        }
    }
    #[cfg(test)]
    pub(crate) fn test_install_observer(&self, observer: TestObserver) {
        *self.test_observer.lock() = Some(observer);
    }
    #[cfg(test)]
    pub(crate) fn test_edge_receiver(&self) -> std::sync::mpsc::Receiver<TestEdge> {
        let (sender, receiver) = std::sync::mpsc::sync_channel(8);
        *self.test_edges.lock() = Some(sender);
        receiver
    }

    #[cfg(test)]
    pub(crate) fn test_edges_lost(&self) -> bool {
        self.test_edges_lost
            .load(std::sync::atomic::Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn test_edge_invalid(&self, edge: u64) -> bool {
        let _state = self.state.lock();
        self.test_edge_invalid_locked(edge)
    }

    #[cfg(test)]
    fn test_edge_invalid_locked(&self, edge: u64) -> bool {
        edge != 0
            && self.test_invalid_edges[edge as usize % 64]
                .load(std::sync::atomic::Ordering::Acquire)
                >= edge
    }

    #[cfg(test)]
    fn test_invalidate_edge(&self, edge: u64) {
        if edge != 0 {
            self.test_invalid_edges[edge as usize % 64]
                .fetch_max(edge, std::sync::atomic::Ordering::AcqRel);
        }
    }

    #[cfg(test)]
    fn test_send_edge(&self, mut edge: TestEdge) {
        if edge.forced {
            self.test_invalidate_edge(edge.id);
        }
        if let Some(observer) = self.test_observer.lock().as_ref() {
            observer(&mut edge);
        }
        let id = edge.id;
        if let Some(sender) = self.test_edges.lock().as_ref() {
            if sender.try_send(edge).is_err() {
                self.test_invalidate_edge(id);
                self.test_edges_lost
                    .store(true, std::sync::atomic::Ordering::Release);
            }
        }
    }
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel(32);
        let (cap_tx, cap_rx) = mpsc::channel(1);
        let (state_tx, _) = broadcast::channel(16);
        let (captured_notify_tx, _) = broadcast::channel(4);
        Self {
            state: Arc::new(Mutex::new(PttInnerState {
                active_channel: None,
                active_button: None,
                bindings: HashMap::new(),
                listening_channel: None,
                #[cfg(all(feature = "audio-hardware", any(windows, target_os = "macos", test)))]
                direct: None,
                #[cfg(all(feature = "audio-hardware", any(windows, target_os = "macos", test)))]
                direct_next: 0,
                #[cfg(all(feature = "audio-hardware", any(windows, target_os = "macos", test)))]
                direct_active: None,
                #[cfg(test)]
                next_edge: 0,
                #[cfg(test)]
                active_edge: None,
            })),
            event_tx: tx,
            event_rx: Arc::new(TokioMutex::new(rx)),
            captured_binding_tx: cap_tx,
            captured_binding_rx: Arc::new(Mutex::new(cap_rx)),
            state_notify_tx: state_tx,
            captured_notify_tx,
            #[cfg(test)]
            test_edges: Mutex::new(None),
            #[cfg(test)]
            test_observer: Mutex::new(None),
            #[cfg(test)]
            test_edges_lost: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            test_invalid_edges: std::array::from_fn(|_| std::sync::atomic::AtomicU64::new(0)),
            #[cfg(test)]
            activation_hook: Mutex::new(None),
        }
    }

    pub fn subscribe_state(&self) -> broadcast::Receiver<PttState> {
        self.state_notify_tx.subscribe()
    }

    pub fn subscribe_captured_binding(&self) -> broadcast::Receiver<CapturedBinding> {
        self.captured_notify_tx.subscribe()
    }

    fn notify_state_change(&self) {
        let _ = self.state_notify_tx.send(self.get_state());
    }

    /// Set a binding for a specific channel slot.
    pub fn set_binding(&self, channel: PttTxSlot, binding: Option<PttBinding>) {
        {
            let mut state = self.state.lock();
            match binding {
                Some(b) => {
                    state.bindings.insert(channel, b);
                }
                None => {
                    state.bindings.remove(&channel);
                }
            }
        }
        self.notify_state_change();
    }

    /// Configuration application must never replace an actively transmitting binding.
    pub fn try_apply_bindings(&self, bindings: HashMap<PttTxSlot, PttBinding>) -> bool {
        {
            let mut state = self.state.lock();
            if state.active_channel.is_some() {
                return false;
            }
            state.bindings = bindings;
        }
        self.notify_state_change();
        true
    }

    /// Get the binding for a specific channel.
    #[allow(dead_code)]
    pub fn get_binding(&self, channel: PttTxSlot) -> Option<PttBinding> {
        self.state.lock().bindings.get(&channel).cloned()
    }

    /// Get all bindings.
    #[allow(dead_code)]
    pub fn get_bindings(&self) -> HashMap<PttTxSlot, PttBinding> {
        self.state.lock().bindings.clone()
    }

    /// Replace all bindings atomically with the provided map.
    /// Slots not present in the new map are removed.
    pub fn replace_all_bindings(&self, bindings: HashMap<PttTxSlot, PttBinding>) {
        {
            let mut state = self.state.lock();
            state.bindings = bindings;
        }
        self.notify_state_change();
    }

    /// Start listening for a joystick button press to bind to the given
    /// channel.
    pub fn start_listening(&self, channel: PttTxSlot) {
        let _ = self.captured_binding_rx.lock().try_recv();
        self.state.lock().listening_channel = Some(channel);
        self.notify_state_change();
    }

    /// Stop listening mode.
    pub fn stop_listening(&self) {
        self.state.lock().listening_channel = None;
        self.notify_state_change();
    }

    /// Whether currently in listening mode.
    #[allow(dead_code)]
    pub fn is_listening(&self) -> bool {
        self.state.lock().listening_channel.is_some()
    }

    /// Which channel we're listening for (if any).
    #[allow(dead_code)]
    pub fn listening_channel(&self) -> Option<PttTxSlot> {
        self.state.lock().listening_channel
    }

    pub fn try_get_captured_binding(&self) -> Option<CapturedBinding> {
        self.captured_binding_rx.lock().try_recv().ok()
    }

    /// Called when a joystick button is pressed.
    ///
    /// In listening mode: captures the button for the target channel.
    /// In normal mode: finds which channel this button is bound to and
    /// activates it.
    ///
    /// First-press-wins: rejects if another channel is already active.
    /// Returns `Ok(Some(channel))` on activation, `Ok(None)` if no binding
    /// matched (or captured in listening mode), `Err(active)` if blocked.
    pub fn on_joystick_button_down(
        &self,
        button: &JoystickButton,
    ) -> Result<Option<PttTxSlot>, PttTxSlot> {
        self.route_joystick_button_down(button).0
    }

    /// Also reports whether the legacy listener took this press.
    pub(super) fn route_joystick_button_down(
        &self,
        button: &JoystickButton,
    ) -> (Result<Option<PttTxSlot>, PttTxSlot>, bool) {
        // Listening mode: capture the button for the target channel
        {
            let mut state = self.state.lock();
            if let Some(channel) = state.listening_channel.take() {
                let captured = CapturedBinding {
                    channel,
                    binding: PttBinding {
                        button: button.clone(),
                        display_name: format!(
                            "{} Button {}",
                            button.device_name, button.button_code
                        ),
                    },
                };
                drop(state);
                let _ = self.captured_notify_tx.send(captured.clone());
                if let Err(e) = self.captured_binding_tx.try_send(captured) {
                    match e {
                        tokio::sync::mpsc::error::TrySendError::Full(_) => {
                            debug!(
                                "Captured binding channel full; previous binding not yet drained"
                            );
                        }
                        tokio::sync::mpsc::error::TrySendError::Closed(_) => {
                            error!("Failed to send captured binding: channel closed");
                        }
                    }
                }
                self.notify_state_change();
                return (Ok(None), true);
            }
        }

        // Normal mode: find which channel this button is bound to
        // Binding lookup and activation share admission with replacement.
        let mut state = self.state.lock();
        let channel = state
            .bindings
            .iter()
            .find(|(_, b)| b.button == *button)
            .map(|(ch, _)| *ch);

        let Some(channel) = channel else {
            return (Ok(None), false);
        };

        #[cfg(test)]
        if let Some(hook) = self.activation_hook.lock().take() {
            hook();
        }

        // First-press-wins policy
        if let Some(existing) = state.active_channel {
            if existing != channel {
                return (Err(existing), false);
            }
            return (Ok(Some(channel)), false);
        }

        state.active_channel = Some(channel);
        state.active_button = Some(button.clone());
        #[cfg(all(feature = "audio-hardware", any(windows, target_os = "macos", test)))]
        Self::direct_edge(&mut state, Some(button), channel, false, false);
        #[cfg(test)]
        {
            state.next_edge += 1;
            state.active_edge = Some(state.next_edge);
            self.test_send_edge(TestEdge {
                button: button.clone(),
                slot: channel,
                id: state.next_edge,
                release: false,
                forced: false,
            });
        }
        #[cfg(test)]
        let accepted_id = state.active_edge.unwrap_or(0);
        let direct = Self::has_direct_admission(&state);
        let sent = self.queue_event(direct, PttEvent::Pressed(channel));
        #[cfg(not(test))]
        drop(state);
        if let Err(e) = sent {
            #[cfg(test)]
            {
                self.test_edges_lost
                    .store(true, std::sync::atomic::Ordering::Release);
                self.test_invalidate_edge(accepted_id);
            }
            match e {
                tokio::sync::mpsc::error::TrySendError::Full(_) => {
                    warn!("PTT event channel full; press event dropped");
                }
                tokio::sync::mpsc::error::TrySendError::Closed(_) => {
                    error!("Failed to send press event: channel closed");
                }
            }
        }
        #[cfg(test)]
        drop(state);
        self.notify_state_change();
        (Ok(Some(channel)), false)
    }

    /// Called when a joystick button is released.
    /// Only clears the active channel if it matches the released button's
    /// binding.
    pub fn on_joystick_button_up(&self, button: &JoystickButton) {
        let mut state = self.state.lock();
        if state.active_button.as_ref() != Some(button) {
            return;
        }
        if let Some(channel) = state.active_channel.take() {
            #[cfg(all(feature = "audio-hardware", any(windows, target_os = "macos", test)))]
            Self::direct_edge(&mut state, Some(button), channel, true, false);
            #[cfg(test)]
            let accepted_id = state.active_edge.unwrap_or(0);
            #[cfg(test)]
            if let Some(id) = state.active_edge.take() {
                self.test_send_edge(TestEdge {
                    button: button.clone(),
                    slot: channel,
                    id,
                    release: true,
                    forced: false,
                });
            }
            state.active_channel = None;
            state.active_button = None;
            let direct = Self::has_direct_admission(&state);
            let sent = self.queue_event(direct, PttEvent::Released(channel));
            #[cfg(not(test))]
            drop(state);
            if let Err(e) = sent {
                #[cfg(test)]
                {
                    self.test_edges_lost
                        .store(true, std::sync::atomic::Ordering::Release);
                    self.test_invalidate_edge(accepted_id);
                }
                match e {
                    tokio::sync::mpsc::error::TrySendError::Full(_) => {
                        warn!("PTT event channel full; release event dropped");
                    }
                    tokio::sync::mpsc::error::TrySendError::Closed(_) => {
                        error!("Failed to send release event: channel closed");
                    }
                }
            }
            #[cfg(test)]
            drop(state);
            self.notify_state_change();
        }
    }

    // Producers enqueue under the state lock, in button order. Leave the
    // last slot for release so a full queue cannot strand a held claim.
    fn queue_event(
        &self,
        direct: bool,
        event: PttEvent,
    ) -> Result<(), mpsc::error::TrySendError<PttEvent>> {
        if direct {
            return Ok(());
        }
        if matches!(event, PttEvent::Pressed(_)) && self.event_tx.capacity() < 2 {
            return Err(mpsc::error::TrySendError::Full(event));
        }
        self.event_tx.try_send(event)
    }

    pub fn simulate_press(&self, channel: PttTxSlot) -> Result<(), PttTxSlot> {
        let mut state = self.state.lock();
        let direct = channel == PttTxSlot::TX4 && Self::has_direct_admission(&state);
        if let Some(existing) = state.active_channel {
            if existing != channel || (direct && state.active_button.is_some()) {
                return Err(existing);
            }
            return Ok(());
        }
        state.active_channel = Some(channel);
        state.active_button = None;
        #[cfg(all(feature = "audio-hardware", any(windows, target_os = "macos", test)))]
        if direct {
            Self::direct_edge(&mut state, None, channel, false, false);
        }
        let sent = self.queue_event(direct, PttEvent::Pressed(channel));
        drop(state);
        if let Err(e) = sent {
            match e {
                tokio::sync::mpsc::error::TrySendError::Full(_) => {
                    warn!("PTT event channel full; simulated press event dropped");
                }
                tokio::sync::mpsc::error::TrySendError::Closed(_) => {
                    error!("Failed to send simulated press event: channel closed");
                }
            }
        }
        self.notify_state_change();
        Ok(())
    }

    pub fn simulate_release(&self, channel: PttTxSlot) {
        let mut state = self.state.lock();
        let direct_admission = Self::has_direct_admission(&state);
        let simulated_direct = direct_admission && channel == PttTxSlot::TX4;
        // A Dev TX4 release can finish only the Dev press that owns the channel.
        if direct_admission
            && (simulated_direct || state.active_channel == Some(PttTxSlot::TX4))
            && (state.active_channel != Some(channel) || state.active_button.is_some())
        {
            return;
        }
        let direct = simulated_direct || (direct_admission && state.active_button.is_some());
        // Preserve the button that must deliver the active slot's release.
        if !direct && state.active_channel.is_some_and(|active| active != channel) {
            return;
        }
        #[cfg(all(feature = "audio-hardware", any(windows, target_os = "macos", test)))]
        if let Some(slot) = state.active_channel.filter(|_| direct) {
            let button = state.active_button.clone();
            Self::direct_edge(
                &mut state,
                button.as_ref(),
                slot,
                simulated_direct,
                !simulated_direct,
            );
        }
        #[cfg(test)]
        if let (Some(id), Some(button), Some(slot)) = (
            state.active_edge.take(),
            state.active_button.clone(),
            state.active_channel,
        ) {
            self.test_send_edge(TestEdge {
                button,
                slot,
                id,
                release: false,
                forced: true,
            });
        }
        state.active_channel = None;
        state.active_button = None;
        let sent = self.queue_event(direct, PttEvent::Released(channel));
        drop(state);
        if let Err(e) = sent {
            match e {
                tokio::sync::mpsc::error::TrySendError::Full(_) => {
                    warn!("PTT event channel full; simulated release event dropped");
                }
                tokio::sync::mpsc::error::TrySendError::Closed(_) => {
                    error!("Failed to send simulated release event: channel closed");
                }
            }
        }
        self.notify_state_change();
    }

    /// Force-release any active channel (e.g. on joystick disconnect).
    pub fn release_all(&self) {
        let mut state = self.state.lock();
        if let Some(channel) = state.active_channel.take() {
            let direct = Self::has_direct_admission(&state)
                && (state.active_button.is_some() || channel == PttTxSlot::TX4);
            #[cfg(all(feature = "audio-hardware", any(windows, target_os = "macos", test)))]
            if direct {
                let button = state.active_button.clone();
                Self::direct_edge(&mut state, button.as_ref(), channel, false, true);
            }
            #[cfg(test)]
            if let (Some(id), Some(button)) =
                (state.active_edge.take(), state.active_button.clone())
            {
                self.test_send_edge(TestEdge {
                    button,
                    slot: channel,
                    id,
                    release: false,
                    forced: true,
                });
            }
            state.active_button = None;
            let sent = self.queue_event(direct, PttEvent::Released(channel));
            drop(state);
            if let Err(e) = sent {
                #[cfg(test)]
                self.test_edges_lost
                    .store(true, std::sync::atomic::Ordering::Release);
                match e {
                    tokio::sync::mpsc::error::TrySendError::Full(_) => {
                        warn!("PTT event channel full; release_all event dropped");
                    }
                    tokio::sync::mpsc::error::TrySendError::Closed(_) => {
                        error!("Failed to send release event in release_all: channel closed");
                    }
                }
            }
            self.notify_state_change();
        }
    }

    /// Which channel is currently active (pressed).
    #[allow(dead_code)]
    pub fn active_channel(&self) -> Option<PttTxSlot> {
        self.state.lock().active_channel
    }

    /// Whether any channel is currently pressed.
    #[allow(dead_code)]
    pub fn is_pressed(&self) -> bool {
        self.state.lock().active_channel.is_some()
    }

    /// Snapshot of the full PTT state.
    pub fn get_state(&self) -> PttState {
        let state = self.state.lock();
        PttState {
            active_channel: state.active_channel,
            bindings: state.bindings.clone(),
            is_listening: state.listening_channel.is_some(),
            listening_channel: state.listening_channel,
        }
    }

    #[allow(dead_code)]
    pub fn get_event_tx(&self) -> mpsc::Sender<PttEvent> {
        self.event_tx.clone()
    }

    pub fn get_event_rx(&self) -> Arc<TokioMutex<mpsc::Receiver<PttEvent>>> {
        self.event_rx.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_button(device: &str, code: u32) -> JoystickButton {
        JoystickButton {
            device_uuid: Some(format!("uuid-{}", device)),
            device_name: device.to_string(),
            button_code: code,
        }
    }

    fn make_binding(device: &str, code: u32) -> PttBinding {
        PttBinding {
            button: make_button(device, code),
            display_name: format!("{} Button {}", device, code),
        }
    }

    #[cfg(feature = "audio-hardware")]
    #[test]
    fn direct_admission_binds_epoch_to_physical_edges_and_disconnect() {
        use std::sync::atomic::Ordering;
        let handler = PttHandler::new();
        let epochs = Arc::new(crate::audio::capture::direct_input::Epochs::default());
        let mut edges = handler
            .install_direct_admission(epochs.clone(), None)
            .unwrap();
        let button = make_button("Original", 1);
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Original", 1)));
        handler.on_joystick_button_down(&button).unwrap();
        let press = edges.try_recv().unwrap();
        assert_eq!(epochs.desired.load(Ordering::Acquire), press.id);
        assert_eq!(press.button.as_ref(), Some(&button));
        assert_eq!(press.slot, PttTxSlot::TX1);
        assert!(!press.release && !press.forced);
        assert!(press.radio.is_none());
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Replacement", 2)));
        handler.on_joystick_button_up(&button);
        let release = edges.try_recv().unwrap();
        assert_eq!(release.id, press.id);
        assert!(release.release && !release.forced);
        assert_eq!(epochs.desired.load(Ordering::Acquire), 0);
        let replacement = make_button("Replacement", 2);
        handler.on_joystick_button_down(&replacement).unwrap();
        let next = edges.try_recv().unwrap();
        handler.release_all();
        let forced = edges.try_recv().unwrap();
        assert!(forced.forced && !forced.release);
        assert_eq!(next.id, forced.id);
        assert!(epochs.faulted(next.id));
        assert!(handler.direct_write_fence(&[next.id], |invalid| invalid));
        assert!(!handler.direct_write_fence(&[press.id], |invalid| invalid));
        epochs.publish_retirement(press.id);
        assert!(handler.direct_write_fence(&[press.id], |invalid| invalid));
    }

    #[test]
    fn accepted_physical_edges_notify_the_owner_before_returning() {
        let handler = PttHandler::new();
        let observed = Arc::new(Mutex::new(Vec::new()));
        let target = observed.clone();
        handler.test_install_observer(Box::new(move |edge| {
            target.lock().push((edge.id, edge.release))
        }));
        let button = make_button("Original", 1);
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Original", 1)));
        handler.on_joystick_button_down(&button).unwrap();
        assert_eq!(*observed.lock(), [(1, false)]);
        handler.on_joystick_button_up(&button);
        assert_eq!(*observed.lock(), [(1, false), (1, true)]);
    }

    #[test]
    fn accepted_edge_preserves_physical_identity_through_rebind() {
        let handler = PttHandler::new();
        let edges = handler.test_edge_receiver();
        let original = make_button("Original", 1);
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Original", 1)));
        handler.on_joystick_button_down(&original).unwrap();
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Replacement", 2)));
        handler.on_joystick_button_up(&original);
        let down = edges.try_recv().unwrap();
        let up = edges.try_recv().unwrap();
        assert_eq!(down.button, original);
        assert_eq!(down.slot, PttTxSlot::TX1);
        assert_eq!(up.id, down.id);
        assert_eq!(up.button, original);
        assert!(!down.release);
        assert!(up.release);
    }

    #[test]
    fn disconnect_is_not_a_matching_release() {
        let handler = PttHandler::new();
        let edges = handler.test_edge_receiver();
        let button = make_button("Original", 1);
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Original", 1)));
        handler.on_joystick_button_down(&button).unwrap();
        handler.release_all();
        let down = edges.try_recv().unwrap();
        let retired = edges.try_recv().unwrap();
        assert_eq!(down.id, retired.id);
        assert!(retired.forced);
    }

    #[test]
    fn dropped_legacy_edge_invalidates_fixture_queue() {
        let handler = PttHandler::new();
        let _edges = handler.test_edge_receiver();
        for _ in 0..32 {
            handler
                .event_tx
                .try_send(PttEvent::Released(PttTxSlot::TX1))
                .unwrap();
        }
        let button = make_button("Original", 1);
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Original", 1)));
        handler.on_joystick_button_down(&button).unwrap();
        assert!(handler.test_edges_lost());
    }

    #[tokio::test]
    async fn lost_edge_does_not_invalidate_a_later_physical_press() {
        let handler = PttHandler::new();
        let _edges = handler.test_edge_receiver();
        for _ in 0..32 {
            handler
                .event_tx
                .try_send(PttEvent::Released(PttTxSlot::TX1))
                .unwrap();
        }
        let button = make_button("Original", 1);
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Original", 1)));
        handler.on_joystick_button_down(&button).unwrap();
        handler.on_joystick_button_up(&button);
        assert!(handler.test_edge_invalid(1));
        let events = handler.get_event_rx();
        let mut events = events.lock().await;
        while events.try_recv().is_ok() {}
        drop(events);
        handler.on_joystick_button_down(&button).unwrap();
        assert!(!handler.test_edge_invalid(2));
    }

    // ── PttTxSlot enum ──

    #[test]
    fn physical_press_rebind_interleaving_preserves_release() {
        let handler = Arc::new(PttHandler::new());
        let button = make_button("Original", 1);
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Original", 1)));
        let weak = Arc::downgrade(&handler);
        *handler.activation_hook.lock() = Some(Box::new(move || {
            let handler = weak.upgrade().unwrap();
            // Attempt replacement at the exact lookup/activation boundary.
            // A held admission lock means replacement must wait until the
            // press becomes active, when the public operation rejects it.
            if handler.state.try_lock().is_some() {
                assert!(handler.try_apply_bindings(HashMap::from([(
                    PttTxSlot::TX1,
                    make_binding("Replacement", 2),
                )])));
            }
        }));
        assert_eq!(
            handler.on_joystick_button_down(&button),
            Ok(Some(PttTxSlot::TX1))
        );
        handler.on_joystick_button_up(&button);
        assert_eq!(handler.get_state().active_channel, None);
        let mut events = handler.event_rx.try_lock().unwrap();
        assert!(matches!(
            events.try_recv(),
            Ok(PttEvent::Pressed(PttTxSlot::TX1))
        ));
        assert!(matches!(
            events.try_recv(),
            Ok(PttEvent::Released(PttTxSlot::TX1))
        ));
        drop(events);
        // Release is tied to the admitted physical source even if a legacy
        // setup caller subsequently removes its mapping.
        assert_eq!(
            handler.on_joystick_button_down(&button),
            Ok(Some(PttTxSlot::TX1))
        );
        handler.set_binding(PttTxSlot::TX1, None);
        handler.on_joystick_button_up(&button);
        assert_eq!(handler.get_state().active_channel, None);
    }

    #[test]
    fn configuration_cannot_rebind_an_active_transmission() {
        let handler = PttHandler::new();
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Original", 1)));
        handler.simulate_press(PttTxSlot::TX1).unwrap();
        let proposed = HashMap::from([(PttTxSlot::TX1, make_binding("Replacement", 2))]);
        assert!(!handler.try_apply_bindings(proposed.clone()));
        assert_eq!(
            handler
                .get_binding(PttTxSlot::TX1)
                .unwrap()
                .button
                .device_name,
            "Original"
        );
        handler.simulate_release(PttTxSlot::TX1);
        assert!(handler.try_apply_bindings(proposed));
        assert_eq!(
            handler
                .get_binding(PttTxSlot::TX1)
                .unwrap()
                .button
                .device_name,
            "Replacement"
        );
    }

    #[test]
    fn test_ptt_tx_slot_has_4_variants() {
        assert_eq!(PttTxSlot::ALL.len(), 4);
        let expected = [
            PttTxSlot::TX1,
            PttTxSlot::TX2,
            PttTxSlot::TX3,
            PttTxSlot::TX4,
        ];
        assert_eq!(PttTxSlot::ALL, expected);
    }

    #[test]
    fn test_ptt_tx_slot_eq_and_hash() {
        let mut map: HashMap<PttTxSlot, &str> = HashMap::new();
        map.insert(PttTxSlot::TX1, "tx1");
        map.insert(PttTxSlot::TX2, "tx2");
        assert_eq!(map.get(&PttTxSlot::TX1), Some(&"tx1"));
        assert_eq!(map.get(&PttTxSlot::TX2), Some(&"tx2"));
        assert_eq!(map.get(&PttTxSlot::TX3), None);
    }

    #[test]
    fn test_ptt_tx_slot_serialization() {
        let json = serde_json::to_string(&PttTxSlot::TX1).unwrap();
        let parsed: PttTxSlot = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, PttTxSlot::TX1);
    }

    #[test]
    fn test_ptt_tx_slot_serde_round_trip() {
        assert_eq!(serde_json::to_string(&PttTxSlot::TX1).unwrap(), r#""TX1""#);
        assert_eq!(serde_json::to_string(&PttTxSlot::TX2).unwrap(), r#""TX2""#);
        assert_eq!(serde_json::to_string(&PttTxSlot::TX3).unwrap(), r#""TX3""#);
        assert_eq!(serde_json::to_string(&PttTxSlot::TX4).unwrap(), r#""TX4""#);
        for slot in PttTxSlot::ALL {
            let json = serde_json::to_string(&slot).unwrap();
            let parsed: PttTxSlot = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, slot);
        }
    }

    // ── Initial state ──

    #[test]
    fn test_handler_initial_state() {
        let handler = PttHandler::new();
        assert!(!handler.is_pressed());
        assert!(handler.active_channel().is_none());
        assert!(!handler.is_listening());
        assert!(handler.listening_channel().is_none());
        assert!(handler.get_bindings().is_empty());
    }

    // ── Multi-binding independence ──

    #[test]
    fn test_multi_binding_set_and_get() {
        let handler = PttHandler::new();
        let b1 = make_binding("Warthog", 0);
        let b2 = make_binding("Warthog", 3);

        handler.set_binding(PttTxSlot::TX1, Some(b1));
        handler.set_binding(PttTxSlot::TX2, Some(b2));

        assert_eq!(
            handler
                .get_binding(PttTxSlot::TX1)
                .unwrap()
                .button
                .button_code,
            0
        );
        assert_eq!(
            handler
                .get_binding(PttTxSlot::TX2)
                .unwrap()
                .button
                .button_code,
            3
        );
        assert!(handler.get_binding(PttTxSlot::TX3).is_none());
    }

    #[test]
    fn test_multi_binding_independence() {
        let handler = PttHandler::new();
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Warthog", 0)));
        handler.set_binding(PttTxSlot::TX2, Some(make_binding("Warthog", 3)));

        // Remove TX1 binding — TX2 should be unaffected
        handler.set_binding(PttTxSlot::TX1, None);
        assert!(handler.get_binding(PttTxSlot::TX1).is_none());
        assert!(handler.get_binding(PttTxSlot::TX2).is_some());
    }

    #[test]
    fn test_get_bindings_returns_all() {
        let handler = PttHandler::new();
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Warthog", 0)));
        handler.set_binding(PttTxSlot::TX3, Some(make_binding("Warthog", 1)));
        handler.set_binding(PttTxSlot::TX4, Some(make_binding("Warthog", 2)));

        let bindings = handler.get_bindings();
        assert_eq!(bindings.len(), 3);
        assert!(bindings.contains_key(&PttTxSlot::TX1));
        assert!(bindings.contains_key(&PttTxSlot::TX3));
        assert!(bindings.contains_key(&PttTxSlot::TX4));
    }

    // ── Press / Release basics ──

    #[test]
    fn test_joystick_button_down_activates_slot() {
        let handler = PttHandler::new();
        let button = make_button("Warthog", 5);
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Warthog", 5)));

        let result = handler.on_joystick_button_down(&button);
        assert_eq!(result, Ok(Some(PttTxSlot::TX1)));
        assert!(handler.is_pressed());
        assert_eq!(handler.active_channel(), Some(PttTxSlot::TX1));
    }

    #[test]
    fn test_joystick_button_up_releases_slot() {
        let handler = PttHandler::new();
        let button = make_button("Warthog", 5);
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Warthog", 5)));

        handler.on_joystick_button_down(&button).unwrap();
        handler.on_joystick_button_up(&button);

        assert!(!handler.is_pressed());
        assert!(handler.active_channel().is_none());
    }

    #[test]
    fn test_unbound_button_does_nothing() {
        let handler = PttHandler::new();
        let button = make_button("Warthog", 99);

        let result = handler.on_joystick_button_down(&button);
        assert_eq!(result, Ok(None));
        assert!(!handler.is_pressed());
    }

    // ── First-press-wins ──

    #[test]
    fn test_first_press_wins_rejects_second_slot() {
        let handler = PttHandler::new();
        let btn_tx1 = make_button("Warthog", 0);
        let btn_tx2 = make_button("Warthog", 3);
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Warthog", 0)));
        handler.set_binding(PttTxSlot::TX2, Some(make_binding("Warthog", 3)));

        // Press TX1
        let r = handler.on_joystick_button_down(&btn_tx1);
        assert_eq!(r, Ok(Some(PttTxSlot::TX1)));

        // Press TX2 while TX1 is held — should be rejected
        let r = handler.on_joystick_button_down(&btn_tx2);
        assert_eq!(r, Err(PttTxSlot::TX1));

        // TX1 still active
        assert_eq!(handler.active_channel(), Some(PttTxSlot::TX1));
    }

    #[test]
    fn test_same_slot_double_press_is_idempotent() {
        let handler = PttHandler::new();
        let button = make_button("Warthog", 5);
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Warthog", 5)));

        handler.on_joystick_button_down(&button).unwrap();
        let r = handler.on_joystick_button_down(&button);
        assert_eq!(r, Ok(Some(PttTxSlot::TX1)));
        assert_eq!(handler.active_channel(), Some(PttTxSlot::TX1));
    }

    #[test]
    fn test_second_slot_allowed_after_first_released() {
        let handler = PttHandler::new();
        let btn_tx1 = make_button("Warthog", 0);
        let btn_tx2 = make_button("Warthog", 3);
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Warthog", 0)));
        handler.set_binding(PttTxSlot::TX2, Some(make_binding("Warthog", 3)));

        handler.on_joystick_button_down(&btn_tx1).unwrap();
        handler.on_joystick_button_up(&btn_tx1);

        let r = handler.on_joystick_button_down(&btn_tx2);
        assert_eq!(r, Ok(Some(PttTxSlot::TX2)));
        assert_eq!(handler.active_channel(), Some(PttTxSlot::TX2));
    }

    // ── release_all ──

    #[test]
    fn test_release_all_clears_active_slot() {
        let handler = PttHandler::new();
        let button = make_button("Warthog", 5);
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Warthog", 5)));

        handler.on_joystick_button_down(&button).unwrap();
        assert!(handler.is_pressed());

        handler.release_all();
        assert!(!handler.is_pressed());
        assert!(handler.active_channel().is_none());
    }

    #[test]
    fn test_release_all_when_nothing_active_is_noop() {
        let handler = PttHandler::new();
        handler.release_all(); // Should not panic or send events
        assert!(!handler.is_pressed());
    }

    // ── Per-slot listening ──

    #[test]
    fn test_start_listening_targets_specific_slot() {
        let handler = PttHandler::new();
        handler.start_listening(PttTxSlot::TX2);

        assert!(handler.is_listening());
        assert_eq!(handler.listening_channel(), Some(PttTxSlot::TX2));
    }

    #[test]
    fn test_listening_captures_button_and_stops() {
        let handler = PttHandler::new();
        handler.start_listening(PttTxSlot::TX3);

        let button = make_button("Warthog", 7);
        let result = handler.on_joystick_button_down(&button);

        // Should capture without activating
        assert_eq!(result, Ok(None));
        assert!(!handler.is_listening());
        assert!(!handler.is_pressed());

        let captured = handler.try_get_captured_binding();
        assert!(captured.is_some());
        let captured = captured.unwrap();
        assert_eq!(captured.channel, PttTxSlot::TX3);
        assert_eq!(captured.binding.button.button_code, 7);
        assert_eq!(captured.binding.button.device_name, "Warthog");
    }

    #[test]
    fn test_stop_listening_cancels() {
        let handler = PttHandler::new();
        handler.start_listening(PttTxSlot::TX1);
        assert!(handler.is_listening());

        handler.stop_listening();
        assert!(!handler.is_listening());
        assert!(handler.listening_channel().is_none());
    }

    #[test]
    fn test_start_listening_drains_stale_captured_binding() {
        let handler = PttHandler::new();

        handler.start_listening(PttTxSlot::TX1);
        let button1 = make_button("Warthog", 1);
        handler.on_joystick_button_down(&button1).unwrap();

        let captured = handler.try_get_captured_binding();
        assert!(captured.is_some());

        handler.start_listening(PttTxSlot::TX2);

        let stale = handler.try_get_captured_binding();
        assert!(stale.is_none());
    }

    #[test]
    fn test_simulate_press_respects_first_press_wins() {
        let handler = PttHandler::new();

        let result1 = handler.simulate_press(PttTxSlot::TX1);
        assert_eq!(result1, Ok(()));
        assert_eq!(handler.active_channel(), Some(PttTxSlot::TX1));

        let result2 = handler.simulate_press(PttTxSlot::TX2);
        assert_eq!(result2, Err(PttTxSlot::TX1));
        assert_eq!(handler.active_channel(), Some(PttTxSlot::TX1));
    }

    #[test]
    fn test_simulate_press_same_slot_is_idempotent() {
        let handler = PttHandler::new();

        let result1 = handler.simulate_press(PttTxSlot::TX3);
        assert_eq!(result1, Ok(()));

        let result2 = handler.simulate_press(PttTxSlot::TX3);
        assert_eq!(result2, Ok(()));

        assert_eq!(handler.active_channel(), Some(PttTxSlot::TX3));
    }

    // ── PttState snapshot ──

    #[test]
    fn test_get_state_snapshot() {
        let handler = PttHandler::new();
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Warthog", 0)));
        handler.start_listening(PttTxSlot::TX2);

        let state = handler.get_state();
        assert!(state.active_channel.is_none());
        assert_eq!(state.bindings.len(), 1);
        assert!(state.is_listening);
        assert_eq!(state.listening_channel, Some(PttTxSlot::TX2));
    }

    #[test]
    fn test_get_state_is_consistent() {
        let handler = PttHandler::new();
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Warthog", 0)));
        handler.set_binding(PttTxSlot::TX3, Some(make_binding("Warthog", 1)));
        handler.start_listening(PttTxSlot::TX2);

        let state = handler.get_state();

        assert_eq!(state.bindings.len(), 2);
        assert!(state.is_listening);
        assert_eq!(state.listening_channel, Some(PttTxSlot::TX2));
        assert!(state.active_channel.is_none());
    }

    // ── JoystickButton equality ──

    #[test]
    fn test_joystick_button_equality() {
        let b1 = make_button("Warthog", 5);
        let b2 = make_button("Warthog", 5);
        let b3 = make_button("Warthog", 6);
        let b4 = make_button("Virpil", 5);

        assert_eq!(b1, b2);
        assert_ne!(b1, b3); // different button_code
        assert_ne!(b1, b4); // different device
    }

    // ── Button release for wrong channel is noop ──

    #[test]
    fn test_release_wrong_button_is_noop() {
        let handler = PttHandler::new();
        let btn_tx1 = make_button("Warthog", 0);
        let btn_tx2 = make_button("Warthog", 3);
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Warthog", 0)));
        handler.set_binding(PttTxSlot::TX2, Some(make_binding("Warthog", 3)));

        handler.on_joystick_button_down(&btn_tx1).unwrap();
        // Release TX2's button while TX1 is active — should not release
        handler.on_joystick_button_up(&btn_tx2);
        assert!(handler.is_pressed());
        assert_eq!(handler.active_channel(), Some(PttTxSlot::TX1));
    }

    // ── Binding serialization ──

    #[test]
    fn test_ptt_binding_serialization() {
        let binding = make_binding("Thrustmaster Warthog", 5);
        let json = serde_json::to_string(&binding).unwrap();
        let parsed: PttBinding = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.button.button_code, 5);
        assert_eq!(parsed.button.device_name, "Thrustmaster Warthog");
        assert_eq!(parsed.display_name, binding.display_name);
    }

    // ── Simulate press/release ──

    #[cfg(feature = "audio-hardware")]
    #[test]
    fn simulated_tx4_uses_one_direct_epoch_until_release_or_retirement() {
        use std::sync::atomic::Ordering::Acquire;

        let handler = PttHandler::new();
        let epochs = Arc::new(crate::audio::capture::direct_input::Epochs::default());
        let mut edges = handler
            .install_direct_admission(epochs.clone(), None)
            .unwrap();
        let tx4 = PttTxSlot::TX4;

        handler.simulate_press(tx4).unwrap();
        let press = edges.try_recv().unwrap();
        assert_eq!(press.slot, tx4);
        assert_eq!(press.control(), "Dev TX4");
        assert!(!press.release && !press.forced);
        assert_eq!(epochs.desired.load(Acquire), press.id);
        handler.simulate_press(tx4).unwrap();
        handler.simulate_release(PttTxSlot::TX1);
        assert!(edges.try_recv().is_err());
        assert_eq!(handler.active_channel(), Some(tx4));

        handler.simulate_release(tx4);
        let release = edges.try_recv().unwrap();
        assert_eq!(release.id, press.id);
        assert_eq!(release.control(), press.control());
        assert!(release.release && !release.forced);
        assert_eq!(epochs.desired.load(Acquire), 0);
        assert!(!epochs.faulted(press.id));
        assert_eq!(handler.active_channel(), None);

        handler.simulate_press(tx4).unwrap();
        let next = edges.try_recv().unwrap();
        assert!(next.id > press.id);
        handler.release_all();
        let forced = edges.try_recv().unwrap();
        assert_eq!(forced.id, next.id);
        assert!(forced.forced && epochs.faulted(next.id));
        assert_eq!(epochs.desired.load(Acquire), 0);
        assert!(handler.event_rx.try_lock().unwrap().try_recv().is_err());
    }

    #[cfg(feature = "audio-hardware")]
    #[test]
    fn simulated_tx4_cannot_release_a_physical_tx4_press() {
        let handler = PttHandler::new();
        let mut edges = handler
            .install_direct_admission(Default::default(), None)
            .unwrap();
        let tx4 = PttTxSlot::TX4;
        let binding = make_binding("Physical TX4", 4);
        let button = binding.button.clone();
        handler.set_binding(tx4, Some(binding));

        handler.on_joystick_button_down(&button).unwrap();
        let press = edges.try_recv().unwrap();
        assert_eq!(handler.simulate_press(tx4), Err(tx4));
        handler.simulate_release(tx4);
        assert!(edges.try_recv().is_err());
        assert_eq!(handler.active_channel(), Some(tx4));

        handler.on_joystick_button_up(&button);
        let release = edges.try_recv().unwrap();
        assert_eq!(release.id, press.id);
        assert!(release.release && !release.forced);
        assert_eq!(handler.active_channel(), None);
    }

    #[tokio::test]
    async fn test_simulate_press_emits_event() {
        let handler = PttHandler::new();
        let rx = handler.get_event_rx();

        let _ = handler.simulate_press(PttTxSlot::TX4);

        let event = rx.lock().await.recv().await;
        assert!(matches!(event, Some(PttEvent::Pressed(PttTxSlot::TX4))));
    }

    #[tokio::test]
    async fn test_simulate_press_sets_active_slot() {
        let handler = PttHandler::new();
        let _ = handler.simulate_press(PttTxSlot::TX1);

        assert_eq!(handler.active_channel(), Some(PttTxSlot::TX1));
        assert!(handler.is_pressed());
    }

    #[tokio::test]
    async fn test_simulate_release_emits_event() {
        let handler = PttHandler::new();
        let rx = handler.get_event_rx();

        handler.simulate_release(PttTxSlot::TX1);

        let event = rx.lock().await.recv().await;
        assert!(matches!(event, Some(PttEvent::Released(PttTxSlot::TX1))));
    }

    #[tokio::test]
    async fn test_simulate_release_clears_active_slot() {
        let handler = PttHandler::new();
        let _ = handler.simulate_press(PttTxSlot::TX3);
        assert!(handler.is_pressed());

        handler.simulate_release(PttTxSlot::TX3);

        assert!(handler.active_channel().is_none());
        assert!(!handler.is_pressed());
    }

    #[tokio::test]
    async fn test_simulate_press_and_release_sequence() {
        let handler = PttHandler::new();
        let rx = handler.get_event_rx();

        let _ = handler.simulate_press(PttTxSlot::TX2);
        let press_event = rx.lock().await.recv().await;
        assert!(matches!(
            press_event,
            Some(PttEvent::Pressed(PttTxSlot::TX2))
        ));
        assert_eq!(handler.active_channel(), Some(PttTxSlot::TX2));

        handler.simulate_release(PttTxSlot::TX2);
        let release_event = rx.lock().await.recv().await;
        assert!(matches!(
            release_event,
            Some(PttEvent::Released(PttTxSlot::TX2))
        ));
        assert!(handler.active_channel().is_none());
    }

    // ── State notification channel ──

    #[test]
    fn test_state_notification_on_binding_change() {
        let handler = PttHandler::new();
        let mut rx = handler.subscribe_state();

        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Warthog", 0)));

        let result = rx.try_recv();
        assert!(
            result.is_ok(),
            "Should receive state notification on binding change"
        );
        let state = result.unwrap();
        assert_eq!(state.bindings.len(), 1);
    }

    #[test]
    fn test_state_notification_on_simulate_press_release() {
        let handler = PttHandler::new();
        let mut rx = handler.subscribe_state();

        let _ = handler.simulate_press(PttTxSlot::TX1);
        let press_state = rx.try_recv().unwrap();
        assert_eq!(press_state.active_channel, Some(PttTxSlot::TX1));

        handler.simulate_release(PttTxSlot::TX1);
        let release_state = rx.try_recv().unwrap();
        assert!(release_state.active_channel.is_none());
    }

    #[test]
    fn test_state_notification_on_listen_start_stop() {
        let handler = PttHandler::new();
        let mut rx = handler.subscribe_state();

        handler.start_listening(PttTxSlot::TX2);
        let state = rx.try_recv().unwrap();
        assert!(state.is_listening);
        assert_eq!(state.listening_channel, Some(PttTxSlot::TX2));

        handler.stop_listening();
        let state = rx.try_recv().unwrap();
        assert!(!state.is_listening);
    }

    #[test]
    fn test_captured_binding_notification() {
        let handler = PttHandler::new();
        let mut rx = handler.subscribe_captured_binding();

        handler.start_listening(PttTxSlot::TX3);
        let button = make_button("Warthog", 7);
        let _ = handler.on_joystick_button_down(&button);

        let captured = rx.try_recv();
        assert!(
            captured.is_ok(),
            "Should receive captured binding notification"
        );
        let captured = captured.unwrap();
        assert_eq!(captured.channel, PttTxSlot::TX3);
        assert_eq!(captured.binding.button.button_code, 7);
    }

    // ── replace_all_bindings ──

    #[test]
    fn test_replace_all_bindings_fewer_than_current() {
        let handler = PttHandler::new();
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Warthog", 0)));
        handler.set_binding(PttTxSlot::TX2, Some(make_binding("Warthog", 1)));
        handler.set_binding(PttTxSlot::TX3, Some(make_binding("Warthog", 2)));

        let mut new_bindings = HashMap::new();
        new_bindings.insert(PttTxSlot::TX1, make_binding("Warthog", 10));

        handler.replace_all_bindings(new_bindings);

        let bindings = handler.get_bindings();
        assert_eq!(bindings.len(), 1);
        assert!(bindings.contains_key(&PttTxSlot::TX1));
        assert_eq!(bindings[&PttTxSlot::TX1].button.button_code, 10);
        assert!(!bindings.contains_key(&PttTxSlot::TX2));
        assert!(!bindings.contains_key(&PttTxSlot::TX3));
    }

    #[test]
    fn test_replace_all_bindings_more_than_current() {
        let handler = PttHandler::new();
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Warthog", 0)));

        let mut new_bindings = HashMap::new();
        new_bindings.insert(PttTxSlot::TX1, make_binding("Warthog", 10));
        new_bindings.insert(PttTxSlot::TX2, make_binding("Warthog", 20));
        new_bindings.insert(PttTxSlot::TX3, make_binding("Warthog", 30));
        new_bindings.insert(PttTxSlot::TX4, make_binding("Warthog", 40));

        handler.replace_all_bindings(new_bindings);

        let bindings = handler.get_bindings();
        assert_eq!(bindings.len(), 4);
        assert_eq!(bindings[&PttTxSlot::TX1].button.button_code, 10);
        assert_eq!(bindings[&PttTxSlot::TX2].button.button_code, 20);
        assert_eq!(bindings[&PttTxSlot::TX3].button.button_code, 30);
        assert_eq!(bindings[&PttTxSlot::TX4].button.button_code, 40);
    }

    #[test]
    fn test_replace_all_bindings_with_empty_clears_all() {
        let handler = PttHandler::new();
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Warthog", 0)));
        handler.set_binding(PttTxSlot::TX2, Some(make_binding("Warthog", 1)));

        handler.replace_all_bindings(HashMap::new());

        assert!(handler.get_bindings().is_empty());
    }

    #[test]
    fn test_replace_all_bindings_emits_exactly_one_notification() {
        let handler = PttHandler::new();
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Warthog", 0)));
        // Drain the notification from set_binding
        let mut rx = handler.subscribe_state();

        let mut new_bindings = HashMap::new();
        new_bindings.insert(PttTxSlot::TX2, make_binding("Warthog", 5));
        new_bindings.insert(PttTxSlot::TX3, make_binding("Warthog", 6));

        handler.replace_all_bindings(new_bindings);

        // Exactly one notification
        let first = rx.try_recv();
        assert!(first.is_ok(), "Should receive exactly one notification");
        let second = rx.try_recv();
        assert!(second.is_err(), "Should not receive a second notification");
    }

    #[test]
    fn test_replace_all_bindings_removes_slots_not_in_new_map() {
        let handler = PttHandler::new();
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Warthog", 0)));
        handler.set_binding(PttTxSlot::TX2, Some(make_binding("Warthog", 1)));

        let mut new_bindings = HashMap::new();
        new_bindings.insert(PttTxSlot::TX3, make_binding("Virpil", 99));

        handler.replace_all_bindings(new_bindings);

        let bindings = handler.get_bindings();
        // TX1 and TX2 must be gone (full replacement, not merge)
        assert!(!bindings.contains_key(&PttTxSlot::TX1));
        assert!(!bindings.contains_key(&PttTxSlot::TX2));
        assert!(bindings.contains_key(&PttTxSlot::TX3));
        assert_eq!(bindings[&PttTxSlot::TX3].button.button_code, 99);
    }
}
