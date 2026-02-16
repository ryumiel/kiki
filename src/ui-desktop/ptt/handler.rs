use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{mpsc, Mutex as TokioMutex};

/// Identifies which radio/comm channel a PTT binding controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PttChannel {
    Radio1,
    Radio2,
    Ics,
    JarvisDirect,
    ReservedMp,
}

impl PttChannel {
    /// All channel variants for iteration.
    #[allow(dead_code)]
    pub const ALL: [PttChannel; 5] = [
        PttChannel::Radio1,
        PttChannel::Radio2,
        PttChannel::Ics,
        PttChannel::JarvisDirect,
        PttChannel::ReservedMp,
    ];
}

/// A physical joystick button identifier.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct JoystickButton {
    /// UUID from the HID/gilrs layer (None if not yet resolved).
    pub device_uuid: Option<String>,
    /// Human-readable device name (e.g. "Thrustmaster Warthog Throttle").
    pub device_name: String,
    /// Button index on the device.
    pub button_code: u32,
}

/// A PTT binding: which joystick button is mapped and how to display it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PttBinding {
    pub button: JoystickButton,
    pub display_name: String,
}

/// Channel-aware PTT events.
#[derive(Debug, Clone)]
pub enum PttEvent {
    Pressed(PttChannel),
    Released(PttChannel),
}

/// Serializable snapshot of the PTT subsystem state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PttState {
    pub active_channel: Option<PttChannel>,
    pub bindings: HashMap<PttChannel, PttBinding>,
    pub is_listening: bool,
    pub listening_channel: Option<PttChannel>,
}

/// A captured binding paired with the channel it was captured for.
/// Self-describing so the frontend doesn't need to track listening_channel
/// independently (the backend clears it before the frontend can poll).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapturedBinding {
    pub channel: PttChannel,
    pub binding: PttBinding,
}

/// Consolidated PTT state behind a single mutex for atomic snapshots.
struct PttInnerState {
    active_channel: Option<PttChannel>,
    bindings: HashMap<PttChannel, PttBinding>,
    listening_channel: Option<PttChannel>,
}

pub struct PttHandler {
    state: Arc<Mutex<PttInnerState>>,
    event_tx: mpsc::Sender<PttEvent>,
    event_rx: Arc<TokioMutex<mpsc::Receiver<PttEvent>>>,
    captured_binding_tx: mpsc::Sender<CapturedBinding>,
    captured_binding_rx: Arc<Mutex<mpsc::Receiver<CapturedBinding>>>,
}

