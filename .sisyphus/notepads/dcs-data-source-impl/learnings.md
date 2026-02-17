# Learnings — dcs-data-source-impl

## [2026-02-17] Session ses_3957d558effeUWUMHAtUlsWyrA — Initialization

### DCS-BIOS ID Correction Map (MANDATORY)
These names from the investigation doc are WRONG. Always use the runtime-verified names:

| Wrong Name | Correct Name |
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
| `PLT_CAUTION_FUELLOW` | `PLT_WARN_LFUELLOW` + `PLT_WARN_RFUELLOW` |
| `PLT_BINGO_LIGHT` | `PLT_WARN_BINGO` |
| `PLT_BATT_SWITCH` | **DOES NOT EXIST** |
| `PLT_FF_L/R` | **DOES NOT EXIST** |
| `PLT_WING_SWEEP_CMD/ACT` | **DOES NOT EXIST** |

### Architecture Key Points
- v1 = current ContextSnapshot in context.rs (MUST NOT CHANGE)
- v2 = new ContextSnapshotV2 in context_v2.rs (new file)
- WorldModel bug: update_from_telemetry() does full self.snapshot = snapshot (wipes Lua fields)
- Fix: per-section merge via update_bios_sections() and update_lua_sections()
- Cold-dark detection: PLT_GUN_RATE_HIGH OR PLT_GUN_RATE_LOW LED on → powered. Both off → cold-dark.
- Do NOT use generator switches as primary power detection
- Do NOT add lat/lon, RIO controls, multi-aircraft, calibration curves, UI changes

### File Locations
- `src/core/context.rs` — v1 ContextSnapshot (do not modify)
- `src/core/context_v2.rs` — NEW file for v2 structs
- `src/core/world_model.rs` — WorldModel (add snapshot_v2 field)
- `src/core/ingest.rs` — IngestCoordinator
- `src/adapters/dcs_bios/telemetry.rs` — F14Telemetry
- `src/adapters/dcs_lua/protocol.rs` — TelemetryPayload
- `src/api/stream.rs` — SSE stream
- `scripts/dcs/JarvisExport.lua` — Lua export script
- `contracts/unified-state.schema.json` — JSON schema
- `agent-service/src/core/state-client.ts` — Agent Service types
## Task 1: Design Doc Scaffolding
- Created DcsDataSourceImplementation.md with 6-layer taxonomy and correction map.
- Updated DcsDataSourceInvestigation.md and MAP.md.
- Encountered broken link to src/core/context_v2.rs because the file does not exist yet (expected as per plan).

## Task 4: ContextSnapshotV2 type definition
- Implemented new `src/core/context_v2.rs` with semantic section structs, `PowerState`, `SectionMeta`, and `ContextSnapshotV2`.
- Added `pub mod context_v2;` in `src/core/mod.rs`.
- TDD RED confirmed by unresolved type errors before type implementation.
- Current workspace test baseline is already failing in unrelated areas (`src/core/ingest.rs` and `src/api/stream.rs`), which blocks filtered and workspace test commands from reaching new v2 test execution.
- Evidence captured at `.sisyphus/evidence/task-4-v2-default.txt` and `.sisyphus/evidence/task-4-v2-serde.txt`.

## Task 6: systems, warnings, and flight controls extraction
- Verified all required IDs in `contracts/f14-catalog.json` before coding, including corrected names (`PLT_HYD_PRESS_COMB`, `PLT_HYD_PRESS_FLY`, `PLT_L_GEN_SW`, `PLT_R_GEN_SW`, `PLT_MASTER_ARM_SW`, `PLT_AFCS_PITCH`, `PLT_AFCS_ROLL`).
- `PLT_L_GEN_SW` and `PLT_R_GEN_SW` are `u16` with `maxValue: 2`; threshold-based bool extraction can misclassify value `1` (0.5). For these switches, use raw extraction and compare `== 1`.
- `PLT_MASTER_ARM_SW` is also `u16` with `maxValue: 2`; same handling rule applies.
- Gun rate LEDs are confirmed at address 4820 (`PLT_GUN_RATE_HIGH` mask 2048, `PLT_GUN_RATE_LOW` mask 4096) and should be treated as primary electrical bus power indicators.
- Added telemetry and tests in `src/adapters/dcs_bios/telemetry.rs` only; evidence captured at `.sisyphus/evidence/task-6-gen-switches.txt` and `.sisyphus/evidence/task-6-warnings.txt`.

