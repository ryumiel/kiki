//! Bounded, allocation-free packetization for the optional direct input lane.
//!
//! The callback is the sole owner of `Packetizer`; the consumer owns the
//! other end of the ring. Epoch zero means that no press owns samples.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

pub(super) const PACKET_SAMPLES: usize = 480;

// Samples stay inline so the realtime callback does not allocate.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Packet {
    Format {
        #[cfg_attr(
            not(any(windows, target_os = "macos")),
            expect(dead_code, reason = "validated by the direct input consumer")
        )]
        producer: u64,
        #[cfg_attr(
            not(any(windows, target_os = "macos", test)),
            expect(
                dead_code,
                reason = "read by the direct input consumer and packet tests"
            )
        )]
        rate: u32,
        #[cfg_attr(
            not(any(windows, target_os = "macos", test)),
            expect(
                dead_code,
                reason = "read by the direct input consumer and packet tests"
            )
        )]
        channels: u16,
    },
    Boundary(u64),
    Samples {
        epoch: u64,
        #[cfg_attr(
            not(any(windows, target_os = "macos", test)),
            expect(
                dead_code,
                reason = "read by the direct input consumer and packet tests"
            )
        )]
        sequence: u64,
        #[cfg_attr(
            not(any(windows, target_os = "macos", test)),
            expect(
                dead_code,
                reason = "read by the direct input consumer and packet tests"
            )
        )]
        count: usize,
        #[cfg_attr(
            not(any(windows, target_os = "macos", test)),
            expect(
                dead_code,
                reason = "read by the direct input consumer and packet tests"
            )
        )]
        samples: [f32; PACKET_SAMPLES],
    },
    Finished {
        epoch: u64,
        #[cfg_attr(
            not(any(windows, target_os = "macos", test)),
            expect(
                dead_code,
                reason = "read by the direct input consumer and packet tests"
            )
        )]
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
    pub(crate) latest: AtomicU64,
    faults: [AtomicU64; 64],
    unpublished_faults: AtomicBool,
    retired_through: AtomicU64,
    write_gate: parking_lot::Mutex<WriteGate>,
}

struct WriteGate {
    retired: [u64; 64],
    next_producer: u64,
    active_producer: Option<u64>,
}

pub(super) struct Producer {
    epochs: Arc<Epochs>,
    pub(super) id: u64,
}

#[cfg(windows)]
impl Producer {
    pub(super) fn is_current(&self) -> bool {
        self.epochs.current_producer() == Some(self.id)
    }
}

impl Drop for Producer {
    fn drop(&mut self) {
        self.epochs.retire_producer(self.id);
    }
}

impl Default for Epochs {
    fn default() -> Self {
        Self {
            desired: AtomicU64::new(0),
            latest: AtomicU64::new(0),
            faults: std::array::from_fn(|_| AtomicU64::new(0)),
            unpublished_faults: AtomicBool::new(false),
            retired_through: AtomicU64::new(0),
            write_gate: parking_lot::Mutex::new(WriteGate {
                retired: [0; 64],
                next_producer: 0,
                active_producer: None,
            }),
        }
    }
}

impl Epochs {
    /// A realtime discontinuity is an indication. The drain publishes it to
    /// the write gate without making the audio callback wait for a socket.
    pub(crate) fn fault(&self, epoch: u64) {
        if epoch != 0 {
            self.faults[epoch as usize % 64].fetch_max(epoch, Ordering::Release);
            self.unpublished_faults.store(true, Ordering::Release);
        }
    }

    pub(crate) fn faulted(&self, epoch: u64) -> bool {
        epoch != 0
            && (self.retired_through.load(Ordering::Acquire) >= epoch
                || self.faults[epoch as usize % 64].load(Ordering::Acquire) >= epoch)
    }

    /// The drain publishes realtime indications at the same gate as socket writes.
    pub(super) fn publish_callback_faults(&self) {
        if self.unpublished_faults.swap(false, Ordering::AcqRel) {
            let mut gate = self.write_gate.lock();
            for (retired, fault) in gate.retired.iter_mut().zip(&self.faults) {
                *retired = (*retired).max(fault.load(Ordering::Acquire));
            }
        }
    }

    pub(crate) fn publish_retirement(&self, epoch: u64) {
        if epoch != 0 {
            let mut gate = self.write_gate.lock();
            let slot = &mut gate.retired[epoch as usize % 64];
            *slot = (*slot).max(epoch);
            self.faults[epoch as usize % 64].fetch_max(epoch, Ordering::Release);
        }
    }

    pub(super) fn open_producer(self: &Arc<Self>) -> Producer {
        let mut gate = self.write_gate.lock();
        gate.next_producer += 1;
        let id = gate.next_producer;
        gate.active_producer = Some(id);
        Producer {
            epochs: self.clone(),
            id,
        }
    }

