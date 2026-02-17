# DCS Data Source Investigation

> **Status:** Investigation (Skeleton)
> **Phase:** 1 (Documentation)
> **Component:** docs/design/

## TL;DR

<!-- TODO: Fill in by Task 4 -->

| Source | Best For | Key Limitation |
|--------|----------|-----------------|
| | | |

## Relationship to Existing Documentation

This document provides a field-level source analysis to inform future implementation decisions. It complements and does not contradict the following existing documentation:

- **[docs/design/UnifiedDcsDataPlane.md](UnifiedDcsDataPlane.md)** — The implemented Core architecture for unified world model, data flow, and freshness semantics. This investigation document catalogs the *sources* that feed into that architecture; the architecture document defines how they are *integrated*.

- **[docs/design/DcsBiosCatalogAndSubscriptions.md](DcsBiosCatalogAndSubscriptions.md)** — Detailed DCS-BIOS control catalog and subscription strategy. This investigation document references that catalog and adds source-selection context.

- **[docs/arch/overview.md](../arch/overview.md)** — System-level architecture and module responsibilities. This investigation document focuses on the data ingestion layer within the Core.

**Role of this document**: Catalog all three DCS data sources (JarvisExport Lua, DCS-BIOS, VAICOM Pro) field-by-field, recommend primary and fallback sources using semantic layer taxonomy, document calibration requirements, classify multiplayer safety, and provide a prototype Lua skeleton for proposed additions. This is *investigation and analysis*, not implementation.

## Current State

### Data Source Architecture

<!-- TODO: ASCII diagram by Task 4 -->
```
DCS-BIOS → Parser → F14Telemetry → IngestCoordinator → ContextSnapshot → WorldModel
DCS Lua  → TCP adapter → TelemetryPayload → WorldModel.update_from_lua_telemetry()
VAICOM   → UDP adapter → State chunks → WorldModel.update_from_vaicom_state/event()
```

### JarvisExport (DCS Lua Export)

<!-- TODO: Detailed description by Task 4 -->

- **Transport**: TCP :44100, JSON, ~10Hz (frame-count coupled)
- **Current fields**: IAS, VS, Mach, model_time (4 fields)
- **Source file**: scripts/dcs/JarvisExport.lua

### DCS-BIOS (F-14 Module)

<!-- TODO: Detailed description by Task 4 -->

- **Transport**: UDP multicast 239.255.50.10:5010, binary, ~30Hz
- **Currently subscribed**: 26 controls (REQUIRED_CONTROL_IDS)
- **Catalog**: contracts/f14-catalog.json (1,041 controls, 76 categories)
- **Source file**: src/adapters/dcs_bios/telemetry.rs

### VAICOM Pro

<!-- TODO: Detailed description by Task 4 -->

- **Transport**: UDP :33491 (cmd), :33492 (state), :44111 (events)
- **Data**: 11 chunks — mission context, radios, recipients, Jester state
- **Source**: src/adapters/vaicom/

### Current ContextSnapshot Fields

<!-- TODO: Exact field listing by Task 4 -->

### Known Issues (Data Orphans & Gaps)

<!-- TODO: Detailed analysis by Task 4 -->

- Mach number: parsed by Lua adapter, dropped before ContextSnapshot
- Radar altitude: extracted from DCS-BIOS (PLT_RADARALTI_NEEDLE), not propagated
- DCS-BIOS IAS: intentionally suppressed (ingest.rs line 40) — Lua override in world_model.rs
- Frame-count throttling: couples update rate to FPS (10Hz at 60fps, 5Hz at 30fps)
- dlc_armed: field exists in AircraftConfig but never populated

## Source Characteristics

### Comparison Matrix

| Characteristic | JarvisExport | DCS-BIOS | VAICOM Pro |
|---|---|---|---|
| Transport | | | |
| Rate | | | |
| Latency | | | |
| Data Nature | | | |
| MP Safety | | | |
| Reliability | | | |

<!-- TODO: Rows added by Task 4 -->

### Semantic Layer Taxonomy (Oracle-recommended)

