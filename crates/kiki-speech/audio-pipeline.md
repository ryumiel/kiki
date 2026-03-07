# Speech Audio Pipeline

## Purpose

This document owns the implemented audio-ingest details for the local speech
stack: capture handoff, branch isolation, resampling, VAD gating, timeout
behavior, observability boundaries, and fixture-based validation. It is the
canonical home for speech-pipeline deep dives that previously lived in the
retired `.context/` bucket.

Cross-process WebSocket streaming to the Agent Service remains documented in
[../../docs/ipc/desktop-agent-audio.md](../../docs/ipc/desktop-agent-audio.md).
The higher-level module topology stays in [architecture.md](architecture.md).

## Pipeline Topology

```text
CPAL callback (device rate, f32)
     |
     v
Lock-free SPSC ring (sample-level backpressure boundary)
     |
     v
Drain thread
     |
     +--- device -> 24 kHz rubato path ----> 24 kHz fallback ring buffer
     |
     +--- device -> 16 kHz rubato path ----> speech actor audio_rx_16k
                                                  |
                                                  v
                                         VAD pre-filter -> Vosk backend
```

The production design avoids a cascaded `device -> 24 kHz -> 16 kHz` path.
The drain thread resamples independently into the two rates it needs:

- `24 kHz` audio is retained for preroll and cloud-fallback forwarding.
- `16 kHz` audio is the direct local-recognition path for VAD and Vosk.

The older 24 kHz -> 16 kHz polyphase FIR resampler is still retained as a
library utility for standalone processing and validation scenarios. Production
recognition no longer depends on it in the hot path.

## Backpressure Model

### Capture boundary

The CPAL callback writes into a lock-free SPSC ring and updates RMS state with
atomics only. This boundary must remain allocation-free and lock-free.

| Boundary | Buffer | Producer | Consumer | Failure mode |
|----------|--------|----------|----------|--------------|
| CPAL callback -> SPSC ring | lock-free `HeapRb<f32>` | CPAL callback | drain thread | sample drops if the drain thread stalls |
| Drain thread -> 24 kHz path | bounded `mpsc` | drain thread | speech actor | counted 24 kHz fallback-chunk drops |
| Drain thread -> 16 kHz path | bounded `mpsc` | drain thread | speech actor | counted 16 kHz recognition-chunk drops |
| Speech actor -> Vosk backend | bounded worker channel | speech actor | Vosk worker | `push_audio` returns error; chunk is counted as dropped |

### Invariants

1. The CPAL callback never blocks on downstream work.
2. The drain thread uses `try_send` semantics so a slow consumer causes counted
   loss instead of thread stalls.
3. The 24 kHz fallback path and 16 kHz recognition path are isolated after the
   drain thread. A slow fallback consumer does not backpressure local Vosk
   recognition.
4. The worst failure is a drain-thread stall, because it can overflow the SPSC
   ring and affect both downstream branches.

### Practical failure scenarios

| Scenario | Expected behavior |
|----------|-------------------|
| Vosk worker stalls | `push_audio` errors are counted, but fallback audio remains available |
| Speech actor stalls unexpectedly | both downstream queues can fill, causing counted chunk drops on both branches |
| Drain thread stalls | the SPSC ring overflows and both branches receive gaps |
| Fallback branch slows down | only the 24 kHz branch drops; the 16 kHz recognition path remains healthy |

## Resampling Notes

### Device-rate fanout

The drain thread performs two independent rubato resamplers:

- device rate -> `24_000` Hz for preroll and fallback audio
- device rate -> `16_000` Hz for local recognition

This preserves the 24 kHz buffer that downstream fallback consumers expect
while eliminating the filter compounding that would come from a chained 24 kHz
intermediate recognition path.

### Retained polyphase FIR utility

The module still ships a 24 kHz -> 16 kHz polyphase FIR decimator in
`resampler.rs`.

| Property | Value |
|----------|-------|
| Ratio | 3:2 |
| Filter | 18-tap Kaiser-windowed sinc |
| Phases | 3 |
| Taps per phase | 6 |
| Stopband attenuation | about -40 dB |

