//! One-slot app-thread reservation shared with the native connection worker.
use parking_lot::Mutex;
use std::{sync::Arc, time::Instant};
use tokio::sync::{oneshot, Notify};

pub(super) struct Lifecycle {
    state: Mutex<State>,
    idle: Notify,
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
        })
    }
    pub fn reserve(
        self: &Arc<Self>,
        deadline: Instant,
        evidence: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Option<(Reservation, ShowRequest, oneshot::Receiver<bool>)> {
        let mut state = self.state.lock();
        if !state.live || state.slot.is_some() || Instant::now() >= deadline {
            return None;
        }
        let id = Arc::new(());
        state.slot = Some(Slot::Pending(id.clone()));
        let (reply, receiver) = oneshot::channel();
        Some((
            Reservation {
                lifecycle: self.clone(),
                id: id.clone(),
            },
            ShowRequest {
                lifecycle: self.clone(),
                id,
                deadline,
                evidence,
                reply,
            },
            receiver,
        ))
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
pub(super) struct Reservation {
    lifecycle: Arc<Lifecycle>,
    id: Arc<()>,
}
impl Reservation {
    /// Observe destructively while holding the same lock used to start Show.
    /// A failed observation removes the pending slot before the lock is released.
    pub fn observe(&self, check: impl FnOnce() -> bool) -> bool {
        let mut state = self.lifecycle.state.lock();
        if !state.live {
            return false;
        }
        if matches!(&state.slot, Some(Slot::Pending(id)) if Arc::ptr_eq(id, &self.id)) {
            if !check() {
                state.slot = None;
                return false;
            }
            true
        } else if matches!(state.slot, Some(Slot::Running)) {
            check()
        } else {
            // A completed callback clears its slot before publishing its reply.
            true
        }
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        let mut state = self.lifecycle.state.lock();
        if matches!(&state.slot, Some(Slot::Pending(id)) if Arc::ptr_eq(id, &self.id)) {
            state.slot = None;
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
    deadline: Instant,
    evidence: Arc<dyn Fn() -> bool + Send + Sync>,
    reply: oneshot::Sender<bool>,
}
impl ShowRequest {
    pub fn run(self, show: impl FnOnce() -> bool) {
        let running = {
            let mut state = self.lifecycle.state.lock();
            if !state.live
                || Instant::now() >= self.deadline
                || self.reply.is_closed()
                || !matches!(&state.slot, Some(Slot::Pending(id)) if Arc::ptr_eq(id, &self.id))
                || !(self.evidence)()
                || Instant::now() >= self.deadline
            {
                return;
            }
            state.slot = Some(Slot::Running);
            Running(&self.lifecycle)
        };
        let shown = show();
        drop(running);
        let _ = self.reply.send(shown);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::atomic::{AtomicBool, Ordering},
        time::Duration,
    };
    #[test]
    fn cancelled_fenced_expired_and_disconnected_requests_do_not_run() {
        for mode in 0..4 {
            let lifecycle = Lifecycle::new();
            let connected = Arc::new(AtomicBool::new(true));
            let evidence = connected.clone();
            let deadline = if mode == 2 {
                Instant::now() + Duration::from_millis(10)
            } else {
                Instant::now() + Duration::from_secs(1)
            };
            let (reservation, request, _reply) = lifecycle
                .reserve(deadline, Arc::new(move || evidence.load(Ordering::SeqCst)))
                .unwrap();
            let mut reservation = Some(reservation);
            if mode == 0 {
                reservation.take();
            }
            if mode == 1 {
                lifecycle.fence();
            }
            if mode == 2 {
                std::thread::sleep(Duration::from_millis(20));
            }
            if mode == 3 {
                connected.store(false, Ordering::SeqCst);
            }
            request.run(|| panic!("invalid request ran"));
        }
    }
    #[test]
    fn destructive_worker_observation_cannot_be_masked_by_later_empty_read() {
        for _record in [Vec::new(), vec![7]] {
            let lifecycle = Lifecycle::new();
            let (reservation, request, _reply) = lifecycle
                .reserve(Instant::now() + Duration::from_secs(1), Arc::new(|| true))
                .unwrap();
            // The worker consumed an extra message; a later observation would be empty.
            assert!(!reservation.observe(|| false));
            request.run(|| panic!("worker-detected extra record was masked"));
        }
    }
    #[tokio::test]
    async fn running_callback_drains_before_idle() {
        let lifecycle = Lifecycle::new();
        let (reservation, request, reply) = lifecycle
            .reserve(Instant::now() + Duration::from_secs(2), Arc::new(|| true))
            .unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            request.run(|| {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                true
            })
        });
        started_rx.recv().unwrap();
        lifecycle.fence();
        assert!(
            tokio::time::timeout(Duration::from_millis(20), lifecycle.wait_idle())
                .await
                .is_err()
        );
        release_tx.send(()).unwrap();
        thread.join().unwrap();
        lifecycle.wait_idle().await;
        assert!(reply.await.unwrap());
        drop(reservation);
    }
}