impl PttHandler {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel(32);
        let (cap_tx, cap_rx) = mpsc::channel(1);
        Self {
            state: Arc::new(Mutex::new(PttInnerState {
                active_channel: None,
                bindings: HashMap::new(),
                listening_channel: None,
            })),
            event_tx: tx,
            event_rx: Arc::new(TokioMutex::new(rx)),
            captured_binding_tx: cap_tx,
            captured_binding_rx: Arc::new(Mutex::new(cap_rx)),
        }
    }

    /// Set a binding for a specific channel slot.
    pub fn set_binding(&self, channel: PttChannel, binding: Option<PttBinding>) {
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

    /// Get the binding for a specific channel.
    #[allow(dead_code)]
    pub fn get_binding(&self, channel: PttChannel) -> Option<PttBinding> {
        self.state.lock().bindings.get(&channel).cloned()
    }

    /// Get all bindings.
    #[allow(dead_code)]
    pub fn get_bindings(&self) -> HashMap<PttChannel, PttBinding> {
        self.state.lock().bindings.clone()
    }

    /// Start listening for a joystick button press to bind to the given
    /// channel.
    pub fn start_listening(&self, channel: PttChannel) {
        let _ = self.captured_binding_rx.lock().try_recv();
        self.state.lock().listening_channel = Some(channel);
    }

    /// Stop listening mode.
    pub fn stop_listening(&self) {
        self.state.lock().listening_channel = None;
    }

    /// Whether currently in listening mode.
    #[allow(dead_code)]
    pub fn is_listening(&self) -> bool {
        self.state.lock().listening_channel.is_some()
    }

    /// Which channel we're listening for (if any).
    #[allow(dead_code)]
    pub fn listening_channel(&self) -> Option<PttChannel> {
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
    ) -> Result<Option<PttChannel>, PttChannel> {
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
                if let Err(e) = self.captured_binding_tx.try_send(captured) {
                    eprintln!("[PTT] Failed to send captured binding: {e}");
                }
                return Ok(None);
            }
        }

        // Normal mode: find which channel this button is bound to
        let channel = {
            let state = self.state.lock();
            state
                .bindings
                .iter()
                .find(|(_, b)| b.button == *button)
                .map(|(ch, _)| *ch)
        };

        let Some(channel) = channel else {
            return Ok(None);
        };

        // First-press-wins policy
        let mut state = self.state.lock();
        if let Some(existing) = state.active_channel {
            if existing != channel {
                return Err(existing);
            }
            return Ok(Some(channel));
        }

        state.active_channel = Some(channel);
        drop(state);
        if let Err(e) = self.event_tx.try_send(PttEvent::Pressed(channel)) {
            eprintln!("[PTT] Failed to send press event: {e}");
        }
        Ok(Some(channel))
    }

    /// Called when a joystick button is released.
    /// Only clears the active channel if it matches the released button's
    /// binding.
    pub fn on_joystick_button_up(&self, button: &JoystickButton) {
        let channel = {
            let state = self.state.lock();
            state
                .bindings
                .iter()
                .find(|(_, b)| b.button == *button)
                .map(|(ch, _)| *ch)
        };

        let Some(channel) = channel else {
            return;
        };

        let mut state = self.state.lock();
        if state.active_channel == Some(channel) {
            state.active_channel = None;
            drop(state);
            if let Err(e) = self.event_tx.try_send(PttEvent::Released(channel)) {
                eprintln!("[PTT] Failed to send release event: {e}");
            }
        }
    }

    pub fn simulate_press(&self, channel: PttChannel) -> Result<(), PttChannel> {
        let mut state = self.state.lock();
        if let Some(existing) = state.active_channel {
            if existing != channel {
                return Err(existing);
            }
            return Ok(());
        }
        state.active_channel = Some(channel);
        drop(state);
        if let Err(e) = self.event_tx.try_send(PttEvent::Pressed(channel)) {
            eprintln!("[PTT] Failed to send simulated press event: {e}");
        }
        Ok(())
    }

    pub fn simulate_release(&self, channel: PttChannel) {
        let mut state = self.state.lock();
        state.active_channel = None;
        drop(state);
        if let Err(e) = self.event_tx.try_send(PttEvent::Released(channel)) {
            eprintln!("[PTT] Failed to send simulated release event: {e}");
        }
    }

    /// Force-release any active channel (e.g. on joystick disconnect).
    pub fn release_all(&self) {
        let mut state = self.state.lock();
        if let Some(channel) = state.active_channel.take() {
            drop(state);
            if let Err(e) = self.event_tx.try_send(PttEvent::Released(channel)) {
                eprintln!("[PTT] Failed to send release event in release_all: {e}");
            }
        }
    }

    /// Which channel is currently active (pressed).
    #[allow(dead_code)]
    pub fn active_channel(&self) -> Option<PttChannel> {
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

    // ── PttChannel enum ──

    #[test]
    fn test_ptt_channel_has_5_variants() {
        assert_eq!(PttChannel::ALL.len(), 5);
        let expected = [
            PttChannel::Radio1,
            PttChannel::Radio2,
            PttChannel::Ics,
            PttChannel::JarvisDirect,
            PttChannel::ReservedMp,
        ];
        assert_eq!(PttChannel::ALL, expected);
    }

    #[test]
    fn test_ptt_channel_eq_and_hash() {
        let mut map: HashMap<PttChannel, &str> = HashMap::new();
        map.insert(PttChannel::Radio1, "r1");
        map.insert(PttChannel::Radio2, "r2");
        assert_eq!(map.get(&PttChannel::Radio1), Some(&"r1"));
        assert_eq!(map.get(&PttChannel::Radio2), Some(&"r2"));
        assert_eq!(map.get(&PttChannel::Ics), None);
    }

    #[test]
    fn test_ptt_channel_serialization() {
        let json = serde_json::to_string(&PttChannel::JarvisDirect).unwrap();
        let parsed: PttChannel = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, PttChannel::JarvisDirect);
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

        handler.set_binding(PttChannel::Radio1, Some(b1));
        handler.set_binding(PttChannel::Radio2, Some(b2));

        assert_eq!(
            handler
                .get_binding(PttChannel::Radio1)
                .unwrap()
                .button
                .button_code,
            0
        );
        assert_eq!(
            handler
                .get_binding(PttChannel::Radio2)
                .unwrap()
                .button
                .button_code,
            3
        );
        assert!(handler.get_binding(PttChannel::Ics).is_none());
    }

    #[test]
    fn test_multi_binding_independence() {
        let handler = PttHandler::new();
        handler.set_binding(PttChannel::Radio1, Some(make_binding("Warthog", 0)));
        handler.set_binding(PttChannel::Radio2, Some(make_binding("Warthog", 3)));

        // Remove Radio1 binding — Radio2 should be unaffected
        handler.set_binding(PttChannel::Radio1, None);
        assert!(handler.get_binding(PttChannel::Radio1).is_none());
        assert!(handler.get_binding(PttChannel::Radio2).is_some());
    }

    #[test]
    fn test_get_bindings_returns_all() {
        let handler = PttHandler::new();
        handler.set_binding(PttChannel::Radio1, Some(make_binding("Warthog", 0)));
        handler.set_binding(PttChannel::Ics, Some(make_binding("Warthog", 1)));
        handler.set_binding(PttChannel::JarvisDirect, Some(make_binding("Warthog", 2)));

        let bindings = handler.get_bindings();
        assert_eq!(bindings.len(), 3);
        assert!(bindings.contains_key(&PttChannel::Radio1));
        assert!(bindings.contains_key(&PttChannel::Ics));
        assert!(bindings.contains_key(&PttChannel::JarvisDirect));
    }

    // ── Press / Release basics ──

    #[test]
    fn test_joystick_button_down_activates_channel() {
        let handler = PttHandler::new();
        let button = make_button("Warthog", 5);
        handler.set_binding(PttChannel::Radio1, Some(make_binding("Warthog", 5)));

        let result = handler.on_joystick_button_down(&button);
        assert_eq!(result, Ok(Some(PttChannel::Radio1)));
        assert!(handler.is_pressed());
        assert_eq!(handler.active_channel(), Some(PttChannel::Radio1));
    }

    #[test]
    fn test_joystick_button_up_releases_channel() {
        let handler = PttHandler::new();
        let button = make_button("Warthog", 5);
        handler.set_binding(PttChannel::Radio1, Some(make_binding("Warthog", 5)));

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
    fn test_first_press_wins_rejects_second_channel() {
        let handler = PttHandler::new();
        let btn_r1 = make_button("Warthog", 0);
        let btn_r2 = make_button("Warthog", 3);
        handler.set_binding(PttChannel::Radio1, Some(make_binding("Warthog", 0)));
        handler.set_binding(PttChannel::Radio2, Some(make_binding("Warthog", 3)));

        // Press Radio1
        let r = handler.on_joystick_button_down(&btn_r1);
        assert_eq!(r, Ok(Some(PttChannel::Radio1)));

        // Press Radio2 while Radio1 is held — should be rejected
        let r = handler.on_joystick_button_down(&btn_r2);
        assert_eq!(r, Err(PttChannel::Radio1));

        // Radio1 still active
        assert_eq!(handler.active_channel(), Some(PttChannel::Radio1));
    }

    #[test]
    fn test_same_channel_double_press_is_idempotent() {
        let handler = PttHandler::new();
        let button = make_button("Warthog", 5);
        handler.set_binding(PttChannel::Radio1, Some(make_binding("Warthog", 5)));

        handler.on_joystick_button_down(&button).unwrap();
        let r = handler.on_joystick_button_down(&button);
        assert_eq!(r, Ok(Some(PttChannel::Radio1)));
        assert_eq!(handler.active_channel(), Some(PttChannel::Radio1));
    }

    #[test]
    fn test_second_channel_allowed_after_first_released() {
        let handler = PttHandler::new();
        let btn_r1 = make_button("Warthog", 0);
        let btn_r2 = make_button("Warthog", 3);
        handler.set_binding(PttChannel::Radio1, Some(make_binding("Warthog", 0)));
        handler.set_binding(PttChannel::Radio2, Some(make_binding("Warthog", 3)));

        handler.on_joystick_button_down(&btn_r1).unwrap();
        handler.on_joystick_button_up(&btn_r1);

        let r = handler.on_joystick_button_down(&btn_r2);
        assert_eq!(r, Ok(Some(PttChannel::Radio2)));
        assert_eq!(handler.active_channel(), Some(PttChannel::Radio2));
    }

    // ── release_all ──

    #[test]
    fn test_release_all_clears_active_channel() {
        let handler = PttHandler::new();
        let button = make_button("Warthog", 5);
        handler.set_binding(PttChannel::Radio1, Some(make_binding("Warthog", 5)));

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
    fn test_start_listening_targets_specific_channel() {
        let handler = PttHandler::new();
        handler.start_listening(PttChannel::Radio2);

        assert!(handler.is_listening());
        assert_eq!(handler.listening_channel(), Some(PttChannel::Radio2));
    }

    #[test]
    fn test_listening_captures_button_and_stops() {
        let handler = PttHandler::new();
        handler.start_listening(PttChannel::Ics);

        let button = make_button("Warthog", 7);
        let result = handler.on_joystick_button_down(&button);

        // Should capture without activating
        assert_eq!(result, Ok(None));
        assert!(!handler.is_listening());
        assert!(!handler.is_pressed());

        let captured = handler.try_get_captured_binding();
        assert!(captured.is_some());
        let captured = captured.unwrap();
        assert_eq!(captured.channel, PttChannel::Ics);
        assert_eq!(captured.binding.button.button_code, 7);
        assert_eq!(captured.binding.button.device_name, "Warthog");
    }

    #[test]
    fn test_stop_listening_cancels() {
        let handler = PttHandler::new();
        handler.start_listening(PttChannel::Radio1);
        assert!(handler.is_listening());

        handler.stop_listening();
        assert!(!handler.is_listening());
        assert!(handler.listening_channel().is_none());
    }

    #[test]
    fn test_start_listening_drains_stale_captured_binding() {
        let handler = PttHandler::new();

        handler.start_listening(PttChannel::Radio1);
        let button1 = make_button("Warthog", 1);
        handler.on_joystick_button_down(&button1).unwrap();

        let captured = handler.try_get_captured_binding();
        assert!(captured.is_some());

        handler.start_listening(PttChannel::Radio2);

        let stale = handler.try_get_captured_binding();
        assert!(stale.is_none());
    }

    #[test]
    fn test_simulate_press_respects_first_press_wins() {
        let handler = PttHandler::new();

        let result1 = handler.simulate_press(PttChannel::Radio1);
        assert_eq!(result1, Ok(()));
        assert_eq!(handler.active_channel(), Some(PttChannel::Radio1));

        let result2 = handler.simulate_press(PttChannel::Radio2);
        assert_eq!(result2, Err(PttChannel::Radio1));
        assert_eq!(handler.active_channel(), Some(PttChannel::Radio1));
    }

    #[test]
    fn test_simulate_press_same_channel_is_idempotent() {
        let handler = PttHandler::new();

        let result1 = handler.simulate_press(PttChannel::Ics);
        assert_eq!(result1, Ok(()));

        let result2 = handler.simulate_press(PttChannel::Ics);
        assert_eq!(result2, Ok(()));

        assert_eq!(handler.active_channel(), Some(PttChannel::Ics));
    }

    // ── PttState snapshot ──

    #[test]
    fn test_get_state_snapshot() {
        let handler = PttHandler::new();
        handler.set_binding(PttChannel::Radio1, Some(make_binding("Warthog", 0)));
        handler.start_listening(PttChannel::Radio2);

        let state = handler.get_state();
        assert!(state.active_channel.is_none());
        assert_eq!(state.bindings.len(), 1);
        assert!(state.is_listening);
        assert_eq!(state.listening_channel, Some(PttChannel::Radio2));
    }

    #[test]
    fn test_get_state_is_consistent() {
        let handler = PttHandler::new();
        handler.set_binding(PttChannel::Radio1, Some(make_binding("Warthog", 0)));
        handler.set_binding(PttChannel::Ics, Some(make_binding("Warthog", 1)));
        handler.start_listening(PttChannel::Radio2);

        let state = handler.get_state();

        assert_eq!(state.bindings.len(), 2);
        assert!(state.is_listening);
        assert_eq!(state.listening_channel, Some(PttChannel::Radio2));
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
        let btn_r1 = make_button("Warthog", 0);
        let btn_r2 = make_button("Warthog", 3);
        handler.set_binding(PttChannel::Radio1, Some(make_binding("Warthog", 0)));
        handler.set_binding(PttChannel::Radio2, Some(make_binding("Warthog", 3)));

        handler.on_joystick_button_down(&btn_r1).unwrap();
        // Release Radio2's button while Radio1 is active — should not
        // release
        handler.on_joystick_button_up(&btn_r2);
        assert!(handler.is_pressed());
        assert_eq!(handler.active_channel(), Some(PttChannel::Radio1));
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

    #[tokio::test]
    async fn test_simulate_press_emits_event() {
        let handler = PttHandler::new();
        let rx = handler.get_event_rx();

        let _ = handler.simulate_press(PttChannel::JarvisDirect);

        let event = rx.lock().await.recv().await;
        assert!(matches!(
            event,
            Some(PttEvent::Pressed(PttChannel::JarvisDirect))
        ));
    }

    #[tokio::test]
    async fn test_simulate_press_sets_active_channel() {
        let handler = PttHandler::new();
        let _ = handler.simulate_press(PttChannel::Radio1);

        assert_eq!(handler.active_channel(), Some(PttChannel::Radio1));
        assert!(handler.is_pressed());
    }

    #[tokio::test]
    async fn test_simulate_release_emits_event() {
        let handler = PttHandler::new();
        let rx = handler.get_event_rx();

        handler.simulate_release(PttChannel::Radio1);

        let event = rx.lock().await.recv().await;
        assert!(matches!(
            event,
            Some(PttEvent::Released(PttChannel::Radio1))
        ));
    }

    #[tokio::test]
    async fn test_simulate_release_clears_active_channel() {
        let handler = PttHandler::new();
        let _ = handler.simulate_press(PttChannel::Ics);
        assert!(handler.is_pressed());

        handler.simulate_release(PttChannel::Ics);

        assert!(handler.active_channel().is_none());
        assert!(!handler.is_pressed());
    }

    #[tokio::test]
    async fn test_simulate_press_and_release_sequence() {
        let handler = PttHandler::new();
        let rx = handler.get_event_rx();

        let _ = handler.simulate_press(PttChannel::Radio2);
        let press_event = rx.lock().await.recv().await;
        assert!(matches!(
            press_event,
            Some(PttEvent::Pressed(PttChannel::Radio2))
        ));
        assert_eq!(handler.active_channel(), Some(PttChannel::Radio2));

        handler.simulate_release(PttChannel::Radio2);
        let release_event = rx.lock().await.recv().await;
        assert!(matches!(
            release_event,
            Some(PttEvent::Released(PttChannel::Radio2))
        ));
        assert!(handler.active_channel().is_none());
    }
}
