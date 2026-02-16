# Core-Agent IPC

## Purpose
The Core-Agent IPC facilitates bidirectional communication between the **Rust Core** (local system orchestrator) and the **Agent Service** (Node.js/TypeScript intelligence layer). It handles tool execution requests, real-time DCS telemetry, voice transcripts, and UI overlay updates.

## Contract(s)
Message structures are governed by JSON schemas in `contracts/`. Do not restate fields here; refer to the authoritative schemas:
- [Tool Request](../../contracts/tool-request.schema.json)
- [Tool Response](../../contracts/tool-response.schema.json)
- [Overlay Payload](../../contracts/overlay-payload.schema.json)
- [Unified State](../../contracts/unified-state.schema.json)
- [Stream Frame](../../contracts/stream-frame.schema.json)
- [Audio Response (DEPRECATED FOR IPC)](../../contracts/audio-response.schema.json)

## Message Types
- **handshake**: Sent by both Core and Agent Service at connection start to negotiate protocol version and identify role. Contains `version` (contract version) and `role` ("core" or "agent").
- **tool_request**: Sent by the Agent Service to request a system action (e.g., "Reset Seat", "Toggle Overlay"). Payload: [ToolRequest](../../contracts/tool-request.schema.json).
- **tool_response**: Sent by the Core to acknowledge or return results of a tool execution. Payload: [ToolResponse](../../contracts/tool-response.schema.json).
- **overlay**: Sent by the Core to update the desktop/VR overlay state (e.g., comm cards, checklist progress). Payload: [OverlayPayload](../../contracts/overlay-payload.schema.json).
- **transcript**: Sent by the Agent Service to relay voice transcription. Includes optional `speaker` (e.g., "pilot", "rio") and `isFinal` (boolean) fields to indicate speaker role and whether transcription is complete.
- **audio_data**: Sent by the Agent Service to stream synthesized voice audio to the Core. Uses binary WebSocket frames. See [Audio Response Streaming](#audio-response-streaming) for the binary frame specification. **Note**: Legacy JSON `audio_response` is deprecated in favor of binary frames.
- **health**: Sent by the Agent Service to the Core as a periodic keepalive probe. Contains `timestamp` field.
- **health_ack**: Sent by the Core in response to a `health` message. Contains matching `timestamp` field.
- **agent_status**: Sent by the Agent Service to report its operational state (e.g., "ready", "processing", "error"). Contains `state` field with status string.

## Sequences

### Handshake Sequence
1. Core sends `handshake` with `version` and `role: "core"`.
2. Agent Service receives and validates version; sends `handshake` with `role: "agent"`.
3. Core validates Agent version and role; connection is established. If version mismatch, connection is terminated.

### Tool Execution
1. Agent Service sends a `tool_request` with a unique `traceId`.
2. Core processes the request (e.g., interacting with DCS-BIOS).
3. Core returns a `tool_response` with the matching `traceId`.

**Bypass & Contexts:**
- `contextId: "voice"`: Default path for agent-driven intents; undergoes full gating (radio selection, frequency, recipient availability).
- `contextId: "cli"`: Bypass path used by the Core CLI; skips most gating checks for debugging.

**Blocked Reasons:**
If execution fails due to gating, the `tool_response` will include a `reason` code. See [Blocked Reasons](../../contracts/blocked-reasons.json) for the full list of canonical codes.

**Example:**
```json
// Tool Request (Agent -> Core)
{
  "type": "tool_request",
  "payload": {
    "version": "1.0.0",
    "intent": "COMMS.TANKER_REQUEST_REFUEL",
    "contextId": "voice",
    "traceId": "550e8400-e29b-41d4-a716-446655440000",
    "timestamp": "2026-02-05T12:00:00.000Z",
    "payload": {
      "recipient": "Texaco",
      "input": "1"
    }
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

> **Note:** The Core stores received transcripts in a `TranscriptBuffer` (ring buffer, capacity 500).
> Both Agent-originated transcripts and in-game radio messages (via VAICOM events)
> are stored and queryable via `GET /v1/transcripts`. See [transcripts-response.schema.json](../../contracts/transcripts-response.schema.json).

**Example (final done — text may be omitted):**
```json
{
  "type": "transcript",
  "speaker": "jarvis",
  "is_final": true
}
```

### Audio Response Streaming
The Agent Service sends synthesized voice audio to the Core using **binary WebSocket frames** (`Message::Binary`). Non-audio messages continue using JSON text frames.

#### Binary Frame Layout

Audio frames consist of a 6-byte fixed header followed by raw PCM16 payload.

| Offset | Size | Field       | Type | Description |
|--------|------|-------------|------|-------------|
| 0      | 1    | msg_type    | u8   | `0x01` = audio_data |
| 1      | 4    | sample_rate | u32  | Audio sample rate in Hz (always `24000`), little-endian |
| 5      | 1    | flags       | u8   | bit 0: `is_final`, bits 1-7: reserved (0) |
| 6      | N    | payload     | [u8] | Raw PCM16 little-endian mono samples |

- **msg_type**: Always `0x01` for Agent -> Core audio.
- **is_final**: Bit 0 of the flags byte. When set to `1`, it signals the end of the response and triggers the Core to drain the remaining resampler buffer.
- **Payload**: Raw bytes. An empty payload is valid when `is_final` is set.

**Example Frame (Hex):**
```
01 C0 5D 00 00 01  [PCM16 BYTES...]
│  │           │
│  │           └─ Flags: 0x01 (is_final=true)
│  └─ Sample rate: 0x00005DC0 = 24000 (u32 LE)
└─ Message type: 0x01 (audio_data)
```

## SSE State Streaming

The Core provides a high-efficiency state and telemetry stream using Server-Sent Events (SSE). This is separate from the bidirectional tool IPC.

| Channel | Protocol | Port | Purpose |
|---------|----------|------|---------|
| **Tool IPC** | WebSocket | 7200 | Bidirectional command execution and transcripts |
| **State Stream**| SSE | 7201 | Unidirectional high-frequency state updates |

### SSE Endpoint: `GET /v1/stream`

The stream is organized into **lanes** (SSE `event` types). Each event contains a JSON [StreamFrame](../../contracts/stream-frame.schema.json).

#### Lanes
- **telemetry**: High-frequency (4Hz) kinematic and flight phase updates.
- **state**: Differential updates to the cockpit state (DCS-BIOS) or communications context (VAICOM).
- **event**: Discrete system or game events (e.g., mission start, landing detected).
- **status**: Source connection health and epoch changes.

### Reconnection and History
The Core maintains a small ring buffer of recent frames. Clients can reconnect without losing data by providing the `Last-Event-ID` HTTP header.

- If the requested ID is in the buffer, the Core replays all frames since that ID.
- If the requested ID is too old or unknown, the Core sends a `resync_required` status frame, indicating the client should fetch the full state from `GET /v1/state`.

### Example Stream Frame
```json
{
  "type": "telemetry",
  "schemaVersion": "1.0.0",
  "seq": 1234,
  "snapshotSeq": 42,
  "observedAt": "2026-02-15T12:00:00.001Z",
  "sourceEpoch": {
    "dcsBios": 7,
    "vaicom": 3,
    "dcsLua": 0
  },
  "payload": {
    "kinematics": {
      "indicated_airspeed_kt": 350.5,
      "altitude_ft": 15000.0
    }
  }
}
```

## Invariants & Edge Cases

- **Port**: The Rust Core listens on the canonical WebSocket port `7200`.
- **Trace Correlation**: All request-response pairs MUST share the same `traceId`.
- **Reconnect Behavior**: The Agent Service should implement exponential backoff if the connection to the Core is dropped.
- **Port Conflicts**: If port `7200` is occupied, the Core will log an error and exit; it does not automatically hunt for open ports to ensure predictability.
