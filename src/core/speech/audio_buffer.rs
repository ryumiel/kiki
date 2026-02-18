//! Dual-buffer audio ingress: 24 kHz ring buffer + 16 kHz chunk accumulator.
//!
//! Accepts raw 24 kHz mono PCM16 audio from the desktop capture pipeline,
//! stores it in a capped ring buffer (for Agent Service fallback forwarding),
//! and simultaneously resamples each chunk to 16 kHz for local Vosk recognition.

use std::collections::VecDeque;

use super::resampler::resample_24k_to_16k;

/// Maximum samples in the 24 kHz ring buffer: ~10 seconds of mono audio.
///
/// 24,000 samples/sec × 10 sec = 240,000 samples (mono i16).
const DEFAULT_MAX_SAMPLES_24K: usize = 240_000;

/// Dual-purpose audio buffer for the speech pipeline.
///
/// - **24 kHz ring buffer**: Retains the most recent ~10 seconds of raw audio
///   so the Agent Service can retrieve it as a fallback when Vosk is uncertain.
/// - **16 kHz chunk list**: Accumulated resampled chunks ready for Vosk consumption.
///
/// All audio is mono PCM16. No compression or encoding is applied.
pub struct AudioDualBuffer {
    /// Ring buffer holding raw 24 kHz samples (oldest dropped when over cap).
    buffer_24k: VecDeque<i16>,
    /// Accumulated 16 kHz chunks for Vosk recognition.
    chunks_16k: Vec<Vec<i16>>,
    /// Maximum number of samples retained in `buffer_24k`.
    max_samples_24k: usize,
}

impl Default for AudioDualBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioDualBuffer {
    /// Creates an empty dual buffer with a 10-second cap at 24 kHz.
    pub fn new() -> Self {
        Self {
            buffer_24k: VecDeque::with_capacity(DEFAULT_MAX_SAMPLES_24K),
            chunks_16k: Vec::new(),
            max_samples_24k: DEFAULT_MAX_SAMPLES_24K,
        }
    }

    /// Push a chunk of 24 kHz mono PCM16 audio.
    ///
    /// 1. Appends all samples to the 24 kHz ring buffer, dropping the oldest
    ///    samples if the buffer exceeds the cap.
    /// 2. Resamples the chunk to 16 kHz via [`resample_24k_to_16k`] and stores
    ///    the result for later Vosk consumption.
    pub fn push_chunk_24k(&mut self, samples: &[i16]) {
        if samples.is_empty() {
            return;
        }

        self.buffer_24k.extend(samples.iter().copied());

        let overflow = self.buffer_24k.len().saturating_sub(self.max_samples_24k);
        if overflow > 0 {
            self.buffer_24k.drain(..overflow);
        }

        let resampled = resample_24k_to_16k(samples);
        if !resampled.is_empty() {
            self.chunks_16k.push(resampled);
        }
    }

    /// Drains and returns all 24 kHz samples, clearing the ring buffer.
    pub fn drain_24k_buffer(&mut self) -> Vec<i16> {
        self.buffer_24k.drain(..).collect()
    }

    /// Takes and returns all accumulated 16 kHz chunks, clearing the list.
    pub fn take_16k_chunks(&mut self) -> Vec<Vec<i16>> {
        std::mem::take(&mut self.chunks_16k)
    }

    /// Discards all buffered audio (both 24 kHz and 16 kHz).
    pub fn clear(&mut self) {
        self.buffer_24k.clear();
        self.chunks_16k.clear();
    }