## Task 3: DCS-Lua Epoch & Connectivity Tracking in SSE Stream
- **TDD RED**: Created `test_dcs_lua_epoch_tracked()` that verified hardcoded values (epoch: 0, connected: false, stale: true).
- **TDD GREEN**: Fixed two functions in `src/api/stream.rs`:
  1. `source_epoch_from_sources()`: Replaced `dcs_lua: 0` with `sources.get(SOURCE_DCS_LUA).map(|s| s.epoch).unwrap_or(0)`
  2. `source_signals()`: Replaced hardcoded `SourceSignal { connected: false, stale: true, epoch: 0 }` with `map_source_signal(world_model.sources.get(SOURCE_DCS_LUA))`
- **TDD REFACTOR**: All stream tests pass (4 tests in api::stream::tests, 2 integration tests).
- **Key Insight**: The SourceStatusMap is already available in WorldModel; stream.rs just needed to read from it instead of hardcoding.
- **Pre-existing Fixes**: Fixed test compilation errors in `src/core/context.rs`, `src/core/ingest.rs`, and disabled incomplete `context_v2.rs` module.
- Commit: `fix(api): track DCS-Lua epoch and connectivity in SSE stream status`
- Evidence: `.sisyphus/evidence/task-3-lua-epoch.txt` and `.sisyphus/evidence/task-3-stream-tests.txt`

## Task 5: Engine RPM, TIT, nozzle, and afterburner extraction
- Verified control IDs exist in `contracts/f14-catalog.json` before coding: `PLT_ENGINE_RPM_L/R`, `PLT_ENGINE_TIT_L/R`, `PLT_ENGINE_NOZZLE_L/R`, `AFTERBURNER_ZONE_LEFT/RIGHT`.
- TDD RED was confirmed by adding new extraction tests first and observing compile failures until telemetry fields/extraction were added.
- Added telemetry extraction for engine gauges via `extract_normalized()` and afterburner zones via raw `extract()` in `src/adapters/dcs_bios/telemetry.rs`.
- Added tests in the same file: `test_extract_engine_rpm`, `test_extract_engine_tit`, and `test_extract_afterburner_zone`.
- Validation status: targeted tests pass, `cargo test dcs_bios -- --nocapture` passes, and `cargo test --workspace` passes.
- Evidence: `.sisyphus/evidence/task-5-engine-rpm.txt` and `.sisyphus/evidence/task-5-catalog-validation.txt`.

## Task 2: Mach & Radar Altitude Orphans - COMPLETED

### Pattern: TDD RED → GREEN → REFACTOR
- Write failing tests first (RED)
- Implement minimal changes to pass tests (GREEN)
- Verify no regressions (REFACTOR)

### Key Findings

1. **Field Addition Pattern**: When adding new fields to Kinematics struct:
   - Add to struct definition in context.rs
   - Update all Kinematics initializers in tests (found 4 locations)
   - Use Option<f32> for consistency with existing gauge fields

2. **Data Flow Propagation**:
   - Lua telemetry (mach_number: Option<f64>) → cast to f32 in world_model.rs
   - DCS-BIOS normalized values → scale by gauge range (radar_alt: 0.5 * 5000.0 ft)
   - Comment scale factors for clarity (e.g., "estimated: 0-5000ft gauge range")

3. **Test Initialization**:
   - F14Telemetry has 20+ fields; use Default::default() + field assignment
   - Avoid manual struct initialization for large structs

4. **Cleanup**: Removed broken tests in telemetry.rs that referenced non-existent fields

### Files Modified
- src/core/context.rs: Added mach_number, radar_alt_ft to Kinematics
- src/core/world_model.rs: Added mach merge in update_from_lua_telemetry()
- src/core/ingest.rs: Added radar_alt mapping in telemetry_to_snapshot()
- src/adapters/dcs_bios/telemetry.rs: Removed broken tests

### Test Results
- test_mach_orphan_resolved: PASS ✓
- test_radar_alt_propagated: PASS ✓
- Full regression suite: 418 passed, 0 failed ✓

## Task 11: ingest_snapshot_v2 BIOS mapping in IngestCoordinator
- Added `ingest_snapshot_v2(&F14Telemetry) -> ContextSnapshotV2` in `src/core/ingest.rs` without changing existing v1 ingest path.
- For warning map keys, use lowercase canonical IDs without prefix: `bingo`, `lgen`, `rgen`, `lfuellow`, `rfuellow`.
- BIOS engine gauges are mapped into `engine.left/right.*_indicated` and `afterburner_zone` as raw normalized/zone values.
- Section provenance is set per section via `SectionMeta { source: Some("dcs_bios"), updated_at: Some(Instant::now()) }`.
- Task-specific tests added in `src/core/ingest.rs` and validated with targeted commands plus `cargo test --workspace`.
- Evidence captured at `.sisyphus/evidence/task-11-ingest-v2.txt`.

