# VAICOM Integration Report

> Archived on 2026-03-07 during the VAICOM documentation reorganization.
> This report preserves the older implementation narrative and historical status
> snapshots. For current docs, start with [../vaicom/README.md](../vaicom/README.md),
> [../ipc/vaicom-dcs-udp.md](../ipc/vaicom-dcs-udp.md),
> [../tools/vaicom-patcher-cli.md](../tools/vaicom-patcher-cli.md), and
> [../tools/vaicom-live-test.md](../tools/vaicom-live-test.md).

Comprehensive technical report covering kiki-core's VAICOM PRO integration implementation, protocol analysis, and lessons learned.

## Executive Summary

**Project**: Kiki - Naval Aviation Voice Companion for DCS World (F-14 Tomcat)
**Integration Status**: Production-ready (95 unit tests passing, live testing verified)
**Last Updated**: January 2026

kiki-core **replaces** the VAICOM Pro Application, communicating directly with DCS World via VAICOM's Lua scripts. This approach eliminates the dependency on VoiceAttack while leveraging VAICOM's robust protocol for comm automation.

```
┌─────────────────────┐     UDP (33491/33492/44111)     ┌─────────────────┐
│      kiki-core      │◄──────────────────────────────►│    DCS World    │
│   (replaces VAICOM  │                                │  (VAICOM Lua    │
│    Pro Application) │                                │   scripts)      │
└─────────────────────┘                                 └─────────────────┘
```

---

## Architecture Overview

### Why VAICOM PRO?

Original plan was a custom TCP Lua hook on port 44100. VAICOM PRO was chosen because:

| Factor | Custom Hook | VAICOM PRO |
|--------|-------------|------------|
| DCS Version Compatibility | Must maintain ourselves | Maintained by community |
| Comm Menu Automation | Complex reverse engineering | Built-in |
| Jester AIRIO Integration | Not available | Included |
| Lua Environment Restrictions | High risk | Handled |
| Community Support | None | Active Discord |

### Integration Model

kiki-core acts as a drop-in replacement for the VAICOM Pro Application:

1. **VAICOM Pro App must NOT run** — Both apps bind the same UDP ports
2. **VAICOM Lua scripts required** — Install via vaicom-patcher or VAICOM Pro installer
3. **kiki-core binds ports** — 33491 (send), 33492 (receive state), 44111 (receive events)

### Port Architecture

| Port | Protocol | Direction | Purpose |
|------|----------|-----------|---------|
| 33491 | UDP | Core → DCS | Commands (aicomms, RequestUpdate) |
| 33492 | UDP | DCS → Core | State broadcast (chunks 1-11) |
| 44111 | UDP | DCS → Core | Radio events |

Internal DCS relay:

| Port | Environment | Role |
|------|-------------|------|
| 33334 | GameGUI (internal) | RadioCommandDialogsPanel receives forwarded commands |

---

## Rust Implementation

### Module Structure

```
crates/kiki-dcs/src/vaicom/
├── mod.rs              # Public API exports
├── protocol.rs         # VaicomCommand enum, StateChunk struct
├── chunks.rs           # Typed payloads for chunks 1-12 (chunk 12 reserved; state assembly uses 1-11)
├── state.rs            # VaicomState, StateBuffer, VaicomStateListener
├── client.rs           # VaicomClient for sending commands
├── radio.rs            # VaicomRadioState, frequency handling
├── recipients.rs       # RecipientRegistry for recipient discovery
├── intents.rs          # execute_comm_intent(), intent→command mapping
├── events.rs           # VaicomEventListener for radio events
├── jester.rs           # Jester AIRIO command integration
├── patcher/            # vaicom-patcher CLI implementation
│   ├── mod.rs
│   ├── config.rs       # Path detection
│   ├── lua_files.rs    # File mapping
│   └── operations.rs   # Patch/revert logic
├── mock/               # Testing infrastructure
│   ├── mod.rs
│   ├── state_emitter.rs
│   ├── event_emitter.rs
│   ├── command_receiver.rs
│   └── scenario.rs
├── live_test/          # Live testing harness
│   ├── mod.rs
│   ├── repl.rs
│   ├── expectations.rs
│   ├── results.rs
│   └── checks/
│       ├── connection.rs
│       ├── state.rs
│       ├── radio.rs
│       └── commands.rs
└── tests.rs            # Integration tests
```

