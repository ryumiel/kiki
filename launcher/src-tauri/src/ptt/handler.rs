use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc;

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
    event_rx: Arc<Mutex<mpsc::Receiver<PttEvent>>>,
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
            event_rx: Arc::new(Mutex::new(rx)),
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
