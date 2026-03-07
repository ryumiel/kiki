# DCS Data Source Investigation

> **Status:** Supporting appendix for [ADR-008](../adr/adr-008-dcs-source-selection.md)
> **Implementation design:** [../arch/dcs-data-source-implementation.md](../arch/dcs-data-source-implementation.md)
> **Phase:** 1 (Documentation)
> **Component:** docs/knowledge/

## TL;DR

Kiki should keep a three-source model with field-level primary and fallback decisions driven by semantic intent, not by source loyalty.
DCS Lua export (KikiExport) is best for actual physics and inventory, DCS-BIOS is best for indicated cockpit state and panel discretes,
and VAICOM Pro is best for comms world model. Current implementation already mixes sources, but two critical data orphans remain: Mach and radar altitude.

The Core should continue to own normalization, freshness, and reconciliation semantics in line with [../arch/unified-dcs-data-plane.md](../arch/unified-dcs-data-plane.md).
This investigation adds a curated matrix for F-14 fields and identifies where implementation can be extended without changing architecture.

| Source | Best For | Key Limitation |
|---|---|---|
| KikiExport (DCS Lua) | Actual physics values, armament inventory | OWNSHIP-gated in MP, FPS-coupled update rate |
| DCS-BIOS | Cockpit gauge readings, system states, MP-immune | Normalized 0-1 values need calibration, partial updates |
| VAICOM Pro | Full comms world model, recipients, frequencies | Comms-only, no flight data |

## Relationship to Existing Documentation

This document provides a field-level source analysis to inform future implementation decisions. It complements and does not contradict the following existing documentation:

- **[docs/adr/adr-008-dcs-source-selection.md](../adr/adr-008-dcs-source-selection.md)** -- The accepted source-selection policy. This appendix carries the field-level evidence and supporting analysis behind that decision.

- **[docs/arch/unified-dcs-data-plane.md](../arch/unified-dcs-data-plane.md)** -- The implemented Core architecture for unified world model, data flow, and freshness semantics. This investigation document catalogs the *sources* that feed into that architecture; the architecture document defines how they are *integrated*.

- **[docs/arch/dcs-bios-catalog-and-subscriptions.md](../arch/dcs-bios-catalog-and-subscriptions.md)** -- Detailed DCS-BIOS control catalog and subscription strategy. This investigation document references that catalog and adds source-selection context.

- **[docs/arch/overview.md](../arch/overview.md)** -- System-level architecture and module responsibilities. This investigation document focuses on the data ingestion layer within the Core.

**Role of this document**: Catalog all three DCS data sources (KikiExport Lua, DCS-BIOS, VAICOM Pro) field-by-field, recommend primary and fallback sources using semantic layer taxonomy, document calibration requirements, classify multiplayer safety, and provide a prototype Lua skeleton for proposed additions. This is *investigation and analysis*, not implementation.

## Current State

### Data Source Architecture

```
DCS-BIOS -> UDP -> BiosParser -> F14Telemetry -> IngestCoordinator -> ContextSnapshot \
DCS Lua  -> TCP -> LuaAdapter -> TelemetryPayload -> WorldModel.update_from_lua()   ---> WorldModel
VAICOM   -> UDP -> VaicomAdapter -> State chunks -> WorldModel.update_from_vaicom() /
```

### KikiExport (DCS Lua Export)

KikiExport currently transmits 4 telemetry fields over TCP `44100`: indicated airspeed, vertical speed, Mach, and model time.
It is currently frame-throttled (every 6 frames) in `scripts/dcs/KikiExport.lua`, so send rate depends on render FPS.
At 60 FPS this is ~10 Hz, but at 30 FPS it drops to ~5 Hz. That creates uneven freshness relative to DCS-BIOS updates.

Current field set in use:
- `indicated_airspeed_kt` from `LoGetIndicatedAirSpeed()`
- `vertical_speed_fpm` from `LoGetVerticalVelocity()`
- `mach_number` from `LoGetMachNumber()`
- `model_time_s` from `LoGetModelTime()`

Observed implementation fact:
- Mach is parsed into `TelemetryPayload` but not merged into `ContextSnapshot` yet (data orphan).

### DCS-BIOS (F-14 Module)

DCS-BIOS is ingested from UDP multicast `239.255.50.10:5010` and updates a memory map that is decoded into `F14Telemetry`.
`crates/kiki-dcs/src/dcs_bios/telemetry.rs` defines 26 `REQUIRED_CONTROL_IDS`, and all are validated against the catalog at load.
Extraction today includes altitude drum composite, AoA normalized value, AoA indexer lights, gear indicators, hook, flaps,
weight-on-wheels aggregate, total fuel display, and radar altimeter needle normalized.

Current implementation behavior with major downstream impact:
- IAS from BIOS is intentionally suppressed in `crates/kiki-core/src/ingest.rs:40`.
- AoA from BIOS is scaled to naval units with `x 30.0` in `crates/kiki-core/src/ingest.rs:43`.

### VAICOM Pro

VAICOM Pro provides comms domain data through UDP `33491` (commands), `33492` (state chunks), and `44111` (events).
It provides mission, player identity, radios, recipients, and event frames; frequencies arrive in Hz and Core normalizes to MHz.
VAICOM data is merged into `WorldModel.comms`. (Legacy `snapshot.radio` projection has been removed in v2).

Important scope boundary:
- VAICOM is authoritative for comms world model.
- VAICOM is not a flight-kinematics source.

### Current ContextSnapshot Fields

The current Core snapshot carries:
- `timestamp` from DCS Lua model time (stringified)
- Kinematics: indicated airspeed, altitude, vertical speed, AoA units
- Aircraft config: WOW, gear down, flaps position, hook down, `dlc_armed`
- Radio projection: selected radio + normalized frequency from VAICOM
- Derived phase + confidence

Coverage notes:
- `dlc_armed` exists but is never populated.
- Mach and radar altitude are available upstream but not represented in current snapshot.

### Known Issues (Data Orphans & Gaps)

