# DCS Data Source Implementation

> **Status:** Implemented
> **Implementation:** `crates/kiki-api/src/world_model/mod.rs`, `crates/kiki-api/src/world_model/bios_mapping.rs`, `crates/kiki-dcs/src/ingest.rs`
> **Priority:** HIGH
> **Component:** `crates/kiki-api/src/world_model/`, `crates/kiki-dcs/src/ingest.rs`, `crates/kiki-dcs/src/dcs_bios/`, `scripts/dcs/KikiExport.lua`

## Overview

This supporting implementation note defines the DCS data source integration strategy, building upon the accepted source-selection policy in [../adr/dcs-source-selection.md](../adr/dcs-source-selection.md). It addresses the technical requirements for multi-source reconciliation, unit normalization, and cold-dark detection to provide a robust world model for Rio.

Unlike [unified-dcs-data-plane.md](unified-dcs-data-plane.md), which owns the stable publication boundary and state-plane contract, this companion document stays focused on source-merge behavior, section ownership, and implementation-facing reconciliation details.

## Semantic Layer Taxonomy

These categories illustrate how Core applies [ADR-008](../adr/dcs-source-selection.md) by semantic intent.

- **Actual**: Physics-engine truth (KikiExport LoGet APIs)
- **Indicated**: Cockpit instrument readings (DCS-BIOS)
- **Discrete**: Boolean/enum system state (DCS-BIOS)
- **Inventory**: Stores and weapon manifest (KikiExport)
- **Comms**: Communication world model (VAICOM Pro)
- **Derived**: Core-computed synthesized state (Core logic)

## Data Flow

```mermaid
flowchart LR
      DcsBios["DCS-BIOS UDP multicast"] --> Ingest["IngestCoordinator"]
      Lua["DCS Lua export TCP 44100"] --> Adapter["Lua adapter"]
      Ingest -->|Controls and gauges| WorldModel["kiki-api WorldModel"]
      Adapter -->|LuaSnapshot| WorldModel
      Vaicom["VAICOM panel via Export producer bridge"] --> WorldModel
      WorldModel --> State["/v1/state"]
      WorldModel --> Stream["/v1/stream and local consumers"]
```

## Observed producer sessions

Export owns observed start/stop sessions on the existing loopback bridge.
A Core UUID seeds ordinary in-memory session and registration identifiers;
reconnect preserves the surviving owner session, while observed stop/start
changes it. Duplicate active starts are idempotent. Unexpected owner replacement
withdraws association until supported start evidence. Title, time and arrival
order never manufacture a mission reset.

Radio registrations are mission-scoped. Seat/unit observations invalidate
cockpit collections and pending actions without revoking otherwise valid radio
capture. The panel uses guarded `Export.LoGetPlayerSeat`, never the aircraft-
specific `SEAT` parameter as a fallback. Real native teardown/socket loss remains
a source gap; it does not erase the mission's retained history.

Captures carry immutable local session/registration, sequence and frame metadata.
The [producer module](../../crates/kiki-dcs/src/producer.rs) validates owner controls,
deduplicates captures and assembles matching state chunks. Tagged adapter events
are distinct from legacy compatibility views; downstream mission reduction and
radio history own their publication into conversation context.

