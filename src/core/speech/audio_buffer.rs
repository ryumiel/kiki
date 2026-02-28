//! Dual-buffer audio ingress: 24 kHz ring buffer + 16 kHz chunk accumulator.
//!
//! Accepts raw 24 kHz mono PCM16 audio from the desktop capture pipeline,
//! stores it in a capped ring buffer (for Agent Service fallback forwarding),
//! and simultaneously resamples each chunk to 16 kHz for local Vosk recognition.

use std::collections::VecDeque;

use super::resampler::{resample_24k_to_16k_stateful, ResamplerState};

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
    /// Stateful polyphase resampler state preserved across chunk boundaries.
    /// Eliminates the boundary transient that zero-padding would introduce.
    resampler_state: ResamplerState,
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
            resampler_state: ResamplerState::new(),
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

        let resampled = resample_24k_to_16k_stateful(&mut self.resampler_state, samples);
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

    /// Discards all buffered audio (both 24 kHz and 16 kHz) and resets the
    /// resampler state to prevent cross-session contamination.
    pub fn clear(&mut self) {
        self.buffer_24k.clear();
        self.chunks_16k.clear();
        self.resampler_state.reset();
    }

    /// Push 24 kHz samples to the ring buffer ONLY (no resampling to 16 kHz).
    /// Used in dual-path mode where 16 kHz audio arrives separately.
    pub fn push_chunk_24k_only(&mut self, samples: &[i16]) {
        if samples.is_empty() {
            return;
        }
        self.buffer_24k.extend(samples.iter().copied());
        let overflow = self.buffer_24k.len().saturating_sub(self.max_samples_24k);
        if overflow > 0 {
            self.buffer_24k.drain(..overflow);
        }
    }

    /// Push pre-resampled 16 kHz samples directly into the chunk list.
    /// Used in dual-path mode where the drain thread provides 16 kHz audio.
    pub fn push_chunk_16k_direct(&mut self, samples: Vec<i16>) {
        if !samples.is_empty() {
            self.chunks_16k.push(samples);
        }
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

    #[test]
    fn test_push_chunk_24k_only_does_not_resample() {
        let mut buf = AudioDualBuffer::new();
        let input = vec![0i16; 2400];
        buf.push_chunk_24k_only(&input);

        // 16 kHz chunks should be empty — no resampling was performed.
        let chunks = buf.take_16k_chunks();
        assert!(
            chunks.is_empty(),
            "push_chunk_24k_only must not produce 16k chunks, got {}",
            chunks.len()
        );

        // 24 kHz ring buffer should contain all samples.
        assert_eq!(
            buf.sample_count_24k(),
            2400,
            "24k buffer should have exactly 2400 samples"
        );
    }

    #[test]
    fn test_push_chunk_16k_direct() {
        let mut buf = AudioDualBuffer::new();
        let input: Vec<i16> = (0..320).map(|i| i as i16).collect();
        buf.push_chunk_16k_direct(input.clone());

        let chunks = buf.take_16k_chunks();
        assert_eq!(chunks.len(), 1, "should have exactly one 16k chunk");
        assert_eq!(chunks[0], input, "16k chunk should match the input vec");
    }

    #[test]
    fn test_dual_path_24k_only_plus_16k_direct() {
        let mut buf = AudioDualBuffer::new();

        // Push 24k-only (no resampling).
        let samples_24k = vec![42i16; 2400];
        buf.push_chunk_24k_only(&samples_24k);

        // Push 16k directly.
        let samples_16k: Vec<i16> = (0..320).map(|i| i as i16).collect();
        buf.push_chunk_16k_direct(samples_16k.clone());

        // Verify 24k ring buffer has the 24k samples.
        assert_eq!(
            buf.sample_count_24k(),
            2400,
            "24k buffer should have 2400 samples from push_chunk_24k_only"
        );

        // Verify 16k chunks contain the direct samples (not resampled from 24k).
        let chunks = buf.take_16k_chunks();
        assert_eq!(chunks.len(), 1, "should have exactly one 16k chunk from direct push");
        assert_eq!(chunks[0], samples_16k, "16k chunk should match the directly pushed vec");
    }

    /// `push_chunk_24k` uses the stateful resampler: two consecutive chunks
    /// produce different boundary samples than two independent stateless calls.
    #[test]
    fn push_chunk_uses_stateful_resampler_at_boundary() {
        use super::super::resampler::resample_24k_to_16k;

        let chunk1 = vec![1000i16; 720];
        let chunk2 = vec![0i16; 720];

        // Reference: stateless (zero-padded) output for chunk2 in isolation.
        let stateless_out2 = resample_24k_to_16k(&chunk2);

        // AudioDualBuffer: stateful — chunk1 primes the history.
        let mut buf = AudioDualBuffer::new();
        buf.push_chunk_24k(&chunk1);
        buf.take_16k_chunks(); // discard chunk1 output
        buf.push_chunk_24k(&chunk2);
        let stateful_chunks = buf.take_16k_chunks();
        assert_eq!(stateful_chunks.len(), 1);
        let stateful_out2 = &stateful_chunks[0];

        assert_eq!(stateless_out2.len(), stateful_out2.len());

        // At least some boundary samples must differ (stateful has 1000-amplitude history).
        let differ = stateless_out2
            .iter()
            .zip(stateful_out2.iter())
            .take(6)
            .any(|(a, b)| a != b);
        assert!(differ, "stateful path must produce different boundary samples than zero-padded");
    }

    /// `clear()` resets the resampler state so the next session starts fresh.
    #[test]
    fn clear_resets_resampler_state() {
        use super::super::resampler::resample_24k_to_16k_stateful;
        use super::super::resampler::ResamplerState;

        let chunk1 = vec![1000i16; 720];
        let chunk2 = vec![0i16; 720];

        // Prime the buffer then clear it.
        let mut buf = AudioDualBuffer::new();
        buf.push_chunk_24k(&chunk1);
        buf.clear();
        buf.push_chunk_24k(&chunk2);
        let after_clear = buf.take_16k_chunks();

        // Fresh-state stateful output for chunk2 (no history).
        let fresh_out = resample_24k_to_16k_stateful(&mut ResamplerState::new(), &chunk2);

        assert_eq!(after_clear.len(), 1);
        assert_eq!(
            after_clear[0], fresh_out,
            "after clear(), output should match fresh-state stateful resampler"
        );
    }
}
