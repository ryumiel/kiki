# VAICOM & DCS Integration Knowledge

## Overview

VAICOM PRO (v3.0.8.1+) is the primary integration for DCS World communication automation. It
exposes three UDP ports — 33491 (commands), 33492 (state), 44111 (events) — and relies on a
Lua script injected into DCS that must be triggered by opening the comm menu before it begins
broadcasting. The Kiki runtime reconciles VAICOM state, DCS-BIOS telemetry, and DCS Lua export
data into a unified `WorldModel` (`crates/kiki-api/src/world_model/mod.rs`) backed by
`ContextSnapshotV2` (`crates/kiki-core/src/context_v2.rs`).

This note complements the canonical VAICOM adapter and architecture docs in
[../../crates/kiki-dcs/src/vaicom/README.md](../../crates/kiki-dcs/src/vaicom/README.md),
[../ipc/vaicom-dcs-udp.md](../ipc/vaicom-dcs-udp.md),
[../arch/vaicom-comms-model.md](../arch/vaicom-comms-model.md), and
[../arch/unified-dcs-data-plane.md](../arch/unified-dcs-data-plane.md). It
keeps the practical integration findings and source-specific pitfalls that
would otherwise become shadow architecture prose.

## Key Learnings

### 1. RequestUpdate Must Include a `debug` Field

VAICOM Lua calls `debugmode(message.debug)` in `ApplySettings()`. If the JSON payload has no
`debug` field, `nil` is passed to `dcsoptions.setOption()`, which may set an unintended debug
configuration value. Processing continues normally — state chunks will still be sent — but
including `"debug": false` in every `RequestUpdate` message is recommended to avoid unexpected
config side effects. The VAICOM Pro app always includes this field.

- Protocol variant: `crates/kiki-dcs/src/vaicom/protocol.rs` — `VaicomCommand::RequestUpdate { debug: bool }`
- All construction sites must supply `debug: false` (client, mock, live-test helpers)
- Reference: `scripts/vaicom-lua/` for Lua source (embedded at compile time)

### 2. ConnectionCheck Must Bind to 0.0.0.0, Not 127.0.0.1

VAICOM Lua broadcasts state to `127.0.0.1:33492`, but on some Windows configurations a UDP
socket bound to `127.0.0.1` will not receive datagrams from DCS. Binding to `0.0.0.0` (all
interfaces) ensures packets are received regardless of routing.

- File: `crates/kiki-tools/src/live_test/checks/connection.rs`
- The `ConnectionCheck` struct takes a configurable `bind_ip` field; default is `0.0.0.0`

### 3. VAICOM Lua Must Be Initialized Before State Arrives

