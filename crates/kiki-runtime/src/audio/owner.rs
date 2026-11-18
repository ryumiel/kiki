//! Fixed-size, callback-safe owner words for tagged playback.
//!
//! Registry allocation and release are serialized by the writer. Entries in
//! the audio queues carry only an index and epoch, so an old entry cannot act
//! on a slot after it has been reassigned.

use std::sync::atomic::{AtomicU64, Ordering};

pub(super) const OWNER_CAPACITY: usize = 1024;
pub(super) const MAX_EPOCH: u64 = (1 << 56) - 1;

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

pub(super) struct OwnerTable {
    words: [AtomicU64; OWNER_CAPACITY],
    progress: AtomicU64,
    queued: AtomicU64,
}

impl OwnerTable {
    pub fn new() -> Self {
        Self {
            words: std::array::from_fn(|_| AtomicU64::new(0)),
            progress: AtomicU64::new(0),
            queued: AtomicU64::new(0),
        }
    }

    /// Only the serialized registry may assign a released slot and fresh epoch.
    pub fn assign(&self, owner: Owner) {
        assert!(owner.slot < OWNER_CAPACITY && (1..=MAX_EPOCH).contains(&owner.epoch));
        self.words[owner.slot].store((owner.epoch << 8) | OPEN, Ordering::SeqCst);
    }

    pub fn state(&self, owner: Owner) -> Option<OwnerState> {
        let word = self.words[owner.slot].load(Ordering::SeqCst);
        if word >> 8 != owner.epoch {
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

    /// This final load is the sample-selection linearization point.
    pub fn selects_sample(&self, owner: Owner) -> bool {
        matches!(
            self.state(owner),
            Some(OwnerState::Open | OwnerState::Sealed)
        )
    }

    pub fn seal(&self, owner: Owner) -> bool {
        self.transition(owner, OPEN, SEALED)
    }

    /// Callback End and non-real-time Abort compete on the same word.
    pub fn drain(&self, owner: Owner) -> bool {
        self.transition(owner, SEALED, DRAINED)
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
        self.transition(owner, OPEN, target) || self.transition(owner, SEALED, target)
    }

    fn transition(&self, owner: Owner, from: u64, to: u64) -> bool {
        self.words[owner.slot]
            .compare_exchange(
                (owner.epoch << 8) | from,
                (owner.epoch << 8) | to,
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