### Key Types

```rust
// Commands sent to DCS (port 33491)
pub enum VaicomCommand {
    AiComms { command, dcsid, reccat, selectunit, selectrecipient, ... },
    DeviceControl { device, command, value, extsequence, devsequence, ... },
    RequestUpdate { client },
}

// State received from DCS (port 33492)
pub struct VaicomState {
    pub chunk1: Option<Chunk1Payload>,  // Theatre, mission info
    pub chunk2: Option<Chunk2Payload>,  // Player callsign, radios
    pub chunk3: Option<Chunk3Payload>,  // Mission briefing
    pub chunk4: Option<Chunk4Payload>,  // Recipients: Tanker, AWACS, etc.
    pub chunk5-8: ...,                  // More recipients (ATC, Allies)
    pub chunk9: Option<Chunk9Payload>,  // Menu/cargo data
    pub chunk10: Option<Chunk10Payload>, // Player position
    pub chunk11: Option<Chunk11Payload>, // RIO state (F-14)
    pub last_update: Option<Instant>,
}

// Intent execution result
pub enum CommResult {
    Executed { intent_id, recipient, freq },
    Blocked { intent_id, recipient, reason },
}
```

### Public API

```rust
use kiki_core::vaicom::{
    VaicomClient,           // Send commands to DCS
    VaicomStateListener,    // Receive state from DCS
    VaicomEventListener,    // Receive radio events
    VaicomRadioState,       // Radio frequency state
    RecipientRegistry,      // Find recipients by name/category
    execute_comm_intent,    // Execute a comm intent
    execute_jester_command, // Execute Jester AIRIO command
};
```

---

## Wire Format Specification

### State Chunks (Port 33492)

VAICOM broadcasts state in **11 chunks** (not 12 as some documentation claims):

| Chunk | Content | Key Fields |
|-------|---------|------------|
| 1 | Mission basics | `theatre`, `sortie`, `country`, `easycomms` |
| 2 | Player state | `playercallsign`, `id` (aircraft), `radios[]` |
| 3 | Mission briefing | `missiontitle`, `missionbriefing` |
| 4 | Recipients batch 1 | `availablerecipients`: Tanker, AWACS, Flight |
| 5 | Recipients: ATC 1 | `availablerecipients`: ATC |
| 6 | Recipients: ATC 2 | `availablerecipients`: ATC (overflow) |
| 7 | Recipients: Allies 1 | `availablerecipients`: Allied units |
| 8 | Recipients: Allies 2 | `availablerecipients`: Allies (overflow) |
| 9 | Menu/cargo | `menuauxdata`, `cargodata` |
| 10 | Player position | `bpos`, `cpos`, `viewexternal` |
| 11 | RIO state (F-14) | `riostate`, `jecmstate`, `intercept` |

### JSON Message Format

All messages are wrapped in a `payload` field:

```json
{
  "cid": 1,
  "client": "VAICOMPRO",
  "mode": "normal",
  "payload": {
    "theatre": "Caucasus",
    "sortie": 68400,
    "country": "USA"
  }
}
```

### Field Type Quirks

The VAICOM protocol has several type inconsistencies that required custom deserializers:

| Field | Documentation Says | Actual Wire Type | Solution |
|-------|-------------------|------------------|----------|
| `chunk1.sortie` | string | integer (68400) | `deserialize_string_or_number` |
| `chunk2.id` | u64 | string ("F-14B") | `deserialize_string_or_number` |
| `chunk2.tod` | string | integer (2) | `deserialize_string_or_number` |
| `chunk2.intercom` | string | integer (2) | `deserialize_string_or_number` |
| `recipient.freq` | f64 | string ("242000129.68841") | `deserialize_string_or_number_f64` |
| `radio.freq` | MHz (251.0) | Hz (242000422.956) | `normalize_freq_to_mhz()` |
| `radio.name` | "name" | "displayName" | `#[serde(alias = "displayName")]` |
| `radio.freq` | "freq" | "frequency" | `#[serde(alias = "frequency")]` |
| `recipient.id` | "id" | "id_" | `#[serde(rename = "id_")]` |

### Frequency Normalization

VAICOM sends frequencies in Hz (e.g., 242000422.956), but the aviation standard is MHz. The `normalize_freq_to_mhz()` function handles this:

