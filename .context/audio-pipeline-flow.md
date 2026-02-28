# Audio Pipeline Flow & Observability

This document describes the end to end journey of voice audio from the moment a pilot presses the PTT button to the final processing by the xAI Realtime API. It focuses on the instrumentation added to track session correlation and latency across the Rust and TypeScript boundary.

## Pipeline Flow
1. **PTT Press (Rust)**: The PTT event loop in `src/ui-desktop/main.rs` triggers audio capture.
2. **Audio Bridge (Rust)**: Chunks are gathered by the producer and sent to the writer actor in `src/ui-desktop/bridge/stream.rs`.
3. **IPC Wire**: Messages are sent over WebSocket, carrying a `session_id` and `ptt_start_ms` for correlation.
4. **Agent Service (TS)**: `agent-service/src/index.ts` receives the audio, correlates it with the active session, and streams it to xAI.
5. **xAI Realtime API**: The `xai-realtime.ts` adapter manages the upstream connection and handles response commits.

## Hop-by-Hop Log Points

### Hop 1: Rust Bridge
Instrumentation in `src/ui-desktop/bridge/stream.rs` tracks the lifecycle of the audio stream.

- **Session Start**: `[Bridge:sid=1] Session started: preroll=4096B channel=ATC`
- **Session End**: `[Bridge:sid=1] Session ended: chunks_sent=45 final_frame=1024B`
- **Connection Status**: `[Bridge] Writer installed, connection active`
- **Producer Lifecycle**: `[Bridge:sid=1] Audio producer started`

### Hop 2: Agent Service Ingest
The agent service logs receipt of audio and calculates the ingestion delay.

**Milestone Logs** (always visible):
- **PTT Start**: `[Audio:sid=1] PTT start received (Δ=12ms from PTT press)`
- **First Audio**: `[Audio:sid=1] First audio Δ=45ms` (fires once per PTT press, inside `!pttActive && !isLast` guard)
- **Transcript FINAL**: `[Transcript FINAL] "request vectors" (Δ=450ms)` (only logs final transcripts with Δ)
- **PTT End**: `[Audio:sid=1] PTT end: chunks=45 totalBytes=144000 audioSent=true Δ=1200ms`
- **Response Complete**: `[Agent] Response complete (Δ=2100ms)` (fires once when xAI response finishes)

**Debug Logs** (suppressed by default, re-enabled with `JARVIS_DEBUG=1`):
- **Audio Chunk**: `[Audio:sid=1] onAudio: buf=3200B isLast=false pttActive=true audioSent=true Δ=450ms` (fires ~50x/sec, use `console.debug`)

### Hop 3: xAI Realtime API
The upstream integration logs connectivity issues and state changes.

- **Send Failure**: `[xAI] Send dropped: type=input_audio_buffer.append ws=readyState=1`
- **Commit State**: `[xAI] commitAndRespond: isResponding=false pendingCommit=true`
- **Response Done**: `[xAI] response.done: status=completed`

## Session Correlation
The system uses a two part key for tracking audio sessions across the process boundary:
1. `session_id`: A monotonic `u64` counter incremented on every PTT press in the Rust Core.
2. `ptt_start_ms`: A UTC timestamp (milliseconds) captured at the exact moment of the PTT event.

These fields are transmitted in the `PttStartMessage` and all subsequent `AudioChunk` messages. The Agent Service uses them to calculate end to end latency and ensure audio from stale PTT sessions is discarded if it arrives out of order.

## Latency Tracking
The `Δ` value in Agent Service logs represents the time elapsed since the physical PTT press.

- **Ingest Latency**: Measured when the `PttStart` message arrives at the Agent.
- **Data Latency**: Measured for each audio chunk as it flows through the ingest handler.

## Diagnostic Playbook

| Symptom | Log Pattern to Check |
|---------|---------------------|
| No audio reaching agent | `[Bridge:sid=X] Session started` (Rust) vs `[Audio:sid=X] PTT start` (TS) |
| High latency | `Δ=...ms` in milestone logs (`[Audio:sid=X] First audio`, `[Transcript FINAL]`, `[Agent] Response complete`) |
| Audio dropped by agent | `[Audio:sid=X] Rejected: client=false` or `xAI not connected` |
| Upstream drops | `[xAI] Send dropped` in agent service logs |
| Producer failures | `[Bridge:sid=X] Audio producer exited` before session end |
| Need detailed per-frame logs | Enable debug mode: `JARVIS_DEBUG=1 npm run dev` (re-enables `console.debug` logs like `[Audio:sid=X] onAudio: buf=...`) |
| Chunks lost before recognition | Check `capture_drops=<N>` in `[speech::metrics]` log — non-zero means the cpal drain thread's `try_send` was backpressured |
| Recognition backend starved | Check `ingest_drops=<N>` in `[speech::metrics]` log — non-zero means `AudioIngestWorker` queue was full (oldest chunks evicted) |
| Vosk push errors | Check `dropped=<N>` in `[speech::metrics]` log — non-zero means `push_audio()` returned errors |

## Pointers
- Rust Bridge: `src/ui-desktop/bridge/stream.rs`
- Agent Audio Ingest: `agent-service/src/index.ts`
- xAI Integration: `agent-service/src/livekit/xai-realtime.ts`
- IPC Protocol: [docs/ipc/launcher-agent-audio.md](../docs/ipc/launcher-agent-audio.md)
- Concurrency Design: [.context/ptt-audio-concurrency.md](ptt-audio-concurrency.md)
