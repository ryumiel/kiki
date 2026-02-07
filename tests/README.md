# Core Testing

This directory contains integration tests and scenario fixtures for validating the Rust Core service.

## How to Run

### Local Rust Tests
Run all unit and integration tests using cargo:
```bash
cargo test
```

### Specialized Test Scripts
For Windows environments, use the provided PowerShell wrappers:
```powershell
# Run all tests
scripts/run-tests.ps1

# Run IPC smoke test
scripts/run-ipc-smoke.ps1
```

## Test Scenarios (`scenarios/`)

The `tests/scenarios/` directory contains YAML fixtures used to mock DCS-BIOS telemetry and VAICOM state. These allow for deterministic testing of flight phase detection and checklist logic.

| Scenario | Purpose |
|----------|---------|
| `minimal.yaml` | Basic cold & dark state for smoke testing |
| `carrier_approach.yaml` | Validates carrier landing checklist triggers |
| `tanker_refuel.yaml` | Validates AAR comm flows and telemetry |
| `vaicom-live-arco11.yaml` | Recorded live session for playback debugging |

## Integration Suites

- **VAICOM Integration** (`vaicom_integration.rs`): Tests the full UDP stack between Core and a mocked DCS VAICOM implementation.
- **Jester Integration** (`jester_integration.rs`): Validates AIRIO command sequences and state tracking.
- **Live Test REPL** (`jarvis-utils/src/live_test/repl.rs`): An interactive tool for developers to manually trigger intents against a running DCS instance.

## Verification

To ensure the Core remains in sync with the Agent Service, run contract validation in the `agent-service` directory:
```bash
npm run validate:contracts
```
