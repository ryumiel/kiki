//! 24 kHz ring buffer for Agent Service fallback audio.
//!
//! Accepts raw 24 kHz mono PCM16 audio from the desktop capture pipeline and
//! stores it in a capped ring buffer for Agent Service fallback forwarding.
//! 16 kHz audio for Vosk recognition arrives via a separate channel (dual-path
//! mode) and does not flow through this buffer.

use std::collections::VecDeque;

/// Maximum samples in the 24 kHz ring buffer: ~10 seconds of mono audio.
///
/// 24,000 samples/sec × 10 sec = 240,000 samples (mono i16).
const DEFAULT_MAX_SAMPLES_24K: usize = 240_000;

/// Audio buffer for the speech pipeline's 24 kHz agent path.
///
/// - **24 kHz ring buffer**: Retains the most recent ~10 seconds of raw audio
///   so the Agent Service can retrieve it as a fallback when Vosk is uncertain.
///
/// All audio is mono PCM16. No compression or encoding is applied.
pub struct AgentAudioBuffer {
    /// Ring buffer holding raw 24 kHz samples (oldest dropped when over cap).
    buffer_24k: VecDeque<i16>,
    /// Maximum number of samples retained in `buffer_24k`.
    max_samples_24k: usize,
}

impl Default for AgentAudioBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentAudioBuffer {
    /// Creates an empty buffer with a 10-second cap at 24 kHz.
    pub fn new() -> Self {
        Self {
            buffer_24k: VecDeque::with_capacity(DEFAULT_MAX_SAMPLES_24K),
            max_samples_24k: DEFAULT_MAX_SAMPLES_24K,
        }
    }

    /// Drains and returns all 24 kHz samples, clearing the ring buffer.
    pub fn drain_24k_buffer(&mut self) -> Vec<i16> {
        self.buffer_24k.drain(..).collect()
    }

    /// Discards all buffered audio.
    pub fn clear(&mut self) {
        self.buffer_24k.clear();
    }

    /// Push 24 kHz samples to the ring buffer ONLY (no resampling to 16 kHz).
    /// In dual-path mode, 16 kHz audio arrives via a separate channel.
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

    /// Returns the current number of samples in the 24 kHz buffer.
    pub fn sample_count_24k(&self) -> usize {
        self.buffer_24k.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_push_chunk_24k_only_does_not_resample() {
        let mut buf = AgentAudioBuffer::new();
        let input = vec![0i16; 2400];
        buf.push_chunk_24k_only(&input);

        // 24 kHz ring buffer should contain all samples.
        assert_eq!(
            buf.sample_count_24k(),
            2400,
            "24k buffer should have exactly 2400 samples"
        );
    }

    #[test]
    fn test_push_chunk_24k_only_stores_samples() {
        let mut buf = AgentAudioBuffer::new();
        buf.push_chunk_24k_only(&[1i16, 2, 3, 4, 5]);
        assert_eq!(buf.sample_count_24k(), 5);
        let drained = buf.drain_24k_buffer();
        assert_eq!(drained, vec![1i16, 2, 3, 4, 5]);
    }

    #[test]
    fn test_push_chunk_24k_only_ring_buffer_caps_at_max() {
        let mut buf = AgentAudioBuffer::new();
        let chunk_size = 24_000;
        for _ in 0..15 {
            buf.push_chunk_24k_only(&vec![0i16; chunk_size]);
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
    fn test_push_chunk_24k_only_drops_oldest() {
        let mut buf = AgentAudioBuffer::new();
        buf.push_chunk_24k_only(&vec![1i16; DEFAULT_MAX_SAMPLES_24K]);
        buf.push_chunk_24k_only(&vec![2i16; 24_000]);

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
    fn test_push_chunk_24k_only_drain_returns_all() {
        let mut buf = AgentAudioBuffer::new();
        let input = vec![42i16; 72_000];
        buf.push_chunk_24k_only(&input);

        let drained = buf.drain_24k_buffer();
        assert_eq!(
            drained.len(),
            72_000,
            "drain should return all 72,000 samples for 3 seconds"
        );

        let second = buf.drain_24k_buffer();
        assert!(
            second.is_empty(),
            "second drain should return empty after buffer was cleared"
        );
    }

    #[test]
    fn test_push_chunk_24k_only_clear_empties() {
        let mut buf = AgentAudioBuffer::new();
        buf.push_chunk_24k_only(&vec![0i16; 24_000]);
        assert!(buf.sample_count_24k() > 0);

        buf.clear();
        assert_eq!(
            buf.sample_count_24k(),
            0,
            "24k buffer should be empty after clear"
        );
    }

    #[test]
    fn test_push_chunk_24k_only_empty_is_noop() {
        let mut buf = AgentAudioBuffer::new();
        buf.push_chunk_24k_only(&[]);
        assert_eq!(buf.sample_count_24k(), 0);
    }
}
