# Design: DCS Data Source Implementation

> **Status:** Implementation (Complete)
> **Priority:** HIGH
> **Component:** `src/core/world_model.rs`, `src/core/context_v2.rs`, `src/adapters/dcs_bios/`, `scripts/dcs/JarvisExport.lua`

## Overview

This document defines the implementation strategy for the DCS data source integration, building upon the analysis in [DcsDataSourceInvestigation.md](DcsDataSourceInvestigation.md). It addresses the technical requirements for multi-source reconciliation, unit normalization, and cold-dark detection to provide a robust world model for the Agent Service.

## Semantic Layer Taxonomy

This implementation follows the 6-layer taxonomy established during investigation. For the specific field-by-field mapping, refer to the matrix in [DcsDataSourceInvestigation.md](DcsDataSourceInvestigation.md).

- **Actual**: Physics-engine truth (JarvisExport LoGet APIs)
- **Indicated**: Cockpit instrument readings (DCS-BIOS)
- **Discrete**: Boolean/enum system state (DCS-BIOS)
- **Inventory**: Stores and weapon manifest (JarvisExport)
- **Comms**: Communication world model (VAICOM Pro)
- **Derived**: Core-computed synthesized state (Core logic)

## Data Flow

```text
DCS-BIOS ──────────┐
(UDP Multicast)    │
                   ▼
             F14Telemetry ──────┐
                                │
DCS-Lua ───────────┐            │
(TCP 44100)        │            ▼
                   ▼       IngestCoordinator ───► ContextSnapshotV2 ───► SSE/Consumers
            TelemetryPayload ───┤                    (WorldModel)
                                │
VAICOM Pro ────────┐            │
(UDP 33491/2)      │            │
                   ▼            │
             VaicomState ───────┘
```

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
- **DCS-Lua (JarvisExport) Owned**: Actual layers of Kinematics/Engine, Fuel actuals, Identity, and Inventory.
- **VAICOM Pro Owned**: Comms context and radio metadata.

The `WorldModel` performs partial updates to the `ContextSnapshotV2` based on the source of the incoming telemetry frame.

## Migration Plan

To ensure system stability, a dual-emit strategy is employed:
1. `ContextSnapshot` (v1) remains the authoritative source for existing features.
2. `ContextSnapshotV2` is developed in parallel in `src/core/context_v2.rs`.
3. Consumers are migrated incrementally to the v2 structure.
4. v1 is deprecated only after all dependent features (checklists, overlays) are validated against v2.

## Implementation References

- `src/core/context_v2.rs` — ContextSnapshotV2 and all sub-structs
- `src/core/world_model.rs` — per-section merge, update_bios_sections(), update_lua_sections()
- `src/core/ingest.rs` — ingest_snapshot_v2()
- `src/adapters/dcs_bios/telemetry.rs` — F14Telemetry with engine/systems/warnings
- `src/adapters/dcs_lua/protocol.rs` — extended TelemetryPayload
- `src/api/stream.rs` — serde-derived v2 SSE emission
- `scripts/dcs/JarvisExport.lua` — wall-clock throttle + engine/kinematics/identity groups
- `agent-service/src/core/state-client.ts` — v2 typed interfaces
- `contracts/unified-state.schema.json` — v2 schema

## Test Commands

```bash
cargo test --workspace          # All Rust tests
cargo test dcs_bios             # Catalog validates all new control IDs
cargo test stream               # SSE stream integration tests
cargo test world_model          # Multi-source merge tests
cd agent-service && npm test    # Agent Service tests
cd agent-service && npm run validate:contracts  # Schema validation
```

- [UnifiedDcsDataPlane.md](UnifiedDcsDataPlane.md)
- [DcsBiosCatalogAndSubscriptions.md](DcsBiosCatalogAndSubscriptions.md)
- [DcsDataSourceInvestigation.md](DcsDataSourceInvestigation.md)
