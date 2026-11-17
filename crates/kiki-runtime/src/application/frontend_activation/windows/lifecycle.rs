//! One-slot app-thread reservation shared with the native connection worker.
use super::native;
use parking_lot::Mutex;
use std::sync::Arc;
use tokio::sync::Notify;

pub(super) struct Lifecycle {
    state: Mutex<State>,
    idle: Notify,
    #[cfg(test)]
    setup_wait: Mutex<Option<std::sync::mpsc::Sender<()>>>,
}
struct State {
    live: bool,
    slot: Option<Slot>,
}
enum Slot {
    Pending(Arc<()>),
    Running,
}
impl Lifecycle {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State {
                live: true,
                slot: None,
            }),
            idle: Notify::new(),
            #[cfg(test)]
            setup_wait: Mutex::new(None),
        })
    }
    // The scheduler must enqueue only: it must not run the request inline.
    pub fn enqueue(
        self: &Arc<Self>,
        deadline: u64,
        dispatch: impl FnOnce(ShowRequest) -> bool,
    ) -> bool {
        let mut state = self.state.lock();
        if !state.live || state.slot.is_some() || native::tick() >= deadline {
            return false;
        }
        let id = Arc::new(());
        state.slot = Some(Slot::Pending(id.clone()));
        let accepted = dispatch(ShowRequest {
            lifecycle: self.clone(),
            id,
        });
        if !accepted {
            state.slot = None;
        }
        accepted
    }
    #[cfg(test)]
    pub fn observe_setup_wait(&self, signal: std::sync::mpsc::Sender<()>) {
        *self.setup_wait.lock() = Some(signal);
    }
    #[cfg(test)]
    pub fn signal_setup_wait(&self) {
        if let Some(signal) = self.setup_wait.lock().take() {
            let _ = signal.send(());
        }
    }
    pub fn fence(&self) {
        self.state.lock().live = false;
    }
    pub async fn wait_idle(&self) {
        loop {
            let notified = self.idle.notified();
            if !matches!(self.state.lock().slot, Some(Slot::Running)) {
                return;
            }
            notified.await;
        }
    }
}
struct Running<'a>(&'a Lifecycle);
impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.state.lock().slot = None;
        self.0.idle.notify_one();
    }
}
pub struct ShowRequest {
    lifecycle: Arc<Lifecycle>,
    id: Arc<()>,
}
impl ShowRequest {
    pub fn run(self, show: impl FnOnce() -> bool) {
        let running = {
            let mut state = self.lifecycle.state.lock();
            if !state.live
                || !matches!(&state.slot, Some(Slot::Pending(id)) if Arc::ptr_eq(id, &self.id))
            {
                return;
            }
            state.slot = Some(Slot::Running);
            Running(&self.lifecycle)
        };
        show();
        drop(running);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn one_slot_refusal_and_fence() {
        let life = Lifecycle::new();
        assert!(!life.enqueue(native::tick() + 1000, |_| false));
        let (tx, rx) = std::sync::mpsc::channel();
        assert!(life.enqueue(native::tick() + 1000, |request| tx.send(request).is_ok()));
        assert!(!life.enqueue(native::tick() + 1000, |_| panic!("slot occupied")));
        let request = rx.recv().unwrap();
        life.fence();
        request.run(|| panic!("fenced pending work ran"));
        let empty = Lifecycle::new();
        empty.fence();
        assert!(!empty.enqueue(native::tick() + 1000, |_| panic!(
            "fenced scheduler invoked"
        )));
    }
    #[tokio::test]
    async fn running_work_drains_after_fence() {
        let life = Lifecycle::new();
        let (tx, rx) = std::sync::mpsc::channel();
        assert!(life.enqueue(native::tick() + 1000, |request| tx.send(request).is_ok()));
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            rx.recv().unwrap().run(|| {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                true
            })
        });
        started_rx.recv().unwrap();
        life.fence();
        assert!(
            tokio::time::timeout(Duration::from_millis(20), life.wait_idle())
                .await
                .is_err()
        );
        release_tx.send(()).unwrap();
        thread.join().unwrap();
        life.wait_idle().await;
    }
}