Why it remains useful:

- deterministic standalone downsampling for tests and experiments
- reference-quality anti-aliasing validation
- a reusable utility for callers that already hold 24 kHz mono PCM

The stateful path carries 17 samples of history across chunk boundaries so the
resampler can eliminate boundary transients when used outside the live drain
thread path.

## VAD and Session Lifecycle

### Adaptive VAD

The 16 kHz recognition branch applies an adaptive RMS-based VAD before audio is
pushed to Vosk.

| Parameter | Default | Role |
|-----------|---------|------|
| `ema_factor` | `4.0` | speech threshold multiplier over the noise floor |
| `alpha` | `0.05` | EMA smoothing factor for the silence-only noise estimate |
| `min_threshold` | `100` RMS | floor that prevents threshold collapse |
| `hangover_chunks` | `3` | keeps speech active for about 60 ms after RMS falls |

Threshold formula:

$$
threshold = \max(noise\_floor \times ema\_factor, min\_threshold)
$$

Design constraints:

- The 24 kHz fallback buffer always receives all audio, including silence.
- Silent 16 kHz chunks are skipped before `push_audio()` to reduce recognition
  cost and false partials.
- Partial-result polling is aligned with voiced chunks rather than wall-clock
  chunk count.

### All-silence sessions

If every 16 kHz chunk in a session is classified as silence, the orchestrator
still calls `end_session()` to clean up the backend handle and then returns
fallback instead of forcing the finalizer through an empty recognition path.

### Session timeout

The speech actor owns timeout enforcement. Each session carries a deadline, and
the actor's `select!` loop finalizes any session that exceeds the configured
timeout.

Current behavior:

- default timeout is settings-backed and applied when constructing
  `SpeechHandle`
- the timeout arm calls `on_ptt_release_async(true)`
- the timeout result is preserved and returned on the later explicit release,
  rather than being silently discarded
- `session_active.swap(false, Ordering::SeqCst)` guarantees that the timeout and
  explicit release paths cannot both finalize the same session

## Latency and Observability

The durable latency boundaries for speech instrumentation are:

1. PTT press ingress in `kiki-runtime`
2. audio capture and preroll in the runtime audio layer
3. speech-session ingest and local recognition in `kiki-speech`
4. finalization and dispatch in the speech dispatch path
5. UX surfacing through runtime session payloads

Current low-rot signals already available:

- `ptt_start_ms` and `ptt_end_ms` in runtime session payloads
- `recv_wait_ms` in the PTT event loop
- session-level `SessionMetrics`
- capture-drop counters from the runtime audio drain path

Recommended extension order when debugging latency regressions:

1. seed a monotonic `Instant` at PTT press in the runtime event loop
2. carry it through the speech active-session state
3. measure press-to-session-start, release-to-finalization,
   finalization-to-dispatch, and end-to-end elapsed time
4. extend `SessionMetrics` before adding UI-facing latency fields

Hot-path rule: avoid per-chunk timing unless the measurement is cheap enough to
preserve the callback and drain-thread constraints.

## Fixture-Based Recognition Testing

End-to-end speech fixtures should follow the same production orchestration path
used by live PTT sessions:

```text
WAV fixture -> orchestrator session start -> audio ingest -> finalization -> intent resolution
```

Practical guidance:

- Prefer Windows SAPI over `espeak-ng` when generating TTS fixtures for the
  small Vosk model.
- Keep fixtures at `24_000` Hz, mono, 16-bit PCM so the orchestrator exercises
  the same format assumptions as live audio.
- Favor phrases with at least three words unless a two-word brevity phrase is a
  deliberate coverage target.
- Expect out-of-vocabulary domain terms to fall through to fallback rather than
  local recognition.

These tests should validate the full pipeline, not just isolated recognizer
calls, so they catch grammar, buffering, and finalization regressions together.

## Related Docs

- [README.md](README.md)
- [architecture.md](architecture.md)
- [vosk-intent-recognizer.md](vosk-intent-recognizer.md)
- [../../docs/ipc/desktop-agent-audio.md](../../docs/ipc/desktop-agent-audio.md)
