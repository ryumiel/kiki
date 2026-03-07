# Audio Pipeline Backpressure Model

This document describes the cascading backpressure model across the audio
pipeline, covering all branch points from the CPAL callback to the Vosk
recognizer. It serves as the prerequisite gate for the dual-resampling
optimization (Step 7) that adds a direct device-to-16 kHz path for Vosk.

It is a supporting failure-mode analysis for the speech and audio stack rather
than the canonical cross-module architecture. See [../docs/arch/overview.md](../docs/arch/overview.md)
for the system topology and [audio-pipeline-analysis.md](audio-pipeline-analysis.md)
for the broader pipeline review.

## Pipeline Topology (Post-Step-7)

```text
CPAL callback (device rate, f32)
     |
     v
Lock-free SPSC ring (12 000 f32 frames, ~250 ms @ 48 kHz)
     |
     v
Drain thread (audio-drain OS thread)
     |
     +--- rubato device->24 kHz -----> [24 kHz accumulator, 480 samples = 20 ms]
     |                                       |
     |                                       +---> preroll ring buffer (always)
     |                                       +---> mpsc_24k(100) when PTT active
     |                                                   |
     |                                                   v
     |                                         SpeechHandle actor mpsc(256)
     |                                                   |
     |                                                   v
     |                                         orchestrator: 24 kHz ring buffer only
     |                                         (fallback for Agent Service)
     |
     +--- rubato device->16 kHz -----> [16 kHz accumulator, 320 samples = 20 ms]
                                             |
                                             +---> mpsc_16k(100) when PTT active
                                                         |
                                                         v
                                               SpeechHandle actor audio_rx_16k(256)
                                                         |
                                                         v
                                               orchestrator: direct 16 kHz path
                                               (VAD -> Vosk, no polyphase FIR)
```

## Branch Points and Failure Modes

### BP1: CPAL callback -> SPSC ring (sample-level)

| Attribute        | Value |
|------------------|-------|
| Buffer           | `HeapRb<f32>` (lock-free SPSC) |
| Capacity         | 12 000 frames (~250 ms @ 48 kHz mono) |
| Producer         | CPAL real-time callback thread |
| Consumer         | Drain thread (`try_pop` loop) |
| Drop granularity | Per-sample (`try_push` failure) |
| Counter          | `dropped_spsc_samples: AtomicU32` |
| Reset            | On `AudioCapture::start()` |
| Surfaced in metrics | No (diagnostic only; a single underrun at 48 kHz stereo inflates the counter by hundreds) |

**Backpressure behavior:** The SPSC ring is the only buffer between the
real-time CPAL callback and the drain thread. If the drain thread falls
behind (CPU spike, rubato stall), samples are silently dropped. The
`dropped_spsc_samples` counter tracks this. Because the CPAL callback is
lock-free (zero mutex acquisitions), there is no risk of priority inversion.

**Sizing rationale:** 12 000 frames at 48 kHz = 250 ms. This accommodates
worst-case thread scheduling jitter on Windows. If the drain thread sleeps
for its full 5 ms `park_timeout` and the OS adds ~10 ms scheduling delay,
the ring still has >200 ms of headroom.

### BP2: Drain thread -> 24 kHz mpsc (chunk-level)

| Attribute        | Value |
|------------------|-------|
| Channel          | `tokio::sync::mpsc(100)` |
| Chunk size       | 480 i16 samples (20 ms @ 24 kHz) |
| Producer         | Drain thread (`try_send`) |
| Consumer         | SpeechHandle actor task |
| Drop granularity | Per-chunk (480 samples = 20 ms) |
| Counter          | `dropped_drain_chunks: AtomicU32` |
| Reset            | On `AudioCapture::start()` |
| Surfaced in metrics | Yes (`SessionMetrics.dropped_capture_chunks`) |

**Backpressure behavior:** When the actor's mpsc(256) backs up and the
drain thread's mpsc(100) fills, `try_send` fails. The drain thread
increments `dropped_drain_chunks` and continues. Audio is lost for the
24 kHz fallback ring buffer but does NOT affect the 16 kHz Vosk path
(independent channel).

**Capacity:** 100 chunks x 20 ms = 2 seconds of buffering. If the actor
is blocked for >2 seconds, 24 kHz chunks start dropping. This is
acceptable because the 24 kHz path is only used for Agent Service fallback
(cloud recognition), where small gaps are tolerable.

### BP3: Drain thread -> 16 kHz mpsc (chunk-level) [NEW]

| Attribute        | Value |
|------------------|-------|
| Channel          | `tokio::sync::mpsc(100)` |
| Chunk size       | 320 i16 samples (20 ms @ 16 kHz) |
| Producer         | Drain thread (`try_send`) |
| Consumer         | SpeechHandle actor task |
| Drop granularity | Per-chunk (320 samples = 20 ms) |
| Counter          | `dropped_drain_chunks_16k: AtomicU32` |
| Reset            | On `AudioCapture::start()` |
| Surfaced in metrics | Yes (new `SessionMetrics.dropped_16k_chunks` field) |

**Backpressure behavior:** Independent of the 24 kHz path. If the actor
falls behind processing 16 kHz chunks, this channel backs up independently.
Drops here directly affect Vosk recognition quality (missing audio).

**Capacity:** 100 chunks x 20 ms = 2 seconds. This matches the 24 kHz
path capacity. Under normal operation the actor processes chunks in
sub-millisecond time, so the buffer should never fill.

**Cross-branch isolation:** A slow 24 kHz consumer does NOT cause 16 kHz
drops, and vice versa. The drain thread uses `try_send` on both channels
independently. This is the key design property of the dual-path
architecture.

### BP4: SpeechHandle actor mpsc (control + audio)