    pub(super) fn retire_producer(&self, id: u64) {
        let mut gate = self.write_gate.lock();
        if gate.active_producer == Some(id) {
            self.retired_through
                .fetch_max(self.latest.load(Ordering::Acquire), Ordering::Release);
            gate.active_producer = None;
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn current_producer(&self) -> Option<u64> {
        self.write_gate.lock().active_producer
    }

    /// Order a single nonblocking write against replacement or retirement of
    /// this exact input producer.
    #[cfg(any(windows, target_os = "macos", test))]
    pub(crate) fn with_producer_permit<T>(
        &self,
        producer: u64,
        write: impl FnOnce() -> T,
    ) -> Option<T> {
        let gate = self.write_gate.lock();
        (gate.active_producer == Some(producer)).then(write)
    }

    /// Serialize a synchronous publication with physical retirement. The
    /// closure must not wait for asynchronous work; socket callers perform at
    /// most one nonblocking write.
    #[cfg(any(windows, target_os = "macos", test))]
    pub(crate) fn with_write_permit<T>(&self, epochs: &[u64], write: impl FnOnce(bool) -> T) -> T {
        let gate = self.write_gate.lock();
        let retired_through = self.retired_through.load(Ordering::Acquire);
        let invalid = epochs.iter().any(|epoch| {
            *epoch == 0
                || retired_through >= *epoch
                || gate.retired[*epoch as usize % 64] >= *epoch
                || self.faulted(*epoch)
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
    fn voice_producer_permit_orders_replacement_across_one_step() {
        use std::sync::Barrier;

        let epochs = Arc::new(Epochs::default());
        let initial = epochs.open_producer();
        let entry = Barrier::new(2);
        let attempted = Barrier::new(2);
        let replacement = std::thread::scope(|scope| {
            let replace = scope.spawn(|| {
                entry.wait();
                let guarded = epochs.write_gate.try_lock().is_none();
                attempted.wait();
                (guarded, epochs.open_producer())
            });
            let step = epochs.with_producer_permit(initial.id, || {
                entry.wait();
                attempted.wait();
                1
            });
            assert_eq!(step, Some(1));
            let (guarded, replacement) = replace.join().unwrap();
            assert!(guarded);
            replacement
        });
        assert_eq!(epochs.with_producer_permit(initial.id, || 2), None);
        assert_eq!(epochs.with_producer_permit(replacement.id, || 3), Some(3));
        drop(replacement);
        assert_eq!(epochs.with_producer_permit(initial.id, || 4), None);
    }

    #[test]
    fn callback_discontinuity_blocks_write_before_drain_publication() {
        let epochs = Arc::new(Epochs::default());
        let _producer = epochs.open_producer();
        epochs.latest.store(4, Ordering::Release);
        epochs.desired.store(4, Ordering::Release);
        assert!(!epochs.with_write_permit(&[4], |invalid| invalid));
        Packetizer::default().callback(&epochs, &[0.25; 480], |_| false);
        assert_eq!(epochs.write_gate.lock().retired[4], 0);
        assert!(epochs.with_write_permit(&[4], |invalid| invalid));
        epochs.publish_callback_faults();
        assert_eq!(epochs.write_gate.lock().retired[4], 4);
    }

    #[test]
    fn producer_retirement_is_ordered_with_the_write_permit() {
        use std::sync::mpsc;

        let epochs = Arc::new(Epochs::default());
        epochs.latest.store(5, Ordering::Release);
        let producer = epochs.open_producer();
        let (won_permit, writer_ready) = mpsc::channel();
        let (allow_write, writer_continue) = mpsc::channel();
        let (retired, retirement_done) = mpsc::channel();
        let (contended, retirer_ready) = mpsc::channel();
        std::thread::scope(|scope| {
            let writer_epochs = &epochs;
            scope.spawn(move || {
                writer_epochs.with_write_permit(&[5], |invalid| {
                    assert!(!invalid);
                    won_permit.send(()).unwrap();
                    writer_continue.recv().unwrap();
                })
            });
            writer_ready.recv().unwrap();
            let retiring_epochs = &epochs;
            scope.spawn(move || {
                assert!(retiring_epochs.write_gate.try_lock().is_none());
                contended.send(()).unwrap();
                drop(producer);
                retired.send(()).unwrap();
            });
            retirer_ready.recv().unwrap();
            assert!(retirement_done.try_recv().is_err());
            allow_write.send(()).unwrap();
            retirement_done.recv().unwrap();
        });
        assert!(epochs.with_write_permit(&[5], |invalid| invalid));
        let replacement = epochs.open_producer();
        epochs.latest.store(6, Ordering::Release);
        assert!(!epochs.with_write_permit(&[6], |invalid| invalid));
        drop(replacement);
        assert!(epochs.with_write_permit(&[6], |invalid| invalid));
    }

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
