use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Serialize, Deserialize)]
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
}

#[derive(Debug, Clone)]
pub enum PttEvent {
    Pressed,
    Released,
}

pub struct PttHandler {
    is_pressed: Arc<AtomicBool>,
    binding: Arc<Mutex<Option<PttBinding>>>,
    event_tx: mpsc::Sender<PttEvent>,
    event_rx: Arc<Mutex<mpsc::Receiver<PttEvent>>>,
}

impl PttHandler {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel(32);
        Self {
            is_pressed: Arc::new(AtomicBool::new(false)),
            binding: Arc::new(Mutex::new(None)),
            event_tx: tx,
            event_rx: Arc::new(Mutex::new(rx)),
        }
    }

    pub fn set_binding(&self, binding: Option<PttBinding>) {
        *self.binding.lock() = binding;
    }

    pub fn get_binding(&self) -> Option<PttBinding> {
        self.binding.lock().clone()
    }

    pub fn on_key_down(&self, key_code: u32) {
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
        }
    }
}
