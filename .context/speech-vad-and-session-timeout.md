# Speech VAD Pre-Filter and Session Timeout — Deep Dive

> **Source files:** `src/core/speech/vad.rs`, `src/core/speech/metrics.rs`, `src/core/speech/orchestrator.rs`, `src/core/speech/session_state.rs`, `src/core/speech/actor.rs`
> **Related docs:** `src/core/speech/architecture.md`, `.context/audio-pipeline-flow.md`

---

## Adaptive VAD Pre-Filter (R2)

### Purpose

The Voice Activity Detection (VAD) pre-filter prevents silent audio chunks from being pushed to the Vosk recognition engine. Microphones continuously output low-level noise even when the user is not speaking. Without filtering, this noise reaches Vosk on every PTT press, consuming CPU cycles and potentially causing spurious partial matches.

### Placement in the Pipeline

The VAD check is applied **after** `push_chunk_24k` but **before** `push_audio`:

```
24 kHz audio chunk arrives
        │
        ▼
AudioDualBuffer::push_chunk_24k()   ← always receives ALL audio (for fallback buffer)
        │
        ▼
AudioDualBuffer::take_16k_chunks()  ← yields resampled 16 kHz chunks
        │
        ▼
VadState::process() → VadDecision { is_silence, rms }
    is_silence=true  → session.total_silent_chunks += 1; continue (skip push_audio)
    is_silence=false → push_audio() → Vosk engine
```

This placement is intentional:

- The 24 kHz ring buffer receives **all** audio including silence, ensuring that fallback audio sent to the Agent Service is complete.
- Vosk only receives **voiced** chunks, reducing unnecessary CPU usage and avoiding noise-induced partial transcripts.
- `chunks_since_poll` (which gates partial result polling) is **not** incremented for silent chunks, so the polling interval stays consistent with actual voice activity.

### Adaptive Threshold Algorithm

The threshold is computed dynamically by `VadState` (in `vad.rs`) using an Exponential Moving Average (EMA) of per-chunk RMS energy:

```
threshold = max(noise_floor × ema_factor, min_threshold)
```

**`VadState` parameters (defaults):**

| Parameter | Default | Description |
|---|---|---|
| `ema_factor` | 4.0 | Multiplier: speech when RMS > 4× noise floor |
| `hangover_chunks` | 3 | ~60 ms hold after voice drops below threshold |
| `alpha` (EMA) | 0.05 | Smoothing; ~20-chunk time constant |
| `min_threshold` | 100 RMS | Floor; prevents near-zero threshold in silence |

**EMA update rule (silence only):**
```
noise_floor = alpha * rms + (1 - alpha) * noise_floor
```
The EMA is only updated during silent chunks so voiced audio does not inflate the noise estimate.

**Hangover timer:** When RMS drops below threshold, the hangover counter is decremented over the next `hangover_chunks` frames. Chunks within the hangover window are treated as voiced. This prevents trailing consonants and word endings from being clipped.

**Typical RMS ranges for 16-bit headset audio:**

| Signal | RMS range |
|---|---|
| Mic self-noise / quantisation floor | 10–50 |
| Ambient cockpit noise (quiet) | 50–150 |
| Loud ambient / engine noise | 200–600 |
| Normal speech | 2000–10000 |

With `ema_factor = 4.0` and a quiet room noise floor of ~50 RMS, the effective threshold is ~200 RMS — well below speech levels. In a louder cockpit (noise floor ~200), the threshold adapts to ~800 RMS automatically.

**Calibration:** Trace logging at `[speech::vad] chunk skipped: rms=… threshold=…` shows the real-time threshold. If speech is being cut off, consider reducing `ema_factor` (e.g., 3.0) or increasing `hangover_chunks` (e.g., 5).

### All-Silence Short-Circuit

When **every** 16 kHz chunk in a PTT session was silent (`total_chunks > 0 && total_silent_chunks == total_chunks`), the orchestrator short-circuits finalization:

```rust
if session.total_chunks > 0 && session.total_silent_chunks == session.total_chunks {
    let _ = self.backend.end_session(session.handle).await;
    return RecognitionResult::Fallback;
}
```

Key design decisions:
- `end_session()` is always called to clean up the Vosk session handle. Skipping it would leak resources in `VoskInProcess`.
- Returns `RecognitionResult::Fallback` (not a new variant). This avoids cascading changes to the Tauri command layer and frontend — an all-silence PTT press is indistinguishable from a no-match at the dispatch level.
- `total_chunks == 0` (zero audio pushed) does **not** trigger the all-silence guard; it falls through to normal finalization, which produces an empty transcript → Unknown outcome → Fallback.

### Observability

