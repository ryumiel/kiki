//! Passive lifetime counters. Queue snapshots are approximate, not playback acknowledgements.
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

#[derive(Default)]
struct Counters {
    writes: AtomicU64,
    input_samples: AtomicU64,
    output_samples: AtomicU64,
    consumed_samples: AtomicU64,
    empty_samples: AtomicU64,
    open_delivery_empty_samples: AtomicU64,
    callbacks: AtomicU64,
    max_callback_gap_us: AtomicU64,
    last_write_us: AtomicU64,
    max_write_gap_us: AtomicU64,
    max_write_duration_us: AtomicU64,
    max_writer_lock_wait_us: AtomicU64,
    open_delivery: AtomicBool,
    final_received: AtomicBool,
}

pub(super) struct PlaybackDiagnostics {
    clock: Instant,
    device_rate: u32,
    counters: Counters,
    pub pending_samples: AtomicU64,
    pub local_samples: AtomicU64,
    pub ring_samples: AtomicU64,
}

#[derive(Debug, PartialEq)]
pub(super) struct PlaybackSnapshot {
    writes: u64,
    input_samples: u64,
    output_samples: u64,
    consumed_samples: u64,
    empty_samples: u64,
    open_delivery_empty_samples: u64,
    callbacks: u64,
    max_callback_gap_us: u64,
    last_write_age_us: Option<u64>,
    max_write_gap_us: u64,
    max_write_duration_us: u64,
    max_writer_lock_wait_us: u64,
    pending_samples: u64,
    drain_local_samples: u64,
    ring_samples: u64,
    open_delivery: bool,
    final_received: bool,
    device_rate: u32,
}

