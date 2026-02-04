# VAICOM Chunk Parsing & Normalization

The system replaces the VAICOM Pro App by consuming state updates 
directly from the VAICOM Lua scripts via UDP.

## Port Architecture
- **33491 (Send)**: Commands (AiComms, DeviceControl, RequestUpdate).
- **33492 (Receive)**: State broadcast in 11 chunks.
- **44111 (Receive)**: Radio events (messages from AI).

## State Chunks (1-11)
- **Chunk 1**: Mission basics (theatre, country).
- **Chunk 2**: Player state (callsign, radios).
- **Chunk 4-8**: Recipient batches (Tanker, AWACS, ATC, Allies).
- **Chunk 10**: Player position (world coordinates).
- **Chunk 11**: RIO state (F-14 specific; Jester status).

## Type Quirks & Normalization
VAICOM's protocol has significant inconsistencies:
- **String/Number Ambiguity**: Fields like `sortie` or `id` can arrive as either.
- **Frequency Scaling**: Sent in Hz (e.g., `242000000`), normalized to MHz for 
  internal logic (±0.1 MHz tolerance for tuning checks).
- **Field Aliases**: `displayName` vs `name`, `frequency` vs `freq`.

## Key Invariants
- **Port Binding**: Only one app can bind these UDP ports. VAICOM Pro App 
  **must** be closed.
- **Payload Wrapping**: All messages are wrapped in a `payload` JSON field.
- **Client ID**: Core identifies as `JARVIS` in command packets.

## Failure Modes
- **Missing Chunks**: High packet loss or DCS lag causing chunk drops.
- **F-14 Exclusive**: Chunk 11 is null in other aircraft modules.
- **Port Conflict**: "Address in use" errors on startup.

## Pointers
- Integration Report: [docs/vaicom/INTEGRATION-REPORT.md](../docs/vaicom/INTEGRATION-REPORT.md)
- Protocol: `core/src/vaicom/protocol.rs`
- Deserializers: `core/src/vaicom/chunks.rs`