`SessionMetrics` captures:
- `total_chunks` — all 16 kHz chunks produced by the resampler
- `silent_chunks_skipped` — chunks rejected by the adaptive VAD (`total_silent_chunks`)
- `dropped_chunks` — chunks where `push_audio` returned an error (Vosk backend)
- `dropped_capture_chunks` — chunks lost at the cpal callback `try_send` boundary
- `dropped_ingest_chunks` — chunks dropped at `AudioIngestWorker` queue overflow
- `outcome: SessionOutcome::AllSilence` — set when the all-silence short-circuit fires

Log line format (at `info!`):
```
[speech::metrics] session=<uuid> duration=<N>ms outcome=AllSilence chunks=<N> silent=<N> dropped=0 capture_drops=0 ingest_drops=0 polls=0
```

---

## Session Timeout (R1)

### Purpose

A recognition session begins on PTT press and ends on PTT release. If the PTT release event is missed (driver crash, USB disconnect, software bug) or the user holds PTT for an extremely long time, the session becomes stuck. A stuck session blocks all subsequent PTT presses (the actor ignores press events while a session is active) and holds a Vosk session handle open indefinitely.

The session timeout auto-finalizes any session that exceeds `SESSION_TIMEOUT = 20` seconds.

### Design

The timeout is managed by the **actor** (`run_actor()` in `actor.rs`), not the orchestrator. The actor maintains a `timeout_deadline: Option<tokio::time::Instant>`:

- Set to `Some(now + 20s)` when a session starts (PTT press succeeds)
- Cleared to `None` on PTT release, test stop, or shutdown

The actor's `select!` loop includes a `sleep_until` arm:

```rust
() = &mut sleep_fut, if timeout_deadline.is_some() => {
    if session_active.swap(false, Ordering::SeqCst) {
        warn!("[speech::actor] session timeout after {:?}", SESSION_TIMEOUT);
        let result = orchestrator.on_ptt_release_async().await;
        let _ = partial_tx.send(None);
        drop(result);
    }
    timeout_deadline = None;
}
```

### Timeout-vs-Release Race Condition

A race condition exists when PTT release and the 20-second timeout fire nearly simultaneously:

```
t=19.999s  PTT release arrives at actor channel
t=20.000s  sleep_fut fires in select!
           Both want to call on_ptt_release_async()
```

Without a guard, both could call `on_ptt_release_async()`, which would attempt to finalize an already-finalized session — causing a double `end_session()` call and potentially a panic or use-after-free in Vosk.

**Guard mechanism:** `session_active` is an `Arc<AtomicBool>` shared between the actor and callers. `swap(false, Ordering::SeqCst)` atomically sets it to `false` and returns the old value. Only the first winner (the one that swaps `true → false`) proceeds with finalization. The second finds `false` and skips.

```
Release arm:  session_active.swap(false) → true  → proceeds
Timeout arm:  session_active.swap(false) → false → skips
```

Or vice versa — exactly one wins, regardless of scheduling order.

### Why 20 Seconds

The timeout value is generous by design:

| Scenario | Typical duration |
|---|---|
| ATC radio call | 1–3 seconds |
| Carrier landing clearance | 2–5 seconds |
| Parameter capture (tune radio) | 3–8 seconds |
| Maximum realistic PTT press | ~10 seconds |

20 seconds covers all realistic scenarios with significant margin while still bounding the worst-case stuck-session duration. The value is a named constant (`SESSION_TIMEOUT`) so it can be promoted to a configurable setting later without changing call sites.

### Tauri Event (Future)

The plan calls for emitting a `session-timeout` Tauri event to the frontend UI when a timeout occurs, allowing the UI to clear the stale partial transcript indicator. This is noted as a TODO in the actor's timeout arm. The metrics `SessionOutcome::Timeout` is already defined in `metrics.rs` for this purpose.

### Observability

On timeout, the actor logs:
```
WARN [speech::actor] session timeout after 20s
```

The metrics outcome will be `SessionOutcome::Timeout` (set by the orchestrator when finalization is triggered by the timeout path).

---

## Failure Modes

| Scenario | Behavior |
|---|---|
| All-silence PTT press | Short-circuit to `Fallback` after `end_session()` |
| Speech below adaptive threshold | May skip voiced chunks if `ema_factor` is too high; reduce multiplier or increase mic gain |
| PTT release missed (driver crash) | Timeout fires at 20s, finalizes session |
| Release + timeout race | `swap(false)` atomic guard, exactly one finalizes |
| Vosk session leaks (pre-timeout) | Prevented: `end_session()` always called on short-circuit |
| Zero audio pushed | Normal finalization; empty transcript → Unknown → Fallback |
