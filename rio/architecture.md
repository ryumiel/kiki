# Rio Architecture

## Data Flow
1. **Pilot Voice**: Captured from the desktop/runtime audio path and streamed to the current
   xAI Grok Realtime client.
2. **Transcript/Tool Call**: xAI returns a transcript or a function call representing an intent.
3. **Intent Handling**: The `RioCoordinator` maps the intent to a structured `tool_request`.
4. **IPC Dispatch**: The request is wrapped in an envelope and sent to the Core over WebSocket.
5. **Feedback Loop**: `tool_response` messages from the Core update the agent state and/or trigger TTS feedback.

## Key Decisions
- **Contract-First**: All IPC messages are validated against JSON schemas in [contracts/](../contracts/) using AJV before dispatch.
- **xAI Grok Realtime**: Chosen for low-latency, high-fidelity aviation intent recognition and natural TTS.
- **Decoupled Logic**: Intent recognition is isolated from transport logic to allow for easy testing and multiple input sources (voice/text).
- **Realtime directory is provider-agnostic**: `rio/src/realtime/` holds the xAI Realtime client
  today; the directory is named generically so additional OpenAI-compatible Realtime providers can
  sit alongside `xai-realtime.ts` without another rename.

## Non-obvious Constraints
- **Canonical Port**: Always connects to the Core on port `7200`.
- **Trace correlation**: All request-response pairs MUST share a `trace_id` for correlation.
- **Envelope Pattern**: All IPC messages must follow the `{ type, payload }` structure.

## Failure Modes & Observability
- **CORE_UNAVAILABLE**: Handled by `RioCoordinator` with exponential backoff reconnection.
- **XAI_DISCONNECTED**: xAI Realtime WebSocket drops are handled with automatic exponential backoff reconnection (3 s base, 1.5× multiplier, ±50% jitter, 30 s cap), matching the `RioCoordinator` pattern. Pilots receive synthetic transcript feedback during outages.
- **TIMEOUT**: Requests pending for >10s are automatically failed with a `TIMEOUT` reason.
- **LOW_CONFIDENCE**: Intents below the execution threshold are blocked and surfaced via the overlay.
- **Contract Mismatch**: Version checks during handshake prevent incompatible IPC communication.
