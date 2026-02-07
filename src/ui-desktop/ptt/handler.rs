use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::{mpsc, Mutex as TokioMutex};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum PttBindingType {
    Keyboard,
    Mouse,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PttBinding {
    pub binding_type: PttBindingType,
    pub key_code: u32,
    pub display_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PttState {
    pub is_pressed: bool,
    pub binding: Option<PttBinding>,
    pub is_listening: bool,
}

#[derive(Debug, Clone)]
pub enum PttEvent {
    Pressed,
    Released,
}

pub struct PttHandler {
    is_pressed: Arc<AtomicBool>,
    is_listening: Arc<AtomicBool>,
    binding: Arc<Mutex<Option<PttBinding>>>,
    event_tx: mpsc::Sender<PttEvent>,
    event_rx: Arc<TokioMutex<mpsc::Receiver<PttEvent>>>,
    captured_binding_tx: mpsc::Sender<PttBinding>,
    captured_binding_rx: Arc<Mutex<mpsc::Receiver<PttBinding>>>,
}

impl PttHandler {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel(32);
        let (cap_tx, cap_rx) = mpsc::channel(1);
        Self {
            is_pressed: Arc::new(AtomicBool::new(false)),
            is_listening: Arc::new(AtomicBool::new(false)),
            binding: Arc::new(Mutex::new(None)),
            event_tx: tx,
            event_rx: Arc::new(TokioMutex::new(rx)),
            captured_binding_tx: cap_tx,
            captured_binding_rx: Arc::new(Mutex::new(cap_rx)),
        }
    }

    pub fn set_binding(&self, binding: Option<PttBinding>) {
        *self.binding.lock() = binding;
    }

    pub fn get_binding(&self) -> Option<PttBinding> {
        self.binding.lock().clone()
    }

    pub fn start_listening(&self) {
        self.is_listening.store(true, Ordering::Relaxed);
    }

    pub fn stop_listening(&self) {
        self.is_listening.store(false, Ordering::Relaxed);
    }

    pub fn is_listening(&self) -> bool {
        self.is_listening.load(Ordering::Relaxed)
    }

    pub fn try_get_captured_binding(&self) -> Option<PttBinding> {
        self.captured_binding_rx.lock().try_recv().ok()
    }

    pub fn on_key_down(&self, key_code: u32) {
        if self.is_listening.load(Ordering::Relaxed) {
            let binding = PttBinding {
                binding_type: PttBindingType::Keyboard,
                key_code,
                display_name: format_key_name(key_code),
            };
            let _ = self.captured_binding_tx.try_send(binding);
            self.is_listening.store(false, Ordering::Relaxed);
            return;
        }

        let binding = self.binding.lock();
        if let Some(ref b) = *binding {
            if matches!(b.binding_type, PttBindingType::Keyboard) && b.key_code == key_code {
                if !self.is_pressed.swap(true, Ordering::Relaxed) {
                    let _ = self.event_tx.try_send(PttEvent::Pressed);
                }
            }
        }
    }

    pub fn on_key_up(&self, key_code: u32) {
        let binding = self.binding.lock();
        if let Some(ref b) = *binding {
            if matches!(b.binding_type, PttBindingType::Keyboard) && b.key_code == key_code {
                if self.is_pressed.swap(false, Ordering::Relaxed) {
                    let _ = self.event_tx.try_send(PttEvent::Released);
                }
            }
        }
    }

    pub fn on_mouse_down(&self, button_code: u32) {
        if self.is_listening.load(Ordering::Relaxed) {
            let binding = PttBinding {
                binding_type: PttBindingType::Mouse,
                key_code: button_code,
                display_name: format_mouse_button(button_code),
            };
            let _ = self.captured_binding_tx.try_send(binding);
            self.is_listening.store(false, Ordering::Relaxed);
            return;
        }

        let binding = self.binding.lock();
        if let Some(ref b) = *binding {
            if matches!(b.binding_type, PttBindingType::Mouse) && b.key_code == button_code {
                if !self.is_pressed.swap(true, Ordering::Relaxed) {
                    let _ = self.event_tx.try_send(PttEvent::Pressed);
                }
            }
        }
    }

    pub fn on_mouse_up(&self, button_code: u32) {
        let binding = self.binding.lock();
        if let Some(ref b) = *binding {
            if matches!(b.binding_type, PttBindingType::Mouse) && b.key_code == button_code {
                if self.is_pressed.swap(false, Ordering::Relaxed) {
                    let _ = self.event_tx.try_send(PttEvent::Released);
                }
            }
        }
    }

    pub fn is_pressed(&self) -> bool {
        self.is_pressed.load(Ordering::Relaxed)
    }

    pub fn get_state(&self) -> PttState {
        PttState {
            is_pressed: self.is_pressed(),
            binding: self.get_binding(),
            is_listening: self.is_listening(),
        }
    }

    pub fn get_event_tx(&self) -> mpsc::Sender<PttEvent> {
        self.event_tx.clone()
    }

    pub fn get_event_rx(&self) -> Arc<TokioMutex<mpsc::Receiver<PttEvent>>> {
        self.event_rx.clone()
    }
}

fn format_key_name(key_code: u32) -> String {
    match key_code {
        0x1B => "Escape".to_string(),
        0x20 => "Space".to_string(),
        0x0D => "Enter".to_string(),
        0x09 => "Tab".to_string(),
        0x10 => "Shift".to_string(),
        0x11 => "Ctrl".to_string(),
        0x12 => "Alt".to_string(),
        0x14 => "CapsLock".to_string(),
        0x70..=0x7B => format!("F{}", key_code - 0x6F),
        0x30..=0x39 => format!("{}", key_code - 0x30),
        0x41..=0x5A => format!("{}", (key_code as u8) as char),
        0xC0 => "`".to_string(),
        _ => format!("Key(0x{:02X})", key_code),
    }
}

fn format_mouse_button(button_code: u32) -> String {
    match button_code {
        4 => "Mouse4 (Back)".to_string(),
        5 => "Mouse5 (Forward)".to_string(),
        _ => format!("Mouse{}", button_code),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ptt_handler_initial_state() {
        let handler = PttHandler::new();
        assert!(!handler.is_pressed());
        assert!(!handler.is_listening());
        assert!(handler.get_binding().is_none());
    }

    #[test]
    fn test_set_keyboard_binding() {
        let handler = PttHandler::new();
        let binding = PttBinding {
            binding_type: PttBindingType::Keyboard,
            key_code: 0x74, // F5
            display_name: "F5".to_string(),
        };
        handler.set_binding(Some(binding.clone()));
        assert_eq!(handler.get_binding().unwrap().key_code, 0x74);
    }

    #[test]
    fn test_key_down_triggers_pressed() {
        let handler = PttHandler::new();
        let binding = PttBinding {
            binding_type: PttBindingType::Keyboard,
            key_code: 0x74,
            display_name: "F5".to_string(),
        };
        handler.set_binding(Some(binding));

        handler.on_key_down(0x74);
        assert!(handler.is_pressed());
    }

    #[test]
    fn test_key_up_releases_pressed() {
        let handler = PttHandler::new();
        let binding = PttBinding {
            binding_type: PttBindingType::Keyboard,
            key_code: 0x74,
            display_name: "F5".to_string(),
        };
        handler.set_binding(Some(binding));

        handler.on_key_down(0x74);
        handler.on_key_up(0x74);
        assert!(!handler.is_pressed());
    }

    #[test]
    fn test_listening_mode_captures_binding() {
        let handler = PttHandler::new();
        handler.start_listening();
        assert!(handler.is_listening());

        handler.on_key_down(0x76); // F7
        assert!(!handler.is_listening()); // Should stop listening

        let captured = handler.try_get_captured_binding();
        assert!(captured.is_some());
        assert_eq!(captured.unwrap().key_code, 0x76);
    }

    #[test]
    fn test_wrong_key_does_not_trigger() {
        let handler = PttHandler::new();
        let binding = PttBinding {
            binding_type: PttBindingType::Keyboard,
            key_code: 0x74, // F5
            display_name: "F5".to_string(),
        };
        handler.set_binding(Some(binding));

        handler.on_key_down(0x75); // F6 - wrong key
        assert!(!handler.is_pressed());
    }

    #[test]
    fn test_mouse_binding() {
        let handler = PttHandler::new();
        let binding = PttBinding {
            binding_type: PttBindingType::Mouse,
            key_code: 4, // Mouse4
            display_name: "Mouse4 (Back)".to_string(),
        };
        handler.set_binding(Some(binding));

        handler.on_mouse_down(4);
        assert!(handler.is_pressed());

        handler.on_mouse_up(4);
        assert!(!handler.is_pressed());
    }

    #[test]
    fn test_format_key_name_linux_codes() {
        // Verify that format_key_name works correctly with evdev-translated VK codes.
        // evdev.rs translates KEY_F5 (63) to VK_F5 (0x74) at the boundary.
        // format_key_name should display this as "F5".

        // F5 key (VK_F5 = 0x74, from evdev KEY_F5 = 63)
        assert_eq!(format_key_name(0x74), "F5");

        // F1 key (VK_F1 = 0x70, from evdev KEY_F1 = 59)
        assert_eq!(format_key_name(0x70), "F1");

        // F12 key (VK_F12 = 0x7B, from evdev KEY_F12 = 88)
        assert_eq!(format_key_name(0x7B), "F12");

        // Other common keys
        assert_eq!(format_key_name(0x1B), "Escape");
        assert_eq!(format_key_name(0x20), "Space");
        assert_eq!(format_key_name(0x0D), "Enter");
        assert_eq!(format_key_name(0x09), "Tab");
        assert_eq!(format_key_name(0x10), "Shift");
        assert_eq!(format_key_name(0x11), "Ctrl");
        assert_eq!(format_key_name(0x12), "Alt");
        assert_eq!(format_key_name(0x14), "CapsLock");

        // Number keys
        assert_eq!(format_key_name(0x30), "0");
        assert_eq!(format_key_name(0x31), "1");
        assert_eq!(format_key_name(0x39), "9");

        // Letter keys
        assert_eq!(format_key_name(0x41), "A");
        assert_eq!(format_key_name(0x5A), "Z");

        // Backtick
        assert_eq!(format_key_name(0xC0), "`");
    }

    #[test]
    fn test_format_mouse_button_linux_codes() {
        // Verify that format_mouse_button works correctly with evdev-translated codes.
        // evdev.rs translates BTN_SIDE (0x113) to Mouse4 and BTN_EXTRA (0x114) to Mouse5.

        assert_eq!(format_mouse_button(4), "Mouse4 (Back)");
        assert_eq!(format_mouse_button(5), "Mouse5 (Forward)");
        assert_eq!(format_mouse_button(1), "Mouse1");
        assert_eq!(format_mouse_button(2), "Mouse2");
        assert_eq!(format_mouse_button(3), "Mouse3");
    }
}