- Mach: parsed by LuaAdapter (`TelemetryPayload.mach_number`), not merged to ContextSnapshot
- Radar alt: `PLT_RADARALTI_NEEDLE` in `F14Telemetry.radar_alt_normalized`, not propagated to ContextSnapshot
- BIOS IAS: intentionally suppressed (`ingest.rs:40` sets to `None`), Lua IAS override in `world_model.rs`
- Frame-count throttling: `KikiExport.lua` uses every-6-frames (FPS-dependent: 10Hz @ 60fps, 5Hz @ 30fps)
- `dlc_armed`: field exists in `AircraftConfig` but never populated

## Source Characteristics

### Comparison Matrix

| Characteristic | KikiExport | DCS-BIOS | VAICOM Pro |
|---|---|---|---|
| Transport | TCP `44100` JSON stream | UDP multicast `239.255.50.10:5010` binary memory updates | UDP `33491/33492/44111` JSON chunks/events |
| Typical Rate | 5-10 Hz currently (frame-coupled) | ~30 Hz memory updates | On-change chunks + event bursts |
| Latency Shape | Depends on FPS + socket send cadence | Low and steady for cockpit values | Low for events, chunk cadence for state |
| Data Nature | Actual flight/physics APIs and inventory APIs | Cockpit-indicated gauges and panel discretes | Comms context, recipients, frequencies |
| MP Safety | Mixed: ALWAYS and OWNSHIP-gated APIs | MP-Immune | N/A (VAICOM local process bridge) |
| Reliability | Good when ownship export allowed | High for cockpit state, requires calibration | High for comms domain only |
| Freshness Risk | Stale under low FPS due to frame-throttle | Partial update ordering in memory blocks | Chunk-level recency varies by channel |
| Integration Today | Lua IAS overrides BIOS IAS in Core | Primary source for most config/indicated fields | Primary source for radio/comms state |

### Semantic Layer Taxonomy (Oracle-recommended)

| Layer | Definition | Primary Source | Examples |
|---|---|---|---|
| Actual | Physics-engine truth | KikiExport (LoGet APIs) | Mach, true airspeed, acceleration, heading |
| Indicated | What cockpit instruments show | DCS-BIOS | AoA indexer, gauge needles, panel positions |
| Discrete | Boolean/enum system state | DCS-BIOS | Gear lights, hook state, WOW wheels, AB zone |
| Inventory | Stores and weapon manifest | KikiExport | Station payload, cannon rounds |
| Comms | Communication world model | VAICOM Pro | Active radios, recipients, mission/beacons |
| Derived | Core-computed synthesized state | Core using mixed inputs | FlightPhase, DLC engaged heuristic |

### Source Selection Rules

1. Start with semantic intent.
   - If the field is "what the pilot sees" use DCS-BIOS.
   - If the field is "actual aircraft state" use KikiExport if MP gate allows.
   - If the field is comms context, use VAICOM Pro.
2. Apply MP safety gate.
   - If the preferred LoGet call is OWNSHIP-gated and unavailable, degrade to indicated/discrete alternatives.
3. Keep provenance explicit.
   - Record source of last update to avoid hidden source conflicts.
4. Prefer calibrated indicated values over guessed conversions.
   - Example: AoA uses F-14 specific naval units from BIOS scaling, not generic angle conversion.
5. Keep Core semantics centralized.
   - Unit normalization, freshness tracking, reconciliation, and source conflict handling stay in Core.

## Field-by-Field Source Matrix

> Matrix curated to Kiki-relevant fields (83 rows).
> For complete DCS-BIOS catalog (1,041 controls), see `contracts/f14-catalog.json`.

### Kinematics

| Field | Layer | DCS-BIOS ID | DCS Lua API | VAICOM | Primary | Fallback | Unit | MP Safety | Rate | Status | Reason |
|---|---|---|---|---|---|---|---|---|---|---|---|
| IAS (indicated) | Indicated | PLT_AIRSPEED_NEEDLE | LoGetIndicatedAirSpeed | - | KikiExport | DCS-BIOS | kt | OWNSHIP (MP) | 5-10Hz Lua / 30Hz BIOS | Implemented | BIOS IAS suppressed in `ingest.rs:40`; Lua value intentionally wins in WorldModel |
| IAS inner drum reference | Indicated | PLT_AIRSPEED_INNER | - | - | DCS-BIOS | - | normalized 0-1 | MP-Immune | 30Hz | Implemented | Required control ID present and subscribed; useful for future calibration checks |
| Altimeter needle reference | Indicated | PLT_ALTIMETER_NEEDLE | - | - | DCS-BIOS | - | normalized 0-1 | MP-Immune | 30Hz | Implemented | Required control ID present for instrument cross-validation |
| Altitude 10000 drum | Indicated | PLT_ALT_METER_10000 | - | - | DCS-BIOS | - | drum digit | MP-Immune | 30Hz | Implemented | Part of current 3-drum decoding path |
| Altitude 1000 drum | Indicated | PLT_ALT_METER_1000 | - | - | DCS-BIOS | - | drum digit | MP-Immune | 30Hz | Implemented | Part of current 3-drum decoding path |
| Altitude 100 drum | Indicated | PLT_ALT_METER_100 | - | - | DCS-BIOS | - | drum digit | MP-Immune | 30Hz | Implemented | Part of current 3-drum decoding path |
| Altitude (barometric composite) | Indicated | PLT_ALT_METER_10000/1000/100 | LoGetAltitudeAboveSeaLevel (optional) | - | DCS-BIOS | KikiExport | ft | MP-Immune primary | 30Hz | Implemented | Already decoded from BIOS drums in telemetry extractor |
| AoA units | Indicated | PLT_AOA_UNITS | LoGetAngleOfAttack | - | DCS-BIOS | KikiExport | naval units (0-30) | MP-Immune | 30Hz | Implemented | F-14 mapping uses `x 30.0` in `ingest.rs:43`; not degrees |
| AoA indexer FAST | Discrete | PLT_AOA_FAST | - | - | DCS-BIOS | - | bool | MP-Immune | 30Hz | Implemented | On-speed cue source for carrier pattern semantics |
| AoA indexer ON_SPEED | Discrete | PLT_AOA_OPT | - | - | DCS-BIOS | - | bool | MP-Immune | 30Hz | Implemented | Key cue for approach quality |
| AoA indexer SLOW | Discrete | PLT_AOA_SLOW | - | - | DCS-BIOS | - | bool | MP-Immune | 30Hz | Implemented | Key cue for approach quality |
| Vertical speed | Actual | - | LoGetVerticalVelocity | - | KikiExport | - | fpm | OWNSHIP (MP) | 5-10Hz | Implemented | Currently merged into snapshot from Lua |
| Mach number | Actual | - | LoGetMachNumber | - | KikiExport | Derived from TAS/IAS if needed | Mach | OWNSHIP (MP) | 5-10Hz | New | Parsed but not stored in ContextSnapshot; critical orphan |
| True airspeed | Actual | - | LoGetTrueAirSpeed | - | KikiExport | Derived estimate | kt | OWNSHIP (MP) | 5-10Hz | New | Actual layer speed for physics-consistent reasoning |
| G-force | Actual | - | LoGetAccelerationUnits().y | - | KikiExport | - | g | OWNSHIP (MP) | 5-10Hz | New | Enables phase confidence and stress-state inference |
| Radar altitude | Indicated | PLT_RADARALTI_NEEDLE | LoGetRadarAltimeter | - | DCS-BIOS | KikiExport | ft (estimated from normalized) | MP-Immune | 30Hz | Implemented | Required control implemented in extraction; not yet propagated, Lua direct feet as fallback/preferred for actual |
| Heading | Actual | - | LoGetSelfData().Heading | - | KikiExport | LoGetMagneticYaw | rad | OWNSHIP (MP) | 5-10Hz | New | Needed for trajectory and intercept logic |
| Pitch/Bank | Actual | - | LoGetADIPitchBankYaw | - | KikiExport | - | rad | OWNSHIP (MP) | 5-10Hz | New | Adds attitude context beyond current minimal kinematics |
| Slip/ball | Indicated | - | LoGetSlipBallPosition | - | KikiExport | DCS-BIOS if mapped later | normalized | OWNSHIP (MP) | 5-10Hz | New | Useful for handling-quality and approach stability checks |

