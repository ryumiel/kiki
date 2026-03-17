//! Voice Activity Detection (VAD) pre-filter for the recognition pipeline.
//!
//! Provides RMS-energy-based silence detection to skip silent audio chunks
//! before they reach the recognition backend. This reduces unnecessary
//! processing and prevents spurious recognitions on mic self-noise.
//!
//! # Adaptive VAD
//!
//! [`VadState`] implements an EMA-based adaptive noise floor tracker with a
//! hangover timer. The noise floor EMA tracks the long-term background RMS;
//! the silence threshold is set at `ema_factor × noise_floor`. Speech is
//! detected when the chunk RMS exceeds the threshold. The hangover timer
//! keeps voice active for `hangover_chunks` additional chunks after the
//! last voiced chunk, preventing clipping of trailing consonants.

/// RMS energy threshold below which a chunk is considered silence.
/// ~-47 dBFS for 16-bit audio. Tuned to ignore mic self-noise while
/// passing normal speech (2000-10000 RMS). May need recalibration
/// after R2 resampler upgrade.
#[allow(dead_code)]
pub(super) const SILENCE_RMS_THRESHOLD: f64 = 150.0;

/// Initial noise floor estimate (RMS units). Chosen to be just above
/// DC offset / quantisation noise for a 16-bit mic at rest.
const INITIAL_NOISE_FLOOR: f64 = 50.0;

/// Configuration parameters for the adaptive VAD state.
///
/// Use `VadConfig::default()` for production defaults. All fields are public
/// to allow override in tests and future per-aircraft profile injection.
#[derive(Debug, Clone)]
pub struct VadConfig {
    /// Threshold multiplier: voiced when RMS > ema_factor × noise_floor.
    pub ema_factor: f64,
    /// Number of consecutive silent chunks to treat as voiced after last voiced chunk.
    pub hangover_chunks: u32,
    /// EMA adaptation rate. Lower = more stable threshold.
    pub alpha: f64,
    /// Absolute minimum silence threshold (RMS units).
    pub min_threshold: f64,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self {
            ema_factor: 4.0,
            hangover_chunks: 3,
            alpha: 0.05,
            min_threshold: 100.0,
        }
    }
}

/// Compute the RMS energy of a 16-bit PCM audio chunk.
pub(super) fn rms_energy(samples: &[i16]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    (sum_sq / samples.len() as f64).sqrt()
}

/// Returns `true` if the chunk's RMS energy is below the silence threshold.
#[allow(dead_code)]
pub(super) fn is_silence(samples: &[i16]) -> bool {
    rms_energy(samples) < SILENCE_RMS_THRESHOLD
}

/// Result of a single [`VadState::process`] call.
#[derive(Debug, Clone, Copy)]
pub struct VadDecision {
    /// `true` when the chunk should be treated as silence (skip push_audio).
    pub is_silence: bool,
    /// Measured RMS of the chunk.
    pub rms: f64,
}

/// Adaptive VAD state: EMA noise-floor tracker + hangover timer.
///
/// Construct with [`VadState::new`], then call [`VadState::process`] once per
/// 16 kHz chunk. One instance is created per recognition session via
/// [`ActiveSession::new`] and is intentionally not shared across sessions.
///
/// # Parameters
/// - `ema_factor`: Threshold multiplier applied to the noise-floor EMA.
///   A value of 4.0 means speech is detected when RMS > 4× the noise floor.
/// - `hangover_chunks`: Number of consecutive silent chunks to treat as voiced
///   after the last voiced chunk (prevents trailing-consonant clipping).
#[derive(Debug)]
pub struct VadState {
    /// EMA estimate of the background noise floor (RMS units).
    noise_floor: f64,
    /// Threshold multiplier: voiced when rms > ema_factor × noise_floor.
    ema_factor: f64,
    /// Hangover budget in chunks remaining.
    hangover_remaining: u32,
    /// Maximum hangover budget (chunks).
    hangover_chunks: u32,
    /// EMA adaptation rate (α). Controls how quickly the noise floor tracks
    /// background changes. Lower values = slower adaptation = more stable
    /// threshold. Default 0.05.
    alpha: f64,
    /// Absolute minimum silence threshold (RMS units). Prevents the threshold
    /// from collapsing toward zero in sustained silence (e.g. muted mic).
    /// Default 100.0.
    min_threshold: f64,
}

