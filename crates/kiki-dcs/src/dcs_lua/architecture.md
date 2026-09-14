# DCS Lua Adapter Architecture

## Data Flow
The Core connects as a client to a DCS-hosted TCP server (default: `127.0.0.1:44100`). The DCS `KikiExport.lua` export script (`scripts/dcs/KikiExport.lua`) streams JSON-encoded payloads containing cockpit state.

1. **DCS**: `KikiExport.lua` collects data using `LoGet*` functions.
2. **TCP**: Data sent as newline-delimited JSON.
3. **Core**: `DcsLuaClient` receives, `TelemetryPayload` parses.
4. **WorldModel**: `update_from_lua()` merges data into the global state.

## Key Decisions
- **TCP over UDP**: Used for reliability and bidirectional command support (though currently primarily used for telemetry).
- **JSON Format**: Simplifies extensibility compared to the bit-packed BIOS protocol.

## Non-obvious Constraints
- **Performance**: Excessive data collection in Lua can impact DCS frame rates. Payloads are tuned for minimal overhead.
- **Port**: Default is 44100.

## Failure Modes & Observability
- **Connection Loss**: Core detects socket closure and marks `dcs_lua` source as disconnected in `UnifiedState`.
