use std::array;
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicU8, Ordering};

#[repr(C)]
pub struct TripleBuffer<T> {
    slots: [UnsafeCell<T>; 3],
    read_index: AtomicU8,
    ready_index: AtomicU8,
    write_index: AtomicU8,
    _padding: u8,
}

impl<T: Clone> TripleBuffer<T> {
    pub fn new(initial: T) -> Self {
        Self {
            slots: array::from_fn(|_| UnsafeCell::new(initial.clone())),
            read_index: AtomicU8::new(0),
            ready_index: AtomicU8::new(1),
            write_index: AtomicU8::new(2),
            _padding: 0,
        }
    }

    #[allow(clippy::mut_from_ref)] // Intentional: UnsafeCell provides interior mutability
    pub fn producer_begin_write(&self) -> &mut T {
        let write_index = self.write_index.load(Ordering::Acquire);
        debug_assert!(write_index < 3);

        unsafe { &mut *self.slots[write_index as usize].get() }
    }

    pub fn producer_publish(&self) {
        let write_index = self.write_index.load(Ordering::Relaxed);
        let previous_ready = self.ready_index.swap(write_index, Ordering::AcqRel);
        self.write_index.store(previous_ready, Ordering::Release);
    }

    pub fn consumer_acquire(&self) -> &T {
        let read_index = self.read_index.load(Ordering::Relaxed);
        let previous_ready = self.ready_index.swap(read_index, Ordering::AcqRel);
        self.read_index.store(previous_ready, Ordering::Release);

        let next_read = self.read_index.load(Ordering::Acquire);
        debug_assert!(next_read < 3);
        unsafe { &*self.slots[next_read as usize].get() }
    }
}

unsafe impl<T: Send> Send for TripleBuffer<T> {}
unsafe impl<T: Send + Sync> Sync for TripleBuffer<T> {}

#[cfg(test)]
mod tests {
    use super::TripleBuffer;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::sync::Arc;
    use std::thread;
    use std::time::Duration;

    #[derive(Clone, Copy, Debug, Default)]
    struct Frame {
        sequence: u64,
        checksum: u64,
    }

    impl Frame {
        const MASK: u64 = 0xA5A5_A5A5_5A5A_5A5A;

        fn from_sequence(sequence: u64) -> Self {
            Self {
                sequence,
                checksum: sequence ^ Self::MASK,
            }
        }

        fn is_valid(self) -> bool {
            self.checksum == (self.sequence ^ Self::MASK)
        }
    }

    #[test]
    fn triple_buffer_single_threaded_produce_consume_cycle() {
        let buffer = TripleBuffer::new(0_u64);

        *buffer.producer_begin_write() = 7;
        buffer.producer_publish();

        assert_eq!(*buffer.consumer_acquire(), 7);
    }

    #[test]
    fn triple_buffer_producer_can_write_three_times_without_consuming() {
        let buffer = TripleBuffer::new(0_u32);

        for value in [10_u32, 20, 30] {
            *buffer.producer_begin_write() = value;
            buffer.producer_publish();
        }

        assert_eq!(*buffer.consumer_acquire(), 30);
    }

    #[test]
    fn triple_buffer_consumer_gets_most_recent_publish() {
        let buffer = TripleBuffer::new(0_u32);

        *buffer.producer_begin_write() = 1;
        buffer.producer_publish();
        *buffer.producer_begin_write() = 2;
        buffer.producer_publish();

        assert_eq!(*buffer.consumer_acquire(), 2);
    }

    #[test]
    fn triple_buffer_concurrent_stress_has_zero_torn_reads() {
        // Hang guard only. The producer is lock-free and finishes in
        // microseconds; this bounds how long the test waits for it and trips
        // solely if it never completes, so it must stay far above any
        // plausible scheduler starvation on CI.
        const PRODUCER_DEADLINE: Duration = Duration::from_secs(60);
        let iterations = 10_000_u64;
        // Initialize with a valid frame (sequence=0 is valid)
        let buffer = Arc::new(TripleBuffer::new(Frame::from_sequence(0)));
        let producer_done = Arc::new(AtomicBool::new(false));
        let (producer_tx, producer_rx) = mpsc::channel();

        let producer_thread = thread::spawn({
            let buffer = Arc::clone(&buffer);
            let producer_done = Arc::clone(&producer_done);
            move || {
                for sequence in 1..=iterations {
                    *buffer.producer_begin_write() = Frame::from_sequence(sequence);
                    buffer.producer_publish();
                }
                producer_done.store(true, Ordering::Release);
                // The receiver is gone only if the test has already failed.
                let _ = producer_tx.send(());
            }
        });

        let consumer_thread = thread::spawn({
            let buffer = Arc::clone(&buffer);
            let producer_done = Arc::clone(&producer_done);
            move || {
                let mut max_sequence = 0_u64;

                loop {
                    // Sample the flag before acquiring. It is set only after
                    // the final publish, so once it reads true that publish
                    // happens-before this acquire. The producer swaps
                    // `ready_index` no further, so this acquire, or an earlier
                    // one on this thread, has returned the final frame.
                    let producer_finished = producer_done.load(Ordering::Acquire);

                    let frame = *buffer.consumer_acquire();
                    assert!(frame.is_valid(), "torn read detected: {frame:?}");
                    max_sequence = max_sequence.max(frame.sequence);

                    if producer_finished {
                        break max_sequence;
                    }
                }
            }
        });

        let producer_result = producer_rx.recv_timeout(PRODUCER_DEADLINE);
        // Release the consumer before asserting so it cannot spin past the
        // test when the producer fails.
        producer_done.store(true, Ordering::Release);
        match producer_result {
            Ok(()) => {}
            Err(RecvTimeoutError::Timeout) => {
                panic!("producer did not finish within {PRODUCER_DEADLINE:?}")
            }
            Err(RecvTimeoutError::Disconnected) => {
                panic!("producer stopped before publishing every frame")
            }
        }
        producer_thread.join().unwrap();
        let max_sequence = consumer_thread.join().unwrap();

        assert_eq!(
            max_sequence, iterations,
            "consumer never observed the final published frame"
        );
    }

    #[test]
    fn triple_buffer_producer_never_blocks() {
        let iterations = 10_000_u32;
        let buffer = Arc::new(TripleBuffer::new(0_u32));
        let producer = Arc::clone(&buffer);
        let (done_tx, done_rx) = mpsc::channel();

        thread::spawn(move || {
            for sequence in 1..=iterations {
                *producer.producer_begin_write() = sequence;
                producer.producer_publish();
            }

            let _ = done_tx.send(());
        });

        assert!(done_rx.recv_timeout(Duration::from_secs(2)).is_ok());
    }
}
