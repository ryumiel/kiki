# DCS Lua Adapter

## Purpose
The `dcs_lua` adapter provides a bidirectional TCP bridge between the DCS World Lua environment and the Kiki Core. It provides high-fidelity telemetry that DCS-BIOS sometimes lacks (e.g., identity, fuel totals, exact engine actuals).

## Public API / entry points
- `DcsLuaClient`: TCP client that connects to the DCS-hosted Lua server (default: `127.0.0.1:44100`).
- `TelemetryPayload`: The payload of a registered `kiki_export` state capture.

## Dependencies
- `tokio`: For async TCP handling.
- `serde_json`: For parsing the Lua JSON frames.

## Quickstart
The adapter starts automatically with the `CoreRuntime`. Ensure `scripts/dcs/KikiExport.lua` is installed in your DCS `Scripts` directory.
For an offline TCP source, `bun scripts/mock-dcs.ts` answers Core's `PeerHello`
and sends registered state captures using the [producer protocol](../../../../contracts/dcs-producer.schema.json).

Versioned fixed-reference captures use the shared producer admission path and
[reference publication contract](../../../../contracts/dcs-producer.schema.json#/definitions/reference_publication),
independently of high-rate telemetry. The
[source and query protocol](../../../../docs/ipc/core-rio.md#fixed-references-and-relative-geometry)
owns normalization, revision and source qualification. Raw route diagnostics do
not establish cockpit point labels or live synchronization; use the bounded
[recording procedure](../../../../docs/tools/vaicom-live-test.md#fixed-navigation-source-recording).