impl VadState {
    /// Create a new `VadState`.
    ///
    /// - `ema_factor`: typically 4.0 (speech must be 4× louder than noise floor)
    /// - `hangover_chunks`: typically 3 (hold voiced for ~60 ms at 16 kHz / 480-sample chunks)
    ///
    /// Use [`VadState::with_alpha`] to override the default EMA rate (0.05).
    pub fn new(ema_factor: f64, hangover_chunks: u32) -> Self {
        debug_assert!(ema_factor > 0.0, "ema_factor must be positive");
        Self {
            noise_floor: INITIAL_NOISE_FLOOR,
            ema_factor,
            hangover_remaining: 0,
            hangover_chunks,
            alpha: 0.05,
            min_threshold: 100.0,
        }
    }

    /// Create a `VadState` from a [`VadConfig`], validating all parameters.
    pub fn from_config(config: VadConfig) -> Self {
        debug_assert!(config.ema_factor > 0.0, "ema_factor must be positive");
        debug_assert!(
            config.alpha > 0.0 && config.alpha <= 1.0,
            "alpha must be in (0.0, 1.0]"
        );
        Self {
            noise_floor: INITIAL_NOISE_FLOOR,
            ema_factor: config.ema_factor,
            hangover_remaining: 0,
            hangover_chunks: config.hangover_chunks,
            alpha: config.alpha.clamp(f64::MIN_POSITIVE, 1.0),
            min_threshold: config.min_threshold,
        }
    }

    /// Override the EMA adaptation rate. Returns `self` for builder chaining.
    ///
    /// `alpha` must be in `(0.0, 1.0]`. Higher values make the noise floor
    /// adapt faster; lower values make it more stable against transients.
    pub fn with_alpha(mut self, alpha: f64) -> Self {
        debug_assert!(alpha > 0.0 && alpha <= 1.0, "alpha must be in (0.0, 1.0]");
        self.alpha = alpha.clamp(f64::MIN_POSITIVE, 1.0);
        self
    }

    /// Process one 16 kHz chunk and return a [`VadDecision`].
    ///
    /// Updates the internal noise-floor EMA on silent chunks and manages the
    /// hangover timer. The EMA uses `self.alpha` (default 0.05) so transient
    /// noise bursts don't rapidly raise the threshold. The computed threshold
    /// is floored at `self.min_threshold` to prevent collapse during silence.
    pub fn process(&mut self, samples: &[i16]) -> VadDecision {
        let rms = rms_energy(samples);
        let threshold = (self.ema_factor * self.noise_floor).max(self.min_threshold);

        if rms >= threshold {
            // Voiced chunk — reset hangover.
            self.hangover_remaining = self.hangover_chunks;
            VadDecision {
                is_silence: false,
                rms,
            }
        } else if self.hangover_remaining > 0 {
            // Within hangover window — still treat as voiced.
            self.hangover_remaining -= 1;
            VadDecision {
                is_silence: false,
                rms,
            }
        } else {
            // Silence — update noise floor EMA.
            self.noise_floor = self.alpha * rms + (1.0 - self.alpha) * self.noise_floor;
            VadDecision {
                is_silence: true,
                rms,
            }
        }
    }