### Engine

| Field | Layer | DCS-BIOS ID | DCS Lua API | VAICOM | Primary | Fallback | Unit | MP Safety | Rate | Status | Reason |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Engine RPM L (actual) | Actual | - | LoGetEngineInfo().RPM.left | - | KikiExport | - | pct | OWNSHIP (MP) | 5-10Hz | New | Actual engine spool state for physics layer |
| Engine RPM R (actual) | Actual | - | LoGetEngineInfo().RPM.right | - | KikiExport | - | pct | OWNSHIP (MP) | 5-10Hz | New | Actual engine spool state for physics layer |
| Engine RPM L (indicated) | Indicated | PLT_ENGINE_RPM_L | - | - | DCS-BIOS | KikiExport | normalized 0-1 | MP-Immune | 30Hz | New | Cockpit needle truth independent of ownship export gate |
| Engine RPM R (indicated) | Indicated | PLT_ENGINE_RPM_R | - | - | DCS-BIOS | KikiExport | normalized 0-1 | MP-Immune | 30Hz | New | Cockpit needle truth independent of ownship export gate |
| TIT L (actual) | Actual | - | LoGetEngineInfo().Temperature.left | - | KikiExport | - | deg C | OWNSHIP (MP) | 5-10Hz | New | Actual thermal state for envelope reasoning |
| TIT R (actual) | Actual | - | LoGetEngineInfo().Temperature.right | - | KikiExport | - | deg C | OWNSHIP (MP) | 5-10Hz | New | Actual thermal state for envelope reasoning |
| TIT L (indicated) | Indicated | PLT_ENGINE_TIT_L | - | - | DCS-BIOS | KikiExport | normalized 0-1 | MP-Immune | 30Hz | New | Cockpit indication used by pilot procedures |
| TIT R (indicated) | Indicated | PLT_ENGINE_TIT_R | - | - | DCS-BIOS | KikiExport | normalized 0-1 | MP-Immune | 30Hz | New | Cockpit indication used by pilot procedures |
| Fuel flow L (actual) | Actual | - | LoGetEngineInfo().FuelConsumption.left | - | KikiExport | - | kg/s | OWNSHIP (MP) | 5-10Hz | New | Engineering flow rate for trend analysis |
| Fuel flow R (actual) | Actual | - | LoGetEngineInfo().FuelConsumption.right | - | KikiExport | - | kg/s | OWNSHIP (MP) | 5-10Hz | New | Engineering flow rate for trend analysis |
| Fuel flow L/R (indicated) | Indicated | PLT_FF_L/PLT_FF_R | - | - | DCS-BIOS | KikiExport | normalized 0-1 | MP-Immune | 30Hz | New | Pilot-gauge perspective for checklist logic |
| Nozzle position L/R | Indicated | PLT_NOZZLE_POS_L/PLT_NOZZLE_POS_R | - | - | DCS-BIOS | - | normalized 0-1 | MP-Immune | 30Hz | New | Unique cockpit metric not directly provided by LoGetEngineInfo |
| Afterburner zone L/R | Discrete | AFTERBURNER_ZONE_L/AFTERBURNER_ZONE_R | - | - | DCS-BIOS | LoGetEngineInfo flags if available | zone enum | MP-Immune | 30Hz | New | Null-category hidden gem gives immediate burner region |
| Afterburner state L/R | Discrete | - | LoGetEngineInfo().Afterburner.left/right | - | KikiExport | DCS-BIOS (if mapped) | bool | MP-Immune | 30Hz | New | KikiExport is the usable primary; DCS-BIOS mapping aspirational |

### Fuel