| Layer | Definition | Primary Source | Examples |
|---|---|---|---|
| Actual | | | |
| Indicated | | | |
| Discrete | | | |
| Inventory | | | |
| Comms | | | |
| Derived | | | |

<!-- TODO: Rows added by Task 4 -->

### Source Selection Rules

<!-- TODO: Detailed rules by Task 4 -->

## Field-by-Field Source Matrix

> Matrix curated to Jarvis-relevant fields (~50-80 rows).
> For complete DCS-BIOS catalog (1,041 controls), see contracts/f14-catalog.json.

### Kinematics

| Field | Layer | DCS-BIOS ID | DCS Lua API | VAICOM | Primary | Fallback | Unit | MP Safety | Rate | Status | Reason |
|---|---|---|---|---|---|---|---|---|---|---|---|
| | | | | | | | | | | | |

<!-- Rows added by Task 4 -->

### Engine

| Field | Layer | DCS-BIOS ID | DCS Lua API | VAICOM | Primary | Fallback | Unit | MP Safety | Rate | Status | Reason |
|---|---|---|---|---|---|---|---|---|---|---|---|
| | | | | | | | | | | | |

<!-- Rows added by Task 4 -->

### Fuel

| Field | Layer | DCS-BIOS ID | DCS Lua API | VAICOM | Primary | Fallback | Unit | MP Safety | Rate | Status | Reason |
|---|---|---|---|---|---|---|---|---|---|---|---|
| | | | | | | | | | | | |

<!-- Rows added by Task 4 -->

### Flight Controls & Configuration

| Field | Layer | DCS-BIOS ID | DCS Lua API | VAICOM | Primary | Fallback | Unit | MP Safety | Rate | Status | Reason |
|---|---|---|---|---|---|---|---|---|---|---|---|
| | | | | | | | | | | | |

<!-- Rows added by Task 4 -->

### Systems & Discrete State

| Field | Layer | DCS-BIOS ID | DCS Lua API | VAICOM | Primary | Fallback | Unit | MP Safety | Rate | Status | Reason |
|---|---|---|---|---|---|---|---|---|---|---|---|
| | | | | | | | | | | | |

<!-- Rows added by Task 4 -->

### Armament & Stores

| Field | Layer | DCS-BIOS ID | DCS Lua API | VAICOM | Primary | Fallback | Unit | MP Safety | Rate | Status | Reason |
|---|---|---|---|---|---|---|---|---|---|---|---|
| | | | | | | | | | | | |

<!-- Rows added by Task 4 -->

### Communications

| Field | Layer | DCS-BIOS ID | DCS Lua API | VAICOM | Primary | Fallback | Unit | MP Safety | Rate | Status | Reason |
|---|---|---|---|---|---|---|---|---|---|---|---|
| | | | | | | | | | | | |

<!-- Rows added by Task 4 -->

### Aircraft Identity & Metadata

| Field | Layer | DCS-BIOS ID | DCS Lua API | VAICOM | Primary | Fallback | Unit | MP Safety | Rate | Status | Reason |
|---|---|---|---|---|---|---|---|---|---|---|---|
| | | | | | | | | | | | |

<!-- Rows added by Task 4 -->

### Derived Fields (Core-computed)

| Field | Inputs | Logic | Notes |
|---|---|---|---|
| | | | |

<!-- Rows added by Task 4 -->

### RIO-Side Context (Reference Appendix)

<!-- TODO: Summary table by Task 4 -->

## Calibration Notes

### Engine Gauges

<!-- TODO: Detailed calibration by Task 4 -->

| Gauge | DCS-BIOS Range | Real Units | LoGetEngineInfo Ground Truth | Calibration Approach |
|---|---|---|---|---|
| | | | | |

<!-- Rows added by Task 4 -->

### AoA Units

<!-- TODO: Detailed explanation by Task 4 -->

### Fuel

<!-- TODO: Detailed explanation by Task 4 -->

### Altitude (Drum Decoding)

<!-- TODO: Detailed explanation by Task 4 -->

### Radar Altitude

