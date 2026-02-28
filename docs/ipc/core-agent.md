# Core-Agent IPC

## Purpose
The Core-Agent IPC facilitates bidirectional communication between the **Rust Core** (local system orchestrator) and the **Agent Service** (Node.js/TypeScript intelligence layer). It handles tool execution requests, real-time DCS telemetry, voice transcripts, and UI overlay updates.

## Contract(s)
Message structures are governed by JSON schemas in `contracts/`. Do not restate fields here; refer to the authoritative schemas:
- [Tool Request](../../contracts/tool-request.schema.json)
- [Tool Response](../../contracts/tool-response.schema.json)
- [Overlay Payload](../../contracts/overlay-payload.schema.json)
- [Transcripts Response](../../contracts/transcripts-response.schema.json)
- [Unified State](../../contracts/unified-state.schema.json)
- [Stream Frame](../../contracts/stream-frame.schema.json)
- [Audio Response (DEPRECATED FOR IPC)](../../contracts/audio-response.schema.json)

## Message Types
- `handshake` — version/role negotiation at connection start.
- `tool_request` / `tool_response` — command execution path; see request/response schemas.
- `overlay` — Core-to-UI state updates.
- `transcript` — Agent-to-Core transcript streaming.
- `audio_data` — Agent-to-Core binary audio frames.
- `health` / `health_ack` / `agent_status` — liveness and status signaling.

Examples in this document are illustrative and non-authoritative; schema files in `contracts/` define canonical fields.

## Sequences

### Handshake Sequence
1. Core and Agent exchange `handshake` envelopes.
2. Both sides validate supported version and role.
3. On mismatch, connection is rejected.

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
The Agent Service sends `transcript` messages to relay voice transcription.
For canonical shape and downstream query payloads, use [transcripts-response.schema.json](../../contracts/transcripts-response.schema.json).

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

#### Binary Frame Notes (non-authoritative)

Audio frames use a fixed header followed by PCM16 payload. Implementation details are maintained in code and may evolve independently from prose docs:
- Core receiver path: `src/api/websocket.rs`
- Agent sender path: `agent-service/src/`

Quick reference (non-authoritative):

| Offset | Size | Meaning |
|--------|------|---------|
| 0 | 1 byte | Message type (`0x01` for `audio_data`) |
| 1 | 4 bytes | Sample rate (`u32`, little-endian; currently `24000`) |
| 5 | 1 byte | Flags (bit 0 = `is_final`, bits 1-7 reserved) |
| 6.. | N bytes | PCM16 mono payload (little-endian) |

Treat this table as a convenience only; code and contracts are authoritative.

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

For field-level validation, always defer to schemas in [contracts/](../../contracts/).
