# Polyphase FIR Resampler — Deep Dive

> **Source file:** `src/core/speech/resampler.rs`
> **Related docs:** `src/core/speech/architecture.md`, `.context/speech-vad-and-session-timeout.md`

---

## Overview

The resampler converts audio from the microphone's capture rate (24 kHz) to Vosk's required input rate (16 kHz). The ratio is 3:2 — for every 3 input samples at 24 kHz, 2 output samples are produced at 16 kHz.

The implementation uses a **polyphase FIR decimation filter** rather than simple linear interpolation. This provides proper anti-aliasing: frequencies above 8 kHz (the Nyquist limit of the 16 kHz output) are attenuated before downsampling, preventing aliasing artifacts that could degrade Vosk accuracy.

---

## Filter Design

### Specification

| Parameter | Value |
|---|---|
| Ratio | 3:2 (24 kHz → 16 kHz) |
| Filter type | Lowpass FIR (prototype) |
| Cutoff frequency | 8 kHz (Nyquist of output) |
| Normalized cutoff | fc = 8000/24000 = 1/3 |
| Window function | Kaiser, β = 5 |
| Prototype filter taps | 18 |
| Phases | 3 |
| Taps per phase | 6 |
| Stopband attenuation | ~−40 dB |

### Why Kaiser Window with β = 5

The Kaiser window offers a tunable trade-off between main-lobe width (transition band) and side-lobe attenuation (stopband rejection). With β = 5:

- Stopband attenuation: approximately −40 dB
- Transition band: moderate (8 kHz cutoff with roll-off to −40 dB by ~11 kHz)

For Vosk speech recognition input, −40 dB stopband is sufficient:
- Speech energy is concentrated below 4 kHz
- Vosk's internal processing handles mild spectral imperfections
- Higher attenuation (e.g., β = 8, −60 dB) would require more taps (longer filter) with no perceptible speech quality improvement

### Coefficient Derivation

The prototype filter coefficients h[n] are computed analytically using the Kaiser-windowed sinc formula:

```
h[n] = sinc(2 * fc * (n - (N-1)/2)) * kaiser(n, β)   for n = 0..N-1

where:
  N   = 18 (total taps)
  fc  = 1/3 (normalized cutoff = 8kHz/24kHz)
  β   = 5 (Kaiser window parameter)
  (N-1)/2 = 8.5 (center of symmetric filter)
```