```rust
fn normalize_freq_to_mhz(freq_raw: f64) -> f64 {
    if freq_raw > 100_000.0 {
        freq_raw / 1_000_000.0  // Hz to MHz
    } else {
        freq_raw  // Already MHz
    }
}
```

---

## Command Protocol

### RequestUpdate Command

Triggers DCS to broadcast current state:

```json
{
  "type": "mission.player.requestupdate",
  "client": "KIKI"
}
```

### AiComms Command

Executes a comm intent (e.g., request refuel from tanker):

```json
{
  "type": "mission.player.aicomms",
  "command": 109,
  "dcsid": "COMMS.TANKER_REQUEST_REFUEL",
  "reccat": "Tanker",
  "selectunit": 16777728,
  "selectrecipient": "Arco1-1",
  "insert": false,
  "parameters": [],
  "client": "KIKI"
}
```

### DeviceControl Command

Controls cockpit devices (radio tuning, switches):

```json
{
  "type": "mission.player.devicecontrol",
  "device": 3,
  "command": 3001,
  "value": 1.0,
  "extsequence": [],
  "devsequence": [],
  "client": "KIKI"
}
```

---

## Intent Mapping

The `intents.rs` module maps Kiki comm intents to VAICOM commands:

| Kiki Intent | VAICOM Command ID | VAICOM DCS ID | Recipient Category |
|---------------|-------------------|---------------|-------------------|
| `COMMS.TANKER_REQUEST_REFUEL` | 109 | Same | Tanker |
| `COMMS.AWACS_REQUEST_BOGEY_DOPE` | 201 | Same | AWACS |
| `COMMS.AWACS_REQUEST_PICTURE` | 202 | Same | AWACS |
| `COMMS.ATC_REQUEST_INBOUND` | 301 | Same | ATC |
| `COMMS.CARRIER_INBOUND` | 401 | Same | ATC |
| `COMMS.WINGMAN_ATTACK_MY_TARGET` | 501 | Same | Flight |

### Validation

Before executing a comm intent, the system validates:

1. **Recipient exists** — Found in `RecipientRegistry` (fuzzy matching with Levenshtein distance)
2. **Radio tuned** — Player's radio frequency matches recipient's frequency (±0.1 MHz tolerance)
3. **Frequency bypass** — Ground power and similar intents skip frequency validation

---

## Testing Infrastructure

### Unit Tests (95 passing)

```powershell
cargo test -p kiki-core vaicom --features scenario-yaml
```

Test coverage:
- Chunk deserialization (all 11 chunks)
- Protocol serialization (commands, state chunks)
- Radio state extraction
- Recipient discovery and fuzzy matching
- Intent validation and execution
- Frequency validation logic
- Mock emitters and receivers

### Live Test Harness

```powershell
cargo run -p kiki-tools --features scenario-yaml --bin vaicom-live-test -- \
  --batch --timeout-ms 15000 \
  --expect tests/scenarios/vaicom-live-arco11.yaml
```

Live test validates:
1. **Connection** — All 11 state chunks received
2. **State Parsing** — Theatre, callsign, recipients parsed correctly
3. **Radio Frequency** — Player tuned to expected frequency (±0.1 MHz tolerance)
4. **Commands** — Comm intents execute and events received

### Command Check Implementation

The command check (`checks/commands.rs`) uses:
- **Async VaicomClient** with `send_aicomms()` method on port 33491
- **Synchronous UDP listener** on port 44111 for radio events with timeout
- **Dry-run mode** validates setup without sending actual commands
- **Case-insensitive callsign matching** for event pattern recognition
- **Follow-up event collection** — After first matching event, waits 500ms for additional responses

### Scenario YAML Format

```yaml
metadata:
  name: "Arco Tanker Test"
  description: "F-14 + S-3B refueling scenario"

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
    expected_result: "Executed"
```

---

## Debugging Case Studies

### Case 1: RequestUpdate Type Mismatch

**Symptom**: No state chunks received despite correct port binding.

**Root Cause**: Wrong message type string:
- We sent: `"missiondata.request"`
- DCS expected: `"mission.player.requestupdate"`

**Fix**: One-line change in `protocol.rs`:
```rust
#[serde(rename = "mission.player.requestupdate")]
```

**Lesson**: Protocol integrations fail on simple string mismatches. Always read the receiver's source code.

### Case 2: Chunk 12 Doesn't Exist

