# Audio Mixer

> **Status:** Implemented
> **Implementation:** `crates/kiki-runtime/src/audio/mixer.rs`, `crates/kiki-runtime/src/audio/sfx.rs`
> **Priority:** HIGH
> **Component:** crates/kiki-runtime/src/audio/mixer.rs, crates/kiki-runtime/src/audio/sfx.rs

This supporting subsystem note documents the mixer internals and implementation
tradeoffs. The canonical cross-module architecture remains in
[../../docs/arch/overview.md](../../docs/arch/overview.md), while broader audio behavior and
failure notes are collected in [../../docs/arch/audio-and-ptt.md](../../docs/arch/audio-and-ptt.md).

## Problem

Single `AudioPlayback` instance prevented concurrent audio playback:
- Agent TTS blocked by voice sample playback
- PTT sound effects couldn't play during agent speech
- `play_voice_sample` used `std::thread::sleep()` blocking UI thread for 2-5 seconds
- Voice selection in Settings tab was ignored (always played "Sal")

## Solution

Lane-based `AudioMixer` with 3 fixed lanes supporting simultaneous multi-source playback through a single cpal output stream.

## Architecture

```
┌─────────────────────────────────────────────────────────┐
│                     AudioMixer                          │
│  ┌──────────────┐  ┌──────────────┐  ┌──────────────┐ │
│  │ Agent Lane   │  │  SFX Lane    │  │ System Lane  │ │
│  │ (24kHz PCM16)│  │ (pre-loaded) │  │ (48kHz Opus) │ │
│  │              │  │              │  │              │ │
│  │ Runtime      │  │ No runtime   │  │ No runtime   │ │
│  │ Resampler    │  │ resampler    │  │ resampler    │ │
│  │ ↓            │  │ ↓            │  │ ↓            │ │
│  │ VecDeque<f32>│  │ VecDeque<f32>│  │ VecDeque<f32>│ │
│  │ × volume     │  │ × volume     │  │ × volume     │ │
│  └──────┬───────┘  └──────┬───────┘  └──────┬───────┘ │
│         └──────────────────┴──────────────────┘         │
│                           ↓                              │
│                    Sum + Clamp [-1.0, 1.0]             │
│                           ↓                              │
│                    cpal Output Stream                    │
└─────────────────────────────────────────────────────────┘
```

## Lanes

| Lane | Source Rate | Purpose | Resampling Strategy |
|------|-------------|---------|---------------------|
| **Agent** | 24kHz PCM16 | Agent TTS from rio | Runtime resampler (SincFixedIn) |
| **SFX** | 48kHz Opus | Sound effects (PTT, error, confirmed) | Pre-resampled at load time (SfxBank) |
| **System** | 48kHz Opus | Voice samples (play_voice_sample) | Pre-resampled at decode time |

## Volume Control

- **Per-lane volume**: 0.0-1.0 (stored in AtomicU32 for lock-free access)
- **Master volume**: Existing `output_volume` in AudioSettings (applied on top of lane volumes)
- **Persistence**: Lane volumes saved to `settings.json` (agent_volume, sfx_volume, system_volume)
- **UI**: 3 sliders in Audio & PTT tab (0-100%, maps to 0.0-1.0)

## Key Decisions

1. **Fixed 3 lanes** (not dynamic): Simplifies implementation, matches known use cases
2. **Pre-resampling for SFX/System**: Zero runtime overhead in cpal callback (~5-10ms)
3. **Single cpal stream**: All lanes mix into one output stream (no conflicts)
4. **SFX as Ogg Opus (`.opus`)**: Reuse existing `opusic-c` decoder, no new dependencies (extension per RFC 7845)
5. **No audio ducking**: Out of scope (volume 0 = mute)

## Implementation Notes

- **Resampler params**: Copied exactly from deprecated `playback.rs` (SincInterpolationType::Linear, sinc_len 256, f_cutoff 0.95, oversampling 256, BlackmanHarris2)
- **SFX preloading**: `SfxBank::load()` at app startup, stored in AppState
- **Voice/model preferences**: Stored in `settings.json` (`xai.voice`, `xai.model`) and read directly by rio
- **Non-blocking playback**: `play_voice_sample` returns immediately, audio plays via System lane

## Files Modified

- `crates/kiki-runtime/src/audio/mixer.rs` — AudioMixer core (426 lines, 10 tests)
- `crates/kiki-runtime/src/audio/sfx.rs` — SfxBank preloader (258 lines, 6 tests)
- `crates/kiki-desktop/src/main.rs` — MixerHandle, AppState, play_voice_sample, PTT SFX trigger
- `crates/kiki-desktop/src/settings.rs` — XaiSettings, lane volume fields
- `crates/kiki-core/src/config_registry.rs` — xai.voice → Settings, 3 lane volume keys
- `desktop/src/components/audio/AudioPttTab.tsx` — Volume sliders UI
- `desktop/src/components/settings/SettingsTab.tsx` — xai.voice handleSave
- Removed: `crates/kiki-desktop/src/audio/playback.rs` (deprecated)

## Testing

- **Unit tests**: 16 tests (10 mixer + 6 SFX)
- **E2E tests**: Playwright verification (volume sliders, non-blocking playback)
- **Manual QA**: Play Sample button, PTT SFX, voice selection

## References

- Momus review: 5 rounds, final verdict OKAY

## Related Deep Dives

- [Audio and PTT](../../docs/arch/audio-and-ptt.md) — CPAL capture behavior, binary bridge framing, tuning details, and failure cases.
