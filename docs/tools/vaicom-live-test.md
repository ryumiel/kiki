# VAICOM Live Test Operational Guide

## TL;DR

> **Quick Summary**: Step-by-step guide to run `vaicom-live-test` against live DCS World to validate Kiki's VAICOM runtime-backed CLI stack.
> 
> **Prerequisites**: DCS with mission loaded (VAICOM Pro Lua scripts installed)
> 
> **Estimated Time**: 5-10 minutes (once prerequisites met)
> **Complexity**: Low (operational guide, not development)

---

## Context

### Architecture Overview

**The `kiki-tools` VAICOM CLIs replace the VAICOM Pro Application** during testing. They communicate directly with DCS World via the Lua scripts installed by VAICOM Pro. The VAICOM Pro Application must NOT be running during testing because both surfaces use the same UDP ports.

```
┌─────────────────────┐     UDP (33491/33492/44111)     ┌─────────────────┐
│      kiki-tools     │◄──────────────────────────────►│    DCS World    │
│ (runtime-backed CLI │                                │  (VAICOM Lua    │
│   and test tools)   │                                │   scripts)      │
└─────────────────────┘                                 └─────────────────┘
```

### What This Tests

The `vaicom-live-test` harness validates:

1. **Connection**: VAICOM Lua scripts are broadcasting state chunks (all 11 chunks received)
2. **State Parsing**: Mission data is correctly parsed (theatre, player callsign, recipients)
3. **Radio Frequency**: Player's radio is tuned to expected frequency
4. **Commands**: Comm intents can be sent and responses received

### When to Use

- After VAICOM adapter or `kiki-tools` CLI changes
- Before deploying to live voice assistant testing
- To diagnose "comms not working" issues
- To capture evidence of VAICOM protocol behavior

---

## Prerequisites

### Software Requirements

| Component | Version | Status Check |
|-----------|---------|--------------|
| DCS World | Any | Running with mission loaded |
| VAICOM Pro Lua Scripts | 3.0.8.1+ | Installed in DCS (via VAICOM Pro installer) |
| Rust Toolchain | stable channel (selected by [rust-toolchain.toml](../../rust-toolchain.toml)) | `rustc --version` |

**Important**: The VAICOM Pro **Application** must NOT be running. The `kiki-tools` CLIs replace it during testing and communicate directly with the VAICOM Lua scripts in DCS.

### Mission Requirements

For Arco11 test scenario:
- Mission: F-14 + S-3B Refueling Practice (Caucasus)
- Player callsign: "Colt11"
- Tanker: "Arco1-1" on 242.0 MHz

### Pre-Flight Checklist

- [ ] DCS running with mission loaded
- [ ] Active pause enabled (optional but recommended)
- [ ] VAICOM Pro Application is **NOT running** (we replace it)
- [ ] F-14 cockpit loaded
- [ ] Radio tuned to 242.0 MHz (for Arco tests)
- [ ] No other applications using ports 33491, 33492, 44111

---

## Build Instructions

### Build Release Binary

The repository configures `lld-link` for the Windows MSVC target in
`.cargo/config.toml`. Build from the repository root so Cargo applies that
configuration:

```powershell
cargo build -p kiki-tools --features scenario-yaml --bin vaicom-live-test --release
```

**Expected output**: Compiles with warnings (unused imports), no errors.

**Binary location**: `target/release/vaicom-live-test.exe`

---

## Running Tests

### Quick Connection Test

Validates VAICOM is broadcasting:

```powershell
cargo run -p kiki-tools --features scenario-yaml --bin vaicom-live-test -- `
  --batch `
  --timeout-ms 5000
```

**Success output**:
```json
{
  "timestamp": "1234567890",
  "checks": [
    {
      "name": "VAICOM Connection",
      "success": true,
      "message": "All 11 state chunks received. Last chunk: {\"cid\":11,\"client\":\"VAICOMPRO\"...}"
    }
  ],
  "overall_success": true
}
```

**Failure output** (VAICOM not running):
```json
{
  "timestamp": "1234567890",
  "checks": [
    {
      "name": "VAICOM Connection",
      "success": false,
      "message": "Timed out waiting for all VAICOM chunks. Received: []/11"
    }
  ],
  "overall_success": false
}
```