    /// Returns the current number of samples in the 24 kHz buffer.
    pub fn sample_count_24k(&self) -> usize {
        self.buffer_24k.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_push_chunk_resamples_to_16k() {
        let mut buf = AudioDualBuffer::new();
        let input = vec![0i16; 2400];
        buf.push_chunk_24k(&input);

        let chunks = buf.take_16k_chunks();
        assert_eq!(chunks.len(), 1, "should produce exactly one 16k chunk");
        let len = chunks[0].len();
        assert!(
            (1598..=1602).contains(&len),
            "expected ~1600 samples at 16k, got {}",
            len
        );
    }

    #[test]
    fn test_drain_24k_returns_all_samples() {
        let mut buf = AudioDualBuffer::new();
        let input = vec![0i16; 72_000];
        buf.push_chunk_24k(&input);

        let drained = buf.drain_24k_buffer();
        assert_eq!(
            drained.len(),
            72_000,
            "drain should return all 72,000 samples for 3 seconds"
        );
    }

    #[test]
    fn test_drain_24k_clears_buffer() {
        let mut buf = AudioDualBuffer::new();
        buf.push_chunk_24k(&vec![0i16; 24_000]);

        let first = buf.drain_24k_buffer();
        assert_eq!(first.len(), 24_000);

        let second = buf.drain_24k_buffer();
        assert!(
            second.is_empty(),
            "second drain should return empty after buffer was cleared"
        );
    }

    #[test]
    fn test_ring_buffer_caps_at_max() {
        let mut buf = AudioDualBuffer::new();
        let chunk_size = 24_000;
        for _ in 0..15 {
            buf.push_chunk_24k(&vec![0i16; chunk_size]);
        }

        assert_eq!(
            buf.sample_count_24k(),
            DEFAULT_MAX_SAMPLES_24K,
            "buffer should cap at {} samples (~10 seconds), got {}",
            DEFAULT_MAX_SAMPLES_24K,
            buf.sample_count_24k()
        );
    }

    #[test]
    fn test_ring_buffer_drops_oldest() {
        let mut buf = AudioDualBuffer::new();
        buf.push_chunk_24k(&vec![1i16; DEFAULT_MAX_SAMPLES_24K]);
        buf.push_chunk_24k(&vec![2i16; 24_000]);

        let drained = buf.drain_24k_buffer();
        assert_eq!(drained.len(), DEFAULT_MAX_SAMPLES_24K);
        assert_eq!(drained[0], 1, "oldest retained samples should be value 1");
        assert_eq!(
            drained[DEFAULT_MAX_SAMPLES_24K - 1],
            2,
            "newest samples should be value 2"
        );
        assert_eq!(
            drained[DEFAULT_MAX_SAMPLES_24K - 24_000],
            2,
            "last 24k samples should all be value 2"
        );
    }

    #[test]
    fn test_clear_empties_both_buffers() {
        let mut buf = AudioDualBuffer::new();
        buf.push_chunk_24k(&vec![0i16; 24_000]);

        assert!(buf.sample_count_24k() > 0);
        assert!(!buf.take_16k_chunks().is_empty());

        buf.push_chunk_24k(&vec![0i16; 24_000]);
        buf.clear();

        assert_eq!(buf.sample_count_24k(), 0, "24k buffer should be empty");
        let chunks = buf.take_16k_chunks();
        assert!(chunks.is_empty(), "16k chunks should be empty");
    }

    #[test]
    fn test_empty_push_is_noop() {
        let mut buf = AudioDualBuffer::new();
        buf.push_chunk_24k(&[]);

        assert_eq!(buf.sample_count_24k(), 0);
        assert!(buf.take_16k_chunks().is_empty());
    }

    #[test]
    fn test_multiple_chunks_accumulate() {
        let mut buf = AudioDualBuffer::new();
        buf.push_chunk_24k(&vec![0i16; 2400]);
        buf.push_chunk_24k(&vec![0i16; 2400]);
        buf.push_chunk_24k(&vec![0i16; 2400]);

        assert_eq!(
            buf.sample_count_24k(),
            7200,
            "24k buffer should have 3 × 2400 = 7200 samples"
        );

        let chunks = buf.take_16k_chunks();
        assert_eq!(chunks.len(), 3, "should have 3 separate 16k chunks");
        for (i, chunk) in chunks.iter().enumerate() {
            assert!(
                (1598..=1602).contains(&chunk.len()),
                "chunk {} expected ~1600 samples, got {}",
                i,
                chunk.len()
            );
        }
    }

    #[test]
    fn test_take_16k_clears_chunks() {
        let mut buf = AudioDualBuffer::new();
        buf.push_chunk_24k(&vec![0i16; 2400]);

        let first = buf.take_16k_chunks();
        assert_eq!(first.len(), 1);

        let second = buf.take_16k_chunks();
        assert!(
            second.is_empty(),
            "second take should return empty after chunks were taken"
        );
    }
}