| Attribute        | Value |
|------------------|-------|
| Channel (24 kHz) | `tokio::sync::mpsc(256)` (existing `audio_tx`) |
| Channel (16 kHz) | `tokio::sync::mpsc(256)` (new `audio_tx_16k`) |
| Channel (control)| `tokio::sync::mpsc(32)` |
| Producer         | PTT event loop, UI commands |
| Consumer         | Actor `select!` loop |
| Drop behavior    | `try_send` returns `Dropped::Overloaded` |

**Backpressure behavior:** The actor's `select!` loop processes audio
chunks from both 24 kHz and 16 kHz channels. Because the actor runs on
a dedicated `current_thread` runtime, it cannot be blocked by other Tokio
tasks. The 256-slot buffer provides ~5 seconds of headroom at 20 ms/chunk.

If the Vosk `push_audio` call blocks (which it shouldn't -- it enqueues
to the Vosk worker thread), the actor falls behind and both mpsc channels
back up to their drain-thread counterparts. The drain-thread `try_send`
then starts dropping chunks, tracked by the per-branch counters.

### BP5: Actor -> Orchestrator (synchronous)

| Attribute        | Value |
|------------------|-------|
| Interface        | Direct method calls (no channel) |
| 24 kHz path      | `orchestrator.on_audio_chunk_24k_async(samples)` -> ring buffer only |
| 16 kHz path      | `orchestrator.on_audio_chunk_16k_async(samples)` -> VAD -> Vosk |

**Backpressure behavior:** The orchestrator is owned directly by the actor
(no `Arc<Mutex<>>`). Method calls are synchronous within the actor's
single-threaded runtime. The only potential blocking point is
`backend.push_audio()`, which sends to the Vosk worker thread via a
bounded channel. If Vosk's channel is full, push_audio returns an error
and the chunk is counted as `dropped_chunks` in `SessionMetrics`.

## Cascading Failure Scenarios

### Scenario 1: Vosk worker stall (CPU overload)

```
Vosk worker blocked
  -> push_audio returns Err -> dropped_chunks increments
  -> actor continues processing both streams (no block)
  -> drain thread channels remain healthy
  -> NO cascade to SPSC ring
```

**Impact:** Vosk misses audio chunks, but the 24 kHz fallback ring buffer
is unaffected. Agent Service fallback receives full audio.

### Scenario 2: Actor task stall (unexpected)

```
Actor blocked (should not happen on current_thread runtime)
  -> actor mpsc(256) fills -> drain mpsc_24k(100) fills -> dropped_drain_chunks++
  -> drain mpsc_16k(100) fills -> dropped_drain_chunks_16k++
  -> drain thread continues reading SPSC (not blocked)
  -> SPSC ring stays healthy (drain thread still consuming)
```

**Impact:** Both 24 kHz and 16 kHz paths lose chunks. The SPSC ring
continues to be drained, so the CPAL callback is unaffected.

### Scenario 3: Drain thread stall (rubato CPU spike)

```
Rubato resampling takes too long
  -> SPSC ring fills -> dropped_spsc_samples++
  -> CPAL callback continues (lock-free, never blocks)
  -> Both 24 kHz and 16 kHz downstream paths receive gaps
```

**Impact:** Raw audio lost at the hardware boundary. Both downstream paths
receive incomplete audio. This is the worst-case scenario and is mitigated
by rubato's efficient SIMD implementation and the 250 ms SPSC headroom.

### Scenario 4: One branch slow, other healthy

```
24 kHz consumer slow (Agent Service backpressure)
  -> mpsc_24k(100) fills -> dropped_drain_chunks++
  -> mpsc_16k(100) unaffected -> Vosk path healthy
  -> Recognition quality preserved
```

**Impact:** Agent Service fallback loses audio, but local Vosk recognition
is unaffected. This is the expected graceful degradation behavior.

## Chunk Size Rationale

| Path      | Chunk size | Duration | Rationale |
|-----------|-----------|----------|-----------|
| 24 kHz    | 480 samples | 20 ms  | Matches existing `CHUNK_SAMPLES` constant; unchanged from pre-Step-7 |
| 16 kHz    | 320 samples | 20 ms  | Maintains 20 ms timing alignment with 24 kHz path; natural 2/3 ratio |

Both paths use 20 ms chunks to keep timing aligned. This simplifies
reasoning about simultaneous drops (a dropped chunk on either path
represents the same time window).

## Counter Summary

| Counter | Location | Granularity | In SessionMetrics? |
|---------|----------|-------------|-------------------|
| `dropped_spsc_samples` | `AudioCapture` | per-sample | No (diagnostic) |
| `dropped_drain_chunks` | `AudioCapture` | per-chunk (24 kHz) | Yes |
| `dropped_drain_chunks_16k` | `AudioCapture` | per-chunk (16 kHz) | Yes |
| `dropped_chunks` | `ActiveSession` | per-chunk (16 kHz, Vosk) | Yes |

## Design Invariants

1. **CPAL callback is lock-free.** No mutex, no channel send, no allocation.
   Only atomic stores and lock-free SPSC `try_push`. (Invariant S1, preserved.)

2. **Drain thread never blocks on downstream.** Uses `try_send` on both
   mpsc channels. A slow consumer causes counted drops, not thread stalls.

3. **Branch independence.** 24 kHz and 16 kHz paths share only the SPSC
   ring and drain thread. Downstream of the drain thread, they are fully
   independent channels with independent drop counters.

4. **Rubato cost is bounded.** The drain thread runs two resamplers per
   raw-buffer read. Rubato's `SincFixedIn` is O(sinc_len * chunk_size)
   per call. With sinc_len=256 and chunk_size=480, each call is ~120K
   multiply-accumulates. Two calls double this to ~240K, well within the
   250 ms SPSC headroom even on modest hardware.
