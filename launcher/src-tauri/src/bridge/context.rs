use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::RwLock;
use tokio::task::JoinHandle;
use tokio::time::{interval, Duration, Instant};

#[derive(Debug, Clone)]
pub struct ContextData {
    pub timestamp: Instant,
    pub aircraft: String,
    pub current_waypoint: Option<u32>,
    pub mission_time: f64,
    pub is_paused: bool,
}

pub struct ContextCache {
    current: Arc<RwLock<Option<ContextData>>>,
    running: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl ContextCache {
    pub fn new() -> Self {
        Self {
            current: Arc::new(RwLock::new(None)),
            running: Arc::new(AtomicBool::new(false)),
            handle: None,
        }
    }

    pub fn start_polling(&mut self) {
        if self.running.load(Ordering::SeqCst) {
            return;
        }

        self.running.store(true, Ordering::SeqCst);
        let _current = self.current.clone();
        let running = self.running.clone();

        let handle = tokio::spawn(async move {
            let mut interval = interval(Duration::from_millis(100));
            while running.load(Ordering::SeqCst) {
                interval.tick().await;
            }
        });

        self.handle = Some(handle);
    }

    pub async fn get_context(&self) -> Option<ContextData> {
        let current = self.current.read().await;
        current.clone()
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }
}

impl Default for ContextCache {
    fn default() -> Self {
        Self::new()
    }
}
