//! Voice Activity Detection (VAD) pre-filter for the recognition pipeline.
//!
//! Provides RMS-energy-based silence detection to skip silent audio chunks
//! before they reach the recognition backend. This reduces unnecessary
//! processing and prevents spurious recognitions on mic self-noise.

/// RMS energy threshold below which a chunk is considered silence.
/// ~-47 dBFS for 16-bit audio. Tuned to ignore mic self-noise while
/// passing normal speech (2000-10000 RMS). May need recalibration
/// after R2 resampler upgrade.
pub(super) const SILENCE_RMS_THRESHOLD: f64 = 150.0;

/// Compute the RMS energy of a 16-bit PCM audio chunk.
pub(super) fn rms_energy(samples: &[i16]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    (sum_sq / samples.len() as f64).sqrt()
}

/// Returns `true` if the chunk's RMS energy is below the silence threshold.
pub(super) fn is_silence(samples: &[i16]) -> bool {
    rms_energy(samples) < SILENCE_RMS_THRESHOLD
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rms_energy_silence_returns_zero() {
        let silence = vec![0i16; 640];
        assert_eq!(rms_energy(&silence), 0.0);
    }

    #[test]
    fn rms_energy_empty_returns_zero() {
        assert_eq!(rms_energy(&[]), 0.0);
    }

    #[test]
    fn rms_energy_constant_signal_returns_amplitude() {
        // All samples = 1000: RMS should be exactly 1000.0
        let samples = vec![1000i16; 640];
        let rms = rms_energy(&samples);
        assert!((rms - 1000.0).abs() < 0.001, "expected ~1000.0, got {rms}");
    }

    #[test]
    fn rms_energy_known_waveform() {
        // [3, 4] -> sqrt((9 + 16) / 2) = sqrt(12.5) ≈ 3.535
        let samples = vec![3i16, 4i16];
        let rms = rms_energy(&samples);
        let expected = (12.5f64).sqrt();
        assert!((rms - expected).abs() < 0.001, "expected {expected}, got {rms}");
    }

    #[test]
    fn rms_energy_above_threshold_for_speech_level_signal() {
        // A 1000 RMS signal is well above the SILENCE_RMS_THRESHOLD of 150.
        let samples = vec![1000i16; 640];
        assert!(rms_energy(&samples) >= SILENCE_RMS_THRESHOLD);
    }

    #[test]
    fn rms_energy_below_threshold_for_silence() {
        // All-zero samples produce 0.0 RMS, well below threshold.
        let silence = vec![0i16; 640];
        assert!(rms_energy(&silence) < SILENCE_RMS_THRESHOLD);
    }
}
