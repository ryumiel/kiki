//! One isolated, backpressured sample contribution on an existing mixer.

use parking_lot::Mutex;
use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc,
};

use super::owner::{AbortReason, Owner, OwnerState, OwnerTable, MAX_EPOCH};
use crate::application::settings_session::SettingsSessionCode;

#[derive(Clone, Copy)]
struct Frame {
    owner: Owner,
    sample: Option<f32>,
}

struct Writer {
    queue: HeapProd<Frame>,
    owner: Option<Owner>,
}

pub(super) struct SampleFeed {
    writer: Mutex<Writer>,
    owners: OwnerTable,
    next: AtomicU64,
    current: AtomicU64,
    producer_closed: AtomicU64,
    started: AtomicU64,
    acknowledged: AtomicU64,
    retiring: AtomicBool,
    failed: AtomicBool,
    callback_gone: AtomicBool,
    pub rate: u32,
}

/// Only the actual output callback owns this guard. Its destruction confirms
/// removal, including when a stalled/erroring output cannot acknowledge again.
pub(super) struct SampleCallback {
    feed: Arc<SampleFeed>,
    queue: HeapCons<Frame>,
    pending: Option<Owner>,
}

impl Drop for SampleCallback {
    fn drop(&mut self) {
        self.feed.callback_gone.store(true, Ordering::Release);
    }
}

impl SampleFeed {
    pub fn new(rate: u32, capacity: usize) -> (Arc<Self>, SampleCallback) {
        let (queue, consumer) = HeapRb::new(capacity).split();
        let feed = Arc::new(Self {
            writer: Mutex::new(Writer { queue, owner: None }),
            owners: OwnerTable::new(),
            next: AtomicU64::new(1),
            current: AtomicU64::new(0),
            producer_closed: AtomicU64::new(0),
            started: AtomicU64::new(0),
            acknowledged: AtomicU64::new(0),
            retiring: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            callback_gone: AtomicBool::new(false),
            rate,
        });
        let callback = SampleCallback {
            feed: feed.clone(),
            queue: consumer,
            pending: None,
        };
        (feed, callback)
    }

    pub fn live(&self) -> bool {
        !self.retiring.load(Ordering::Acquire)
            && !self.failed.load(Ordering::Acquire)
            && !self.callback_gone.load(Ordering::Acquire)
    }

    /// A later device failure cannot replace a callback-confirmed success.
    pub fn live_or_drained(&self, owner: Owner) -> bool {
        self.live() || self.outcome(owner) == Some(true)
    }