<!-- TODO: Detailed explanation by Task 4 -->

### Cold-Dark Behavior

<!-- TODO: Detailed explanation by Task 4 -->

### DCS-BIOS Partial Update Ordering

<!-- TODO: Detailed explanation by Task 4 -->

## DCS-BIOS Catalog Summary

### Category Counts

| Category | Count | Data Types | Relevance |
|---|---|---|---|
| | | | |

<!-- Rows added by Task 4 -->

### Hidden Gem Controls (null category — 17 controls)

| Control ID | Type | Description | Use Case |
|---|---|---|---|
| | | | |

<!-- Rows added by Task 4 -->

### Gauges as Light (27 controls — weapon store indicators)

<!-- TODO: Detailed explanation by Task 4 -->

### F-14A vs F-14B

<!-- TODO: Detailed comparison by Task 4 -->

### "Pure Readable" Clarification

<!-- TODO: Detailed explanation by Task 4 -->

## Multiplayer Safety Classification

### DCS Lua Export Permission Gates

| Gate | Config Key | Availability |
|---|---|---|
| | | |

<!-- Rows added by Task 4 -->

### Per-API Classification

| API | Gate | Used For | Notes |
|---|---|---|---|
| | | | |

<!-- Rows added by Task 4 -->

### DCS-BIOS MP Immunity

<!-- TODO: Detailed explanation by Task 4 -->

### Graceful Degradation Strategy

<!-- TODO: Detailed explanation by Task 4 -->

## Prototype JarvisExport Lua Skeleton

### Design Decisions

<!-- TODO: Detailed rationale by Task 4 -->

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
    -- LoGetAltitude() is ALWAYS-available
    -- LoGetPilotName(), LoGetMissionStartTime() — session metadata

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

<!-- TODO: Detailed notes by Task 4 -->

## Architecture Recommendations

### Oracle Red Flags

<!-- TODO: Detailed red flags by Task 4 -->

### ContextSnapshot v2 — Conceptual Outline

(Section headers and responsibilities ONLY — no Rust struct definitions)

- **Kinematics**: speed, altitude, attitude, AoA
- **Engine**: actual + indicated, per-engine, nozzle/AB
- **Fuel**: total, per-tank, bingo, internal/external
- **FlightControls**: gear, flaps, hook, spoilers, sweep
- **Systems**: hydraulics, electrics, SAS, autopilot
- **Warnings**: caution/warning panel lights
- **Armament**: pylon inventory, CMDS, master arm
- **Comms**: radio state, recipients — from VAICOM
- **Identity**: aircraft type, variant, callsign
- **Derived**: phase, DLC, health indicators

### Subscription Grouping Strategy

<!-- TODO: Detailed strategy by Task 4 -->

### Multi-Aircraft Architecture Concept

<!-- TODO: One paragraph by Task 4 -->

## Out of Scope

The following items are explicitly excluded from this investigation:

- **LoGetWorldObjects / nearest airbase** — Too heavy, MP-restricted, explicitly skipped per user decision
- **Write-only / input-only DCS-BIOS controls** — Not relevant to data ingestion; matrix includes readable controls only
- **Full 1,041-control catalog replication** — Reference `contracts/f14-catalog.json` for the complete catalog; this document curates to Jarvis-relevant subset
- **Other aircraft modules** (F/A-18, A-10, etc.) — F-14 Tomcat focus; multi-aircraft architecture is a one-paragraph concept only
- **ContextSnapshot v2 Rust struct definition** — This is investigation, not implementation; section headers and responsibilities only
- **Source arbitration algorithm code** — Document the approach (primary + fallback pattern), not pseudo-code or implementation
- **Engine gauge calibration curve fitting** — Note ranges and calibration requirements; defer mathematical curve fitting to implementation phase
- **VAICOM chunk parsing internals** — Already fully implemented and documented; this document classifies overlapping comms fields only
- **Full JarvisExport.lua rewrite** — Skeleton shows ONLY new `sendTelemetry()` additions; existing 4 fields (IAS, VS, Mach, model_time) remain unchanged