The VAICOM Lua script does not begin broadcasting until the player opens the comm menu (default
`\` key) at least once per mission. Before that trigger, no UDP state packets are sent.
Additionally, the player must be in-cockpit (not in the briefing or mission menu).

### 4. Mission Lifecycle: Legacy VAICOM and Observed Producer Sessions

In [legacy ingestion](../../crates/kiki-runtime/src/runtime/vaicom_task.rs), an explicit
`MissionStart` suppresses duplicate start inference on the next snapshot. Otherwise,
[`detect_new_mission`](../../crates/kiki-dcs/src/vaicom/state.rs) infers a start when
there is no previous identity or when `id`, `playerunitid`, `missiontitle`, or `easycomms`
changes. `MissionEnd` clears the stored identity and current state and enters Ready Room
mode. A fresh snapshot exits Ready Room mode.

With producer context enabled, Core suppresses publication of both explicit and inferred
legacy mission boundaries. Core assigns a mission UUID to each
[observed producer session](../ipc/core-rio.md#observed-mission-context).

### 5. Recipient Registry: HashMap of HashMaps, Not Arrays

The `CommsState.recipients` field is typed as `HashMap<String, HashMap<u64, Recipient>>` — outer
key is category string, inner key is unit ID. It serializes to nested JSON objects, not arrays.
Any CLI or client code that calls `.as_array()` on recipient data will silently get nothing.

- Registry: `crates/kiki-dcs/src/vaicom/recipients.rs` — `RecipientRegistry::from_state()`
- World model path: `crates/kiki-api/src/world_model/recipients.rs` — `recipients_by_category()`
- Serde rename: the `id` field on `Recipient` is serialized as `"id_"` (not `"id"` or `"unitId"`)
- Frequency normalization (`normalize_freq_to_mhz`) must be applied to both `freq` and `altfreq`
  at both normalization sites; the function is idempotent (divides by 1M only if >100,000)

### 6. DCS-BIOS Control ID Names Must Be Verified Against the Catalog

Several control IDs commonly referenced in design docs differ from the names actually exported by
DCS-BIOS. Always verify against `contracts/f14-catalog.json` before using a name in code.
Known corrections:

| Wrong Name              | Correct Name            |
|-------------------------|-------------------------|
| `PLT_MASTER_ARM`        | `PLT_MASTER_ARM_SW`     |
| `AFTERBURNER_ZONE_L/R`  | `AFTERBURNER_ZONE_LEFT/RIGHT` |
| `PLT_NOZZLE_POS_L/R`    | `PLT_ENGINE_NOZZLE_L/R` |
| `PLT_HYD_PRESS_UTIL`    | `PLT_HYD_PRESS_COMB`    |
| `PLT_HYD_PRESS_FLIGHT`  | `PLT_HYD_PRESS_FLY`     |
| `PLT_GEN_L/R`           | `PLT_L_GEN_SW` / `PLT_R_GEN_SW` |
| `PLT_SAS_PITCH/ROLL`    | `PLT_AFCS_PITCH/ROLL`   |
| `PLT_CAUTION_FUELLOW`   | `PLT_WARN_LFUELLOW` + `PLT_WARN_RFUELLOW` |
| `PLT_BINGO_LIGHT`       | `PLT_WARN_BINGO`        |
| `PLT_BATT_SWITCH`       | **does not exist**      |
| `PLT_WING_SWEEP_CMD/ACT`| **does not exist**      |

Files: `crates/kiki-dcs/src/dcs_bios/telemetry.rs`, `contracts/f14-catalog.json`

### 7. DCS-BIOS Sensor Extraction Must Be Resilient to Partial Data

Using the `?` operator when extracting multi-sensor fields (e.g., weight-on-wheels, altitude
drums) causes the entire result to become `None` if any single sensor is absent. Use
`.map(|v| condition).unwrap_or(default)` instead, following the pattern in `extract_gear_state`.

```rust
// Resilient pattern:
let nose = catalog_address("EXT_WOW_NOSE")
    .extract(memory)
    .map(|v| v == 1)
    .unwrap_or(false);
```

- File: `crates/kiki-dcs/src/dcs_bios/telemetry.rs`
- Also applies to altitude drum extraction (`extract_altitude`)

### 8. Cold-Dark Detection via Gun Rate LEDs

Do not use generator switches (`PLT_L_GEN_SW`, `PLT_R_GEN_SW`) as the primary electrical bus
power indicator — their values can be ambiguous (maxValue 2 means a value of 1 maps to 0.5 in
normalized form). The canonical power-state signal is the gun rate LEDs:

- `PLT_GUN_RATE_HIGH` (address 4820, mask 2048) or `PLT_GUN_RATE_LOW` (mask 4096) on → `Running`
- Both off → `Unpowered`
- Neither data present → `Unknown`

Implementation: `crates/kiki-api/src/world_model/bios_mapping.rs` — `determine_power_state()`

### 9. DCS Lua Adapter: Lua Is the Server, Core Is the Client (Port 44100)

The shipped [KikiExport.lua](../../scripts/dcs/KikiExport.lua) binds its TCP server to
`127.0.0.1:44100` (loopback). Core connects as the TCP client. Installed copies may
differ, so check the host and port in the script DCS actually loads.

- Core client: `crates/kiki-dcs/src/dcs_lua/` (was `DcsLuaServer`, now `DcsLuaClient`)
- Runtime spawn: `crates/kiki-runtime/src/runtime/lua_task.rs` — `run_dcs_lua_client()`

### 10. KikiExport.lua: Wall-Clock Throttling, Not Frame-Count

Frame-counter throttling (`frame_counter >= interval`) is FPS-dependent. Use wall-clock time:
`socket.gettime() - last_send_time >= SEND_INTERVAL_S` for stable 10 Hz emission.

The `LoIsOwnshipExportAllowed` capability check has a subtle Lua pitfall:
`fn and fn() or true` evaluates to `true` even when `fn()` returns `false`. Use an explicit
`pcall` + `result ~= false` pattern instead.

### 11. Unified World Model: Per-Section Multi-Source Merge

`WorldModel` (`crates/kiki-api/src/world_model/mod.rs`) owns both a v1 `ContextSnapshot`
(deprecated) and the authoritative `ContextSnapshotV2` (`snapshot_v2`). Updates are split by
source:

- `update_bios_sections(&HashMap<String, ControlValue>)` — replaces the `bios` control map and re-derives power state and flight phase
- `merge_lua(&LuaSnapshot)` — merges engine actuals, fuel, extended kinematics, identity, armament into the `lua` section

A critical bug: `update_from_telemetry()` previously passed a default telemetry struct to
`update_bios_sections()`, which silently zeroed all v2 BIOS sections at runtime. The fix passes
the live control map that `IngestCoordinator::extract_bios_map()` returns.

### 12. ContextSnapshotV2 and the `_meta` Fields

The v2 snapshot (`crates/kiki-core/src/context_v2.rs`) has `_meta` fields (e.g., `kinematics_meta`,
`engine_meta`) for internal staleness tracking. These must be annotated with
`#[serde(skip_serializing, default)]` so they are excluded from JSON output — the contract
schema (`contracts/unified-state.schema.json`) has `additionalProperties: false` and will
reject them otherwise.

### 13. Warning Key Naming: Bare Names Without Prefix

The `SnapshotWarnings.warnings` field is a `HashMap<String, bool>`. Keys must use bare names
without a "warn_" prefix. Canonical names: `bingo`, `lgen`, `rgen`, `fuel_low_l`, `fuel_low_r`.
Using prefixed keys (e.g., `warn_bingo`) caused inconsistency between the world model and the
ingest coordinator.

### 14. Multi-Source State Reconciliation: VAICOM as Comms Source, DCS-BIOS as Telemetry Source

The `WorldModel` aggregates three source channels, each tracked independently via
`SourceStatusMap`:

- `dcs_bios` — cockpit gauges, gear, warnings, weight-on-wheels (UDP multicast 239.255.50.10:5010)
- `vaicom_state` — comms world (recipients, mission, player, radios) via UDP 33492
- `vaicom_events` — mission lifecycle events (start/end, radio messages) via UDP 44111
- `dcs_lua` — flight actuals (IAS, VS, mach, engine, armament) via TCP 44100

Lua IAS overrides DCS-BIOS IAS when available. Phase detection falls back to `Enroute` with
0.3 confidence when IAS is `None` (Lua disconnected); it must not assume 0 kt (that would trigger
false `Approach` classification).

### 15. Terrain Preset Radio Frequencies Are Stored in Hz

DCS terrain Lua files (e.g., `Orig.Terrain.Siani.radio.lua`) store frequencies as Hz
(e.g., `118500000.0`), not MHz. The same `normalize_freq_to_mhz` idempotent function used for
VAICOM recipients should be applied here. Callsigns can be empty (`callsign = {}`), frequencies
can be unassigned (`frequency = {}`), and duplicate callsigns exist — all must be handled.

### 16. DCS-BIOS Sync Sequence Required Before Frame Processing

The DCS-BIOS parser requires a specific sync sequence (`0x55 0x55 0x55 0x55`) before it begins
processing frames. Until this sequence is received, all incoming bytes are discarded. If
telemetry appears "stuck" after connection, the most likely cause is that the sync sequence
hasn't arrived yet (e.g., DCS-BIOS export script not running or multicast not reaching Core).

- Parser: `crates/kiki-dcs/src/dcs_bios/` — sync detection in frame parser
- The sync sequence marks the start of a valid DCS-BIOS frame boundary

### 17. DCS-BIOS Heartbeat Drop Detection

Heartbeat checks in `telemetry.rs` detect if DCS has stopped exporting data. If no DCS-BIOS
frames arrive within the heartbeat timeout, Core marks the `dcs_bios` source as `Stale` in
`SourceStatusMap`. This prevents stale cockpit data from being served to the Agent as if it
were current.

- Implementation: `crates/kiki-dcs/src/dcs_bios/telemetry.rs`
- Status tracking: `crates/kiki-api/src/world_model/mod.rs` — `WorldModel.sources`
  (`SourceStatusMap` comes from `crates/kiki-core/src/world_model_types.rs`)

## Common Pitfalls

- **Silent Lua failures**: VAICOM Lua errors produce no visible output in DCS. If state chunks
  never arrive on port 33492, the most likely cause is a malformed `RequestUpdate` payload
  (wrong `type` string is the most common — see Case Study above). Consult
  the VAICOM Lua sources in `scripts/vaicom-lua/`.

- **Wrong protocol string constants**: A single character difference in a message type string
  causes complete protocol mismatch. If the official VAICOM app works but Kiki does not, the
  issue is almost certainly in the JSON field names or type string values, not the infrastructure.

- **Same-title re-entry**: In legacy mode, check whether `MissionEnd` arrived. Clearing
  the identity lets the next snapshot infer a start even if all fields match, unless an
  explicit start already arrived. With producer context, compare mission UUIDs: a stop
  and restart under the same title gets a new UUID; a duplicate observation of the same
  verified active session keeps its UUID.

- **DCS-BIOS ID lookup failures**: IDs that work in theory but produce no data at runtime are
  almost always renamed. Verify every new ID against `contracts/f14-catalog.json` before coding.

- **`luac` is unavailable on Windows dev machines**: Use `python -c "from luaparser import ast;
  ast.parse(...)"` for Lua syntax validation, or manual block-balance analysis.

- **Phase detection false positives**: `unwrap_or(true)` on `Option<f32>` speed checks means
  "if no data, assume speed OK for Approach" — this triggers false Approach at altitude when
  DCS Lua is disconnected. Always use `unwrap_or(false)` for approach gate speed checks.

- **v2 BIOS sections zeroed at runtime**: Passing an empty control map to
  `update_bios_sections` silently zeroes all BIOS v2 data. Always pass the live map from
  `IngestCoordinator::extract_bios_map()`.

## Related Docs

- [DCS Lua Script API Guide](dcs-lua-api.md)
- [VAICOM Adapter](../../crates/kiki-dcs/src/vaicom/README.md)
- [VAICOM <-> DCS UDP](../ipc/vaicom-dcs-udp.md)
- [VAICOM Patcher Architecture](../../crates/kiki-tools/src/patcher/architecture.md)
- [F-14 PROXY Device Architecture](../../crates/kiki-dcs/src/vaicom/jester/architecture.md)
- [Unified DCS Data Plane Architecture](../arch/unified-dcs-data-plane.md)
- [VAICOM Comms Model Design](../arch/vaicom-comms-model.md)
- [DCS-BIOS Catalog and Subscriptions](../arch/dcs-bios-catalog-and-subscriptions.md)
- [DCS Data Source Implementation](../arch/dcs-data-source-implementation.md)
- [Debugging Case Studies](vaicom-debugging-case-studies.md)
