# Core Service (Rust)

Local orchestration service for Jarvis. Handles real-time DCS telemetry, VAICOM Pro communication, and system tool execution.

## Purpose
The Core Service acts as the authoritative local state manager. It parses raw telemetry from DCS World, manages cockpit context, and executes intents (e.g., comm commands, seat resets) requested by the Agent Service. It ensures safety-critical operations (the "Local Lane") continue even if the cloud-based AI Lane is unavailable.

## Public API

### Agent IPC (WebSocket)
- **Port**: `7200`
- **Protocol**: JSON over WebSocket
- **Envelope**: `{ type: string, payload: object }`
- **Contracts**: Message shapes are defined in [contracts/](../contracts/). See [IPC Documentation](../docs/ipc/core-agent.md) for sequence details.

### VAICOM Integration (UDP)
- **Commands**: Port `33491`
- **State**: Port `33492`
- **Events**: Port `44111`
- **Docs**: See [VAICOM README](../docs/vaicom/README.md).

### DCS-BIOS (UDP Multicast)
- **Address**: `239.255.50.10:5010`
- **Module**: `src/adapters/dcs_bios/`

## Dependencies
- **DCS-BIOS**: Required for cockpit telemetry.
- **VAICOM Pro Lua Scripts**: Required for communication automation.
- **contracts**: Authoritative JSON schemas for IPC.

## Quickstart
```bash
# Run as standalone headless CLI
cargo run --bin naval-aviation-core

# Run as part of the GUI App
cd launcher && npm run tauri dev
```

For more details on internal data flow, see [Architecture Overview](arch/overview.md).