| Field | Layer | DCS-BIOS ID | DCS Lua API | VAICOM | Primary | Fallback | Unit | MP Safety | Rate | Status | Reason |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Fuel total quantity | Indicated | PLT_FUEL_TOTAL_DISP | - | - | DCS-BIOS | - | lbs | MP-Immune | 30Hz | Implemented | Raw u16 already ingested as pounds display |
| Fuel internal quantity | Actual | - | LoGetEngineInfo().fuel_internal | - | KikiExport | Derived from total/bingo profile | kg | OWNSHIP (MP) | 5-10Hz | New | Distinguishes internal state from aggregate total |
| Fuel external quantity | Actual | - | LoGetEngineInfo().fuel_external | - | KikiExport | Derived from loadout assumptions | kg | OWNSHIP (MP) | 5-10Hz | New | Needed for tank state and jettison reasoning |
| Fuel flow aggregate | Actual | - | LoGetEngineInfo().FuelConsumption.left/right | - | KikiExport | DCS-BIOS gauge estimate | kg/s | OWNSHIP (MP) | 5-10Hz | New | Better for endurance calculations |
| Bingo setpoint indicator | Discrete | PLT_BINGO_SET/PLT_BINGO_LIGHT | - | - | DCS-BIOS | - | lbs/bool | MP-Immune | 30Hz | New | Cockpit cue for fuel management transitions |
| Fuel low caution | Discrete | PLT_CAUTION_FUELLOW | - | - | DCS-BIOS | - | bool | MP-Immune | 30Hz | New | Warning lane feed for Derived health indicators |

### Flight Controls & Configuration

| Field | Layer | DCS-BIOS ID | DCS Lua API | VAICOM | Primary | Fallback | Unit | MP Safety | Rate | Status | Reason |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Gear lever command | Discrete | PLT_GEAR_LEVER | - | - | DCS-BIOS | - | bool | MP-Immune | 30Hz | Implemented | Required control ID and currently extracted |
| Gear nose indicator | Discrete | PLT_GEAR_NOSE_IND | - | - | DCS-BIOS | - | bool threshold | MP-Immune | 30Hz | Implemented | Required control ID and currently extracted |
| Gear left indicator | Discrete | PLT_GEAR_L_IND | - | - | DCS-BIOS | - | bool threshold | MP-Immune | 30Hz | Implemented | Required control ID and currently extracted |
| Gear right indicator | Discrete | PLT_GEAR_R_IND | - | - | DCS-BIOS | - | bool threshold | MP-Immune | 30Hz | Implemented | Required control ID and currently extracted |
| Gear nose light replica | Discrete | PLT_GEAR_NOSE_IND_L | - | - | DCS-BIOS | PLT_GEAR_NOSE_IND | bool | MP-Immune | 30Hz | Implemented | Required control ID available for light-level fidelity |
| Gear left light replica | Discrete | PLT_GEAR_L_IND_L | - | - | DCS-BIOS | PLT_GEAR_L_IND | bool | MP-Immune | 30Hz | Implemented | Required control ID available for light-level fidelity |
| Gear right light replica | Discrete | PLT_GEAR_R_IND_L | - | - | DCS-BIOS | PLT_GEAR_R_IND | bool | MP-Immune | 30Hz | Implemented | Required control ID available for light-level fidelity |
| Hook lever command | Discrete | PLT_HOOK_LEVER | - | - | DCS-BIOS | - | bool threshold | MP-Immune | 30Hz | Implemented | Required control ID and currently extracted |
| Hook external state | Discrete | EXT_HOOK | - | - | DCS-BIOS | PLT_HOOK_LEVER | bool | MP-Immune | 30Hz | Implemented | Required control ID, useful for external-model truth |
| Flap lever command | Discrete | PLT_FLAPS_LEVER | - | - | DCS-BIOS | - | normalized 0-1 | MP-Immune | 30Hz | Implemented | Required control ID; command intent separate from indicator |
| Flap indicator | Indicated | PLT_FLAPS_IND | - | - | DCS-BIOS | - | normalized 0-1 | MP-Immune | 30Hz | Implemented | Required control ID, currently mapped to UP/HALF/FULL |
| WOW nose | Discrete | EXT_WOW_NOSE | - | - | DCS-BIOS | - | bool | MP-Immune | 30Hz | Implemented | Required control ID in current WOW aggregate |
| WOW left | Discrete | EXT_WOW_LEFT | - | - | DCS-BIOS | - | bool | MP-Immune | 30Hz | Implemented | Required control ID in current WOW aggregate |
| WOW right | Discrete | EXT_WOW_RIGHT | - | - | DCS-BIOS | - | bool | MP-Immune | 30Hz | Implemented | Required control ID in current WOW aggregate |
| Speedbrake position | Indicated | PLT_SPDBRK_IND | - | - | DCS-BIOS | - | normalized 0-1 | MP-Immune | 30Hz | New | Proposed DLC input; control ID not yet in REQUIRED_CONTROL_IDS |
| Spoiler inner L/R | Indicated | PLT_SPOILER_IND_IL/PLT_SPOILER_IND_IR | - | - | DCS-BIOS | - | normalized 0-1 | MP-Immune | 30Hz | New | Proposed DLC input; control IDs not yet in REQUIRED_CONTROL_IDS |
| Wing sweep commanded/actual | Indicated | PLT_WING_SWEEP_CMD/PLT_WING_SWEEP_ACT | - | - | DCS-BIOS | - | deg or normalized | MP-Immune | 30Hz | New | Supports approach config and oversweep detection |

### Systems & Discrete State

| Field | Layer | DCS-BIOS ID | DCS Lua API | VAICOM | Primary | Fallback | Unit | MP Safety | Rate | Status | Reason |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Hydraulic pressure utility | Indicated | PLT_HYD_PRESS_UTIL | - | - | DCS-BIOS | - | psi (estimated) | MP-Immune | 30Hz | New | System-health signal not represented in Lua |
| Hydraulic pressure flight | Indicated | PLT_HYD_PRESS_FLIGHT | - | - | DCS-BIOS | - | psi (estimated) | MP-Immune | 30Hz | New | System-health signal not represented in Lua |
| Generator left | Discrete | PLT_GEN_L | - | - | DCS-BIOS | - | bool | MP-Immune | 30Hz | New | Electrical state for cold-dark and failures |
| Generator right | Discrete | PLT_GEN_R | - | - | DCS-BIOS | - | bool | MP-Immune | 30Hz | New | Electrical state for cold-dark and failures |
| Battery master | Discrete | PLT_BATT_SWITCH | - | - | DCS-BIOS | - | bool | MP-Immune | 30Hz | New | Used to gate unpowered gauge interpretation |
| SAS pitch | Discrete | PLT_SAS_PITCH | - | - | DCS-BIOS | - | bool | MP-Immune | 30Hz | New | Flight-control augmentation context |
| SAS roll | Discrete | PLT_SAS_ROLL | - | - | DCS-BIOS | - | bool | MP-Immune | 30Hz | New | Flight-control augmentation context |
| Master caution summary | Discrete | PLT_MASTER_CAUTION | - | - | DCS-BIOS | - | bool | MP-Immune | 30Hz | New | Warning lane source for pilot prompting |

