//! Bounded, allocation-free packetization for the optional direct input lane.
//!
//! The callback is the sole owner of `Packetizer`; the consumer owns the
//! other end of the ring. Epoch zero means that no press owns samples.

use std::sync::atomic::{AtomicU64, Ordering};

pub(super) const PACKET_SAMPLES: usize = 480;

// Samples stay inline so the realtime callback does not allocate.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Packet {
    Format {
        rate: u32,
        channels: u16,
    },
    Boundary(u64),
    Samples {
        epoch: u64,
        sequence: u64,
        count: usize,
        samples: [f32; PACKET_SAMPLES],
    },
    Finished {
        epoch: u64,
        packets: u64,
    },
}

impl Packet {
    pub(crate) fn epoch(&self) -> Option<u64> {
        match self {
            Self::Format { .. } => None,
            Self::Boundary(epoch) | Self::Samples { epoch, .. } | Self::Finished { epoch, .. } => {
                Some(*epoch)
            }
        }
    }
}

/// Fault indications are consumed outside the callback. Slots retain the
/// largest faulted identity so a delayed consumer cannot accept a reused slot.
pub(crate) struct Epochs {
    pub(crate) desired: AtomicU64,
    faults: [AtomicU64; 64],
    retired: parking_lot::Mutex<[u64; 64]>,
}

impl Default for Epochs {
    fn default() -> Self {
        Self {
            desired: AtomicU64::new(0),
            faults: std::array::from_fn(|_| AtomicU64::new(0)),
            retired: parking_lot::Mutex::new([0; 64]),
        }
    }
}

impl Epochs {
    pub(crate) fn fault(&self, epoch: u64) {
        if epoch != 0 {
            self.faults[epoch as usize % 64].fetch_max(epoch, Ordering::Release);
        }
    }

    pub(crate) fn faulted(&self, epoch: u64) -> bool {
        epoch != 0 && self.faults[epoch as usize % 64].load(Ordering::Acquire) >= epoch
    }

    /// Called by the drain/owner, never by the realtime callback.
    pub(crate) fn publish_retirement(&self, epoch: u64) {
        if epoch != 0 {
            let mut retired = self.retired.lock();
            let slot = &mut retired[epoch as usize % 64];
            *slot = (*slot).max(epoch);
        }
    }

    /// The closure must perform at most one nonblocking write and never wait.
    pub(crate) fn with_write_permit<T>(&self, epochs: &[u64], write: impl FnOnce(bool) -> T) -> T {
        let retired = self.retired.lock();
        let invalid = epochs.iter().any(|epoch| {
            *epoch == 0 || retired[*epoch as usize % 64] >= *epoch || self.faulted(*epoch)
        });
        write(invalid)
    }
}

#[derive(Default)]
pub(super) struct Packetizer {
    epoch: u64,
    sequence: u64,
}

impl Packetizer {
    /// `emit` must be a nonblocking push into the preallocated SPSC ring.
    pub(super) fn callback(
        &mut self,
        epochs: &Epochs,
        data: &[f32],
        mut emit: impl FnMut(Packet) -> bool,
    ) {
        let before = epochs.desired.load(Ordering::Acquire);
        if before != self.epoch {
            let previous = self.epoch;
            if self.epoch != 0
                && !emit(Packet::Finished {
                    epoch: self.epoch,
                    packets: self.sequence,
                })
            {
                epochs.fault(self.epoch);
            }
            self.epoch = before;
            self.sequence = 0;
            if before != 0 && !emit(Packet::Boundary(before)) {
                epochs.fault(before);
            }
            if epochs.desired.load(Ordering::Acquire) != before {
                epochs.fault(previous);
                epochs.fault(before);
                return;
            }
        }
        if before == 0 || epochs.faulted(before) {
            return;
        }
        for chunk in data.chunks(PACKET_SAMPLES) {
            let mut samples = [0.0; PACKET_SAMPLES];
            samples[..chunk.len()].copy_from_slice(chunk);
            if epochs.desired.load(Ordering::Acquire) != before {
                epochs.fault(before);
                return;
            }
            if !emit(Packet::Samples {
                epoch: before,
                sequence: self.sequence,
                count: chunk.len(),
                samples,
            }) {
                epochs.fault(before);
                return;
            }
            self.sequence += 1;
            if epochs.desired.load(Ordering::Acquire) != before {
                epochs.fault(before);
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boundaries_samples_and_terminal_are_ordered() {
        let epochs = Epochs::default();
        let mut packetizer = Packetizer::default();
        let mut packets = Vec::new();
        epochs.desired.store(1, Ordering::Release);
        packetizer.callback(&epochs, &[], |p| {
            packets.push(p);
            true
        });
        packetizer.callback(&epochs, &[0.5; 481], |p| {
            packets.push(p);
            true
        });
        epochs.desired.store(0, Ordering::Release);
        packetizer.callback(&epochs, &[9.0], |p| {
            packets.push(p);
            true
        });
        assert!(matches!(packets[0], Packet::Boundary(1)));
        assert!(
            matches!(&packets[1], Packet::Samples { epoch: 1, sequence: 0, count: 480, samples } if samples[0] == 0.5)
        );
        assert!(matches!(
            packets[2],
            Packet::Samples {
                epoch: 1,
                sequence: 1,
                count: 1,
                ..
            }
        ));
        assert!(matches!(
            packets[3],
            Packet::Finished {
                epoch: 1,
                packets: 2
            }
        ));
        assert!(!epochs.faulted(1));
    }

    #[test]
    fn overflow_or_mid_callback_epoch_change_faults_original_epoch() {
        let epochs = Epochs::default();
        let mut packetizer = Packetizer::default();
        epochs.desired.store(1, Ordering::Release);
        packetizer.callback(&epochs, &[], |_| true);
        packetizer.callback(&epochs, &[1.0], |_| false);
        assert!(epochs.faulted(1));
        epochs.desired.store(2, Ordering::Release);
        packetizer.callback(&epochs, &[], |_| true);
        packetizer.callback(&epochs, &[1.0], |_| {
            epochs.desired.store(3, Ordering::Release);
            true
        });
        assert!(epochs.faulted(2));
        assert!(!epochs.faulted(3));
    }
}
