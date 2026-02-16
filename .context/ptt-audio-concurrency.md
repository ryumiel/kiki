# PTT Audio Bridge Concurrency

This document details the redesign of the PTT/audio pipeline to eliminate deadlocks and reduce transcription latency.

## The Deadlock Root Cause
Prior to the redesign, the WebSocket (WS) stream was protected by a `TokioMutex` shared between the background streaming task and the `stop_audio_streaming()` call.

1. **Streaming Task**: Acquired WS lock, called `ws.send().await`.
2. **Backpressure**: If `agent-service` was slow, the `.await` blocked while holding the lock.
3. **PTT Release**: `stop_audio_streaming()` attempted to acquire the same WS lock to send the final frame.
4. **Frozen Event Loop**: Because `stop_audio_streaming()` was called within the sequential PTT event loop while holding the `BridgeClient` lock, the entire loop froze.

## The Fix: Writer Actor Pattern
We eliminated the shared mutex by moving WS ownership to a dedicated **Writer Actor** (`src/ui-desktop/bridge/stream.rs`).

- **Single Ownership**: Only the `writer_loop` owns the WS sink.
- **Dual Channels**:
    - `control_tx`: High-priority commands (Start, FinalFrame).
    - `audio_tx`: Low-priority data (AudioChunks).
- **Biased Select**: The actor uses `tokio::select! { biased; ... }` to ensure control commands are processed before pending audio chunks.

## Session ID Pattern
Rapid PTT toggling could lead to "stale" audio chunks from an old session arriving at the writer after a new session started.

We introduced **Monotonic Session IDs**:
- Every `Start`, `Chunk`, and `FinalFrame` is tagged with a `u64` session ID.
- The `writer_loop` maintains a `current_session` variable.
- Chunks with mismatched IDs are silently dropped, preventing "audio bleeding" between PTT presses.

## Watch Channel for ActiveTx
Updating `ActiveTx` (identifying which radio is transmitting) originally required a `WorldModel` write lock. This created a circular dependency where PTT blocked on the model, and the model blocked on PTT events.

**Solution**: `tokio::sync::watch`
- The PTT handler holds a `watch::Sender<ActiveTx>`.
- `WorldModel` holds a `watch::Receiver<ActiveTx>`.
- Updates are non-blocking for the PTT loop, and the model always has the latest "live" state without needing a lock.

## Handler Ordering & Preroll
To minimize ASR clipping (e.g., "Chief..." becoming "...ief"), we reordered the `PttEvent::Pressed` handler in `src/ui-desktop/main.rs`:

1. **Immediate**: Start audio capture and play SFX (latency-critical).
2. **Concurrent**: Capture preroll buffer.
3. **Deferred**: Acquire `WorldModel` read lock and resolve channel context.
4. **Final**: Connect bridge and start streaming.

This ensures the preroll buffer starts filling the moment the button is touched, regardless of async contention.

## Pointers
- Deadlock Analysis: [.sisyphus/reports/ptt-audio-bridge-bugs.md](../.sisyphus/reports/ptt-audio-bridge-bugs.md)
- Writer Actor: `src/ui-desktop/bridge/stream.rs`
- Event Loop: `src/ui-desktop/main.rs`
- IPC Protocol: [docs/ipc/launcher-agent-audio.md](../docs/ipc/launcher-agent-audio.md)