impl PlaybackDiagnostics {
    pub fn new(device_rate: u32) -> Self {
        Self {
            clock: Instant::now(),
            device_rate,
            counters: Counters::default(),
            pending_samples: AtomicU64::new(0),
            local_samples: AtomicU64::new(0),
            ring_samples: AtomicU64::new(0),
        }
    }
    pub fn begin_write(&self, bytes: usize) {
        let c = &self.counters;
        let now = self.clock.elapsed().as_micros() as u64;
        let was_open = c.open_delivery.swap(true, Ordering::Relaxed);
        let was_final = c.final_received.swap(false, Ordering::Relaxed);
        let previous = c.last_write_us.swap(now, Ordering::Relaxed);
        if was_open && !was_final {
            c.max_write_gap_us
                .fetch_max(now.saturating_sub(previous), Ordering::Relaxed);
        }
        c.writes.fetch_add(1, Ordering::Relaxed);
        c.input_samples
            .fetch_add((bytes / 2) as u64, Ordering::Relaxed);
    }
    pub fn lock_wait(&self, duration_us: u64) {
        self.counters
            .max_writer_lock_wait_us
            .fetch_max(duration_us, Ordering::Relaxed);
    }
    pub fn wrote(&self, duration_us: u64) {
        self.counters
            .max_write_duration_us
            .fetch_max(duration_us, Ordering::Relaxed);
    }
    pub fn produced(&self, samples: usize) {
        self.counters
            .output_samples
            .fetch_add(samples as u64, Ordering::Relaxed);
    }
    pub fn final_received(&self) {
        self.counters.final_received.store(true, Ordering::Relaxed);
    }
    pub fn flushed(&self) {
        self.counters.open_delivery.store(false, Ordering::Relaxed);
        self.counters.final_received.store(false, Ordering::Relaxed);
        self.pending_samples.store(0, Ordering::Relaxed);
    }
    /// Called once per device callback: no allocations, locks, or logging.
    pub fn callback(&self, consumed: u64, empty: u64, ring: usize, gap_us: u64) {
        let c = &self.counters;
        c.callbacks.fetch_add(1, Ordering::Relaxed);
        c.consumed_samples.fetch_add(consumed, Ordering::Relaxed);
        c.empty_samples.fetch_add(empty, Ordering::Relaxed);
        c.max_callback_gap_us.fetch_max(gap_us, Ordering::Relaxed);
        self.ring_samples.store(ring as u64, Ordering::Relaxed);
        if c.open_delivery.load(Ordering::Relaxed) && !c.final_received.load(Ordering::Relaxed) {
            c.open_delivery_empty_samples
                .fetch_add(empty, Ordering::Relaxed);
        }
        if c.final_received.load(Ordering::Relaxed)
            && ring == 0
            && self.pending_samples.load(Ordering::Relaxed) == 0
            && self.local_samples.load(Ordering::Relaxed) == 0
        {
            c.open_delivery.store(false, Ordering::Relaxed);
        }
    }
    pub fn snapshot(&self) -> PlaybackSnapshot {
        let c = &self.counters;
        PlaybackSnapshot {
            writes: c.writes.load(Ordering::Relaxed),
            input_samples: c.input_samples.load(Ordering::Relaxed),
            output_samples: c.output_samples.load(Ordering::Relaxed),
            consumed_samples: c.consumed_samples.load(Ordering::Relaxed),
            empty_samples: c.empty_samples.load(Ordering::Relaxed),
            open_delivery_empty_samples: c.open_delivery_empty_samples.load(Ordering::Relaxed),
            callbacks: c.callbacks.load(Ordering::Relaxed),
            max_callback_gap_us: c.max_callback_gap_us.load(Ordering::Relaxed),
            last_write_age_us: (c.writes.load(Ordering::Relaxed) > 0).then(|| {
                (self.clock.elapsed().as_micros() as u64)
                    .saturating_sub(c.last_write_us.load(Ordering::Relaxed))
            }),
            max_write_gap_us: c.max_write_gap_us.load(Ordering::Relaxed),
            max_write_duration_us: c.max_write_duration_us.load(Ordering::Relaxed),
            max_writer_lock_wait_us: c.max_writer_lock_wait_us.load(Ordering::Relaxed),
            pending_samples: self.pending_samples.load(Ordering::Relaxed),
            drain_local_samples: self.local_samples.load(Ordering::Relaxed),
            ring_samples: self.ring_samples.load(Ordering::Relaxed),
            open_delivery: c.open_delivery.load(Ordering::Relaxed),
            final_received: c.final_received.load(Ordering::Relaxed),
            device_rate: self.device_rate,
        }
    }
    pub fn report(&self, reason: &str) {
        log::info!(
            "[playback-diagnostics] reason={} approximate={:?}",
            reason,
            self.snapshot()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_silence_is_not_open_delivery_starvation_and_zero_pcm_is_consumed() {
        let d = PlaybackDiagnostics::new(48000);
        d.callback(0, 480, 0, 10000);
        assert_eq!(d.snapshot().open_delivery_empty_samples, 0);
        d.begin_write(960);
        d.produced(960);
        d.callback(960, 0, 0, 20000);
        assert_eq!(d.snapshot().consumed_samples, 960);
        d.callback(0, 480, 0, 10000);
        assert_eq!(d.snapshot().open_delivery_empty_samples, 480);
        d.final_received();
        d.callback(0, 480, 0, 10000);
        assert!(!d.snapshot().open_delivery);
        d.callback(0, 480, 0, 10000);
        assert_eq!(d.snapshot().open_delivery_empty_samples, 480);
    }
    #[test]
    fn final_does_not_hide_pending_or_private_drain_backlog() {
        let d = PlaybackDiagnostics::new(44100);
        d.begin_write(960);
        d.final_received();
        d.local_samples.store(123, Ordering::Relaxed);
        d.pending_samples.store(456, Ordering::Relaxed);
        d.callback(0, 10, 0, 100);
        let s = d.snapshot();
        assert!(s.open_delivery);
        assert_eq!(s.drain_local_samples, 123);
        assert_eq!(s.pending_samples, 456);
        d.flushed();
        assert!(!d.snapshot().open_delivery);
        assert_eq!(d.snapshot().pending_samples, 0);
    }
}
