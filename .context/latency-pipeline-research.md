# Latency Pipeline Research — PTT-to-Dispatch

Context gathered for implementing end-to-end latency measurement and budgeting.

---

## 1. Current Tracing/Logging Infrastructure

### Dependencies
- **`log` (0.4)** — primary logging crate used everywhere. All modules use `log::info!`, `log::warn!`, `log::error!`, `log::debug!`.
- **`env_logger` (0.11)** — log backend, initialized in `src/core/logging.rs` via `init_logging()`. Format: message-only (no timestamps from env_logger itself).
- **`tracing` (0.1.44)** — listed in `Cargo.toml` but **barely used**. Only 2 call sites: `tracing::warn!()` in `speech/worker.rs` and `adapters/vaicom/jester/mod.rs`. No `tracing-subscriber` dependency. No `#[instrument]` attributes anywhere in the codebase.
- **Launcher (`launcher/src-tauri/Cargo.toml`)**: depends on `log` only, no `tracing`.

### Key Takeaway
The project uses **`log` crate, not `tracing` spans**. The `tracing` dep exists but is vestigial. Any instrumentation should either:
1. Add `tracing-subscriber` and bridge `log` → `tracing` (bigger lift), or
2. Use `std::time::Instant` based manual span timing with `log::info!` emissions (matches existing patterns).

---

## 2. Pipeline Hops and Key Function Boundaries

### Hop 1: PTT Press Event Received
- **File**: `src/ui-desktop/ptt/event_loop.rs`
- **Function**: `run_ptt_event_loop()` (line 56) — main loop, receives `PttEvent` from `ptt_handler.get_event_rx()`
- **Existing timing**: `recv_started_at = Instant::now()` / `recv_wait = recv_started_at.elapsed()` — already measures channel wait time (logged as `recv_wait_ms`)
- **Key timestamp**: `ptt_start_ms = utc_timestamp_epoch_ms()` — wall-clock epoch ms captured in press handler

### Hop 2: Audio Capture Start + Preroll
- **File**: `src/ui-desktop/ptt/event_loop.rs`, `handle_ptt_pressed()` (line 140)
- **Key ops**: `audio_capture.drain_pending_chunks()`, `audio_capture.on_ptt_press()` (returns preroll samples)
- **No timing** on drain/preroll today

### Hop 3: SpeechHandle.press()
- **File**: `src/core/speech/actor.rs`, `SpeechHandle::press()` (line 115)
- **Mechanism**: Sends `ControlCommand::Press` to actor via `mpsc::channel(32)`, awaits `oneshot` reply
- **Actor processes in**: `run_actor()` (line 296), `ControlCommand::Press` arm, calls either `start_structured_session()` or legacy path
- **Returns**: `PttPressOutcome::SessionStarted { recipient_class, session_id }` on success
- **No timing** on press→response round-trip

### Hop 4: Audio Chunks via Drain Thread
- **File**: `src/ui-desktop/audio/capture.rs`
- **Drain thread** (line 447): named `"audio-drain"`, reads from lock-free SPSC ring (`HeapRb<f32>`), resamples to 24kHz + 16kHz, sends via `mpsc::try_send()`
- **Drop counters**: `dropped_drain_chunks` (24kHz), `dropped_drain_chunks_16k` (16kHz), `dropped_spsc_samples` (per-sample)
- **Wake latency**: CPAL callback calls `drain_thread_handle.unpark()`, drain thread uses `park_timeout(5ms)`
- **No timing** on chunk propagation latency

### Hop 5: Vosk Recognition (Orchestrator)
- **File**: `src/core/speech/orchestrator.rs`
- **Audio ingestion**: `on_audio_chunk_16k_async()` (line 224) — VAD + push to backend + partial polling
- **Session start timing**: `session_start_instant = Some(Instant::now())` — used for elapsed calcs in partial polling
- **No latency tracking** for individual push_audio calls or partial polling durations

### Hop 6: PTT Release + Finalization
- **File**: `src/core/speech/orchestrator.rs`, `on_ptt_release_async()` (line 248)
- **Captures metrics**: `SessionMetrics::capture(&session)` before destructuring, then `pending.finalize(outcome, timed_out)`
- **Existing `SessionMetrics`** (file `metrics.rs`): duration, total_chunks, silent_chunks, dropped counts, partial_poll_count, swap flags, timed_out. **Duration = session_start to PTT release** (not end-to-end).

### Hop 7: SessionFinalizer
- **File**: `src/core/speech/finalizer.rs`, `SessionFinalizer` (line 43)
- **Borrowed context struct**: `finalize_command_session()`, `finalize_parameter_session()`
- **Calls**: `backend.end_session(handle)` → `RecognitionOutcome` → resolve intent → `RecognitionResult`
- **No timing** on finalization path

### Hop 8: PttDispatcher.dispatch()
- **File**: `src/core/speech/ptt_dispatcher.rs`, `PttDispatcher::dispatch()` (line 63)
- **Calls**: `build_dispatch_payload()` → `dispatch_tool_request()` → `IntentExecutor::execute()`
- **Lock ordering**: acquires `world_model.read()` then drops, acquires `core_runtime.write()`
- **No timing** on dispatch round-trip

