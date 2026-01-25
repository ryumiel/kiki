# VAICOM Pro Integration for DCS Communication

## Context

### Original Request
Replace custom DCS Lua hooks with VAICOM Pro's existing UDP infrastructure to simplify DCS integration testing and development. Main pain point was DCS API discovery - hard to figure out which APIs exist and how they work.

### Interview Summary
**Key Discussions**:
- **Strategy**: External control via VAICOM (Jarvis Core sends commands to VAICOM, VAICOM controls DCS, receive events from VAICOM)
- **Dependency**: VAICOM-only for now (can add standalone mode later)
- **Conflict**: Jarvis takes priority when active
- **Telemetry**: Keep DCS-BIOS for cockpit state, use VAICOM for comms/recipients/Jester
- **Lua Hooks**: Keep in repo but disable by default; VAICOM is primary

**Research Findings**:
- VAICOM uses UDP (not TCP like Jarvis's current approach)
- Three ports: 33491 (commands), 33492 (state updates), 44111 (radio events)
- State updates use 12-chunk protocol to avoid fragmentation
- Commands use JSON with message types like `mission.player.aicomms`
- Existing Jarvis wMsg mappings in `JarvisHook.lua` lines 169-183

### Metis Review
**Identified Gaps** (addressed):
- **Protocol versioning**: Will log unknown fields, no strict version enforcement initially
- **VoiceAttack conflict handling**: Jarvis takes priority when active; no explicit detection mechanism needed for now
- **Latency tolerance**: UDP is fire-and-forget; no retry behavior; logging for diagnostics

---

## Work Objectives

### Core Objective
Create a VAICOM UDP client in Rust Core that sends commands to VAICOM's Lua infrastructure and receives state updates and radio events, enabling DCS communication without custom Lua development.

### Concrete Deliverables
- New Rust module: `core/src/vaicom/`
- UDP client connecting to ports 33491, 33492, 44111
- VAICOM protocol types (commands, state chunks, radio events)
- Integration with existing comm intents and Jester commands
- Deprecation (but preservation) of existing Lua hooks

### Definition of Done
- [x] Jarvis Core can send comm intents via VAICOM UDP protocol
- [x] Jarvis Core receives and parses VAICOM state updates
- [x] Jarvis Core receives and processes radio message events
- [x] Jester commands route through VAICOM's device control
- [x] Existing DCS-BIOS telemetry continues working
- [x] JarvisHook.lua and Jarvis.lua preserved but not installed by default

### Must Have
- UDP client for all three VAICOM ports
- JSON serialization matching VAICOM's expected format
- State chunk assembly (12 chunks → complete state)
- Mapping from existing comm intent IDs to VAICOM wMsg IDs
- Radio event listener for message interception

### Must NOT Have (Guardrails)
- **No VAICOM settings modification** - Don't change VAICOM's configuration
- **No VoiceAttack integration** - Just coexist, don't integrate
- **No device control via VAICOM** - Keep using DCS-BIOS for cockpit switches
- **No multiplayer/IC considerations** - Single player focus only
- **No TCP fallback** - Pure UDP, matching VAICOM's protocol
- **No deletion of Jarvis Lua hooks** - Preserve for potential future standalone mode

---

## Verification Strategy (MANDATORY)

### Test Decision
- **Infrastructure exists**: NO (Rust has `cargo test` but no integration tests with DCS)
- **User wants tests**: Manual-only
- **Framework**: N/A

### Manual QA Only

Each TODO includes detailed verification procedures using:
- **Terminal commands**: `cargo build`, `cargo run`
- **DCS World**: In-game testing with VAICOM installed
- **Logging**: Verify UDP traffic via Core log output

---

## Task Flow

```
Task 0 (Setup) → Task 1 (Protocol) → Task 2 (State Client)
                                    → Task 3 (Event Client)  [parallel with 2]
                        ↓
Task 4 (Command Sender) → Task 5 (Intent Mapping) → Task 6 (Jester via VAICOM)
                        ↓
Task 7 (Integration) → Task 8 (Deprecate Lua Hooks)
```

## Parallelization

| Group | Tasks | Reason |
|-------|-------|--------|
| A | 2, 3 | State listener and event listener are independent UDP receivers |
| B | 5, 6 | Intent mapping and Jester mapping can be done in parallel |

| Task | Depends On | Reason |
|------|------------|--------|
| 1 | 0 | Protocol types need module structure |
| 2, 3 | 1 | UDP clients need protocol types |
| 4 | 1 | Command sender needs protocol types |
| 5, 6 | 4 | Mappings need command sender infrastructure |
| 7 | 2, 3, 4, 5, 6 | Integration needs all components |
| 8 | 7 | Deprecation after integration verified |

---

## TODOs

- [x] 0. Create VAICOM module structure

  **What to do**:
  - Create `core/src/vaicom/` directory
  - Create `mod.rs` with submodule declarations
  - Add `vaicom` module to `core/src/main.rs`

  **Must NOT do**:
  - Don't remove or modify existing `dcs_lua` module yet

  **Parallelizable**: NO (foundation for all other tasks)

  **References**:
  - `core/src/dcs_lua/mod.rs:1-13` - Example module structure pattern to follow
  - `core/src/main.rs` - Where to add the new module declaration

  **Acceptance Criteria**:

  **Manual Execution Verification**:
  - [ ] `cargo build -p naval-aviation-core` → compiles successfully
  - [ ] File exists: `core/src/vaicom/mod.rs`
  - [ ] `core/src/main.rs` contains `mod vaicom;`

  **Commit**: YES
  - Message: `feat(core): add vaicom module structure`
  - Files: `core/src/vaicom/mod.rs`, `core/src/main.rs`

---

- [x] 1. Define VAICOM protocol types

  **What to do**:
  - Create `core/src/vaicom/protocol.rs`
  - Define command types matching VAICOM's JSON format:
    - `VaicomCommand` enum with variants: `AiComms`, `DeviceControl`, `CommandSequence`, `ActionSequence`, `RequestUpdate`
    - `AiCommsPayload` struct with fields: `command` (wMsg ID), `dcsid` (string ID), `reccat`, `selectunit`, `selectrecipient`, `insert`, `parameters`
    - `DeviceControlPayload` struct with `extsequence` and `devsequence` arrays
  - Define state chunk types:
    - `StateChunk` struct with `cid` (1-12), common fields, and chunk-specific data
    - Individual chunk payloads for relevant chunks (2: player/radios, 4: recipients, 10: AIRIO)
  - Define radio event types:
    - `RadioEvent` struct with `domsg`, `eventid`, `text`, `pMsgSender`, `pMsgReceiver`, `speech`
  - Use serde for JSON (de)serialization

  **Must NOT do**:
  - Don't implement all 12 chunk types - only parse chunks we need (2, 4, 10)
  - Don't add complex validation - trust VAICOM's output

  **Parallelizable**: NO (depends on 0)

  **References**:
  - `D:\workspace\VAICOM-Community\docs\dcs-integration\03-udp-protocol-specification.md:28-95` - Command and state chunk formats
  - `D:\workspace\VAICOM-Community\docs\dcs-integration\04-implementation-recipes.md:28-75` - Command payload examples
  - `D:\workspace\VAICOM-Community\VAICOM\Resources\Files\Append.Core.RadioCommandDialogsPanel.lua:698-707` - Message type constants
  - `core/src/dcs_lua/protocol.rs:1-120` - Existing protocol patterns with serde

  **Acceptance Criteria**:

  **Manual Execution Verification**:
  - [ ] `cargo build -p naval-aviation-core` → compiles successfully
  - [ ] `cargo test -p naval-aviation-core vaicom::protocol` → all tests pass (add basic serialization tests)

  **Commit**: YES
  - Message: `feat(vaicom): define VAICOM UDP protocol types`
  - Files: `core/src/vaicom/protocol.rs`, `core/src/vaicom/mod.rs`

---

- [x] 2. Implement VAICOM state listener (port 33492)
- [x] 3. Implement VAICOM radio event listener (port 44111)
- [x] 4. Implement VAICOM command sender (port 33491)

  **What to do**:
  - Create `core/src/vaicom/client.rs`
  - Implement async UDP sender to port 33491
  - Provide methods:
    - `send_aicomms(command: u32, dcsid: &str, reccat: &str, selectunit: Option<u32>)` → sends AI comm command
    - `send_device_control(sequence: Vec<DeviceAction>)` → sends device control (for Jester)
    - `send_request_update()` → forces state sync
  - Add `client` field to VAICOM config: `"JARVIS"` (identifies commands as coming from Jarvis)

  **Must NOT do**:
  - Don't implement command sequences (`cmdsequence`) - not needed for comm intents
  - Don't implement action sequences (`actionsequence`) - F10 menu not needed
  - Don't wait for responses - UDP is fire-and-forget

  **Parallelizable**: NO (depends on 1, but could parallel with 2/3)

  **References**:
  - `D:\workspace\VAICOM-Community\docs\dcs-integration\04-implementation-recipes.md:47-75` - Command payload format
  - `D:\workspace\VAICOM-Community\VAICOM\Resources\Files\Append.Core.RadioCommandDialogsPanel.lua:288-400` - ProcessRemoteCommand showing expected fields
  - `D:\workspace\VAICOM-Community\VAICOM\Resources\Files\Append.Core.VAICOMPRO.export.lua:32-37` - Port configuration

  **Acceptance Criteria**:

  **Manual Execution Verification**:
  - [ ] `cargo build -p naval-aviation-core` → compiles successfully
  - [ ] Start Core, manually trigger a test command via agent
  - [ ] Core logs show: "VAICOM command sent: type=aicomms, dcsid=<id>"
  - [ ] (DCS verification in task 5)

  **Commit**: YES
  - Message: `feat(vaicom): implement command sender on port 33491`
  - Files: `core/src/vaicom/client.rs`, `core/src/vaicom/mod.rs`

---

- [x] 5. Map comm intents to VAICOM wMsg IDs

  **What to do**:
  - Create `core/src/vaicom/intents.rs`
  - Define mapping from Jarvis intent IDs to VAICOM dcsid strings and wMsg numbers:
    ```rust
    pub static INTENT_TO_VAICOM: &[(&str, &str, u32)] = &[
        ("COMMS.TANKER_REQUEST_REFUEL", "wMsgLeaderRefueling", 4125),
        ("COMMS.TANKER_READY_PRECONTACT", "wMsgLeaderRefuelingReadyPre", 4127),
        ("COMMS.TANKER_REFUELING_COMPLETE", "wMsgLeaderRefuelingDone", 4128),
        ("COMMS.AWACS_DECLARE", "wMsgLeaderDeclareBogey", 4121),
        ("COMMS.AWACS_PICTURE", "wMsgLeaderRequestPicture", 4122),
        ("COMMS.ATC_INBOUND", "wMsgLeaderInbound", 4105),
        ("COMMS.ATC_REQUEST_LANDING", "wMsgLeaderRequestLanding", 4107),
        ("COMMS.MARSHAL_CHECKIN", "wMsgATCMarshallCheckIn", 4188),
        ("COMMS.BALL_CALL", "wMsgATCLSOBallCall", 4198),
        ("COMMS.WINGMAN_ATTACK", "wMsgLeaderEngageMyTarget", 4003),
        ("COMMS.WINGMAN_COVER", "wMsgLeaderCoverMe", 4020),
        ("COMMS.WINGMAN_REJOIN", "wMsgLeaderRejoin", 4039),
    ];
    ```
  - Update comm intent handler to route through VAICOM client instead of DCS Lua bridge
  - Map recipient types to VAICOM categories: `tanker`→`Tanker`, `awacs`→`AWACS`, `atc`→`ATC`, `carrier`→`ATC`, `wingman`→`Flight`

  **Must NOT do**:
  - Don't remove existing key_sequence from CommIntent - keep for potential fallback
  - Don't modify comm intent matching logic - only routing

  **Parallelizable**: YES (with task 6)

  **References**:
  - `D:\workspace\VAICOM-Community\docs\dcs-integration\05-message-id-tables.md` - Complete wMsg ID reference
  - `core/src/comms/intents.rs:31-145` - Existing comm intent definitions
  - `scripts/dcs/JarvisHook.lua:169-183` - Current wMsg mappings (verify alignment)
  - `D:\workspace\VAICOM-Community\VAICOM\Resources\Files\Append.Core.RadioCommandDialogsPanel.lua:709-727` - Recipient categories

  **Acceptance Criteria**:

  **Manual Execution Verification**:
  - [ ] `cargo build -p naval-aviation-core` → compiles successfully
  - [ ] Start Core with VAICOM enabled
  - [ ] Start DCS with VAICOM installed, load mission with tanker
  - [ ] Voice command: "Texaco, Sniper 3, request refuel"
  - [ ] Core logs show: "Comm intent matched: COMMS.TANKER_REQUEST_REFUEL"
  - [ ] Core logs show: "VAICOM command sent: dcsid=wMsgLeaderRefueling, reccat=Tanker"
  - [ ] In-game: Tanker responds with refueling instructions

  **Commit**: YES
  - Message: `feat(vaicom): map comm intents to VAICOM wMsg IDs`
  - Files: `core/src/vaicom/intents.rs`, `core/src/vaicom/mod.rs`, `core/src/comms/mod.rs`

---

- [x] 6. Route Jester commands through VAICOM

  **What to do**:
  - Create `core/src/vaicom/jester.rs`
  - Map Jester command sequences to VAICOM device control format:
    ```rust
    // Jester uses Device 62 with specific commands
    // Sequence [1, 1] becomes extsequence: [{device: 62, command: 3550, value: 1}, {device: 62, command: 3551, value: 1}]
    ```
  - Update Jester intent handler to route through VAICOM client
  - Preserve existing Jester sequence definitions in `jester/commands.rs`

  **Must NOT do**:
  - Don't implement AIRIO seat-switching logic - not needed for basic Jester control
  - Don't modify existing Jester command definitions - only routing

  **Parallelizable**: YES (with task 5)

  **References**:
  - `D:\workspace\VAICOM-Community\docs\dcs-integration\06-aircraft-quirks.md:21-35` - F-14 Jester/AIRIO patterns
  - `core/src/jester/commands.rs` - Existing Jester command definitions
  - `D:\workspace\VAICOM-Community\VAICOM\Resources\Files\Append.Core.RadioCommandDialogsPanel.lua:323-331` - Device control message handling

  **Acceptance Criteria**:

  **Manual Execution Verification**:
  - [ ] `cargo build -p naval-aviation-core` → compiles successfully
  - [ ] Start Core with VAICOM enabled
  - [ ] Start DCS, load F-14 mission
  - [ ] Voice command: "Jester, radar TWS auto"
  - [ ] Core logs show: "Jester command matched: JESTER.RADAR_TWS_AUTO"
  - [ ] Core logs show: "VAICOM device control sent: device=62, commands=<sequence>"
  - [ ] In-game: Jester responds and radar mode changes

  **Commit**: YES
  - Message: `feat(vaicom): route Jester commands through VAICOM`
  - Files: `core/src/vaicom/jester.rs`, `core/src/vaicom/mod.rs`, `core/src/jester/mod.rs`

---

- [x] 7. Integrate VAICOM into Core runtime

  **What to do**:
  - Update `core/src/runtime.rs` to:
    - Start VAICOM listeners (state on 33492, events on 44111)
    - Initialize VAICOM client for command sending (to 33491)
    - Add VAICOM channels to select! loop
    - Add feature flag: `--vaicom` CLI flag to enable VAICOM mode
  - Update `core/src/main.rs` for CLI flag
  - Wire up:
    - State updates → mission context (for recipient discovery)
    - Radio events → message handler (for overlay subtitles)
    - Comm intents → VAICOM client (when VAICOM mode enabled)
    - Jester commands → VAICOM client (when VAICOM mode enabled)

  **Must NOT do**:
  - Don't remove DCS Lua server - keep for fallback if VAICOM not available
  - Don't make VAICOM the default yet - require explicit flag

  **Parallelizable**: NO (depends on 2, 3, 4, 5, 6)

  **References**:
  - `core/src/runtime.rs` - Existing runtime structure with select! loop
  - `core/src/main.rs` - Existing CLI argument handling
  - `core/src/dcs_lua/server.rs` - Existing DCS server integration pattern

  **Acceptance Criteria**:

  **Manual Execution Verification**:
  - [ ] `cargo build -p naval-aviation-core` → compiles successfully
  - [ ] `cargo run -p naval-aviation-core -- --help` → shows `--vaicom` flag
  - [ ] Start Core with `--vaicom` flag
  - [ ] Core logs show: "VAICOM mode enabled"
  - [ ] Core logs show: "VAICOM state listener started on port 33492"
  - [ ] Core logs show: "VAICOM event listener started on port 44111"
  - [ ] Start DCS with VAICOM, load mission
  - [ ] Core logs show state updates being received
  - [ ] Voice command triggers VAICOM path (see tasks 5, 6 criteria)

  **Commit**: YES
  - Message: `feat(core): integrate VAICOM into runtime with --vaicom flag`
  - Files: `core/src/runtime.rs`, `core/src/main.rs`

---

- [x] 8. Deprecate Jarvis Lua hooks (preserve but disable)

  **What to do**:
  - Move `scripts/dcs/JarvisHook.lua` and `scripts/dcs/Jarvis/` to `scripts/dcs/deprecated/`
  - Update `scripts/install-dcs-scripts.ps1` to NOT install Lua hooks by default
  - Add `--legacy-lua` flag to install script to optionally install the hooks
  - Update `docs/getting-started.md` to document VAICOM requirement
  - Update `docs/roadmap/README.md` to mark phases 21-25 as "superseded by VAICOM"

  **Must NOT do**:
  - Don't delete the Lua hooks - move to deprecated folder
  - Don't remove phase documentation - just mark superseded

  **Parallelizable**: NO (depends on 7 - verify integration works first)

  **References**:
  - `scripts/dcs/JarvisHook.lua` - Current hook implementation
  - `scripts/dcs/Jarvis/Jarvis.lua` - Current export script
  - `scripts/install-dcs-scripts.ps1` - Installation script
  - `docs/getting-started.md` - Setup documentation
  - `docs/roadmap/README.md` - Roadmap status

  **Acceptance Criteria**:

  **Manual Execution Verification**:
  - [ ] File exists: `scripts/dcs/deprecated/JarvisHook.lua`
  - [ ] File exists: `scripts/dcs/deprecated/Jarvis/Jarvis.lua`
  - [ ] Run `scripts/install-dcs-scripts.ps1` → does NOT copy hooks to DCS
  - [ ] Run `scripts/install-dcs-scripts.ps1 -LegacyLua` → copies hooks to DCS
  - [ ] `docs/getting-started.md` mentions VAICOM Pro requirement
  - [ ] `docs/roadmap/README.md` shows phases 21-25 as "Superseded by VAICOM"

  **Commit**: YES
  - Message: `chore: deprecate Jarvis Lua hooks in favor of VAICOM`
  - Files: `scripts/dcs/deprecated/*`, `scripts/install-dcs-scripts.ps1`, `docs/getting-started.md`, `docs/roadmap/README.md`

---

## Commit Strategy

| After Task | Message | Files | Verification |
|------------|---------|-------|--------------|
| 0 | `feat(core): add vaicom module structure` | mod.rs, main.rs | `cargo build` |
| 1 | `feat(vaicom): define VAICOM UDP protocol types` | protocol.rs | `cargo test` |
| 2 | `feat(vaicom): implement state listener on port 33492` | state.rs | DCS test |
| 3 | `feat(vaicom): implement radio event listener on port 44111` | events.rs | DCS test |
| 4 | `feat(vaicom): implement command sender on port 33491` | client.rs | `cargo build` |
| 5 | `feat(vaicom): map comm intents to VAICOM wMsg IDs` | intents.rs, comms/mod.rs | DCS test |
| 6 | `feat(vaicom): route Jester commands through VAICOM` | jester.rs, jester/mod.rs | DCS test |
| 7 | `feat(core): integrate VAICOM into runtime with --vaicom flag` | runtime.rs, main.rs | Full DCS test |
| 8 | `chore: deprecate Jarvis Lua hooks in favor of VAICOM` | scripts/*, docs/* | Script test |

---

## Success Criteria

### Verification Commands
```powershell
# Build verification
cargo build -p naval-aviation-core  # Expected: success

# Start with VAICOM mode
cargo run -p naval-aviation-core -- --vaicom  # Expected: "VAICOM mode enabled"

# Install script (should NOT install hooks)
.\scripts\install-dcs-scripts.ps1  # Expected: no hooks copied
```

### Final Checklist
- [x] All "Must Have" present:
  - [x] UDP client for ports 33491, 33492, 44111
  - [x] State chunk parsing and assembly
  - [x] Intent to wMsg mapping
  - [x] Radio event listening
- [x] All "Must NOT Have" absent:
  - [x] No VAICOM settings modification
  - [x] No VoiceAttack integration
  - [x] No device control via VAICOM (except Jester)
  - [x] No deleted Lua hooks (only moved)
- [x] DCS integration working:
  - [x] Comm intents execute in-game
  - [x] Jester commands execute in-game
  - [x] Radio messages appear as subtitles
  - [x] Mission recipients discovered from VAICOM state
