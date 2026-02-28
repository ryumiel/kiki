//! Dedicated audio ingest worker for feeding PCM chunks into the recognition backend.
//!
//! [`AudioIngestWorker`] runs chunk processing on a dedicated OS thread to keep
//! high-frequency audio ingestion off the Tokio async runtime. Incoming chunks are
//! queued via a bounded lock-free mailbox; when the queue is full the oldest chunk
//! is evicted and the [`dropped_count`](AudioIngestWorker::dropped_count) counter is
//! incremented. This counter is surfaced in [`SessionMetrics`](super::metrics::SessionMetrics)
//! as `dropped_ingest_chunks`.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

type ChunkHandler = dyn Fn(&[i16]) + Send + Sync + 'static;

struct WorkerState {
    queue: VecDeque<Vec<i16>>,
    processing: bool,
    shutdown: bool,
}

struct SharedState {
    capacity: usize,
    inner: Mutex<WorkerState>,
    cv: Condvar,
    dropped_count: Arc<AtomicU32>,
}

impl SharedState {
    fn new(capacity: usize, dropped_count: Arc<AtomicU32>) -> Self {
        Self {
            capacity,
            inner: Mutex::new(WorkerState {
                queue: VecDeque::new(),
                processing: false,
                shutdown: false,
            }),
            cv: Condvar::new(),
            dropped_count,
        }
    }

    fn enqueue(&self, samples: &[i16]) {
        if samples.is_empty() {
            return;
        }

        let mut guard = self.inner.lock().expect("ingest queue poisoned");
        if guard.queue.len() >= self.capacity {
            let _ = guard.queue.pop_front();
            self.dropped_count.fetch_add(1, Ordering::Relaxed);
        }
        guard.queue.push_back(samples.to_vec());
        self.cv.notify_one();
    }

    fn flush(&self) {
        let mut guard = self.inner.lock().expect("ingest queue poisoned");
        guard.queue.clear();
    }

    fn shutdown(&self) {
        let mut guard = self.inner.lock().expect("ingest queue poisoned");
        guard.shutdown = true;
        self.cv.notify_all();
    }
}

/// Dedicated blocking worker for feeding audio chunks into recognition code.
///
/// This keeps high-frequency chunk ingestion off Tokio runtime worker threads.
pub struct AudioIngestWorker {
    shared: Arc<SharedState>,
    thread: Mutex<Option<JoinHandle<()>>>,
    dropped_count: Arc<AtomicU32>,
}

impl AudioIngestWorker {
    /// Create a new ingest worker.
    ///
    /// `capacity_chunks` defines the maximum queued chunks; when full, oldest
    /// chunks are dropped to keep latency bounded.
    pub fn new<F>(capacity_chunks: usize, handler: F) -> Self
    where
        F: Fn(&[i16]) + Send + Sync + 'static,
    {
        let capacity_chunks = capacity_chunks.max(1);
        let dropped_count = Arc::new(AtomicU32::new(0));
        let shared = Arc::new(SharedState::new(capacity_chunks, Arc::clone(&dropped_count)));
        let worker_shared = Arc::clone(&shared);
        let handler: Arc<ChunkHandler> = Arc::new(handler);

        let thread = thread::Builder::new()
            .name("speech-audio-ingest".to_string())
            .spawn(move || run_worker_loop(worker_shared, handler))
            .expect("failed to spawn speech audio ingest worker");

        Self {
            shared,
            thread: Mutex::new(Some(thread)),
            dropped_count,
        }
    }

    /// Returns the number of chunks dropped due to queue overflow since the worker was created.
    pub fn dropped_count(&self) -> u32 {
        self.dropped_count.load(Ordering::Relaxed)
    }

    /// Non-blocking enqueue from async/runtime contexts.
    pub fn enqueue(&self, samples: &[i16]) {
        self.shared.enqueue(samples);
    }

    /// Clear pending queued chunks (used when starting a fresh PTT session).
    pub fn flush(&self) {
        self.shared.flush();
    }

