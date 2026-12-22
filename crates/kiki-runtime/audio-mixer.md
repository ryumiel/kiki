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
┌─────────────────────────────────────────────────────────────────┐
│                          AudioMixer                             │
│                                                                 │
│  Rio Lane (24kHz PCM16)                                         │
│  ┌─────────────────────────────────────────────────────────┐   │
│  │ Writer (WS inbound)                                     │   │
│  │   → resample (SincFixedIn, writer side)                 │   │
│  │   → VecDeque<f32> (unbounded, no backpressure)           │   │
│  │          ↓                                              │   │
│  │   rio-audio-drain thread                                │   │
│  │     park_timeout(5ms) when HeapRb full (backpressure)   │   │
│  │          ↓                                              │   │
│  │   HeapRb SPSC (48K / 1s)  × volume                     │   │
│  └──────────────────────────────┬──────────────────────────┘   │
│                                 │                               │
│  ┌──────────────┐  ┌────────────┴──┐                           │
│  │  SFX Lane    │  │ System Lane   │                           │
│  │ (pre-loaded) │  │ (48kHz Opus)  │                           │
│  │ Writer-side  │  │ Writer-side   │                           │
│  │ (pre-resampl)│  │ (pre-resampl) │                           │
│  │ direct push  │  │ direct push   │  ← no drain thread        │
│  │ ↓            │  │ ↓             │                           │
│  │ HeapRb SPSC  │  │ HeapRb SPSC   │                           │
│  │ × volume     │  │ × volume      │                           │
│  └──────┬───────┘  └──────┬────────┘                           │
│         └────────┬─────────┘                                    │
│                  │  (+ Rio lane consumer above)                 │
│       CPAL callback: try_pop() × 3 lanes                        │
│               (zero mutex acquisitions)                          │
│                        ↓                                        │
│               Sum + Clamp [-1.0, 1.0]                          │
│                        ↓                                        │
│               cpal Output Stream                                │
└─────────────────────────────────────────────────────────────────┘
```

## Lanes

| Lane | Source Rate | Purpose | Resampling Strategy |
|------|-------------|---------|---------------------|
| **Rio** | 24kHz PCM16 | TTS from Rio | Runtime resampler (SincFixedIn) |
| **SFX** | 48kHz Opus | Sound effects (PTT, error, confirmed) | Pre-resampled at load time (SfxBank) |
| **System** | 48kHz Opus | Voice samples (play_voice_sample) | Pre-resampled at decode time |

## Isolated settings sample contribution

On Windows, `audio/sample.rs` adds an independently tagged feed to the System
lane's sum. The legacy System queue and Rio writer remain separate. Its bounded
ring uses backpressure outside the producer mutex, not overflow truncation.
Each feed retains its callback generation and each contribution its owner epoch.
An End marker is only pending completion: the subsequent callback boundary
arbitrates drain against abort and confirms removal. The callback-owned lifetime
guard can confirm that no further selection is possible after native retirement;
its destruction never converts incomplete playback to success.

`audio/sample_playback.rs` registers the sample catalog and lease adapter through
the existing Integration audio authority. The blocking worker retains the exact
claim and optional standalone mixer through late acquisition and cleanup, while
the common settings worker retains join observation. Claim release follows the
outer worker join. Sharing is available only on a committed live flight output;
replacement reserves its incumbent before allocating another endpoint. See the
[administration contract](../../docs/ipc/integration-admin.md#temporary-resources-and-lifecycle)
for completion, buffered hardware tail and quarantine behavior. This feed does
not change the legacy unowned System queue's overflow policy.

## Volume Control

- **Per-lane volume**: 0.0-1.0 (stored in AtomicU32 for lock-free access)
- **Master volume**: Existing `output_volume` in AudioSettings (applied on top of lane volumes)
- **Persistence**: Lane volumes saved to `settings.json` (rio_volume, sfx_volume, system_volume)
- **UI**: 3 sliders in Audio & PTT tab (0-100%, maps to 0.0-1.0)

## Key Decisions

1. **Fixed 3 lanes** (not dynamic): Simplifies implementation, matches known use cases
2. **Pre-resampling for SFX/System**: Zero runtime overhead in cpal callback (~5-10ms)
3. **Single cpal stream**: All lanes mix into one output stream (no conflicts)
4. **SFX as Ogg Opus (`.opus`)**: Reuse existing `opusic-c` decoder, no new dependencies (extension per RFC 7845)
5. **No audio ducking**: Out of scope (volume 0 = mute)
6. **Lock-free CPAL callback**: Per-lane `HeapRb` SPSC ring buffers. Writer side holds `Mutex<RioWriteState>` for resampling; callback side uses only `try_pop()` with no mutex acquisition per frame. Eliminates mutex contention risk on the audio hot path.
7. **Drain thread for Rio lane (backpressure over drop-newest)**: Rather than dropping samples when the SPSC ring buffer is full, the dedicated `rio-audio-drain` thread parks (`park_timeout(5ms)`) until space is available. This mirrors the capture-side drain pattern in `capture.rs` while retaining owner identity; stalled delivery can terminate instead of waiting indefinitely. SFX and System lanes use direct SPSC push because their ring buffers are fed at low and bursty rates where a full buffer is transient. The Rio lane needs the drain thread because TTS frames can arrive faster than the device pulls them during a stall. Ring buffer capacity is 48K samples (~1s at 48 kHz; actual duration depends on the output device rate); the drain thread paces the feed so a larger buffer is not needed. A `log::warn` fires when the pending `VecDeque` exceeds ~3 seconds of device-rate samples to surface a stalled output device.

Rio entries carry an owner slot and epoch through each queue. The playback data callback
performs bounded, nonblocking owner checks and terminal arbitration without Kiki locks,
allocation, logging, network operations, or waits. The native output-error callback
latches a fault and attempts bounded diagnostic publication; only on overflow may it
destroy the incoming CPAL-owned error payload. Non-real-time polling handles accepted
error payloads and health reporting.

## Implementation Notes

- **Resampler params**: Copied exactly from deprecated `playback.rs` (SincInterpolationType::Linear, sinc_len 256, f_cutoff 0.95, oversampling 256, BlackmanHarris2)
- Integration preloads the SFX bank at startup. Native Frontend opens its
  effects output on demand outside the managed launch guard. A stream fault
  discards pending cues when the next fresh cue opens a replacement.
- The local radio wait tone uses an 80 ms buffer synthesized at the device
  rate when the mixer opens. A separate atomic cursor lets Integration cancel
  the tone without flushing other effects. The output callback applies SFX
  volume and never synthesizes samples or takes a lock.
- Audio builds embed the seven Git LFS Ogg Opus assets. The default bank uses
  those bytes for missing files when the build checkout is absent. Custom
  paths still report missing files. An unhydrated pointer fails compilation.
- **Voice/model preferences**: Stored in `settings.json` (`xai.voice`, `xai.model`) and read directly by rio
- **Non-blocking playback**: `play_voice_sample` returns immediately, audio plays via System lane

## Files Modified

- `crates/kiki-runtime/src/audio/mixer.rs` — AudioMixer core; lock-free SPSC ring buffers per lane, `Mutex<RioWriteState>` writer side, `try_pop()` callback
- `crates/kiki-runtime/src/audio/sfx.rs` — SfxBank preloader
- `crates/kiki-desktop/src/main.rs` — MixerHandle (`state: Mutex<RioWriteState>`), AppState, play_voice_sample
- `crates/kiki-runtime/src/live_feedback.rs` — Integration input, recognition and action cues
- `crates/kiki-desktop/src/settings.rs` — XaiSettings, lane volume fields
- `crates/kiki-core/src/config_registry.rs` — xai.voice → Settings, 3 lane volume keys
- `desktop/src/components/settings/AudioVolumes.tsx` — Volume fields and percentage conversion
- `desktop/src/components/views/RioProviderControls.tsx` — Grok voice selection and provider settings apply
- Removed: `crates/kiki-desktop/src/audio/playback.rs` (deprecated)

## Testing

- **Unit tests**: 16 tests (10 mixer + 6 SFX)
- **E2E tests**: Playwright verification (volume sliders, non-blocking playback)
- **Manual QA**: Play Sample button, PTT SFX, voice selection

## References

- Momus review: 5 rounds, final verdict OKAY

## Related Deep Dives

- [Audio and PTT](../../docs/arch/audio-and-ptt.md) — CPAL capture behavior, binary bridge framing, tuning details, and failure cases.
