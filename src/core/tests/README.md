# Core Tests

## How to run tests
```bash
cargo test -p naval-aviation-core
```

## Scenario Coverage
- **Telemetry Ingestion**: Validating BIOS and Lua payloads correctly update the `WorldModel`.
- **Phase Heuristics**: Ensuring aircraft flight phases (Cold, Taxi, Flight) are correctly detected from telemetry.
- **Checklist Triggers**: Verifying that telemetry thresholds correctly advance checklists.
- **Audio Mixing**: Smoke tests for the concurrent mixer lanes.
