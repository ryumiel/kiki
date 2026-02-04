# Core Architecture

This document details the internal design and data flow of the Rust Core service.

## Data Flow

### 1. Telemetry Lane (Inbound)
1. **DCS-BIOS** broadcasts UDP multicast packets.
2. `UdpListener` (in `src/dcs_bios/udp.rs`) captures raw bytes.
3. `DcsBiosParser` synchronizes frames and updates the memory map.
4. `ContextSnapshot` evaluates high-level state (e.g., flight phase, aircraft configuration).

### 2. IPC Lane (Bidirectional)
1. **Agent Service** initiates a WebSocket connection to port `7200`.
2. `AgentSession` (in `src/transport/ws.rs`) handles serialization via `AgentEnvelope`.
3. `ToolRequest` payloads are validated against [shared/contracts/](../shared/contracts/) schemas.
4. Core executes the intent and returns a `ToolResponse`.

### 3. VAICOM Lane (Outbound/Inbound)
1. Core sends JSON commands to DCS via UDP port `33491`.
2. Core listens for state updates and events on ports `33492` and `44111`.
3. See [VAICOM Architecture](../docs/vaicom/architecture/protocol-and-ports.md) for details.

## Key Decisions

- **Two-Lane Model**: Separation of the deterministic "Local Lane" (checklist logic, AOA coaching) from the "AI Lane" (NLP, intent recognition) ensures system stability during connectivity issues.
- **Contract-First IPC**: Using shared JSON schemas ensures that the TypeScript Agent and Rust Core remain in sync without manual code duplication.
- **Asynchronous Runtime**: Powered by `tokio` to handle multiple concurrent UDP/WebSocket streams without blocking.

## Non-obvious Constraints

- **Fixed Port**: Port `7200` is the canonical entry point. The service will exit if this port is occupied to prevent unpredictable behavior in the two-service ecosystem.
- **Linker Configuration**: Rust builds on Windows use `rust-lld` as specified in `.cargo/config.toml` for faster link times.
- **DCS-BIOS Sync**: The parser requires a specific sync sequence (`0x55 0x55 0x55 0x55`) to start processing frames.

## Failure Modes & Observability

- **Contract Violations**: Core logs detailed schema validation errors for malformed IPC messages.
- **DCS-BIOS Drops**: Heartbeat checks in `telemetry.rs` detect if DCS has stopped exporting data.
- **Port Conflicts**: Immediate failure on startup if required UDP/TCP ports are unavailable.
