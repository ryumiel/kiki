# Desktop -> Agent Audio Streaming

## Purpose

Kiki Desktop streams PTT-gated audio from the pilot's microphone to the Agent Service for voice recognition. Each audio message includes channel context (radio, frequency, recipient) sourced from the `WorldModel` so the AI can tailor its responses to the communication context.

This is a **separate WebSocket pathway** from the Core-Agent IPC (port 7200). Kiki Desktop connects directly to the Agent Service's audio server.

## Contract(s)

- **PTT Start**: `contracts/ptt-start.schema.json`
- **Audio Capture**: Binary frame layout (no JSON schema, see [Message Format](#message-format))
- **Fallback Audio Metadata**: `contracts/fallback-audio.schema.json`
- **Wire Contract Fixtures**: `contracts/fixtures/` — shared binary `.bin` fixtures + `manifest.json` consumed by both Rust and TS test suites to verify byte-for-byte codec agreement (see `contracts/fixtures/README.md`)

## Transport

| Parameter | Value |
|-----------|-------|
| Protocol | WebSocket (JSON + Binary) |
| Endpoint | `ws://localhost:8080/audio` |
| Direction | Desktop -> Agent Service |
| Trigger | PTT joystick button press |

## Message Format

Audio streaming uses a hybrid protocol: an initial JSON message for context, followed by raw binary frames for audio data.

### 1. PTT Start (JSON)

Sent as a text frame once per PTT press to establish context.

```json
{
  "type": "ptt_start",
  "ptt_channel": {
    "channel": "TX1",
    "radio_name": "UHF",
    "frequency_mhz": 265.0,
    "recipient": "Texaco",
    "recipient_type": "Radio"
  }
}
```

### 2. Audio Capture (Binary)

All subsequent audio chunks (including pre-roll) are sent as binary frames.

| Offset | Size | Field       | Type | Description |
|--------|------|-------------|------|-------------|
| 0      | 1    | msg_type    | u8   | `0x02` = audio_capture |
| 1      | 4    | sample_rate | u32  | Audio sample rate in Hz (always `24000`), little-endian |
| 5      | 1    | flags       | u8   | bit 0: `is_final`, bits 1-7: reserved (0) |
| 6      | N    | payload     | [u8] | Raw PCM16 little-endian mono samples |

- **is_final**: Bit 0 of the flags byte. When set to `1` (on PTT release), it signals the end of the transmission.

### PttChannelContext

The `PttChannelContext` is constructed by the desktop app by querying the `WorldModel`. While the fields remain compatible with the previous VAICOM-direct implementation, the `WorldModel` now serves as the authoritative source, integrating both cockpit telemetry and communication state.

| Field | Type | Description |
|-------|------|-------------|
| `channel` | `PttTxSlot` | Enum: `TX1`, `TX2`, `TX3`, `TX4` |
| `radio_name` | `string?` | Radio name (e.g., "UHF", "VHF/AM") — null for ICS/SystemAgent |
| `frequency_mhz` | `f64?` | Tuned frequency in MHz — null for ICS/SystemAgent |
| `recipient` | `string?` | Resolved recipient (e.g., "Texaco", "Jester") — null if unknown |
| `recipient_type` | `RecipientType` | Enum: `Radio`, `Ics`, `SystemAgent` |

## Sequences

### PTT Press -> Audio Stream

```
Joystick ──button press──► PttHandler ──PttEvent::Pressed(slot)──► PTT Event Loop
                                                                         │
                                                                    resolve channel
                                                                    context (WorldModel)
                                                                         │
                                                                    has_listener()?
                                                                    ┌────┴────┐
                                                                   YES       NO
                                                                    │         │
                                                               start stream   emit overlay
                                                               via BridgeClient  "No listener"
                                                                    │
                                                               ┌─────────────┐
                                                               │  ptt_start  │──JSON WS──► Agent Service
                                                               │   (JSON)    │             (port 8080)
                                                               └──────┬──────┘
                                                                       │
                                                                ┌──────┴──────┐
                                                                │ audio_frame │──Binary───► Agent Service
                                                                │  (Binary)   │             (port 8080)
                                                                └─────────────┘
```

The `WorldModel` serves as the single source of truth for channel context. When a PTT button is pressed, the system updates the `active_tx` state in the `WorldModel`, which then resolves the appropriate frequency and recipient based on the current cockpit state (DCS-BIOS) and communication library (VAICOM).

### Channel-Aware AI Prompting

The Agent Service uses `PttChannelContext` to build a system prompt for the AI:

| Channel Type | AI Behavior |
|-------------|-------------|
| `Radio` (with recipient) | Respond as the addressed station (e.g., Texaco tanker) |
| `Ics` | Internal crew communication, casual tone |
| `SystemAgent` | Direct interaction with the Kiki assistant |

## Invariants

- **No-Listener Gating**: If `has_listener()` returns false for the resolved channel, audio is NOT streamed. An overlay notification is shown instead.
- **Lazy Connection**: The desktop app attempts connection to the Agent audio server on first PTT press if not already connected.
- **First-Press-Wins**: Only one PTT channel can be active at a time. If a button is already held, subsequent presses are ignored.
- **Pre-roll**: Audio capture runs continuously with a 500ms ring buffer. On PTT press, the buffer is drained as the first audio chunk to avoid clipping the first syllable.
- **Single Writer**: Only one task sends frames to the WS. No shared mutex on the socket.
- **Non-blocking Stop**: PTT release handler never blocks on WS operations (uses `try_send` on control channel).

## Related

- [Core-Agent IPC](core-agent.md) — Tool execution and telemetry (port 7200)
- [Desktop frontend README](../../desktop/README.md) — desktop app entry point, runbook links, and troubleshooting pointers

## Concurrency Model

The Context Bridge uses a persistent writer actor pattern to eliminate deadlocks:

- **Single Writer Task**: Owns the WebSocket write half exclusively (no shared mutex)
- **Control Channel**: `mpsc::Receiver<WriterControl>` for Start/FinalFrame commands (buffer: 4)
- **Audio Channel**: `mpsc::Receiver<AudioChunk>` for audio frames (buffer: 32)
- **Priority Selection**: `tokio::select! { biased; }` ensures control messages process before audio backlog
- **Session-Based Routing**: Monotonic session IDs ensure stale chunks from previous PTT presses are discarded
- **Timeout Guards**: 5s per WS send, 10s for connection handshake

The deadlock this replaces was a shared WebSocket mutex held across `send().await`
while the sequential PTT loop also needed the same socket to flush the final
frame. Moving socket ownership into the writer actor removes that lock-sharing
pattern entirely.

Additional implementation invariants:

- `ActiveTx` updates use a watch channel rather than a world-model write lock,
  so the PTT loop does not block on state publication.
- PTT press ordering prioritizes audio capture and preroll before slower context
  resolution, reducing first-syllable clipping.
- Session IDs are attached to `Start`, `Chunk`, and `FinalFrame` commands so
  late audio from an old press is dropped instead of bleeding into a new
  session.

## Correlation and Latency Signals

The bridge and agent ingest path carry a two-part session key across the
boundary:

- `session_id` for monotonic per-press identity
- `ptt_start_ms` for wall-clock correlation from the original press event

Operationally useful log boundaries:

- PTT start receipt at the agent boundary
- first audio arrival for a session
- final transcript completion
- PTT end and total bytes sent
- response completion from the agent side

These are the lowest-rot places to debug end-to-end audio latency without
instrumenting every individual chunk send.

## Failure Modes

| Failure | Detection | Recovery |
|---------|-----------|----------|
| WS connection lost during streaming | Timeout on `ws.send()` (5s) | Writer exits, bridge marks disconnected, next PTT press reconnects |
| Agent-service backpressure (slow consumer) | Timeout fires, WS closed | Clean reconnect on next press |
| Rapid PTT toggle (stale chunks) | Session ID mismatch | Writer discards chunks not matching current session |
| Bridge writer task death | `writer_handle.is_finished()` check | Bridge clears senders + streaming flag, lazy-reconnect on next press |

All failures result in clean state: bridge marks itself disconnected, streaming flag cleared, next PTT press triggers reconnection.