### Armament & Stores

| Field | Layer | DCS-BIOS ID | DCS Lua API | VAICOM | Primary | Fallback | Unit | MP Safety | Rate | Status | Reason |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Station inventory list | Inventory | - | LoGetPayloadInfo().Stations | - | KikiExport | Gauges as Light indications | station array | OWNSHIP (MP) | 5-10Hz | New | Required for per-station weapon awareness |
| Station weapon count | Inventory | - | LoGetPayloadInfo().Stations[i].count | - | KikiExport | STORE/READY lights | count | OWNSHIP (MP) | 5-10Hz | New | Needed for depletion tracking |
| Station weapon type name | Inventory | - | LoGetNameByType(level1..4) | - | KikiExport | Raw type tuple only | string | Always | 5-10Hz | New | API is always available for name resolution |
| Cannon shells | Inventory | - | LoGetPayloadInfo().Cannon.shells | - | KikiExport | - | rounds | OWNSHIP (MP) | 5-10Hz | New | Direct gun inventory state |
| Weapon STORE lights | Discrete | WPN_STORE_1..WPN_STORE_N | - | - | DCS-BIOS | KikiExport inventory | bool | MP-Immune | 30Hz | New | Gauges-as-light gives cockpit weapon station readiness |
| Master arm state | Discrete | PLT_MASTER_ARM | - | - | DCS-BIOS | - | bool | MP-Immune | 30Hz | New | Required for intent safety and cue generation |

### Communications

| Field | Layer | DCS-BIOS ID | DCS Lua API | VAICOM | Primary | Fallback | Unit | MP Safety | Rate | Status | Reason |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Mission context (theatre/title/briefing) | Comms | - | - | chunk1/chunk3 | VAICOM Pro | - | text | N/A (VAICOM) | chunk-driven | Implemented | Already merged into `WorldModel.comms.mission` |
| Radio stack active channels | Comms | - | - | chunk2.radios | VAICOM Pro | DCS-BIOS strings for display only | MHz | N/A (VAICOM) | chunk-driven | Implemented | VAICOM carries active tuned radios with modulation metadata |
| UHF frequency string | Comms | UHF_FREQ | - | chunk2.radios[*].freq | VAICOM Pro | DCS-BIOS | string/MHz | N/A (VAICOM) | chunk-driven | Implemented | Prefer VAICOM normalized numeric source; BIOS string as UI cross-check |
| VHF/UHF frequency string | Comms | VUHF_FREQ | - | chunk2.radios[*].freq | VAICOM Pro | DCS-BIOS | string/MHz | N/A (VAICOM) | chunk-driven | Implemented | VAICOM gives canonical routing data; BIOS helps cockpit-display parity |
| Recipient registry | Comms | - | - | chunks4-8 recipients | VAICOM Pro | - | recipient list | N/A (VAICOM) | chunk-driven | Implemented | Authoritative comms world model |
| Jester state/context | Comms | - | - | VAICOM state chunks | VAICOM Pro | - | enum/text | N/A (VAICOM) | chunk-driven | Implemented | Operational RIO-agent context lives in VAICOM lane |
| Radio message events | Comms | - | - | event stream `44111` | VAICOM Pro | - | event payload | N/A (VAICOM) | event-driven | Implemented | Event lane supports transcript and temporal context |

### Aircraft Identity & Metadata

| Field | Layer | DCS-BIOS ID | DCS Lua API | VAICOM | Primary | Fallback | Unit | MP Safety | Rate | Status | Reason |
|---|---|---|---|---|---|---|---|---|---|---|---|
| F-14 variant flag | Discrete | IS_F14A | - | - | DCS-BIOS | aircraft_type string | bool | MP-Immune | 30Hz | New | Null-category hidden gem for A/B differentiation |
| Aircraft type | Discrete | - | LoGetSelfData().Name | chunk2 module text if present | KikiExport | VAICOM metadata | string | OWNSHIP (MP) | 5-10Hz | New | Canonical airframe identity for generic model abstraction |
| Model time | Actual | - | LoGetModelTime | - | KikiExport | - | s | Always | 5-10Hz | Implemented | Already merged as snapshot timestamp |
| Callsign/pilot name | Identity | - | LoGetPilotName | chunk2.playercallsign | KikiExport | VAICOM | string | Always | 5-10Hz | New | Always-available API, useful even when ownship export disabled |
| Mission start time | Identity | - | LoGetMissionStartTime | chunk beacons | KikiExport | VAICOM beacons | s | Always | 5-10Hz | New | Supports session metadata and drift checks |
| Coalition/player username | Identity | - | - | chunk2.playercoalition/playerusername | VAICOM Pro | - | string | N/A (VAICOM) | chunk-driven | Implemented | Already exposed in comms player context |

### Derived Fields (Core-computed)

| Field | Inputs | Logic | Notes |
|---|---|---|---|
| FlightPhase | WOW + IAS + altitude + gear + flaps | Current threshold-based phase classifier in Core | Implemented now; confidence already tracked |
| DLC engaged | PLT_SPOILER_IND_IL/IR + PLT_SPDBRK_IND | Consider engaged when spoiler/speedbrake pattern matches DLC profile | New; subject to partial-update ordering caveat |

### RIO-Side Context (Reference Appendix)

