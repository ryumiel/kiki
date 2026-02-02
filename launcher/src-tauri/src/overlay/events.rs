use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum OverlayEvent {
    Show,
    Hide,
    Update {
        text: String,
        duration: Option<u64>,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub struct OverlayState {
    pub visible: bool,
    pub current_text: String,
    pub hide_timer: Option<Duration>,
}

impl Default for OverlayState {
    fn default() -> Self {
        Self {
            visible: false,
            current_text: String::new(),
            hide_timer: None,
        }
    }
}

static SENDER: OnceLock<mpsc::Sender<OverlayEvent>> = OnceLock::new();
static RECEIVER: Mutex<Option<mpsc::Receiver<OverlayEvent>>> = Mutex::new(None);

pub fn subscribe_to_events() -> mpsc::Receiver<OverlayEvent> {
    if SENDER.get().is_none() {
        let (tx, rx) = mpsc::channel(100);
        SENDER.set(tx).expect("Failed to set SENDER");
        let mut lock = RECEIVER.lock().expect("Failed to lock RECEIVER");
        *lock = Some(rx);
    }

    let mut lock = RECEIVER.lock().expect("Failed to lock RECEIVER");
    lock.take().expect("Overlay events already subscribed")
}

pub fn get_sender() -> mpsc::Sender<OverlayEvent> {
    if let Some(sender) = SENDER.get() {
        sender.clone()
    } else {
        let (tx, rx) = mpsc::channel(100);
        SENDER.set(tx).expect("Failed to set SENDER");
        let mut lock = RECEIVER.lock().expect("Failed to lock RECEIVER");
        *lock = Some(rx);
        SENDER.get().unwrap().clone()
    }
}

pub fn emit_event(event: OverlayEvent) {
    let sender = get_sender();
    tauri::async_runtime::spawn(async move {
        let _ = sender.send(event).await;
    });
}

pub fn get_state() -> Arc<Mutex<OverlayState>> {
    static STATE: OnceLock<Arc<Mutex<OverlayState>>> = OnceLock::new();
    STATE
        .get_or_init(|| Arc::new(Mutex::new(OverlayState::default())))
        .clone()
}
