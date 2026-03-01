# Context Bridge Module

## Purpose

WebSocket client connecting Launcher to Agent Service's audio server for PTT-gated audio streaming.

## Public API / Entry Points

**`BridgeClient` struct** — Main interface:
- `connect_ws()` — Async associated function, creates WS connection + writer actor
- `start_audio_streaming(preroll: Vec<u8>)` — Begin audio stream session
- `stop_audio_streaming()` — End stream (non-blocking, channel send)
- `shutdown()` — Cleanup: drop senders, abort writer task

## Architecture

**Persistent writer actor pattern**:
- Single task owns WebSocket write half exclusively (no shared mutex)
- Fed via control (`mpsc::Sender<WriterControl>`) + audio (`mpsc::Sender<AudioChunk>`) channels
- Session-based command routing for rapid PTT toggle safety
- Timeout guards on all WS send operations (5s) and connection (10s)
- On failure: writer exits, bridge marks disconnected, lazy-reconnect on next PTT press

## Dependencies

- `tokio` — Async runtime, mpsc channels
- `tokio-tungstenite` — WebSocket client
- `naval_aviation_core::transport::binary_audio` — Wire format encoding/decoding

## Related

- **Protocol Spec**: [Launcher-Agent Audio IPC](../../../docs/ipc/launcher-agent-audio.md)
- **Concurrency Deep Dive**: [PTT Audio Concurrency](../../../.context/ptt-audio-concurrency.md)
- **Parent Module**: PTT event loop in `src/ui-desktop/ptt/event_loop.rs`