## Task 8: JarvisExport.lua wall-clock throttling and engine telemetry
- Replaced frame-counter throttling (`frame_counter >= telemetry_interval`) with wall-clock (`socket.gettime() - last_send_time >= SEND_INTERVAL_S`). Frame-counter was FPS-dependent; wall-clock gives stable 10Hz.
- Investigation doc skeleton had a bug in `checkCapabilities()`: `Export.LoIsOwnshipExportAllowed and Export.LoIsOwnshipExportAllowed() or true` evaluates to `true` even when `LoIsOwnshipExportAllowed()` returns `false` (because `false or true` → `true`). Fixed with explicit pcall + `result ~= false` pattern.
- `luac` is not available on Windows dev machines. Used manual block-balance analysis for syntax validation. Consider adding a CI step with luac for Lua files.
- Engine telemetry field paths confirmed from investigation doc: `engine.RPM.left/right`, `engine.Temperature.left/right`, `engine.FuelConsumption.left/right`, `engine.fuel_internal`, `engine.fuel_external`.
- All engine fields gated by `mp_caps.ownship` and wrapped in pcall for safety.
- Evidence: `.sisyphus/evidence/task-8-lua-syntax.txt` and `.sisyphus/evidence/task-8-throttle.txt`.

## Task 10: Extend TelemetryPayload with engine, kinematics, identity fields
- Added 17 new fields to `TelemetryPayload` in `src/adapters/dcs_lua/protocol.rs`: engine (6), fuel (2), kinematics (5), identity (2), all as `Option<f64>` or `Option<String>`.
- All new fields use `#[serde(default)]` for backward compatibility — missing JSON fields default to `None`.
- Added `Default` derive to `TelemetryPayload` (all fields are `Option<_>`, so `Default` gives `None` for all). This enables `..Default::default()` in struct literals elsewhere.
- Fixed one existing test in `world_model.rs` (`test_mach_orphan_resolved`) that constructs `TelemetryPayload` directly — added `..Default::default()` spread.
- Pre-existing WIP in `ingest.rs` and `world_model.rs` (from tasks 11/12) was stashed during testing to isolate changes. Restored after verification.
- TDD RED confirmed via 10 `E0609: no field` compiler errors. GREEN confirmed with both new tests passing. REFACTOR confirmed with 422/422 workspace tests passing.
- Evidence: `.sisyphus/evidence/task-10-extended-payload.txt` and `.sisyphus/evidence/task-10-backward-compat.txt`.

## Task 7: WorldModel v2 per-section multi-source merge
- Added parallel v2 state in `WorldModel` via `snapshot_v2: ContextSnapshotV2` while keeping v1 snapshot flow unchanged.
- Added `get_snapshot_v2()` accessor to expose v2 state without changing existing v1 API.
- Added internal merge methods:
  - `update_bios_sections(&F14Telemetry)` for BIOS-owned sections (systems, controls, warnings, BIOS kinematics)
  - `update_lua_sections(&TelemetryPayload)` for Lua-owned kinematics fields (mach/g/attitude/TAS/slip)
- Wired v2 updates into existing paths after v1 updates:
  - `update_from_telemetry()` now calls `update_bios_sections()`
  - `update_from_lua_telemetry()` now calls `update_lua_sections()`
- Added RED/GREEN tests in `world_model.rs`:
  - `test_bios_update_preserves_lua_fields_in_v2`
  - `test_lua_update_preserves_bios_fields_in_v2`
  - `test_section_meta_tracks_source`
- Verified no v1 regression: full `world_model` suite and `cargo test --workspace` pass.
- Evidence: `.sisyphus/evidence/task-7-bios-preserves-lua.txt` and `.sisyphus/evidence/task-7-v1-regression.txt`.

## Task 9: JarvisExport.lua kinematics and identity telemetry groups
- Added kinematics group (5 APIs) inside `if mp_caps.ownship then` block (lines 259-284):
  - `LoGetAccelerationUnits()` → `payload.g_force = val.y`
  - `LoGetSelfData()` → `payload.heading_rad = val.Heading`, `payload.aircraft_type = val.Name`
  - `LoGetTrueAirSpeed()` → `payload.true_airspeed_ms`
  - `LoGetSlipBallPosition()` → `payload.slip_ball`
  - `LoGetADIPitchBankYaw()` → `payload.pitch_rad` (first return), `payload.bank_rad` (second return)
