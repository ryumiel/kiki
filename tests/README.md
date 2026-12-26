# Core Testing

This directory contains integration tests and scenario fixtures for validating the Rust Core service.

## How to Run

### Local Rust Tests
Run the Rust workspace tests from the repository root:

```bash
cargo test --locked --workspace
```

### Specialized Test Scripts
On Windows, run these PowerShell scripts from the repository root:

```powershell
# Run Core tests only (kiki-core)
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
- **Live Test REPL** (`kiki-tools/src/live_test/repl.rs`): An interactive tool for developers to manually trigger intents against a running DCS instance.

## Verification

Run [contract validation](../package.json) from the repository root:

```bash
npm run validate:contracts
```