**Symptom**: Test times out waiting for chunk 12.

**Root Cause**: VAICOM Lua code:
```lua
chunk[12] = {}  -- Defined but...
for i = 1, 11 do  -- ...never sent! Loop is 1-11
```

**Fix**: Updated connection check to expect chunks 1-11 only.

**Lesson**: Don't assume protocol details from variable names. Trace actual execution.

### Case 3: GUI Lua Logging

**Symptom**: `base.print()` debugging calls produce no output.

**Root Cause**: DCS has multiple Lua environments:
- Export scripts: `base.print()` works
- GUI scripts: Only `log.write('VAICOM.GUI', log.INFO, msg)` outputs to dcs.log

**Lesson**: Different DCS Lua environments have different logging mechanisms.

### Case 4: Type Mismatches in Wire Format

**Symptom**: Deserialization errors on live data.

**Root Cause**: Multiple field type inconsistencies between documentation and actual wire format (see table above).

**Fix**: Custom deserializers that handle both string and number types flexibly.

**Lesson**: Trust the actual wire data, not documentation. Always test against live DCS.

---

## vaicom-patcher Tool

The `vaicom-patcher` binary applies VAICOM Lua patches persistently without requiring the VAICOM Pro App:

```powershell
# Check current status
cargo run --bin vaicom-patcher -- status

# Apply patches (persistent until reverted)
cargo run --bin vaicom-patcher -- apply

# Revert to vanilla DCS
cargo run --bin vaicom-patcher -- revert

# Preview changes
cargo run --bin vaicom-patcher -- --dry-run apply
```

### Files Patched

| File | Location | Operation |
|------|----------|-----------|
| RadioCommandDialogsPanel.lua | DCS Root | Append |
| TabSheetBar.lua | DCS Root | Append |
| speech.lua | DCS Root | Append |
| common.lua | DCS Root | Append |
| gameMessages.lua | DCS Root | Replace |
| Export.lua | Saved Games | Append |
| VAICOMPRO.export.lua | Saved Games | Replace |

---

## Operational Checklist

### Prerequisites

- [ ] DCS World installed
- [ ] VAICOM Lua scripts patched (via vaicom-patcher or VAICOM Pro installer)
- [ ] VAICOM Pro Application is **NOT running**
- [ ] No other apps using ports 33491, 33492, 44111

### Port Verification

```powershell
# Check port bindings
Get-NetUDPEndpoint -LocalPort 33491,33492,44111 | 
  Select-Object LocalAddress, LocalPort, OwningProcess

# Verify scripts patched
Select-String -Path "C:\Program Files\Eagle Dynamics\DCS World OpenBeta\Scripts\UI\RadioCommandDialogPanel\RadioCommandDialogsPanel.lua" -Pattern "vaicom"
```

### Quick Test

```powershell
cargo run -p kiki-tools --features scenario-yaml --bin vaicom-live-test -- \
  --batch --timeout-ms 5000
```

Expected output:
```json
{
  "overall_success": true,
  "checks": [
    {"name": "VAICOM Connection", "success": true}
  ]
}
```

---

## Known Limitations

1. **Single client only** — kiki-core must be the only VAICOM client (no VAICOM Pro App)
2. **Mission required** — State chunks only broadcast when in a DCS mission
3. **Cockpit required** — Player must be in aircraft cockpit for full state
4. **F-14 RIO state** — Chunk 11 (RIO/Jester) only populated in F-14 Tomcat

---

## Future Work

1. **Jester Deep Integration** — Expand `jester.rs` for full AIRIO command coverage
2. **Radio Tuning** — Implement `DeviceControl` for automatic radio frequency tuning
3. **Event Parsing** — Expand `events.rs` for rich radio message parsing
4. **Multi-Aircraft Support** — Test and document support for other aircraft modules

---

## References

- **VAICOM-Community Source**: `third_party/VAICOM-Community/` (local submodule)
- [VAICOM <-> DCS UDP](../ipc/vaicom-dcs-udp.md)
- [VAICOM Patcher Architecture](../../crates/kiki-tools/src/patcher/architecture.md)
- [VAICOM Live Test](../tools/vaicom-live-test.md)
- [Debugging Case Studies](../knowledge/vaicom-debugging-case-studies.md)
- [Comms Intent Specifications](../specs/comms-intents.md)