The sinc function: `sinc(x) = sin(π·x) / (π·x)` (with sinc(0) = 1 by L'Hôpital).

The Kaiser window: `kaiser(n, β) = I₀(β·√(1-(2n/(N-1)-1)²)) / I₀(β)`, where I₀ is the modified Bessel function of the first kind, order 0.

The resulting 18 prototype coefficients:

```rust
const H: [f64; 18] = [
    -0.004_482, -0.010_246, -0.004_530,  0.030_646,  0.086_338,  0.151_927,
     0.197_785,  0.197_785,  0.151_927,  0.086_338,  0.030_646, -0.004_530,
    -0.010_246, -0.004_482,  0.000_889,  0.002_152,  0.001_231, -0.000_208,
];
```

Note: The filter is approximately symmetric (linear phase), which preserves the relative timing of spectral components in the speech signal — important for Vosk's acoustic model.

---

## Polyphase Decomposition

### Concept

For a 3:2 decimation, the noble identity allows us to decompose the prototype 18-tap filter H into 3 sub-filters (phases) of 6 taps each, then commute the downsampling operation. This avoids computing filter outputs that will be discarded by decimation.

### Phase Extraction

Phase p collects every 3rd coefficient starting at index p:

```
Phase 0: H[0], H[3], H[6],  H[9],  H[12], H[15]
Phase 1: H[1], H[4], H[7],  H[10], H[13], H[16]
Phase 2: H[2], H[5], H[8],  H[11], H[14], H[17]
```

In code:
```rust
p[phase][tap] = H[phase + tap * PHASES];
```

### Output Mapping for 3:2 Ratio

For 3:2 decimation (upsample by L=2, downsample by M=3), output sample k maps to:

```
input_center = floor(k * 3 / 2)   (integer division)
phase_index  = (k * 3) % 2        (0 or 1 — alternates with each output)
```

This means:
- Even-indexed outputs (k=0,2,4,...) use phase 0
- Odd-indexed outputs (k=1,3,5,...) use phase 1

Phase 2 is not directly used in the 3:2 output schedule (it contributes to phases 0 and 1 via the polyphase decomposition). The filter naturally handles this through coefficient placement.

### Applying Each Phase

For output k with phase p and center input index `c`:

```
output[k] = Σ phase_p[tap] * input[c - (5 - tap)]   for tap = 0..5
           (with zero-padding for out-of-bounds indices)
```

Per-phase DC gain normalization is applied so that a constant input signal reproduces exactly:

```rust
let normalized = if gain.abs() > 1e-10 { acc / gain } else { acc };
```

---

## Boundary Handling

The pipeline uses the **stateful** resampler as its default path. The stateless version remains available for standalone use and testing.

### Stateful Mode (Default Pipeline Path)

`resample_24k_to_16k_stateful(state: &mut ResamplerState, input: &[i16])` preserves the last `HISTORY_LEN = TAPS_PER_PHASE * PHASES - 1 = 17` input samples across calls. At each chunk boundary the filter reads from this history buffer instead of zero-padding, eliminating the boundary transient entirely.

`ResamplerState` lives on `AudioDualBuffer` for the lifetime of a recognition session:
- Created fresh in `AudioDualBuffer::new()` — zero-initialized (equivalent to zero-pad on the very first chunk)
- Reset in `AudioDualBuffer::clear()` — prevents cross-session contamination
- `ActiveSession::new()` creates a new `AudioDualBuffer`, so each session starts with a clean state

### Stateless Mode (Testing / Standalone)

`resample_24k_to_16k(input: &[i16])` processes each chunk independently with zero-padding at the left boundary. Missing input samples before the first real sample are treated as zero.

### Transient Analysis (Stateless Reference)

With 6 taps per phase and a chunk boundary at sample position 0:
- The filter "sees" up to 5 zero-padded samples before the first real sample
- This introduces a transient of approximately `(TAPS_PER_PHASE - 1) / 2 / 16000` seconds
- At 16 kHz with 6 taps: `5 / 2 / 16000 ≈ 0.16 ms` per boundary

For the standard 960-sample 24 kHz chunks (40 ms duration):
- Boundary transient duration: ~0.16 ms
- As a fraction of chunk duration: ~0.4%

The transient is imperceptible to Vosk's acoustic model (25 ms frames, 10 ms shift), but the stateful path eliminates it regardless at negligible additional cost.

### Stateful vs Stateless Comparison

| Property | Stateless (`resample_24k_to_16k`) | Stateful (`resample_24k_to_16k_stateful`) |
|---|---|---|
| Boundary transient | ~0.16 ms per chunk boundary | None |
| Session state | None | `ResamplerState` (17 × i16 = 34 bytes) |
| Cross-session safety | N/A | `clear()` resets state |
| First-chunk output | Zero-padded (same as stateful cold start) | Zero-padded (history starts at zero) |
| Pipeline use | Testing, standalone calls | `AudioDualBuffer::push_chunk_24k` |
| Thread safety | Trivially safe (no shared state) | One instance per `AudioDualBuffer` |

### Why Stateful is Now Used

The stateful resampler was introduced (R3) because:
1. Chunk boundaries occur at ~50 Hz (every 40 ms chunk), producing a periodic low-amplitude transient in the 16 kHz stream
2. The state struct is trivially small (34 bytes) and the lifecycle is already managed by `AudioDualBuffer`
3. `AudioDualBuffer::clear()` provides a clean session-boundary reset hook with zero additional API surface

The stateless function is retained for:
- Unit tests that verify filter accuracy without session lifecycle concerns
- Standalone callers that process audio outside the `AudioDualBuffer` pipeline

---

## Anti-Aliasing Validation

The resampler is validated by frequency-domain unit tests in `resampler.rs`:

### Passband Test (`test_1khz_tone_passes_through`)
- Input: 1 kHz sine wave at 24 kHz, amplitude 10000
- Expected: < 3 dB attenuation in steady-state (RMS ratio > 0.6 relative to theoretical sine RMS)
- 1 kHz is well within the 8 kHz passband

### Stopband Test (`test_10khz_tone_is_attenuated`)
- Input: 10 kHz sine wave at 24 kHz, amplitude 10000
- Expected: > 6 dB attenuation (RMS ratio < 0.5 relative to theoretical sine RMS)
- 10 kHz is above the 8 kHz Nyquist limit of the output; aliasing must be suppressed

### Nyquist Attenuation Test (`test_alternating_signal_preserves_range`)
- Input: alternating +1000/−1000 at 24 kHz sample rate (= 12 kHz, Nyquist of input)
- Expected: steady-state output RMS < 500 (< 50% of input RMS)
- Validates that the FIR filter correctly attenuates the Nyquist component

### Frequency Preservation Test (`test_frequency_preservation_no_pitch_shift`)
- Input: 440 Hz sine wave (A4 note) at 24 kHz
- Output: 440 Hz sine wave at 16 kHz (same pitch, different sample rate)
- Validated by counting zero-crossings and comparing to expected count ±10%
- Confirms no pitch shift or frequency distortion

---

## Comparison to Linear Interpolation (Previous Implementation)

| Property | Linear Interpolation | Polyphase FIR |
|---|---|---|
| Anti-aliasing | None (no lowpass filtering) | ~−40 dB stopband |
| Passband flatness | Good (within Nyquist) | Good |
| Pitch preservation | Yes | Yes |
| Boundary transient | None (stateless) | ~0.16 ms per boundary |
| CPU cost | Very low (1 multiply per output) | Moderate (6 multiplies per output) |
| Nyquist attenuation | Aliased (12 kHz folds back) | Attenuated |

The FIR filter's main benefit is preventing 8–12 kHz energy (e.g., mic self-noise, breath sounds, sibilants) from aliasing back into the 0–8 kHz speech band after downsampling. This results in cleaner Vosk input and potentially improved recognition accuracy for high-frequency consonant sounds.

---

## VAD Threshold Interaction

The adaptive VAD (`VadState`) operates on the **resampled 16 kHz output** of this resampler. The polyphase FIR may produce slightly different RMS values than linear interpolation for the same input, but the adaptive noise-floor tracker converges to the actual signal level regardless of the absolute RMS offset.

If empirical testing reveals that the FIR introduces unexpected noise amplification (e.g., due to coefficient rounding), the `ema_factor` multiplier in `VadState::new(ema_factor, hangover_chunks)` can be adjusted. See `.context/speech-vad-and-session-timeout.md` for the adaptive VAD algorithm details.