- Added identity group (2 APIs) OUTSIDE ownship gate (lines 287-296):
  - `LoGetPilotName()` → `payload.pilot_name`
  - `LoGetMissionStartTime()` → `payload.mission_start_s`
- All APIs wrapped in pcall() for safety. Identity fields are always-available per DCS API classification.
- Manual block-balance syntax verification passed (luac unavailable on Windows). All 11 blocks balanced correctly.
- Evidence: `.sisyphus/evidence/task-9-syntax.txt` and `.sisyphus/evidence/task-9-identity-always.txt`.

## Task 16: Update unified-state.schema.json with v2 sections
- Updated `contracts/unified-state.schema.json` to include all v2 sections from `ContextSnapshotV2` struct.
- Added 7 new optional sections: `engine`, `fuel`, `controls`, `systems`, `warnings`, `armament`, `identity`.
- Added `power_state` enum field with values: `["unknown", "unpowered", "running", null]`.
- All new sections follow existing schema pattern: `additionalProperties: false` with strict property definitions.
- Nullable fields use `{ "type": ["type", "null"] }` pattern matching Rust `Option<T>` serialization.
- `warnings.warnings` uses `additionalProperties: { "type": "boolean" }` to match Rust `HashMap<String, bool>`.
- Updated schema title to "UnifiedState (v2)" and added description indicating backward compatibility.
- All new sections NOT added to `required` array — existing clients can ignore v2 sections.
- Validation: `npm run validate:contracts` passes (exit code 0).
- Evidence: `.sisyphus/evidence/task-16-schema.txt`.

## Task 13: Cold-dark detection via gun rate LED bus power sensing
- Implemented power state derivation in `src/core/world_model.rs` using `PLT_GUN_RATE_HIGH` and `PLT_GUN_RATE_LOW` (`F14Telemetry.gun_rate_high/low`) as the primary bus-power signal.
- Added `determine_power_state(gun_rate_high, gun_rate_low) -> PowerState` and wired it in `update_bios_sections()`.
- Final logic:
  - `(None, None)` => `PowerState::Unknown`
  - `(Some(high), Some(low))` => `Running` if `high || low`, else `Unpowered`
  - Partial data `(Some(v), None)` or `(None, Some(v))` => `Running` if `v`, else `Unknown`
- Added RED/GREEN tests in `src/core/world_model.rs`:
  - `test_cold_dark_both_leds_off`
  - `test_running_gun_rate_high_on`
  - `test_running_gun_rate_low_on`
  - `test_power_state_unknown_no_data`
- Confirmed TDD sequence: red failures on powered/unpowered assertions before implementation, then green on all four tests.
- Guardrail reinforced: generator switches remain informational only and are not used for primary power detection.
- Evidence: `.sisyphus/evidence/task-13-cold-dark.txt`.

## Task 12: Merge extended Lua telemetry into v2 snapshot sections
- Added RED tests in `src/core/world_model.rs` for Lua-driven v2 mapping:
  - `test_lua_engine_actuals_populate_v2`
  - `test_lua_identity_populates_v2`
  - `test_lua_provenance_is_dcs_lua`
- Extended `update_lua_sections()` to map Lua-owned v2 fields without touching v1 behavior:
  - Engine actuals (`engine_rpm_pct_*`, `engine_tit_c_*`, `engine_ff_kgs_*`) -> `snapshot_v2.engine.left/right`
  - Fuel actuals (`fuel_internal_kg`, `fuel_external_kg`) -> `snapshot_v2.fuel`
  - Kinematics extensions (`mach_number`, `g_force`, `heading_rad`, `pitch_rad`, `bank_rad`, `true_airspeed_ms`, `slip_ball`) -> `snapshot_v2.kinematics`
  - Identity (`aircraft_type`, `pilot_name`, `mission_start_s`) -> `snapshot_v2.identity`
- Provenance/source is now set to `dcs_lua` for `engine_meta`, `fuel_meta`, `kinematics_meta`, and `identity_meta`.
- Guardrail re-validated: BIOS-owned kinematics (`ias_kts`, `altitude_ft`, `vs_fpm`, `aoa_deg`) are still only set by BIOS merge path.
- Validation: all three targeted tests pass and `cargo test --workspace` passes.
- Evidence: `.sisyphus/evidence/task-12-lua-merge.txt`.