### Full Scenario Test

Validates connection, state, radio, and commands:

```powershell
cargo run -p kiki-tools --features scenario-yaml --bin vaicom-live-test -- `
  --batch `
  --timeout-ms 15000 `
  --expect tests/scenarios/vaicom-live-arco11.yaml
```

### Interactive REPL Mode

For manual exploration and debugging:

```powershell
cargo run -p kiki-tools --features scenario-yaml --bin vaicom-live-test
```

**Commands**:

| Key | Command | Description |
|-----|---------|-------------|
| 1 | `connection` | Check VAICOM heartbeat |
| 2 | `state` | Display current state (theatre, callsign, radios, recipients) |
| 3 | `request` | Send RequestUpdate to VAICOM |
| 4 | `events` | Listen for radio events (5 seconds) |
| q | `quit` | Exit REPL |

---

## CLI Reference

### Core CLI (recommended for quick testing)

The `kiki-cli` binary includes built-in VAICOM commands — the single source of truth for intent tables and command logic:

```
kiki-cli vaicom <COMMAND>

Commands:
  send-intent <INTENT_ID> [--recipient <CALLSIGN>] [--unit-id <ID>]
                                          Send a comm intent to DCS via VAICOM
  list-intents                            List all available comm intents
  status [--timeout-ms N]                 Show current VAICOM state (theatre, callsign, radios, recipients)
  recipients [--category C] [--raw] [--timeout-ms N]
                                          List mission recipients
  jester tune-radio <CHANNEL>             Tune the ARC-182 radio to a preset channel
  jester tune-tacan <CHANNEL> [--mode T|A] [--aa]
                                          Tune TACAN to a channel
  presets [--timeout-ms N]                Show terrain channel presets for the current theatre
```

Run `kiki-cli vaicom --help` for the authoritative option list.

**Examples**:

```powershell
# Send ground power command
cargo run --bin kiki-cli -- vaicom send-intent COMMS.GROUND_POWER_ON

# List all intents with DCS IDs
cargo run --bin kiki-cli -- vaicom list-intents

# Check VAICOM connection status
cargo run --bin kiki-cli -- vaicom status --timeout-ms 5000
```

### Live Test CLI (batch/REPL/expectations)

The `vaicom-live-test` binary provides batch testing with YAML expectations and interactive REPL:

```
vaicom-live-test [OPTIONS]

Options:
  --batch                    Run in batch mode (no interactive prompts)
  --timeout-ms <TIMEOUT_MS>  Timeout in milliseconds [default: 5000]
  --expect <EXPECT>          Path to expectations YAML file
  --bind-ip <BIND_IP>        IP address to bind to [default: 127.0.0.1]
  --send-intent <INTENT>     Send a comm intent directly
  --list-intents             List all available intents
  --status                   Show current VAICOM state
  --debug                    Enable debug output
  -h, --help                 Print help
  -V, --version              Print version
```

> **Note**: Both CLIs use the same workspace intent table and VAICOM command path. `vaicom-live-test --send-intent` delegates to the shared Rust `send_intent_direct()` flow rather than duplicating logic.

### Exit Codes

| Code | Meaning | Action |
|------|---------|--------|
| 0 | All checks passed | Success - proceed with confidence |
| 1 | One or more checks failed | Review JSON output for failures |
| 2 | Precondition failure | Connection failed or expectations file invalid |

---

## Expectations File Format

```yaml
metadata:
  name: "Test Name"
  description: "Optional description"

expected_theatre: "Caucasus"
expected_player_callsign: "Colt11"
expected_recipients:
  - "Arco1-1"
  - "Texaco2-1"
expected_radio_freq: 242.0

command_tests:
  - name: "Request Refuel from Arco"
    intent: "COMMS.TANKER_REQUEST_REFUEL"
    recipient: "Arco1-1"
    expected_result: "Executed"  # or "Blocked"
    expected_reason: null        # optional, for Blocked results
