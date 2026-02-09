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

| Field | Type | Required | Description |
|-------|------|----------|-------------|
| `type` | `"transcript"` | yes | Message type discriminator |
| `text` | `string` | no | Transcript content. May be omitted on final done events (xAI sends `response.output_audio_transcript.done` without text). Core defaults to `""`. |
| `speaker` | `string` | no | Speaker role: `"pilot"` or `"jarvis"` |
| `is_final` | `boolean` | no | Whether transcription is complete for this turn |

**Example (delta):**
```json
{
  "type": "transcript",
  "text": "Texaco, Viper 1, request refuel",
  "speaker": "pilot",
  "is_final": false
}
```

**Example (final done — text may be omitted):**
```json
{
  "type": "transcript",
  "speaker": "jarvis",
  "is_final": true
}
```

### Audio Response Streaming
The Agent Service sends `audio_response` messages to stream synthesized voice audio to the Core for playback.

| Field | Type | Required | Description |
|-------|------|----------|-------------|
| `type` | `"audio_response"` | yes | Message type discriminator |
| `audio` | `string` | yes | Base64-encoded PCM16 mono audio at 24kHz. Empty string on final. |
| `sample_rate` | `number` | yes | Audio sample rate in Hz (always `24000`) |
| `is_final` | `boolean` | yes | `true` on the last message — triggers drain of remaining resampler buffer |
| `trace_id` | `string` | no | Correlation ID |

**Playback behavior on `is_final: true`:** The Core drains any remaining samples through the resampler (zero-padded) and lets the playback buffer play out naturally. It does **not** flush/discard buffered audio.

**Example (streaming delta):**
```json
{
  "type": "audio_response",
  "audio": "//NExAAiYAP4AAAA...",
  "sample_rate": 24000,
  "is_final": false
}
```

**Example (stream end):**
```json
{
  "type": "audio_response",
  "audio": "",
  "sample_rate": 24000,
  "is_final": true
}
```

## Invariants & Edge Cases
- **Port**: The Rust Core listens on the canonical WebSocket port `7200`.
- **Trace Correlation**: All request-response pairs MUST share the same `traceId`.
- **Reconnect Behavior**: The Agent Service should implement exponential backoff if the connection to the Core is dropped.
- **Port Conflicts**: If port `7200` is occupied, the Core will log an error and exit; it does not automatically hunt for open ports to ensure predictability.