    pub fn begin(&self) -> Result<Owner, SettingsSessionCode> {
        let mut writer = self.writer.lock();
        if !self.live() {
            return Err(SettingsSessionCode::Unavailable);
        }
        if writer.owner.is_some_and(|owner| !self.removed(owner)) {
            return Err(SettingsSessionCode::Busy);
        }
        let epoch = self
            .next
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |next| {
                (next <= MAX_EPOCH).then_some(next + 1)
            })
            .map_err(|_| SettingsSessionCode::Unavailable)?;
        let owner = Owner { slot: 0, epoch };
        self.owners.assign(owner);
        self.producer_closed.store(0, Ordering::Release);
        writer.owner = Some(owner);
        self.current.store(epoch, Ordering::Release);
        Ok(owner)
    }

    /// A short attempt only: backpressure waits belong outside this mutex.
    pub fn write(&self, owner: Owner, samples: &[f32]) -> Result<usize, SettingsSessionCode> {
        let mut writer = self.writer.lock();
        if !self.live() || self.owners.state(owner) != Some(OwnerState::Open) {
            return Err(SettingsSessionCode::Unavailable);
        }
        let mut written = 0;
        for &sample in samples {
            if writer
                .queue
                .try_push(Frame {
                    owner,
                    sample: Some(sample),
                })
                .is_err()
            {
                break;
            }
            written += 1;
        }
        Ok(written)
    }

    pub fn finish(&self, owner: Owner) -> Result<bool, SettingsSessionCode> {
        let mut writer = self.writer.lock();
        if !self.live() || self.owners.state(owner) != Some(OwnerState::Open) {
            return Err(SettingsSessionCode::Unavailable);
        }
        if writer.queue.is_full() {
            return Ok(false);
        }
        self.owners.seal(owner);
        // Only this serialized producer can fill capacity; the callback only pops.
        assert!(writer
            .queue
            .try_push(Frame {
                owner,
                sample: None
            })
            .is_ok());
        self.producer_closed.store(owner.epoch, Ordering::Release);
        Ok(true)
    }

    pub fn cancel(&self, owner: Owner) {
        let writer = self.writer.lock();
        if writer.owner == Some(owner) {
            self.owners.abort(owner, AbortReason::Interrupted);
            self.producer_closed.store(owner.epoch, Ordering::Release);
        }
    }

    pub fn retire(&self) {
        let writer = self.writer.lock();
        self.retiring.store(true, Ordering::Release);
        if let Some(owner) = writer.owner {
            self.owners.abort(owner, AbortReason::DeviceReset);
            self.producer_closed.store(owner.epoch, Ordering::Release);
        }
    }

    /// Error callbacks cannot acquire a Kiki lock.
    pub fn fail(&self) {
        self.failed.store(true, Ordering::Release);
        let epoch = self.current.load(Ordering::Acquire);
        if epoch != 0 {
            self.owners
                .abort(Owner { slot: 0, epoch }, AbortReason::DeviceStalled);
        }
    }

    pub fn removed(&self, owner: Owner) -> bool {
        self.callback_gone.load(Ordering::Acquire)
            || self.acknowledged.load(Ordering::Acquire) >= owner.epoch
    }

    /// The actual output callback selected a frame from this contribution.
    pub fn started(&self, owner: Owner) -> bool {
        self.started.load(Ordering::Acquire) == owner.epoch
    }

    pub fn outcome(&self, owner: Owner) -> Option<bool> {
        if self.acknowledged.load(Ordering::Acquire) >= owner.epoch {
            Some(self.owners.state(owner) == Some(OwnerState::Drained))
        } else if self.callback_gone.load(Ordering::Acquire) {
            Some(false)
        } else {
            None
        }
    }
}

impl SampleCallback {
    /// Previous buffer selection has returned to the backend. Arbitrate drain
    /// here, so cancellation/error before this boundary can still win.
    pub fn begin(&mut self) {
        if let Some(owner) = self.pending.take() {
            if !self.feed.live() {
                self.feed.owners.abort(owner, AbortReason::DeviceReset);
            }
            self.feed.owners.drain(owner);
            self.feed.acknowledged.store(owner.epoch, Ordering::Release);
        }
    }

    pub fn sample(&mut self, budget: &mut usize) -> Option<f32> {
        while *budget > 0 {
            let frame = self.queue.try_pop()?;
            *budget -= 1;
            if let Some(sample) = frame.sample {
                if self.feed.owners.selects_sample(frame.owner) {
                    if self.feed.started.load(Ordering::Relaxed) != frame.owner.epoch {
                        self.feed
                            .started
                            .store(frame.owner.epoch, Ordering::Release);
                    }
                    return Some(sample);
                }
            }
        }
        None
    }