```

### Creating Custom Scenarios

1. Copy `tests/scenarios/vaicom-live-arco11.yaml`
2. Modify fields to match your mission
3. Run with `--expect path/to/your-scenario.yaml`

---

## Troubleshooting

### Connection Issues

| Symptom | Cause | Solution |
|---------|-------|----------|
| "Timed out waiting for all VAICOM chunks" | DCS not in mission | Load a mission in DCS World |
| "Timed out waiting for all VAICOM chunks" | VAICOM Lua scripts not installed | Install VAICOM Pro to get the Lua scripts |
| "Timed out waiting for all VAICOM chunks" | Wrong port | Verify VAICOM Lua scripts using default ports (33492 for state) |
| "Timed out waiting for all VAICOM chunks" | Loopback bind misses packets on this machine | Retry with `--bind-ip 0.0.0.0` |
| "Failed to bind to UDP port" | Port in use by VAICOM Pro App | Close VAICOM Pro Application (we replace it) |
| "Failed to bind to UDP port" | Port in use by zombie process | Kill zombie processes: `taskkill /F /IM vaicom-live-test.exe` |

If the default `127.0.0.1` bind never receives chunks even though DCS is
patched and the relay chain is active, binding to `0.0.0.0` helps rule out a
Windows loopback-delivery quirk or a host-network configuration mismatch.

### Build Issues

| Symptom | Cause | Solution |
|---------|-------|----------|
| "scenario-yaml feature not enabled" | Missing feature flag | Add `--features scenario-yaml` to cargo command |

### State Parsing Issues

| Symptom | Cause | Solution |
|---------|-------|----------|
| Theatre mismatch | Wrong mission loaded | Load correct mission in DCS |
| Callsign mismatch | Mission uses different callsign | Update expectations YAML |
| No recipients | VAICOM not fully initialized | Wait a few seconds, retry |

### Command Issues

| Symptom | Cause | Solution |
|---------|-------|----------|
| "Unknown intent" | Invalid intent ID | Run `kiki-cli vaicom list-intents` to see available intents |
| No events received | Recipient not in range | Ensure target is available in VAICOM's recipient list |
| "Failed to create VAICOM client" | Command port blocked | Check port 33491 availability |
| Ground crew command has no effect | Wrong `reccat` or `insert` | Must use `reccat: "Crew"` and `insert: false` for ground commands |

---

## Port Reference

| Port | Protocol | Direction | Purpose |
|------|----------|-----------|---------|
| 33491 | UDP | Core → VAICOM | Commands (aicomms) |
| 33492 | UDP | VAICOM → Core | State broadcast (chunks 1-11) |
| 44111 | UDP | VAICOM → Core | Radio events |

---

## Evidence Collection

For debugging or reporting issues, collect:

1. **JSON output**: Redirect to file with `> output.json`
2. **VAICOM logs**: `%APPDATA%\VAICOM PRO\Logs\`
3. **DCS logs**: `%USERPROFILE%\Saved Games\DCS\Logs\`

```powershell
# Save test output
cargo run -p kiki-tools --features scenario-yaml --bin vaicom-live-test -- `
  --batch --timeout-ms 15000 `
  --expect tests/scenarios/vaicom-live-arco11.yaml `
  > vaicom-test-results.json 2>&1
```

---

## Success Criteria

A complete successful test shows:

```json
{
  "timestamp": "...",
  "checks": [
    {"name": "VAICOM Connection", "success": true, "message": "Heartbeat received..."},
    {"name": "State Parsing", "success": true, "message": "Theatre: Caucasus, Callsign: Colt11..."},
    {"name": "Radio Frequency", "success": true, "message": "Tuned to 242.0 MHz..."},
    {"name": "Command: Request Refuel from Arco", "success": true, "message": "Command sent, events received..."}
  ],
  "overall_success": true
}
```

Exit code: `0`

---

## Related Documentation

- [VAICOM Adapter](../../crates/kiki-dcs/src/vaicom/README.md)
- [VAICOM <-> DCS UDP](../ipc/vaicom-dcs-udp.md)
- [dcs-patcher CLI](dcs-patcher-cli.md)
- [Comms Intent Specifications](../specs/comms-intents.md)
- [Architecture Overview](../arch/overview.md)