| Field | Layer | DCS-BIOS ID | DCS Lua API | VAICOM | Primary | Fallback | Unit | MP Safety | Rate | Status | Reason |
|---|---|---|---|---|---|---|---|---|---|---|---|
| RIO radar elevation | Indicated | RIO_AWG9_ELEVATION | - | - | DCS-BIOS | - | normalized 0-1 | MP-Immune | 30Hz | New | RIO-side tactical context for intercept assistance |
| RIO TID brightness | Indicated | RIO_TID_BRIGHTNESS | - | - | DCS-BIOS | - | normalized 0-1 | MP-Immune | 30Hz | New | UI/visibility context in two-seat operations |
| RIO weapon panel status | Discrete | RIO_WEAPON_PANEL_* | - | - | DCS-BIOS | - | bool/enum | MP-Immune | 30Hz | New | Helps reconcile rear-seat armament intent |
| RIO caution lights | Discrete | RIO_CAUTION_* | - | - | DCS-BIOS | - | bool | MP-Immune | 30Hz | New | Safety prompts can include rear-seat warnings |
| Jester intent mode | Comms | - | - | VAICOM Jester chunk | VAICOM Pro | DCS-BIOS RIO panel hints | enum | N/A (VAICOM) | chunk-driven | Implemented | Existing VAICOM lane already tracks Jester-side context |
| RIO seat occupancy hint | Identity | - | LoGetPilotName (seat suffix if available) | chunk2 player data | VAICOM Pro | KikiExport | text | Always | chunk-driven | New | Useful for dual-seat behavior and command routing |

## Calibration Notes

### Engine Gauges

DCS-BIOS engine gauges are normalized values and should be treated as indicated instrument positions.
For practical interpretation, use stable linear first-pass mappings and clearly mark them as estimated until empirical test runs are captured.

| Gauge | DCS-BIOS Range | Real Units | LoGetEngineInfo Ground Truth | Calibration Approach |
|---|---|---|---|---|
| RPM | 0.0-1.0 | 0-110% (estimated) | `EngineInfo.RPM.left/right` | map normalized gauge to percent with simple linear scaling |
| TIT/EGT | 0.0-1.0 | 0-1200 deg C (estimated) | `EngineInfo.Temperature.left/right` | map normalized gauge to approximate thermal range |
| Fuel flow | 0.0-1.0 | 0-10000 lbs/hr (estimated) | `EngineInfo.FuelConsumption.left/right` | convert engineering flow to comparable display range |
| Nozzle | 0.0-1.0 | 0-100% | no direct equivalent | use normalized percent directly until validated against cockpit |

### AoA Units

`PLT_AOA_UNITS` is not degrees and must stay in F-14 naval units.
Core currently applies the conversion in `crates/kiki-core/src/ingest.rs:43` by scaling normalized AoA with `x 30.0`.
This yields a 0-30 unit domain aligned with F-14 carrier pattern conventions and the AoA indexer cues.

### Fuel

`PLT_FUEL_TOTAL_DISP` is currently ingested as raw `u16` and treated as pounds display value; no conversion needed in current pipeline.
`LoGetEngineInfo()` fuel fields (`fuel_internal`, `fuel_external`) are kg; if compared with BIOS pounds, convert using `kg * 2.20462`.
Keep both actual and indicated values available rather than forcing one representation globally.

### Altitude (Drum Decoding)

Current altitude decode uses three controls:
- `PLT_ALT_METER_10000`
- `PLT_ALT_METER_1000`
- `PLT_ALT_METER_100`

Decoder behavior in telemetry extraction rounds each normalized drum to a digit, then composes feet value.
This is cockpit-indicated altitude and can differ from actual pressure-model APIs during transitions.

### Radar Altitude

`PLT_RADARALTI_NEEDLE` is normalized and likely maps to an estimated 0-5000 ft gauge range.
`LoGetRadarAltimeter()` returns direct feet (OWNSHIP-gated).
Recommendation: store both layers where possible:
- Indicated radar alt from BIOS for cockpit parity.
- Actual radar alt from Lua when ownship export is permitted.

### Cold-Dark Behavior

In cold-dark conditions, many DCS-BIOS gauges return `0.0` rather than absent data.
Treat zero values carefully: they may mean "unpowered instrument" instead of real measured zero.
Use electrical state checks (battery/generator/master bus indicators) before interpreting persistent zeros as valid physics.

### DCS-BIOS Partial Update Ordering

DCS-BIOS updates memory in blocks, not as an atomic frame-level snapshot.
A derived value that combines multiple controls can briefly observe mixed-frame state.
Example: DLC derived from spoiler + speedbrake can momentarily mismatch during update ordering.
Mitigation options:
- Accept small transient inconsistency in fast lanes.
- Or buffer one short window before evaluating strict derived transitions.

## DCS-BIOS Catalog Summary

### Category Counts

| Category | Count | Data Types | Relevance |
|---|---|---|---|
| All controls | 1041 | mixed readable/write-capable definitions | Full F-14 control universe |
| All categories | 76 | grouped by cockpit/system areas | Top-level browsing and curation |
| PLT Gauges | 139 | indicator/gauge values | Primary indicated flight/system state |
| PLT Indicator Lights | 106 | discrete indicator lights | caution and procedural cues |
| RIO Gauges | 49 | rear-seat indicators | two-seat context extension |
| RIO Indicator Lights | 187 | rear-seat discrete lights | tactical/rear-seat warning surface |
| Gauges as Light | 27 | light-like gauge outputs | per-station store/ready lights |
| External Aircraft Model | 21 | external state outputs | WOW and hook/external geometry |
| null category | 17 | uncategorized but high-value controls | hidden gems (`IS_F14A`, AB zone, strings) |

### Hidden Gem Controls (null category -- 17 controls)

| Control ID | Type | Description | Use Case |
|---|---|---|---|
| IS_F14A | discrete | F-14A variant flag | A/B behavior branching |
| AFTERBURNER_ZONE_L | discrete/zone | left engine burner zone | burner state detail |
| AFTERBURNER_ZONE_R | discrete/zone | right engine burner zone | burner state detail |
| BUFFET | discrete/intensity | buffet indicator | high AoA / departure cues |
| CATAPULTING | discrete | catapult state flag | launch phase detection |
| UHF_FREQ | string | cockpit UHF frequency string | comms display cross-check |
| VUHF_FREQ | string | cockpit V/UHF frequency string | comms display cross-check |
| TACAN_CH | string | TACAN channel text | nav context (future) |

### Gauges as Light (27 controls -- weapon store indicators)

This category is a valuable complement to `LoGetPayloadInfo()`.
Inventory APIs give object-level payload identity and counts, while Gauges-as-Light gives cockpit station readiness cues.
For armament UX, keep both:
- Inventory layer: station payload truth from Lua.
- Discrete layer: station store/ready indication from BIOS lights.