    /// Returns the current adaptive silence threshold (RMS units), floored at
    /// `min_threshold`.
    pub fn current_threshold(&self) -> f64 {
        (self.ema_factor * self.noise_floor).max(self.min_threshold)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Create a constant-amplitude PCM buffer with the given RMS (== amplitude
    /// for DC signals) and length in samples.
    fn make_samples(rms: f64, len: usize) -> Vec<i16> {
        vec![rms as i16; len]
    }

    // ---- VadState unit tests ----

    #[test]
    fn vad_state_ema_converges_to_background_noise() {
        let mut vad = VadState::new(4.0, 3);
        let chunk = make_samples(40.0, 480);
        for _ in 0..50 {
            let decision = vad.process(&chunk);
            assert!(
                decision.is_silence,
                "low-RMS chunk must be classified silence"
            );
        }
        // After 50 chunks at RMS=40, noise_floor should have moved toward 40.
        // With alpha=0.05: floor converges from 50 → ~41 after 50 steps.
        assert!(
            vad.noise_floor < 50.0,
            "noise_floor should have decreased toward 40, got {}",
            vad.noise_floor
        );
    }

    #[test]
    fn vad_state_hangover_prevents_premature_silence() {
        let hangover = 3u32;
        let mut vad = VadState::new(4.0, hangover);
        // Prime with a few silence chunks so noise_floor is well below speech level.
        let silence = make_samples(40.0, 480);
        for _ in 0..10 {
            vad.process(&silence);
        }
        // One loud voiced chunk — should set hangover_remaining = hangover_chunks.
        let speech = make_samples(5000.0, 480);
        let voiced = vad.process(&speech);
        assert!(!voiced.is_silence, "speech chunk must be voiced");

        // The next `hangover_chunks` silent chunks must still be classified voiced.
        for i in 0..hangover {
            let d = vad.process(&silence);
            assert!(
                !d.is_silence,
                "hangover chunk {i} should still be voiced (hangover active)"
            );
        }
        // After the hangover budget is exhausted, silence resumes.
        let d = vad.process(&silence);
        assert!(d.is_silence, "after hangover expires chunk must be silence");
    }

    #[test]
    fn vad_state_speech_does_not_inflate_background() {
        let mut vad = VadState::new(4.0, 0);
        // Establish a stable noise floor with silence.
        let silence = make_samples(40.0, 480);
        for _ in 0..30 {
            vad.process(&silence);
        }
        let floor_before = vad.noise_floor;
        // Feed speech chunks; noise floor must not change (EMA only updates on silence).
        let speech = make_samples(5000.0, 480);
        for _ in 0..10 {
            vad.process(&speech);
        }
        assert_eq!(
            vad.noise_floor, floor_before,
            "noise_floor must not change during speech chunks"
        );
    }

    #[test]
    fn vad_state_min_threshold_prevents_near_zero() {
        let mut vad = VadState::new(4.0, 0);
        let zeros = make_samples(0.0, 480);
        // Drive the noise floor toward zero with all-silent input.
        for _ in 0..1000 {
            vad.process(&zeros);
        }
        assert!(
            vad.current_threshold() >= 100.0,
            "threshold must not drop below min_threshold (100.0), got {}",
            vad.current_threshold()
        );
    }

    #[test]
    fn vad_state_custom_alpha_changes_convergence() {
        // Higher alpha converges faster toward the signal level.
        let mut slow = VadState::new(4.0, 0); // default alpha=0.05
        let mut fast = VadState::new(4.0, 0).with_alpha(0.5);

        let chunk = make_samples(40.0, 480);
        for _ in 0..20 {
            slow.process(&chunk);
            fast.process(&chunk);
        }
        // fast should be closer to 40.0 than slow (lower noise_floor since both
        // start at INITIAL_NOISE_FLOOR=50 and converge down toward 40).
        assert!(
            fast.noise_floor < slow.noise_floor,
            "higher alpha should converge faster: fast={} slow={}",
            fast.noise_floor,
            slow.noise_floor
        );
    }

    // ---- rms_energy tests ----

    #[test]
    fn vad_config_default_matches_hardcoded_values() {
        let config = VadConfig::default();
        assert_eq!(config.ema_factor, 4.0);
        assert_eq!(config.hangover_chunks, 3);
        assert_eq!(config.alpha, 0.05);
        assert_eq!(config.min_threshold, 100.0);
    }

    #[test]
    fn vad_state_from_config_uses_custom_min_threshold() {
        let config = VadConfig {
            min_threshold: 200.0,
            ..VadConfig::default()
        };
        let vad = VadState::from_config(config);
        assert_eq!(vad.current_threshold(), 200.0);
    }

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
        assert!(
            (rms - expected).abs() < 0.001,
            "expected {expected}, got {rms}"
        );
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