    pub fn finish(&mut self) {
        let epoch = self.feed.current.load(Ordering::Acquire);
        if epoch != 0
            && self.feed.producer_closed.load(Ordering::Acquire) == epoch
            && self.queue.is_empty()
        {
            let owner = Owner { slot: 0, epoch };
            if matches!(
                self.feed.owners.state(owner),
                Some(OwnerState::Sealed | OwnerState::Aborted(_))
            ) {
                self.pending = Some(owner);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn consume(callback: &mut SampleCallback, frames: usize) -> Vec<f32> {
        callback.begin();
        let mut budget = frames * 2 + 64;
        let samples = (0..frames)
            .filter_map(|_| callback.sample(&mut budget))
            .collect();
        callback.finish();
        samples
    }

    #[test]
    fn native_failure_preserves_success_only_after_the_drain_boundary() {
        for acknowledged in [false, true] {
            let (feed, mut callback) = SampleFeed::new(48_000, 8);
            let owner = feed.begin().unwrap();
            feed.write(owner, &[0.2]).unwrap();
            feed.finish(owner).unwrap();
            assert_eq!(consume(&mut callback, 2), vec![0.2]);
            // The worker can read pending, then resume after this boundary.
            assert_eq!(feed.outcome(owner), None);
            if acknowledged {
                callback.begin();
                assert_eq!(feed.outcome(owner), Some(true));
            }
            // The worker has not observed the callback result yet.
            feed.fail();
            assert!(!feed.live());
            assert_eq!(feed.live_or_drained(owner), acknowledged);
            callback.begin();
            assert_eq!(feed.outcome(owner), Some(acknowledged));
        }
    }

    #[test]
    fn completion_waits_for_the_next_boundary_and_cancellation_can_win() {
        for abort in [false, true] {
            let (feed, mut callback) = SampleFeed::new(48_000, 8);
            let owner = feed.begin().unwrap();
            assert_eq!(feed.write(owner, &[0.2, 0.3]).unwrap(), 2);
            assert!(feed.finish(owner).unwrap());
            assert_eq!(consume(&mut callback, 3), vec![0.2, 0.3]);
            assert_eq!(feed.outcome(owner), None);
            if abort {
                feed.cancel(owner);
            }
            callback.begin();
            assert_eq!(feed.outcome(owner), Some(!abort));
            feed.cancel(owner);
            assert_eq!(feed.outcome(owner), Some(!abort));
        }
    }

    #[test]
    fn callback_destruction_and_errors_confirm_removal_without_success() {
        for mode in 0..3 {
            let (feed, mut callback) = SampleFeed::new(48_000, 8);
            let owner = feed.begin().unwrap();
            feed.write(owner, &[0.4]).unwrap();
            feed.finish(owner).unwrap();
            consume(&mut callback, 2);
            match mode {
                0 => drop(callback),
                1 => {
                    feed.fail();
                    callback.begin();
                }
                _ => {
                    feed.retire();
                    callback.begin();
                }
            }
            assert!(feed.removed(owner));
            assert_eq!(feed.outcome(owner), Some(false));
        }
    }

    #[test]
    fn backpressure_preserves_all_frames_and_never_holds_the_lock_while_waiting() {
        let (feed, mut callback) = SampleFeed::new(48_000, 4);
        let owner = feed.begin().unwrap();
        let samples = vec![0.25; 48_000 * 4 + 1];
        let mut offset = 0;
        let mut observed = Vec::new();
        while offset < samples.len() {
            offset += feed.write(owner, &samples[offset..]).unwrap();
            observed.extend(consume(&mut callback, 4));
        }
        assert!(feed.finish(owner).unwrap());
        observed.extend(consume(&mut callback, 4));
        callback.begin();
        assert_eq!(observed, samples);
        assert_eq!(feed.outcome(owner), Some(true));

        let next = feed.begin().unwrap();
        feed.write(next, &[0.1; 4]).unwrap();
        assert_eq!(feed.write(next, &[0.2]).unwrap(), 0);
        feed.retire(); // Does not wait for the deliberately stalled callback.
        assert!(feed.write(next, &[0.2]).is_err());
        assert!(!feed.removed(next));
        drop(callback);
        assert!(feed.removed(next));
    }

    #[test]
    fn acknowledgments_cannot_cross_stream_generations_or_revive_old_epochs() {
        let (first, mut callback) = SampleFeed::new(48_000, 4);
        let old = first.begin().unwrap();
        assert!(!first.started(old));
        first.finish(old).unwrap();
        consume(&mut callback, 1);
        callback.begin();
        assert!(!first.started(old)); // An empty marker is not native sample startup.
        let next = first.begin().unwrap();
        first.cancel(old);
        first.write(next, &[0.5]).unwrap();
        assert!(!first.started(next));
        assert_eq!(consume(&mut callback, 1), vec![0.5]);
        assert!(first.started(next));
        assert_eq!(first.outcome(next), None);
        let (second, _other_callback) = SampleFeed::new(48_000, 4);
        let other = second.begin().unwrap();
        assert_eq!(other.epoch, old.epoch);
        assert!(!second.started(other));
        assert_eq!(second.outcome(other), None);
    }
}