### F-14A vs F-14B

Most shared gauge and indicator channels are common across both variants.
`IS_F14A` should gate any variant-specific interpretation and avoid hardcoding F-14B assumptions into generic model fields.
This aligns with the airframe-scaling recommendation: keep semantic fields generic and map module-specific IDs behind adapters.

### "Pure Readable" Clarification

All 1,041 controls have readable address definitions in the generated catalog.
The often-quoted split is:
- approximately 531 output-only controls (readable telemetry/indicators without write commands)
- approximately 510 controls that also have write command definitions

For this investigation matrix, only readable telemetry-relevant controls are listed.
No input-only command controls are included.

## Multiplayer Safety Classification

### DCS Lua Export Permission Gates

| Gate | Config Key | Availability |
|---|---|---|
| Always APIs | n/a (always exported) | `LoGetModelTime`, `LoGetAltitude`, `LoGetPilotName`, `LoGetMissionStartTime`, `LoGetNameByType` |
| Ownship export | `server.advanced.allow_ownship_export` | `LoGetIndicatedAirSpeed`, `LoGetMachNumber`, `LoGetEngineInfo`, `LoGetPayloadInfo`, `LoGetAccelerationUnits`, `LoGetSelfData` |
| Object export | `server.advanced.allow_object_export` | Object enumeration APIs — excluded from this document (see Out of Scope) |
| Sensor export | `server.advanced.allow_sensor_export` | radar/sensor APIs (not required for this matrix) |

### Per-API Classification

| API | Gate | Used For | Notes |
|---|---|---|---|
| LoGetModelTime | Always | snapshot timestamp/freshness bridge | safe in MP and SP |
| LoGetAltitude | Always | always-available altitude fallback | used for degradation mode |
| LoGetPilotName | Always | identity/callsign metadata | safe metadata path |
| LoGetMissionStartTime | Always | session metadata | stable for session timelines |
| LoGetNameByType | Always | station weapon name resolution | useful with payload info |
| LoGetIndicatedAirSpeed | OWNSHIP | IAS actual-indicated hybrid value | current primary IAS source |
| LoGetVerticalVelocity | OWNSHIP | VS in fpm | currently implemented |
| LoGetMachNumber | OWNSHIP | Mach | parsed now, not merged yet |
| LoGetEngineInfo | OWNSHIP | RPM/temp/flow/fuel internal/external | core engine actual source |
| LoGetPayloadInfo | OWNSHIP | station inventory/cannon shells | primary armament inventory |
| LoGetAccelerationUnits | OWNSHIP | g-force | planned kinematics extension |
| LoGetSelfData | OWNSHIP | heading/aircraft type/position | planned identity+attitude extension |
| LoGetTrueAirSpeed | OWNSHIP | true airspeed | planned kinematics extension |
| LoGetADIPitchBankYaw | OWNSHIP | pitch/bank/yaw attitude | planned kinematics extension |
| LoGetSlipBallPosition | OWNSHIP | slip ball position | planned kinematics extension |

### DCS-BIOS MP Immunity

DCS-BIOS telemetry extraction is MP-immune for this architecture because it reads cockpit/export memory stream through its own export path,
not through client-restricted LoGet ownship/object/sensor gates. This makes BIOS the robust fallback for indicated/discrete state in MP servers.

### Graceful Degradation Strategy

When ownship export is disabled:
- Continue sending ALWAYS-available Lua metadata (`model_time`, pilot/session metadata).
- Continue full DCS-BIOS ingestion for indicated/discrete/system state.
- Keep VAICOM comms lane unaffected.
- Mark actual-layer Lua fields as unavailable rather than replacing them with silent zeros.

The user-visible behavior should become "indicated-only + comms-complete" rather than hard failure.

## Prototype KikiExport Lua Skeleton

### Design Decisions

- Wall-clock throttling is required because current frame counter ties telemetry cadence to render FPS.
- `socket.gettime()` is available because LuaSocket is already required.
- Capability checks should be cached and applied per call group, not per field.
- Skeleton intentionally shows only new additions; existing 4 field behavior remains intact.

### Skeleton Code

```lua
-- NEW: Wall-clock throttling (replaces frame_counter)
local SEND_INTERVAL_S = 0.1  -- 100ms = 10Hz regardless of FPS
local last_send_time = 0

-- NEW: Capability cache (checked once per session, not per frame)
local mp_caps = { ownship = nil }

local function checkCapabilities()
    mp_caps.ownship = Export.LoIsOwnshipExportAllowed and Export.LoIsOwnshipExportAllowed() or true
end

-- MODIFIED: sendTelemetry with new data groups
function jarvis.sendTelemetry()
    local payload = {}

    -- Group 1: Existing fields (OWNSHIP gated)
    -- [existing IAS, VS, Mach, model_time code unchanged]

    -- Group 2: ALWAYS-available fields
    payload.model_time_s = LoGetModelTime()
    payload.pilot_name = LoGetPilotName()
    payload.mission_start_s = LoGetMissionStartTime()
    -- LoGetAltitude() is ALWAYS-available (degradation fallback, not sent by default)

    -- Group 3: Engine data (OWNSHIP gated)
    if mp_caps.ownship then
        local ok, engine = pcall(LoGetEngineInfo)
        if ok and engine then
            payload.engine_rpm_pct_l = engine.RPM and engine.RPM.left
            payload.engine_rpm_pct_r = engine.RPM and engine.RPM.right
            payload.engine_tit_c_l = engine.Temperature and engine.Temperature.left
            payload.engine_tit_c_r = engine.Temperature and engine.Temperature.right
            payload.engine_ff_kgs_l = engine.FuelConsumption and engine.FuelConsumption.left
            payload.engine_ff_kgs_r = engine.FuelConsumption and engine.FuelConsumption.right
            payload.fuel_internal_kg = engine.fuel_internal
            payload.fuel_external_kg = engine.fuel_external
        end
    end

    -- Group 4: Armament (OWNSHIP gated)
    if mp_caps.ownship then
        local ok, pinfo = pcall(LoGetPayloadInfo)
        if ok and pinfo then
            payload.weapon_stations = {}
            if pinfo.Stations then
                for i, station in pairs(pinfo.Stations) do
                    local entry = { index = i, count = station.count or 0 }
                    if station.weapon then
                        local wname = LoGetNameByType(
                            station.weapon.level1, station.weapon.level2,
                            station.weapon.level3, station.weapon.level4
                        )
                        entry.name = wname
                        entry.type = station.weapon
                    end
                    payload.weapon_stations[#payload.weapon_stations + 1] = entry
                end
            end
            if pinfo.Cannon then
                payload.cannon_shells = pinfo.Cannon.shells
            end
        end
    end

    -- Group 5: Additional kinematics (OWNSHIP gated)
    if mp_caps.ownship then
        local ok, val
        ok, val = pcall(LoGetAccelerationUnits)
        if ok then payload.g_force = val and val.y end
        ok, val = pcall(LoGetSelfData)
        if ok and val then
            payload.aircraft_type = val.Name
            payload.lat = val.LatLongAlt and val.LatLongAlt.Lat
            payload.lon = val.LatLongAlt and val.LatLongAlt.Long
            payload.heading_rad = val.Heading
        end
        ok, val = pcall(LoGetTrueAirSpeed)
        if ok then payload.true_airspeed_ms = val end
        ok, val = pcall(LoGetSlipBallPosition)
        if ok then payload.slip_ball = val end
        do -- LoGetADIPitchBankYaw returns (pitch, bank, yaw) as separate values
            local aok, pitch, bank = pcall(LoGetADIPitchBankYaw)
            if aok then payload.pitch_rad = pitch; payload.bank_rad = bank end
        end
    end

    return jarvis.send({ type = "telemetry", payload = payload })
end

-- MODIFIED: LuaExportAfterNextFrame with wall-clock throttling
function LuaExportAfterNextFrame()
    -- [existing accept logic unchanged]

    if not jarvis.connected then return end

    -- Wall-clock throttle (replaces frame_counter)
    local now = socket.gettime()
    if now - last_send_time < SEND_INTERVAL_S then return end
    last_send_time = now

    -- Check MP capabilities periodically (not every frame)
    if mp_caps.ownship == nil then checkCapabilities() end

    jarvis.sendTelemetry()
end
```