Association describes Kiki's observed session/capture. Opaque native queued work
may not expose its original occurrence or seat, so uncertain audience/provenance
stays qualified. This documented limit is not a perfect-attribution acceptance
gate. See the [wire boundary](../ipc/vaicom-dcs-udp.md#producer-bridge-transition)
and [manual verification](../tools/vaicom-live-test.md#producer-association-recording).

## Ownship telemetry

KikiExport checks current ownship permission for each capture, reads only
`LoGetSelfData().Position`, and calls the runtime-provided DCS geographic
converter with `(x,z)` for latitude/longitude. Prefer the installed Export.lua's
`LoLoCoordinatesToGeoCoordinates`; accept `LoCoordinatesToGeoCoordinates` when
only that documented alias exists. Missing/failed conversion is unavailable.
DCS local axes are x north, z east and y up, in meters;
geographic results are degrees, not raw local axes. Conversion failures and
nonfinite/out-of-range coordinates omit the position. Local y is not exported
as MSL altitude without verification, so altitude remains null.

`LoGetMagneticYaw()` is captured separately from self-data `Heading`; Core
normalizes radians once with positive modulo into `[0,360)`. No magnetic
variation model, track substitution or other-object position accessor is used.
The [native procedure](../tools/vaicom-live-test.md#ownship-accessor-recording)
checks accessor sign/reference, north wraparound and actual conversion behavior;
API names and offline fixtures alone are insufficient evidence.

The existing challenged producer admission supplies immutable session/player
association before WorldModel mutation. Ownship uses f64 precision and complete
capture replacement, unlike older optional Lua scalars that merge when present.
Missing position and heading withdraw independently. Compatibility telemetry
cannot populate these version-1 facts. Publication and ownship queries check
Lua freshness and player availability under the WorldModel lock. Observed
seat/slot changes clear them while retaining mission/discussion/radio history;
fresh qualified captures recover them under the new player Binding. Native
opaque callback limitations remain those of the observed producer sessions.

## DCS-BIOS ID Correction Map

The following table maps identifiers used in investigation documentation to the canonical IDs required by the runtime.

| Wrong Investigation Doc Name | Correct Runtime ID |
|---|---|
| `PLT_MASTER_ARM` | `PLT_MASTER_ARM_SW` |
| `AFTERBURNER_ZONE_L` | `AFTERBURNER_ZONE_LEFT` |
| `AFTERBURNER_ZONE_R` | `AFTERBURNER_ZONE_RIGHT` |
| `PLT_NOZZLE_POS_L` | `PLT_ENGINE_NOZZLE_L` |
| `PLT_NOZZLE_POS_R` | `PLT_ENGINE_NOZZLE_R` |
| `PLT_HYD_PRESS_UTIL` | `PLT_HYD_PRESS_COMB` |
| `PLT_HYD_PRESS_FLIGHT` | `PLT_HYD_PRESS_FLY` |
| `PLT_GEN_L` | `PLT_L_GEN_SW` |
| `PLT_GEN_R` | `PLT_R_GEN_SW` |
| `PLT_SAS_PITCH` | `PLT_AFCS_PITCH` |
| `PLT_SAS_ROLL` | `PLT_AFCS_ROLL` |
| `PLT_BATT_SWITCH` | **DOES NOT EXIST in DCS-BIOS** |
| `PLT_FF_L/R` | **DOES NOT EXIST in DCS-BIOS** |
| `PLT_WING_SWEEP_CMD/ACT` | **DOES NOT EXIST** |

## ContextSnapshotV2 Structure

[WorldModel](../../crates/kiki-api/src/world_model/mod.rs) stores telemetry in
[`snapshot_v2`](../../crates/kiki-core/src/context_v2.rs). Its four sections are:

- `bios`: a flat `HashMap<String, ControlValue>` keyed by DCS-BIOS control ID.
  Values can be booleans, integers, floats or strings.
- `gauges`: `GaugeSnapshot` holds reconstructed cockpit indications and their
  source and availability information.
- `lua`: `LuaSnapshot` holds flight readings, engine actuals, fuel, identity,
  ownship data and inventory.
- `derived`: `DerivedState` holds `power_state`, `phase` and `phase_confidence`.

The [F-14 warning sampler](../../crates/kiki-api/src/world_model/f14_display.rs)
requires a BIOS watermark and a non-stale BIOS source. It preserves full IDs
from the F-14 BIOS observations: `PLT_MASTER_CAUTION` and IDs starting with
`PLT_WARN_`, such as `PLT_WARN_BINGO`, `PLT_WARN_LGEN`, `PLT_WARN_RGEN`,
`PLT_WARN_LFUELLOW` and `PLT_WARN_RFUELLOW`. A historical `SnapshotWarnings`
map with bare keys such as `bingo` is absent from this model.

## Cold-Dark Detection

A state machine governs the interpretation of zero-valued telemetry:

- **State: Unknown**: Initial state upon connection.
- **State: Unpowered**: Both gun rate LEDs are OFF. Indicates actual bus power is absent. Instruments returning zero should be treated as "off" rather than "measuring zero".
- **State: Running**: Either gun rate LED is ON. Indicates the bus is powered by external power, APU, or generators.

**Rationale**: Gun rate LEDs are used instead of the battery switch because the battery switch position is not exported by DCS-BIOS for the F-14. The LEDs provide a reliable indicator of actual electrical bus activity.

## Multi-Source Merge Strategy

[`update_bios_sections`](../../crates/kiki-api/src/world_model/bios_mapping.rs)
replaces `bios` with the incoming control map and derives power and phase.
`merge_lua` updates `lua` and recalculates phase. Neither operation writes
the other source's readings. VAICOM supplies [comms](vaicom-comms-model.md)
separately.

### Flight readings and inventory

The [Lua adapter](../../crates/kiki-dcs/src/dcs_lua/mod.rs) converts
`TelemetryPayload` to `LuaSnapshot` with `lua_payload_to_snapshot()`.
For captures with a mission clock, [WorldModel::apply_lua](../../crates/kiki-api/src/world_model/mod.rs)
clears IAS, altitude, both fuel quantities, weapon stations and cannon shells
before merging. Missing values in that group therefore withdraw previous
readings. Compatibility updates without a clock skip this clearing step.

| Payload field | Stored reading | How `merge_lua` updates it |
|---|---|---|
| `indicated_airspeed_kt` | `lua.ias_kts` | Copies a supplied IAS. The BIOS airspeed needle stays separate. |
| `vertical_speed_fpm` | `lua.vs_fpm` | Copies a supplied value; omission retains the previous value. |
| `mach_number` | `lua.mach_number` | Copies a supplied value; omission retains the previous value. |
| `altitude_ft_fallback` | `lua.altitude_ft` | Fills an empty Lua altitude after applying any incoming primary `altitude_ft`. The adapter leaves the primary empty. BIOS drums play no part in this merge. |
| `radar_alt_ft` | `lua.radar_alt_ft` | Copies a supplied value; omission retains the previous value independently of `bios.PLT_RADARALTI_NEEDLE`. |

[KikiExport](../../scripts/dcs/KikiExport.lua) converts `LoGetAltitude()` from
meters to feet for the fallback and passes `LoGetRadarAltimeter()` through
as `radar_alt_ft`. For inventory, it reads `LoGetPayloadInfo()` when permitted.
The adapter maps stations to `WeaponStation` entries (`index`, `count`,
optional `weapon_name`) and accepts whole cannon counts in the `u16` range.
`merge_lua` copies nonempty lists into `lua.weapon_stations` and supplied
counts into `lua.cannon_shells`. Older references to `SnapshotArmament`
describe a historical layout. See [DCS Lua API coverage](../knowledge/dcs-lua-api.md).

### Phase calculation

[`update_phase_v2`](../../crates/kiki-core/src/context_v2.rs) returns `Startup`
for unpowered aircraft. With power running, it returns `Approach` immediately
when **all three** conditions hold:

- Radar altitude is below 1,500 ft. Use `lua.radar_alt_ft` if present,
  otherwise the numeric BIOS `PLT_RADARALTI_NEEDLE`.
- BIOS reports gear down through the lever or all three indicator lights.
- `lua.ias_kts` is present and below 200 kt.

This radar fallback is local to the calculation. It leaves both readings
intact. If the check fails, or power is unknown, `calculate_phase_heuristic`
builds a temporary legacy `ContextSnapshot`. It uses the same radar choice
and tries Lua altitude, BIOS altimeter drums, then radar altitude for its
altitude input. IAS, vertical speed and Mach come from Lua. Only IAS of
those three affects the [legacy phase rules](../../crates/kiki-core/src/context.rs):
an airborne aircraft with gear down or flaps extended can still qualify for
`Approach` below 250 kt if altitude is absent or below 10,000 ft. Missing IAS
fails both approach speed checks. Unknown power sets v2 confidence to 0.3.

The [tool validation context](../../crates/kiki-api/src/world_model/types.rs)
separately checks for finite IAS in the latest Lua update and a current Lua
source. A retained IAS alone cannot satisfy that check.

## HTTP state response

For `GET /v1/state`, [server.rs](../../crates/kiki-api/src/server.rs) calls
`build_unified_state` with no audio snapshot. It serializes the
`UnifiedStateResponse` assembled by `build_unified_state_typed`.
`snapshot_for_publication()` supplies top-level `bios`, `gauges`, `lua` and
`derived` after freshness checks. The response's `snapshot` contains just
`phase` and `phase_confidence` from `derived`. The builder adds version,
revision, status, context, comms and optional audio. See the
[unified state schema](../../contracts/unified-state.schema.json) for the wire shape.

## Implementation References

- `crates/kiki-core/src/context_v2.rs` — ContextSnapshotV2 and all sub-structs
- `crates/kiki-api/src/world_model/bios_mapping.rs` — per-section merge, `update_bios_sections()`, `merge_lua()`
- `crates/kiki-dcs/src/ingest.rs` — `IngestCoordinator` (`process_dcs_bios_packet()`, `extract_bios_map()`)
- `crates/kiki-dcs/src/dcs_bios/json_loader.rs` — control catalog loader and the required control set
- `crates/kiki-dcs/src/dcs_lua/protocol.rs` — extended TelemetryPayload
- `crates/kiki-api/src/stream.rs` — serde-derived v2 SSE emission
- `scripts/dcs/KikiExport.lua` — wall-clock throttle + engine/kinematics/identity groups
- `contracts/unified-state.schema.json` — v2 schema

## Test Commands

```bash
cargo test --workspace          # All Rust tests
cargo test dcs_bios             # Catalog validates all new control IDs
cargo test stream               # SSE stream integration tests
cargo test world_model          # Multi-source merge tests
npm run test:shared-fixtures  # Shared Rio fixture tests
npm run validate:contracts  # Schema validation
```

- [unified-dcs-data-plane.md](unified-dcs-data-plane.md)
- [dcs-bios-catalog-and-subscriptions.md](dcs-bios-catalog-and-subscriptions.md)
- [../adr/dcs-source-selection.md](../adr/dcs-source-selection.md)