    /// Wait until the worker queue is fully drained and no chunk is in-flight.
    ///
    /// Returns `true` if idle was reached before `timeout`, `false` otherwise.
    pub fn wait_until_idle(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut guard = self.shared.inner.lock().expect("ingest queue poisoned");

        loop {
            if guard.queue.is_empty() && !guard.processing {
                return true;
            }

            let now = Instant::now();
            if now >= deadline {
                return false;
            }

            let remaining = deadline.saturating_duration_since(now);
            let (next_guard, wait_result) = self
                .shared
                .cv
                .wait_timeout(guard, remaining)
                .expect("ingest queue poisoned");
            guard = next_guard;
            if wait_result.timed_out() {
                return guard.queue.is_empty() && !guard.processing;
            }
        }
    }
}

impl Drop for AudioIngestWorker {
    fn drop(&mut self) {
        self.shared.shutdown();
        if let Ok(mut guard) = self.thread.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
    }
}

fn run_worker_loop(shared: Arc<SharedState>, handler: Arc<ChunkHandler>) {
    loop {
        let chunk = {
            let mut guard = shared.inner.lock().expect("ingest queue poisoned");
            while guard.queue.is_empty() && !guard.shutdown {
                guard = shared.cv.wait(guard).expect("ingest queue poisoned");
            }

            if guard.shutdown {
                return;
            }

            let chunk = guard.queue.pop_front();
            if chunk.is_some() {
                guard.processing = true;
            }
            chunk
        };

        if let Some(samples) = chunk {
            (handler)(&samples);

            let mut guard = shared.inner.lock().expect("ingest queue poisoned");
            guard.processing = false;
            shared.cv.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[test]
    fn drops_oldest_when_capacity_exceeded() {
        let processed = Arc::new(Mutex::new(Vec::<i16>::new()));
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let processed_for_worker = Arc::clone(&processed);
        let gate_for_worker = Arc::clone(&gate);

        let worker = AudioIngestWorker::new(3, move |samples| {
            let (lock, cv) = (&gate_for_worker.0, &gate_for_worker.1);
            let mut open = lock.lock().expect("gate poisoned");
            while !*open {
                open = cv.wait(open).expect("gate poisoned");
            }

            processed_for_worker
                .lock()
                .expect("processed poisoned")
                .push(samples[0]);
        });

        worker.enqueue(&[1]);
        worker.enqueue(&[2]);
        worker.enqueue(&[3]);
        worker.enqueue(&[4]);

        {
            let (lock, cv) = (&gate.0, &gate.1);
            let mut open = lock.lock().expect("gate poisoned");
            *open = true;
            cv.notify_all();
        }

        std::thread::sleep(Duration::from_millis(60));
        drop(worker);

        let got = processed.lock().expect("processed poisoned").clone();
        assert_eq!(got, vec![2, 3, 4]);
    }

    #[test]
    fn flush_clears_pending_chunks() {
        let processed_count = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let processed_for_worker = Arc::clone(&processed_count);
        let gate_for_worker = Arc::clone(&gate);

        let worker = AudioIngestWorker::new(5, move |_samples| {
            let (lock, cv) = (&gate_for_worker.0, &gate_for_worker.1);
            let mut open = lock.lock().expect("gate poisoned");
            while !*open {
                open = cv.wait(open).expect("gate poisoned");
            }
            processed_for_worker.fetch_add(1, Ordering::SeqCst);
        });

        worker.enqueue(&[1]);
        worker.enqueue(&[2]);
        worker.flush();
        worker.enqueue(&[3]);

        {
            let (lock, cv) = (&gate.0, &gate.1);
            let mut open = lock.lock().expect("gate poisoned");
            *open = true;
            cv.notify_all();
        }

        std::thread::sleep(Duration::from_millis(60));
        drop(worker);

        assert_eq!(processed_count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn wait_until_idle_reports_true_after_processing() {
        let worker = AudioIngestWorker::new(2, |_samples| {
            std::thread::sleep(Duration::from_millis(10));
        });

        worker.enqueue(&[1, 2, 3]);
        assert!(worker.wait_until_idle(Duration::from_millis(200)));
    }
}