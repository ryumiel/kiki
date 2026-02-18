/// PCM16 audio resampler: 24kHz → 16kHz (3:2 ratio)
///
/// Provides stateless, chunk-by-chunk downsampling using linear interpolation.
/// For every 3 input samples at 24kHz, produces 2 output samples at 16kHz.
///
/// # Example
/// ```
/// use naval_aviation_core::speech::resampler::resample_24k_to_16k;
/// let input_24k = vec![0i16; 2400]; // 0.1s @ 24kHz
/// let output_16k = resample_24k_to_16k(&input_24k);
/// assert_eq!(output_16k.len(), 1600); // 0.1s @ 16kHz
/// ```
pub fn resample_24k_to_16k(input: &[i16]) -> Vec<i16> {
    let in_len = input.len();
    if in_len == 0 {
        return Vec::new();
    }

    // Calculate output length: ceil(in_len * 2 / 3)
    let out_len = (in_len * 2).div_ceil(3);
    let mut output = Vec::with_capacity(out_len);

    for i in 0..out_len {
        // Compute source position in input array
        // For output sample i, the corresponding position in input is i * 3 / 2
        let src_pos = i as f64 * 3.0 / 2.0;
        let src_idx = src_pos as usize;
        let frac = src_pos - src_idx as f64;

        // Get the two surrounding samples for linear interpolation
        let s0 = input[src_idx] as f64;
        let s1 = if src_idx + 1 < in_len {
            input[src_idx + 1] as f64
        } else {
            s0 // Clamp to last sample if we're at the boundary
        };

        // Linear interpolation: s0 + (s1 - s0) * frac
        let interpolated = s0 + (s1 - s0) * frac;
        output.push(interpolated as i16);
    }

    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_empty_input() {
        let input: Vec<i16> = vec![];
        let output = resample_24k_to_16k(&input);
        assert_eq!(output.len(), 0, "empty input should produce empty output");
    }

    #[test]
    fn test_silence_in_silence_out() {
        let input = vec![0i16; 2400];
        let output = resample_24k_to_16k(&input);
        assert_eq!(output.len(), 1600, "2400 samples @ 24kHz → 1600 @ 16kHz");
        assert!(
            output.iter().all(|&s| s == 0),
            "silence input should produce silence output"
        );
    }

    #[test]
    fn test_ratio_2400_to_1600() {
        let input = vec![100i16; 2400]; // 0.1s @ 24kHz
        let output = resample_24k_to_16k(&input);
        assert_eq!(
            output.len(),
            1600,
            "2400 samples → 1600 samples (3:2 ratio)"
        );
        // All samples should be ~100 (constant signal)
        assert!(
            output.iter().all(|&s| (s - 100).abs() <= 1),
            "constant signal should remain constant after resampling"
        );
    }

    #[test]
    fn test_ratio_24000_to_16000() {
        let input = vec![50i16; 24000]; // 1s @ 24kHz
        let output = resample_24k_to_16k(&input);
        assert_eq!(
            output.len(),
            16000,
            "24000 samples → 16000 samples (1s @ 24kHz → 1s @ 16kHz)"
        );
        // All samples should be ~50
        assert!(
            output.iter().all(|&s| (s - 50).abs() <= 1),
            "constant signal should remain constant"
        );
    }

    #[test]
    fn test_single_sample() {
        let input = vec![42i16];
        let output = resample_24k_to_16k(&input);
        // ceil(1 * 2 / 3) = 1
        assert_eq!(
            output.len(),
            1,
            "single sample should produce single sample"
        );
        assert_eq!(output[0], 42, "single sample value should be preserved");
    }

    #[test]
    fn test_two_samples() {
        let input = vec![0i16, 100i16];
        let output = resample_24k_to_16k(&input);
        // ceil(2 * 2 / 3) = 2
        assert_eq!(output.len(), 2, "two samples should produce two samples");
        // First sample at position 0.0 → input[0] = 0
        assert_eq!(output[0], 0);
        // Second sample at position 1.5 → interpolate between input[1] and input[1] (clamped)
        // = 100 + (100 - 100) * 0.5 = 100
        assert_eq!(output[1], 100);
    }

    #[test]
    fn test_three_samples() {
        let input = vec![0i16, 100i16, 200i16];
        let output = resample_24k_to_16k(&input);
        // ceil(3 * 2 / 3) = 2
        assert_eq!(output.len(), 2, "three samples should produce two samples");
        // First output at position 0.0 → input[0] = 0
        assert_eq!(output[0], 0);
        // Second output at position 1.5 → interpolate between input[1]=100 and input[2]=200
        // = 100 + (200 - 100) * 0.5 = 150
        assert_eq!(output[1], 150);
    }

    #[test]
    fn test_very_large_input_correct_ratio() {
        let input = vec![42i16; 100_000];
        let output = resample_24k_to_16k(&input);
        // Expected: ceil(100_000 * 2 / 3) = 66667
        let expected_len = (100_000usize * 2).div_ceil(3);
        assert_eq!(
            output.len(),
            expected_len,
            "100k samples should produce {} samples, got {}",
            expected_len,
            output.len()
        );
        assert!(
            output.iter().all(|&s| (s - 42).abs() <= 1),
            "constant signal should remain constant after resampling"
        );
    }

    #[test]
    fn test_alternating_signal_preserves_range() {
        // Alternating +/- signal
        let input: Vec<i16> = (0..2400)
            .map(|i| if i % 2 == 0 { 1000 } else { -1000 })
            .collect();
        let output = resample_24k_to_16k(&input);
        assert_eq!(output.len(), 1600);
        assert!(
            output.iter().all(|&s| s >= -1000 && s <= 1000),
            "interpolated samples should stay within input amplitude range"
        );
    }

    #[test]
    fn test_six_samples_produces_four() {
        // 6 input → ceil(6*2/3) = 4 output
        let input = vec![0i16, 10, 20, 30, 40, 50];
        let output = resample_24k_to_16k(&input);
        assert_eq!(output.len(), 4, "6 samples should produce 4 samples");
    }

    #[test]
    fn test_linear_ramp() {
        // Create a linear ramp: 0, 1, 2, 3, ..., 99
        let input: Vec<i16> = (0..100).map(|i| i as i16).collect();
        let output = resample_24k_to_16k(&input);

        // Output length should be ceil(100 * 2 / 3) = 67
        let expected_len = (100usize * 2).div_ceil(3);
        assert_eq!(output.len(), expected_len);

        // For a linear ramp, the output should also be approximately linear
        // Check that output is monotonically increasing
        for i in 1..output.len() {
            assert!(
                output[i] >= output[i - 1],
                "output should be monotonically increasing for linear ramp input"
            );
        }
    }
}