### Hop 9: PTT Release Event Loop Orchestration
- **File**: `src/ui-desktop/ptt/event_loop.rs`, `handle_ptt_released()` (line 527)
- **Sequence**: `speech_handle.set_capture_drops()` → `speech_handle.release()` → `dispatcher.dispatch()` → `emit_recognition_ux_events()` → `PttSessionEndPayload`
- **Existing**: `ptt_end_ms = utc_timestamp_epoch_ms()` captured at the top
- **No end-to-end latency** calculation (ptt_end_ms - ptt_start_ms would approximate session time, but this doesn't decompose into sub-hop latencies)

---

## 3. Existing Metrics and Timing Code

### `SessionMetrics` (src/core/speech/metrics.rs)
The most complete existing timing. Fields:
```rust
pub struct SessionMetrics {
    pub session_id: String,
    pub duration: Duration,          // session_start → PTT release
    pub outcome: SessionOutcome,
    pub total_chunks: u32,
    pub silent_chunks_skipped: u32,
    pub dropped_chunks: u32,
    pub dropped_capture_chunks: u32,
    pub dropped_16k_capture_chunks: u32,
    pub partial_poll_count: u32,
    pub grammar_swap_attempted: bool,
    pub grammar_swap_succeeded: bool,
    pub timed_out: bool,
}
```
Logged via `metrics.log()` → `log::info!("[speech::metrics] session=... duration=...ms ...")`.

### `PttSessionEndPayload` (src/ui-desktop/ux_events.rs)
Already carries per-session data to the frontend:
```rust
pub struct PttSessionEndPayload {
    pub kind: &'static str,
    pub observed_at: String,
    pub session_id: String,
    pub channel: String,
    pub ptt_end_ms: u64,
    pub timed_out: bool,
    pub dropped_chunks: Option<u32>,
    pub dropped_16k_chunks: Option<u32>,
}
```

### `AudioBackpressurePayload`
Real-time backpressure info with delta/cumulative drop counts.

### Event Loop Timing
- `recv_wait_ms` — time the event loop spent blocking on channel recv (logged but not surfaced)
- `ptt_start_ms` / `ptt_end_ms` — wall-clock epoch timestamps (available in begin/end payloads)

---

## 4. Data Structures That Could Carry Latency Info

### Best candidates for extension:

1. **`SessionMetrics`** — natural home for per-hop timing breakdown. Add fields like:
   - `press_to_session_start_ms: u64` (PTT press → Vosk session opened)
   - `release_to_finalization_ms: u64` (PTT release → end_session complete)
   - `finalization_to_dispatch_ms: u64` (end_session → tool_request executed)
   - `total_e2e_ms: u64` (PTT press → dispatch complete)

2. **`PttSessionEndPayload`** — already surfaced to UI. Could add:
   - `latencyMs: u64` (total press→dispatch end-to-end)
   - Sub-phase breakdown fields

3. **New `LatencyBudget` struct** — created at PTT press, passed through pipeline, finalized at dispatch:
   ```rust
   struct LatencyBudget {
       press_at: Instant,
       session_started_at: Option<Instant>,
       release_at: Option<Instant>,
       finalized_at: Option<Instant>,
       dispatched_at: Option<Instant>,
   }
   ```

---

## 5. Patterns to Follow

### Logging
- All pipeline modules use `log::info!()` / `log::warn!()` with `[module_prefix]` convention
- Timestamps formatted via `utc_timestamp_ms()` → chrono RFC 3339 millis
- Pipeline logs use `[{timestamp}]` prefix for grep-ability

### UX Events
- `UxEventSink` trait (send+sync) — abstracts Tauri `AppHandle::emit()` for testability
- `CollectingEventSink` exists for tests
- All payloads are `#[derive(Serialize)]` with `camelCase` serde renames
- Emitted via `emit_ux_event(channel, serde_json::to_value(...))` — fire-and-forget

### Metrics
- `SessionMetrics::capture()` takes snapshot from `ActiveSession` before destructure
- `PendingMetrics::finalize()` adds final outcome
- Single `metrics.log()` call at `info` level

### Actor Pattern
- Commands sent via `mpsc::Sender<ControlCommand>`, replies via `oneshot`
- Single-threaded tokio runtime for the actor (enforced by `debug_assert!`)
- Fire-and-forget for some commands (`SetCaptureDrops` uses `try_send`)

---

## 6. Recommended Instrumentation Points

| Hop | Location | What to Measure |
|-----|----------|----------------|
| 1 | `run_ptt_event_loop` match arm | `Instant::now()` at press arrival (already has `recv_wait`) |
| 2 | `handle_ptt_pressed` | Time drain + preroll capture |
| 3 | `SpeechHandle::press()` | Round-trip time for oneshot response |
| 4 | Drain thread inner loop | Per-chunk propagation latency (caution: hot path) |
| 5 | `on_audio_chunk_16k_async` | Accumulate total ingest time across chunks |
| 6 | `SpeechHandle::release()` | Round-trip time for oneshot response (includes hops 7-8) |
| 7 | `SessionFinalizer::finalize_*` | `end_session` call duration |
| 8 | `PttDispatcher::dispatch()` | `build_payload` + `dispatch_tool_request` time |
| 9 | `handle_ptt_released` post-dispatch | Total press→dispatch elapsed |

### Critical Design Decision
The `Instant` must be created at PTT press and **threaded through** to PTT release for end-to-end measurement. Current options:
- Store in `PttSessionState` (already present as a mutable variable in the event loop)
- Add to `ActiveSession` (already has `started_at: Instant`)
- Pass through the `SpeechHandle` actor via a new field

### Surfacing to UI
Extend `PttSessionEndPayload` with optional latency fields. The `UxEventSink` pattern and existing serialization infra handle this cleanly. The UI already consumes `ptt-session` events.
