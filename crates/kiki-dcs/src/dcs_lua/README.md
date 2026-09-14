# DCS Lua Adapter

## Purpose
The `dcs_lua` adapter provides a bidirectional TCP bridge between the DCS World Lua environment and the Kiki Core. It provides high-fidelity telemetry that DCS-BIOS sometimes lacks (e.g., identity, fuel totals, exact engine actuals).

## Public API / entry points
- `DcsLuaClient`: TCP client that connects to the DCS-hosted Lua server (default: `127.0.0.1:44100`).
- `TelemetryPayload`: The structured data received from the `KikiExport.lua` export script.

## Dependencies
- `tokio`: For async TCP handling.
- `serde_json`: For parsing the Lua JSON frames.

## Quickstart
The adapter starts automatically with the `CoreRuntime`. Ensure `scripts/dcs/KikiExport.lua` is installed in your DCS `Scripts` directory.
