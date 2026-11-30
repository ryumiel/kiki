//! Fixed-size, callback-safe owner words for tagged playback.
//!
//! Registry allocation and release are serialized by the writer. Entries in
//! the audio queues carry only an index and epoch, so an old entry cannot act
//! on a slot after it has been reassigned.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

pub(super) const OWNER_CAPACITY: usize = 1024;
pub(super) const MAX_EPOCH: u64 = (1 << 32) - 1;
const EPOCH_SHIFT: u32 = 32;
const STATE_REASON_MASK: u64 = 0x7f;
const CHECKPOINT_DISABLED: u64 = 0x80;
static NEXT_ROUTE_ID: AtomicU64 = AtomicU64::new(1);

const OPEN: u64 = 1;
const SEALED: u64 = 2;
const DRAINED: u64 = 3;
const ABORTED: u64 = 4;
const STATE_MASK: u64 = 7;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Owner {
    pub slot: usize,
    pub epoch: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(super) enum AbortReason {
    Interrupted = 1,
    Incomplete = 2,
    TransportLost = 3,
    DeviceReset = 4,
    DeviceStalled = 5,
    DeliveryTimeout = 6,
    ProtocolError = 7,
    Shutdown = 8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum OwnerState {
    Open,
    Sealed,
    Drained,
    Aborted(AbortReason),
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(super) struct OwnerTable {
    words: [AtomicU64; OWNER_CAPACITY],
    #[cfg(any(windows, target_os = "macos"))]
    estimated_complete: [AtomicU64; OWNER_CAPACITY],
    progress: AtomicU64,
    queued: AtomicU64,
    route_healthy: AtomicBool,
    #[cfg(windows)]
    checkpoint_route_invalid: AtomicBool,
    #[cfg(any(windows, target_os = "macos"))]
    playback_volume_epoch: AtomicU64,
    route_id: u64,
    route_origin: Instant,
    last_callback_ns: AtomicU64,
    max_gap_ns: AtomicU64,
    monitor_callbacks: AtomicBool,
    route_trusted: AtomicBool,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl OwnerTable {
    fn check_route_at(&self, elapsed_ns: u64) -> bool {
        if self.monitor_callbacks.load(Ordering::Acquire)
            && elapsed_ns.saturating_sub(self.last_callback_ns.load(Ordering::Acquire))
                > self.max_gap_ns.load(Ordering::Acquire)
        {
            self.revoke_route();
        }
        self.route_healthy.load(Ordering::Acquire)
    }
    fn elapsed_ns(&self) -> u64 {
        u64::try_from(self.route_origin.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }
    pub fn callback(&self) {
        let now = self.elapsed_ns();
        self.check_route_at(now);
        self.last_callback_ns.store(now, Ordering::Release);
    }
    pub fn monitor_callbacks(&self, max_gap: std::time::Duration, trusted: bool) {
        let nanos = u64::try_from(max_gap.as_nanos()).unwrap_or(u64::MAX);
        self.last_callback_ns
            .store(self.elapsed_ns(), Ordering::Release);
        self.max_gap_ns.store(nanos, Ordering::Release);
        self.route_trusted.store(trusted, Ordering::Release);
        self.monitor_callbacks.store(true, Ordering::Release);
    }
    pub fn route_trusted(&self) -> bool {
        self.route_healthy() && self.route_trusted.load(Ordering::Acquire)
    }
    pub fn route_id(&self) -> u64 {
        self.route_id
    }
    pub fn route_healthy(&self) -> bool {
        let healthy = self.check_route_at(self.elapsed_ns());
        #[cfg(windows)]
        let healthy = healthy && !self.checkpoint_route_invalid.load(Ordering::Acquire);
        healthy
    }
    pub fn revoke_route(&self) {
        self.route_healthy.store(false, Ordering::Release);
    }

    #[cfg(windows)]
    pub fn invalidate_checkpoint_route(&self) {
        self.checkpoint_route_invalid.store(true, Ordering::Release);
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub fn estimated_route_healthy(&self) -> bool {
        self.check_route_at(self.elapsed_ns())
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub fn set_playback_muted(&self, muted: bool) {
        #[cfg(windows)]
        if muted {
            self.invalidate_checkpoint_route();
        }
        let _ =
            self.playback_volume_epoch
                .try_update(Ordering::AcqRel, Ordering::Acquire, |epoch| {
                    ((epoch & 1 != 0) != muted)
                        .then(|| epoch.checked_add(1))
                        .flatten()
                });
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub fn eligible_playback_epoch(&self) -> Option<u64> {
        let epoch = self.playback_volume_epoch.load(Ordering::Acquire);
        (epoch & 1 == 0).then_some(epoch)
    }

    pub fn new() -> Self {
        Self {
            words: std::array::from_fn(|_| AtomicU64::new(0)),
            #[cfg(any(windows, target_os = "macos"))]
            estimated_complete: std::array::from_fn(|_| AtomicU64::new(0)),
            progress: AtomicU64::new(0),
            queued: AtomicU64::new(0),
            route_healthy: AtomicBool::new(true),
            #[cfg(windows)]
            checkpoint_route_invalid: AtomicBool::new(false),
            #[cfg(any(windows, target_os = "macos"))]
            playback_volume_epoch: AtomicU64::new(0),
            route_origin: Instant::now(),
            last_callback_ns: AtomicU64::new(0),
            max_gap_ns: AtomicU64::new(10_000_000_000),
            monitor_callbacks: AtomicBool::new(false),
            route_trusted: AtomicBool::new(false),
            route_id: NEXT_ROUTE_ID
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |id| id.checked_add(1))
                .expect("audio route identity exhausted"),
        }
    }

    /// Only the serialized registry may assign a released slot and fresh epoch.
    pub fn assign(&self, owner: Owner) {
        assert!(owner.slot < OWNER_CAPACITY && (1..=MAX_EPOCH).contains(&owner.epoch));
        self.words[owner.slot].store((owner.epoch << EPOCH_SHIFT) | OPEN, Ordering::SeqCst);
    }

    pub fn state(&self, owner: Owner) -> Option<OwnerState> {
        let word = self.words[owner.slot].load(Ordering::SeqCst);
        if word >> EPOCH_SHIFT != owner.epoch {
            return None;
        }
        match word & STATE_MASK {
            OPEN => Some(OwnerState::Open),
            SEALED => Some(OwnerState::Sealed),
            DRAINED => Some(OwnerState::Drained),
            ABORTED => Some(OwnerState::Aborted(match (word >> 3) & 15 {
                1 => AbortReason::Interrupted,
                2 => AbortReason::Incomplete,
                3 => AbortReason::TransportLost,
                4 => AbortReason::DeviceReset,
                5 => AbortReason::DeviceStalled,
                6 => AbortReason::DeliveryTimeout,
                7 => AbortReason::ProtocolError,
                8 => AbortReason::Shutdown,
                _ => unreachable!("invalid abort reason in owner word"),
            })),
            _ => None,
        }
    }

    #[allow(dead_code)]
    pub fn terminal_checkpoint(&self, owner: Owner) -> Option<u32> {
        let word = self.words[owner.slot].load(Ordering::SeqCst);
        if word >> EPOCH_SHIFT != owner.epoch
            || word & CHECKPOINT_DISABLED != 0
            || !matches!(word & STATE_MASK, DRAINED | ABORTED)
        {
            return None;
        }
        let ticks = ((word >> 8) & 0xffffff) as u32;
        (ticks != 0).then_some(ticks)
    }

    /// Writer-side loss invalidates the entire owner's estimate.
    pub fn invalidate_checkpoint(&self, owner: Owner) {
        let atomic = &self.words[owner.slot];
        let mut word = atomic.load(Ordering::SeqCst);
        loop {
            if word >> EPOCH_SHIFT != owner.epoch || !matches!(word & STATE_MASK, OPEN | SEALED) {
                return;
            }
            match atomic.compare_exchange(
                word,
                word | CHECKPOINT_DISABLED,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return,
                Err(observed) => word = observed,
            }
        }
    }

    /// Publish once, without retrying on callback contention. A stale or
    /// terminal word cannot be updated and progress never moves backwards.
    #[allow(dead_code)]
    pub fn publish_checkpoint(&self, owner: Owner, ticks: u32) -> bool {
        const MAX_TICKS: u32 = (1 << 24) - 1;
        if ticks == 0 {
            return false;
        }
        let atomic = &self.words[owner.slot];
        if ticks > MAX_TICKS {
            let mut word = atomic.load(Ordering::SeqCst);
            for _ in 0..2 {
                if word >> EPOCH_SHIFT != owner.epoch || !matches!(word & STATE_MASK, OPEN | SEALED)
                {
                    return false;
                }
                match atomic.compare_exchange(
                    word,
                    word | CHECKPOINT_DISABLED,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                ) {
                    Ok(_) => return false,
                    Err(observed) => word = observed,
                }
            }
            return false;
        }
        let word = atomic.load(Ordering::SeqCst);
        if word >> EPOCH_SHIFT != owner.epoch
            || word & CHECKPOINT_DISABLED != 0
            || !matches!(word & STATE_MASK, OPEN | SEALED)
            || ((word >> 8) & u64::from(MAX_TICKS)) >= u64::from(ticks)
        {
            return false;
        }
        let next = (word & !(u64::from(MAX_TICKS) << 8)) | (u64::from(ticks) << 8);
        atomic
            .compare_exchange(word, next, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    /// This final load is the sample-selection linearization point.
    pub fn selects_sample(&self, owner: Owner) -> bool {
        matches!(
            self.state(owner),
            Some(OwnerState::Open | OwnerState::Sealed)
        )
    }

    pub fn seal(&self, owner: Owner) -> bool {
        self.transition(owner, OPEN, SEALED, false)
    }

    /// Callback End and non-real-time Abort compete on the same word.
    pub fn drain(&self, owner: Owner) -> bool {
        self.transition(owner, SEALED, DRAINED, true)
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub fn publish_estimated_completion(&self, owner: Owner) {
        if self.state(owner) == Some(OwnerState::Drained) && self.estimated_route_healthy() {
            self.estimated_complete[owner.slot].store(owner.epoch, Ordering::Release);
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub fn invalidate_estimated_completions(&self) {
        for completion in &self.estimated_complete {
            completion.store(0, Ordering::Release);
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub fn has_estimated_completion(&self, owner: Owner) -> bool {
        self.estimated_complete[owner.slot].load(Ordering::Acquire) == owner.epoch
            && self.state(owner) == Some(OwnerState::Drained)
            && self.estimated_route_healthy()
    }

    pub fn consumed(&self) {
        self.progress.fetch_add(1, Ordering::Relaxed);
    }

    pub fn progress(&self) -> u64 {
        self.progress.load(Ordering::Relaxed)
    }

    pub fn queued(&self, count: u64) {
        self.queued.fetch_add(count, Ordering::Relaxed);
    }
    pub fn removed(&self, consumed: bool) {
        self.queued.fetch_sub(1, Ordering::Relaxed);
        if consumed {
            self.consumed();
        }
    }
    pub fn pending(&self) -> u64 {
        self.queued.load(Ordering::Relaxed)
    }

    pub fn abort(&self, owner: Owner, reason: AbortReason) -> bool {
        let target = ABORTED | ((reason as u64) << 3);
        self.transition(owner, OPEN, target, false) || self.transition(owner, SEALED, target, false)
    }

    fn transition(&self, owner: Owner, from: u64, to: u64, callback: bool) -> bool {
        let word = self.words[owner.slot].load(Ordering::SeqCst);
        self.transition_from(owner, from, to, callback, word)
    }

    fn transition_from(
        &self,
        owner: Owner,
        from: u64,
        to: u64,
        callback: bool,
        mut word: u64,
    ) -> bool {
        let atomic = &self.words[owner.slot];
        // The callback never spins. Other transitions execute off the audio
        // thread and must not lose an abort to a racing publication.
        let mut attempts = 0;
        loop {
            if word >> EPOCH_SHIFT != owner.epoch || word & STATE_MASK != from {
                return false;
            }
            let next = (word & !STATE_REASON_MASK) | to;
            match atomic.compare_exchange(word, next, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => return true,
                Err(observed) => {
                    word = observed;
                    attempts += 1;
                    if callback && attempts == 2 {
                        return false;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_and_drain_retry_after_racing_publication() {
        let table = OwnerTable::new();
        let owner = Owner { slot: 0, epoch: 1 };
        table.assign(owner);
        let open = table.words[owner.slot].load(Ordering::SeqCst);
        assert!(table.publish_checkpoint(owner, 12));
        assert!(table.transition_from(owner, OPEN, SEALED, false, open));
        let sealed = table.words[owner.slot].load(Ordering::SeqCst);
        assert!(table.publish_checkpoint(owner, 13));
        assert!(table.transition_from(owner, SEALED, DRAINED, true, sealed));
        assert_eq!(table.terminal_checkpoint(owner), Some(13));
    }

    #[test]
    fn idle_route_stall_is_sticky() {
        let table = OwnerTable::new();
        table.monitor_callbacks(std::time::Duration::from_secs(10), false);
        let last = table.last_callback_ns.load(Ordering::Acquire);
        assert!(!table.check_route_at(last + 10_000_000_001));
        assert!(!table.route_healthy());
    }

    #[test]
    fn overflow_invalidates_previous_and_future_checkpoints() {
        let table = OwnerTable::new();
        let owner = Owner { slot: 0, epoch: 1 };
        table.assign(owner);
        assert!(table.publish_checkpoint(owner, 12));
        assert!(!table.publish_checkpoint(owner, 1 << 24));
        assert!(!table.publish_checkpoint(owner, 13));
        assert!(table.abort(owner, AbortReason::Interrupted));
        assert_eq!(table.terminal_checkpoint(owner), None);
    }

    #[test]
    fn checkpoint_is_exposed_only_after_terminal() {
        let table = OwnerTable::new();
        let owner = Owner { slot: 0, epoch: 1 };
        table.assign(owner);
        assert!(table.publish_checkpoint(owner, 12));
        assert_eq!(table.terminal_checkpoint(owner), None);
        assert!(table.seal(owner));
        assert!(table.drain(owner));
        assert_eq!(table.terminal_checkpoint(owner), Some(12));
        assert!(!table.publish_checkpoint(owner, 13));
        assert_eq!(table.terminal_checkpoint(owner), Some(12));
    }

    #[test]
    fn checkpoint_freezes_at_terminal_and_old_epoch_cannot_publish() {
        let table = OwnerTable::new();
        let old = Owner { slot: 0, epoch: 1 };
        let next = Owner { slot: 0, epoch: 2 };
        table.assign(old);
        assert!(table.publish_checkpoint(old, 12));
        assert!(table.abort(old, AbortReason::Interrupted));
        assert!(!table.publish_checkpoint(old, 13));
        assert_eq!((table.words[0].load(Ordering::SeqCst) >> 8) & 0xffffff, 12);
        table.assign(next);
        assert!(!table.publish_checkpoint(old, 14));
        assert_eq!((table.words[0].load(Ordering::SeqCst) >> 8) & 0xffffff, 0);
    }

    #[test]
    fn seal_and_drain_preserve_published_ticks() {
        let table = OwnerTable::new();
        let owner = Owner { slot: 0, epoch: 1 };
        table.assign(owner);
        // Simulate callback publication in the reserved checkpoint field.
        table.words[owner.slot].fetch_or(12 << 8, Ordering::SeqCst);
        assert!(table.seal(owner));
        assert!(table.drain(owner));
        assert_eq!(
            (table.words[owner.slot].load(Ordering::SeqCst) >> 8) & 0xffffff,
            12
        );
    }

    #[test]
    fn terminal_winner_is_immutable_in_both_orders() {
        let table = OwnerTable::new();
        let a = Owner { slot: 0, epoch: 1 };
        table.assign(a);
        assert!(table.seal(a));
        assert!(table.drain(a));
        assert!(!table.abort(a, AbortReason::Interrupted));
        assert_eq!(table.state(a), Some(OwnerState::Drained));

        let b = Owner { slot: 1, epoch: 2 };
        table.assign(b);
        assert!(table.seal(b));
        assert!(table.abort(b, AbortReason::Incomplete));
        assert!(!table.drain(b));
        assert_eq!(
            table.state(b),
            Some(OwnerState::Aborted(AbortReason::Incomplete))
        );

        let c = Owner { slot: 2, epoch: 3 };
        table.assign(c);
        assert!(table.abort(c, AbortReason::Interrupted));
        assert!(!table.seal(c));
        assert!(!table.drain(c));
        assert_eq!(
            table.state(c),
            Some(OwnerState::Aborted(AbortReason::Interrupted))
        );
    }

    #[test]
    fn reused_slot_rejects_old_samples_and_end() {
        let table = OwnerTable::new();
        let old = Owner { slot: 0, epoch: 1 };
        let new = Owner { slot: 0, epoch: 2 };
        table.assign(old);
        assert!(table.abort(old, AbortReason::Interrupted));
        table.assign(new);
        assert!(!table.selects_sample(old));
        assert!(!table.drain(old));
        assert!(!table.abort(old, AbortReason::Shutdown));
        assert!(table.selects_sample(new));
        assert_eq!(table.state(new), Some(OwnerState::Open));
    }
}
