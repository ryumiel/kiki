# Speech Latency Instrumentation

This note captures the narrow implementation boundaries for measuring end-to-end PTT-to-dispatch latency across the runtime, speech, and UX layers.

## Why this stays in `.context`

This topic crosses crate boundaries, hot paths, and observability concerns. It is too implementation-specific for architecture or product specs, but it remains useful when instrumenting or debugging latency regressions.

## Current observability baseline

- Logging is initialized in `crates/kiki-core/src/logging.rs`, and most of the speech pipeline still emits through the `log` crate.
- `tracing` is present but lightly used; current call sites are narrow warnings rather than a span-based pipeline.
- Session-level speech metrics live in `crates/kiki-speech/src/metrics.rs`.
- Runtime UX payloads live in `crates/kiki-runtime/src/ux_events.rs` and already carry session timestamps plus capture-drop counters.

## Pipeline boundaries

### 1. PTT press ingress

- `crates/kiki-runtime/src/ptt/event_loop.rs`
- Split implementation under `crates/kiki-runtime/src/ptt/event_loop/`
- The press path already captures `ptt_start_ms` and is the cleanest place to seed an end-to-end `Instant`.

### 2. Audio capture and preroll

- `crates/kiki-runtime/src/audio/capture.rs`
- The drain thread, preroll capture, and capture-drop counters live here.
- Any per-chunk timing added here must stay cheap enough for callback-adjacent execution.

### 3. Speech session lifecycle

- `crates/kiki-speech/src/actor.rs`
- `crates/kiki-speech/src/orchestrator.rs`
- `crates/kiki-speech/src/session_state.rs`

Press and release oneshot round-trips, VAD-filtered ingest, partial polling, and timeout behavior all pass through this layer.

### 4. Finalization and dispatch

- `crates/kiki-speech/src/finalizer.rs`
- `crates/kiki-speech/src/ptt_dispatcher.rs`
- `crates/kiki-speech/src/dispatch.rs`

This is the boundary where recognition becomes `ToolRequest` execution, so finalization time and dispatch time should be measured separately.

### 5. UX surfacing

- `crates/kiki-runtime/src/ux_events.rs`
- `crates/kiki-runtime/src/ptt/event_loop/session.rs`

`PttSessionEndPayload` is the cleanest existing structure for surfacing coarse latency summaries to UI consumers.

## Existing timing and backpressure signals

- `recv_wait_ms` in the PTT event loop for channel wait time
- `ptt_start_ms` and `ptt_end_ms` in runtime session payloads
- `SessionMetrics.duration` plus chunk counts, silent-chunk counts, partial polls, and timeout flags
- Capture-drop counters from the runtime audio drain path

These signals are useful today, but they do not yet provide a stable per-hop latency breakdown.

## Recommended instrumentation plan

1. Seed a monotonic `Instant` on PTT press in the runtime event loop.
2. Carry that value through either `PttSessionState` or the speech-side active session state.
3. Capture at least four boundaries: press-to-session-start, release-to-finalization, finalization-to-dispatch, and total end-to-end elapsed time.
4. Extend `SessionMetrics` first, because it is already the durable logging surface.
5. Add UI-facing latency fields to `PttSessionEndPayload` only once there is a concrete consumer.

## Constraints

- Avoid high-overhead per-chunk timers in hot paths.
- Keep monotonic timing (`Instant`) separate from wall-clock UX timestamps.
- Prefer manual timing with `log::info!` over a partial `tracing` migration unless the repo is intentionally adopting a broader tracing stack.
- Do not blur crate ownership: runtime owns PTT and UX event boundaries, speech owns recognition lifecycle and dispatch timing.
