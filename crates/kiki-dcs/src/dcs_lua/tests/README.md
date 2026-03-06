# DCS Lua Adapter Tests

## How to run tests
```bash
cargo test -p naval-aviation-core --lib adapters::dcs_lua
```

## Local Dependencies
Requires a simulated TCP client or a running DCS instance with `Jarvis.lua` active.

## Scenario Coverage
- **Handshake**: Verifying the initial connection and protocol version check.
- **Payload Parsing**: Ensuring all `TelemetryPayload` fields (engine, fuel, identity) are correctly mapped from JSON.
- **Stale Handling**: Verifying the world model correctly handles source timeouts.
