# Core-Agent IPC

## Purpose
The Core-Agent IPC facilitates bidirectional communication between the **Rust Core** (local system orchestrator) and the **Agent Service** (Node.js/TypeScript intelligence layer). It handles tool execution requests, real-time DCS telemetry, voice transcripts, and UI overlay updates.

## Contract(s)
Message structures are governed by JSON schemas in `contracts/`. Do not restate fields here; refer to the authoritative schemas:
- [Tool Request](../../contracts/tool-request.schema.json)
- [Tool Response](../../contracts/tool-response.schema.json)
- [Overlay Payload](../../contracts/overlay-payload.schema.json)
- [Audio Response](../../contracts/audio-response.schema.json)

## Message Types
- **tool_request**: Sent by the Agent Service to request a system action (e.g., "Reset Seat", "Toggle Overlay"). Payload: [ToolRequest](../../contracts/tool-request.schema.json).
- **tool_response**: Sent by the Core to acknowledge or return results of a tool execution. Payload: [ToolResponse](../../contracts/tool-response.schema.json).
- **overlay**: Sent by the Core to update the desktop/VR overlay state (e.g., comm cards, checklist progress). Payload: [OverlayPayload](../../contracts/overlay-payload.schema.json).
- **transcript**: Sent by the Agent Service to relay voice transcription. Includes optional `speaker` (e.g., "pilot", "rio") and `isFinal` (boolean) fields to indicate speaker role and whether transcription is complete.
- **audio_response**: Sent by the Core to stream audio feedback to the Agent Service. Payload: [AudioResponse](../../contracts/audio-response.schema.json). Contains base64-encoded audio, sample rate, finality flag, and optional trace ID for correlation.

## Sequences

### Tool Execution
1. Agent Service sends a `tool_request` with a unique `traceId`.
2. Core processes the request (e.g., interacting with DCS-BIOS).
3. Core returns a `tool_response` with the matching `traceId`.

**Example:**
```json
// Tool Request (Agent -> Core)
{
  "type": "tool_request",
  "payload": {
    "version": "1.0.0",
    "intent": "reset_seat",
    "contextId": "voice",
    "traceId": "550e8400-e29b-41d4-a716-446655440000",
    "timestamp": "2026-02-05T12:00:00.000Z",
    "payload": {}
  }
}

// Tool Response (Core -> Agent)
{
  "type": "tool_response",
  "payload": {
    "version": "1.0.0",
    "executed": true,
    "traceId": "550e8400-e29b-41d4-a716-446655440000",
    "timestamp": "2026-02-05T12:00:01.000Z"
  }
}
```

### Overlay Streaming
The Core broadcasts `overlay` messages to update the UI state based on system events or agent output.

**Example:**
```json
// Overlay Update (Core -> UI)
{
  "type": "overlay",
  "payload": {
    "version": "1.0.0",
    "kind": "subtitle",
    "text": "Jarvis, contact the tanker",
    "severity": "info",
    "traceId": "550e8400-e29b-41d4-a716-446655440000"
  }
}
```

### Transcript Streaming
The Agent Service sends `transcript` messages to relay voice transcription with optional speaker and finality information.

**Example:**
```json
// Transcript (Agent -> Core)
{
  "type": "transcript",
  "text": "Texaco, Viper 1, request refuel",
  "speaker": "pilot",
  "isFinal": true
}
```

### Audio Response Streaming
The Core sends `audio_response` messages to stream audio feedback (e.g., synthesized voice responses) to the Agent Service.

**Example:**
```json
// Audio Response (Core -> Agent)
{
  "type": "audio_response",
  "audio": "//NExAAiYAP4AAAA...",
  "sampleRate": 24000,
  "isFinal": false,
  "traceId": "550e8400-e29b-41d4-a716-446655440000"
}
```

## Invariants & Edge Cases
- **Port**: The Rust Core listens on the canonical WebSocket port `7200`.
- **Trace Correlation**: All request-response pairs MUST share the same `traceId`.
- **Reconnect Behavior**: The Agent Service should implement exponential backoff if the connection to the Core is dropped.
- **Port Conflicts**: If port `7200` is occupied, the Core will log an error and exit; it does not automatically hunt for open ports to ensure predictability.