### Notes on Skeleton

- `pcall()` wraps all OWNSHIP-gated calls for robust MP degradation behavior.
- Groups are arranged by gate level to keep failure mode obvious.
- `SEND_INTERVAL_S = 0.1` enforces stable 10 Hz independent of render FPS.
- This is a skeleton for additive changes, not a full script replacement.

## Architecture Recommendations

### Oracle Red Flags

1. **Field conflicts without arbitration**: Current IAS override (Lua overrides BIOS) is ad-hoc and will not scale with more overlaps. Recommendation: enforce a consistent per-field model with primary, fallback, provenance, and last-updated metadata.
2. **Lack of timestamps across heterogeneous rates**: 10Hz TCP, 30Hz UDP, and on-change events can make stale data appear current. Recommendation: carry explicit `last_updated` per field or at least per source lane and expose stale status to consumers.
3. **Airframe scaling risk**: F-14-specific control IDs currently leak into generic semantics. Recommendation: keep generic model concepts stable and isolate module-specific ID maps in adapters.

### ContextSnapshot v2 -- Conceptual Outline

(Section headers and responsibilities ONLY -- no Rust struct definitions)

- **Kinematics**: speed, altitude, attitude, AoA responsibilities for flight-state reasoning.
- **Engine**: actual plus indicated per-engine metrics, nozzle and afterburner context.
- **Fuel**: total display, internal/external state, bingo and caution cues.
- **FlightControls**: gear, flaps, hook, spoilers, wing sweep, and related config state.
- **Systems**: hydraulics, electrics, SAS/autopilot and system-health primitives.
- **Warnings**: caution/warning panel light summary and detail channels.
- **Armament**: pylon inventory, gun rounds, master-arm and stores-ready signals.
- **Comms**: radio stack, recipients, mission and event context from VAICOM.
- **Identity**: aircraft type, variant, callsign, and session identity metadata.
- **Derived**: phase, DLC engagement, and health/confidence indicators from mixed inputs.

### Subscription Grouping Strategy

A practical grouping for future incremental rollout:
- Group A (fast indicated): AoA indexer, WOW, gear indicators, speedbrake/spoiler.
- Group B (slow systems): electrical, hydraulics, caution lights.
- Group C (engine indicated): RPM/TIT/FF/nozzle gauges.
- Group D (armament discrete): stores-ready lights and master arm.

Keep each group under bounded update volume and align with existing stream lane model in the Unified Data Plane design.

### Multi-Aircraft Architecture Concept

Use a generic field namespace in Core (`kinematics.mach`, `engine.left.rpm_actual`, `config.gear_down`) and keep per-airframe mapping tables in adapters.
For F-14, map these generic fields to DCS-BIOS IDs and Lua APIs listed in this investigation. For other modules, map equivalent controls/APIs without
changing downstream contracts. This avoids schema churn and prevents F-14 ID leakage into generic logic.

## Out of Scope

The following items are explicitly excluded from this investigation:

- **LoGetWorldObjects / nearest airbase** -- Too heavy, MP-restricted, explicitly skipped per user decision
- **Write-only / input-only DCS-BIOS controls** -- Not relevant to data ingestion; matrix includes readable controls only
- **Full 1,041-control catalog replication** -- Reference `contracts/f14-catalog.json` for the complete catalog; this document curates to Kiki-relevant subset
- **Other aircraft modules** (F/A-18, A-10, etc.) -- F-14 Tomcat focus; multi-aircraft architecture is a one-paragraph concept only
- **ContextSnapshot v2 Rust struct definition** -- This is investigation, not implementation; section headers and responsibilities only
- **Source arbitration algorithm code** -- Document the approach (primary + fallback pattern), not pseudo-code or implementation
- **Engine gauge calibration curve fitting** -- Note ranges and calibration requirements; defer mathematical curve fitting to implementation phase
- **VAICOM chunk parsing internals** -- Already fully implemented and documented; this document classifies overlapping comms fields only
- **Full KikiExport.lua rewrite** -- Skeleton shows ONLY new `sendTelemetry()` additions; existing 4 fields (IAS, VS, Mach, model_time) remain unchanged