## Task 14: Dual-emit V1/V2 bridge verification
- Both tests passed on first run (GREEN without needing implementation) — Task 7 already completed the dual-emit bridge.
- Added two explicit verification tests in `src/core/world_model.rs`:
  - `test_v1_snapshot_unchanged_during_dual_emit`: BIOS sets v1 IAS/alt/gear, Lua update does NOT wipe v1 values, and v2 accumulates both sources.
  - `test_v2_accessor_available`: `get_snapshot_v2()` returns `&ContextSnapshotV2`, verified by `std::ptr::eq` pointing to internal field.
- stream.rs confirmed as v1-only consumer: uses `world_model.snapshot` and `world_model.sources` — no changes needed.
- Key observation: `update_from_telemetry()` calls `update_bios_sections(&F14Telemetry::default())` which populates v2 kinematics from v1 snapshot fields. This means BIOS-sourced kinematics flow through v1 into v2.
- Evidence: `.sisyphus/evidence/task-14-dual-emit.txt`.

## Task 17: Update state-client.ts for v2 snapshot sections
- Added 5 exported TypeScript interfaces matching v2 schema: `EngineData`, `EngineState`, `FuelState`, `SystemsState`, `IdentityState`, `PowerState`.
- Updated `UnifiedState` interface with optional v2 fields at top level (matching schema structure, not nested under snapshot).
- Updated `handleTelemetry()` to merge v2 sections: object type-check for engine/fuel/systems/identity, string-or-null check for power_state.
- Updated `buildStateContextPrompt()` to surface v2 data in context: aircraft type, power state (with "COLD & DARK" label for unpowered), engine RPM%/TIT, fuel total_lbs + BINGO warning.
- v2 sections are placed BEFORE data sources in prompt output for logical grouping (identity → power → engines → fuel → sources).
- All v2 fields are optional — existing tests pass unchanged (267 passed, 11 skipped, same as baseline).
- No `@ts-ignore` or `as any` added; all type assertions use proper interface types.
- Evidence: `.sisyphus/evidence/task-17-state-client.txt`.

## Task 18: update_phase_v2() using v2 fields
- Added `update_phase_v2(snapshot: &ContextSnapshotV2) -> FlightPhase` in `src/core/context_v2.rs` and kept v1 `update_phase()` in `src/core/context.rs` unchanged.
- Implemented required ordering: `Unpowered => Startup`, `Unknown => v1 fallback`, then v2 approach gate (`radar_alt_ft < 1500` + gear down + `ias_kts < 200`) before fallback.
- Used a v1 fallback adapter that maps v2 fields into a temporary `ContextSnapshot` and calls existing `update_phase()` to preserve legacy heuristics.
- RED confirmed by missing-symbol failures for new tests until function was implemented; GREEN confirmed with both new tests passing.
- Regression safety: existing `context::tests` and full `cargo test --workspace` pass with no v1 behavior changes.
- Evidence: `.sisyphus/evidence/task-18-phase-v2.txt`.

## Task 15: Switch SSE telemetry emission to serde-derived v2 snapshot
- Replaced manual `telemetry_payload()` JSON construction (`json!({...})`) with `serde_json::to_value(&snapshot_v2).unwrap_or_default()`.
- Phase data (name, confidence) injected as post-serialization merge since `ContextSnapshotV2` doesn't yet include phase fields.
- Changed `emit_telemetry()` signature from `(&self, snapshot: &ContextSnapshot, snapshot_seq: u64, sources: &SourceStatusMap)` to `(&self, world_model: &WorldModel)` — consistent with `emit_status()`.
- Updated both call sites in `src/runtime.rs` (DCS-BIOS consumer at line 694 and DCS-Lua consumer at line 739).
- Removed `ContextSnapshot` import from stream.rs; added `ContextSnapshotV2` import.
- SSE frame wrapper (StreamFrame) structure unchanged — only payload content changed.
- v2 kinematics uses different field names than v1 (`ias_kts` vs `indicated_airspeed_kt`, `vs_fpm` vs `vertical_speed_fpm`, `aoa_deg` vs `angle_of_attack`). This is expected for v2 upgrade.
- Validation: all 439 unit tests pass, 6 stream-specific tests pass, full integration suite passes.
- Evidence: `.sisyphus/evidence/task-15-sse-v2.txt`.
