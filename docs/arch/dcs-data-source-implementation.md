# DCS Data Source Implementation

> **Status:** Implemented
> **Implementation:** `crates/kiki-api/src/world_model/mod.rs`, `crates/kiki-api/src/world_model/bios_mapping.rs`, `crates/kiki-dcs/src/ingest.rs`
> **Priority:** HIGH
> **Component:** `crates/kiki-api/src/world_model/`, `crates/kiki-dcs/src/ingest.rs`, `crates/kiki-dcs/src/dcs_bios/`, `scripts/dcs/KikiExport.lua`

## Overview

This supporting implementation note defines the DCS data source integration strategy, building upon the accepted source-selection policy in [../adr/dcs-source-selection.md](../adr/dcs-source-selection.md). It addresses the technical requirements for multi-source reconciliation, unit normalization, and cold-dark detection to provide a robust world model for Rio.

Unlike [unified-dcs-data-plane.md](unified-dcs-data-plane.md), which owns the stable publication boundary and state-plane contract, this companion document stays focused on source-merge behavior, section ownership, and implementation-facing reconciliation details.

## Semantic Layer Taxonomy

This implementation follows the 6-layer taxonomy established by [ADR-008](../adr/dcs-source-selection.md).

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
      Lua["DCS Lua export TCP 44100"] --> Ingest
      Ingest --> Snapshot["ContextSnapshotV2 patches"]
      Snapshot --> WorldModel["kiki-api WorldModel"]
      Vaicom["VAICOM UDP 33492 and 44111"] --> WorldModel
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

`ContextSnapshotV2` is organized into logical sections to improve maintainability and support granular merge strategies.

- **Kinematics**: High-rate flight data including speed, altitude, attitude, and AoA units.
- **Engine**: Detailed engine performance metrics (Actual and Indicated) for both engines.
- **Fuel**: Comprehensive fuel state including internal, external, and display quantities.
- **Controls**: Command and position status for gear, flaps, hook, and wing sweep.
- **Systems**: Electrical, hydraulic, and stabilization system states.
- **Warnings**: Master caution and specific warning panel bitfields.
- **Armament**: Weapon inventory, cannon shells, and station readiness.
- **Identity**: Aircraft variant, callsign, and mission metadata.

## Cold-Dark Detection

A state machine governs the interpretation of zero-valued telemetry:

- **State: Unknown**: Initial state upon connection.
- **State: Unpowered**: Both gun rate LEDs are OFF. Indicates actual bus power is absent. Instruments returning zero should be treated as "off" rather than "measuring zero".
- **State: Running**: Either gun rate LED is ON. Indicates the bus is powered by external power, APU, or generators.

**Rationale**: Gun rate LEDs are used instead of the battery switch because the battery switch position is not exported by DCS-BIOS for the F-14. The LEDs provide a reliable indicator of actual electrical bus activity.

## Multi-Source Merge Strategy

Ownership of fields is assigned per-section to prevent conflicting updates in the `WorldModel`.

- **DCS-BIOS Owned**: Controls, Systems, Warnings, and Indicated layers of Kinematics/Engine.
- **DCS-Lua (KikiExport) Owned**: Actual layers of Kinematics/Engine, Fuel actuals, Identity, and Inventory.
- **VAICOM Pro Owned**: Comms context and radio metadata.

The `WorldModel` performs partial updates to the `ContextSnapshotV2` based on the source of the incoming telemetry frame.

## V2 Migration (Complete)

The v2 migration is complete. `ContextSnapshotV2` is now the authoritative data model used across the entire system.

## Current Path to Implementation

- `crates/kiki-dcs/src/ingest.rs` wires the DCS-BIOS ingest coordinator and packet readers.
- `crates/kiki-api/src/world_model/bios_mapping.rs` owns the DCS-BIOS to `ContextSnapshotV2` mapping rules.
- `crates/kiki-api/src/world_model/mod.rs` owns the authoritative `WorldModel` used for reconciliation and publication.
- `crates/kiki-runtime/src/runtime/mod.rs` starts the DCS-facing tasks and feeds their outputs into the runtime.
- `scripts/dcs/KikiExport.lua` remains the optional Lua-side companion for host metadata and harness-driven flows.

### Summary of Changes

- **Authoritative Data Model**: `ContextSnapshotV2` is used for all rule evaluations, checklists, and telemetry emission. The v2 schema is defined in `contracts/unified-state.schema.json`.
- **Serialization**: The state API (`/v1/state`) and Tauri IPC return v2 sections at the top level via direct `serde` serialization of the `WorldModel`.
- **Fixed Data Flow**: F14Telemetry→WorldModel data flow is fixed, ensuring v2 BIOS sections are populated at runtime.
- **First-Class Phase**: `phase` and `phase_confidence` are now first-class fields on `ContextSnapshotV2`.
- **Weapon Station Data Flow**: Lua `LoGetPayloadInfo` → `TelemetryPayload` → `SnapshotArmament` → `ContextSnapshotV2`.
- **Warning Standardization**: `SnapshotWarnings` keys use bare names (e.g., `bingo`, `lgen`, `rgen`, `fuel_low_l`, `fuel_low_r`).
- **Deprecated V1**: The original `ContextSnapshot` (v1) is deprecated (`#[deprecated(since = "0.2.0")]`) and should not be used for new features.

### New Lua APIs

The `KikiExport.lua` script has been extended with the following APIs:
- `LoGetPayloadInfo`: Provides weapon station inventory (OWNSHIP-gated).
- `LoGetRadarAltimeter`: Provides direct radar altitude in feet (OWNSHIP-gated).
- `LoGetAltitude`: Provides barometric altitude (ALWAYS-available). Converted from meters to feet (× 3.28084).
- `afterburner`: State captured for both engines.

Detailed DCS Lua surface coverage, return shapes, capability gates, and cockpit/UI APIs live in [../knowledge/dcs-lua-api.md](../knowledge/dcs-lua-api.md).

## Implementation References

- `crates/kiki-core/src/context_v2.rs` — ContextSnapshotV2 and all sub-structs
- `crates/kiki-api/src/world_model/bios_mapping.rs` — per-section merge, `update_bios_sections()`, `merge_lua()`
- `crates/kiki-dcs/src/ingest.rs` — `IngestCoordinator` (`process_dcs_bios_packet()`, `extract_bios_map()`)
- `crates/kiki-dcs/src/dcs_bios/json_loader.rs` — control catalog loader and the required control set
- `crates/kiki-dcs/src/dcs_lua/protocol.rs` — extended TelemetryPayload
- `crates/kiki-api/src/stream.rs` — serde-derived v2 SSE emission
- `scripts/dcs/KikiExport.lua` — wall-clock throttle + engine/kinematics/identity groups
- `rio/src/core/state-client.ts` — v2 typed interfaces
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
