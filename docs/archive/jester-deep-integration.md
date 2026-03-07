# Jester Deep Integration: Architecture & Roadmap

Archived design and rollout record for Jester (F-14 AI RIO) voice control
integration via VAICOM PRO. Current canonical ownership lives in
[../../crates/kiki-dcs/src/vaicom/README.md](../../crates/kiki-dcs/src/vaicom/README.md)
and
[../../crates/kiki-dcs/src/vaicom/jester/architecture.md](../../crates/kiki-dcs/src/vaicom/jester/architecture.md).

**Last updated**: 2026-02-26
**Status**: Catalog-driven Jester voice control is implemented end-to-end. Next: expand direct-command coverage (discover `command_defs.lua` IDs) and refresh this document to match current code.

This file is historical. Some completed sections preserve implementation detail
from before the current crate layout; use the current module-local docs when
jumping from this file into code.

---

## Executive Summary

### Current State

Jester voice control is functional end-to-end: voice input flows through Vosk recognition to the Core runtime, which dispatches commands to DCS via VAICOM UDP. The system supports 22 commands covering radar, weapons, navigation, datalink, countermeasures, crew, and system categories.

An architecture analysis revealed **sextuple data duplication** across multiple independent sources with no compile-time consistency enforcement, confirmed bugs from intent shadowing and phrase mismatches, and significant untapped capability from `command_defs.lua` direct commands. The current implementation consolidates intent definitions into `intent_definitions/jester.json` as the primary source of truth (22 intents with execution metadata).

### Target State

1. **Single source of truth**: `intent_definitions/jester.json` owns IDs, phrases, execution paths, and command metadata. All runtime code resolves from the `IntentCatalog`, not static arrays.
2. **Two-tier command execution**: Direct DCS device commands (Tier 1, no wheel menu) preferred over menu sequences (Tier 2, fallback only).
3. **Expanded coverage**: 40+ commands using direct device commands from `command_defs.lua`, especially radar target management (10024/10025) and range controls.
4. **Zero data duplication**: `JESTER_INTENTS` (source #2) eliminated in Phase 2. `INTENT_PATTERNS` (source #3) eliminated in Phase 5 — replaced by `IntentMatcher` built from `IntentCatalog` at runtime. Only `JesterCommand` enum (source #4) remains as the typed execution layer.

### Key Decisions

| Decision | Rationale |
|----------|-----------|
| `jester.json` becomes the single source | Already loaded by `IntentCatalog`; adding `sequence` and `command_type` fields closes the data gap |
| Eliminate `crates/kiki-core/src/jester/intents.rs` static array | Redundant with catalog; source of shadowing bugs |
| Keep `JesterCommand` enum in VAICOM adapter | Typed execution layer with `command_type()` mapping is valuable; just load from catalog |
| Prefer direct commands over menu sequences | Direct commands are instant, deterministic, and immune to menu state desync |
| `runtime/mod.rs` resolves from catalog | Replaces `find_intent_by_id()` lookup into static array |

---

## Architecture: Data Flow & Sources

### The Duplication Problem (Resolved)

Jester intent data originally lived in **four independent, manually-synchronized locations**. Phases 1-5 consolidated these down to two:

| # | File | Status | Data | Role |
|---|------|--------|------|------|
| 1 | `intent_definitions/jester.json` | **Active (single source of truth)** | IDs, phrases, keywords, descriptions, command_type, sequence, direct_command | Grammar generation, intent matching via IntentCatalog |
| 2 | `crates/kiki-core/src/jester/intents.rs` (`JESTER_INTENTS`) | **Eliminated (Phase 2)** | — | — |
| 3 | `crates/kiki-dcs/src/vaicom/jester/intents.rs` (`INTENT_PATTERNS`) | **Eliminated (Phase 5)** | — | Replaced by `IntentMatcher::from_catalog()` |
| 4 | `crates/kiki-dcs/src/vaicom/jester/commands.rs` (`JesterCommand`) | **Active (typed execution layer)** | Command types (Direct/Menu/SET), device IDs, values | Command execution dispatch |

Sources 1 and 4 are the two remaining data locations. Source 1 owns all phrase, keyword, and execution metadata. Source 4 provides compile-time type safety for command dispatch. Adding a new intent requires a `jester.json` entry + a `JesterCommand` variant + a `from_intent_id()` match arm.

### Data Flow

```
Voice Input
    |
    v
Vosk Recognition (grammar from jester.json via IntentCatalog)
    |
    v
IntentCatalog phrase lookup -> IntentEntry (with sequence + command_type + keywords)
    |
    v
runtime/mod.rs execute_tool()
    |-- resolves from IntentCatalog directly
    |-- dispatches via JesterCommand execution layer
    |
    v
DCS World (via VAICOM UDP)
```

For Jester-specific voice matching, `IntentMatcher::from_catalog()` builds owned patterns at startup:

```
IntentCatalog -> IntentMatcher::from_catalog(&catalog) -> Vec<OwnedIntentPattern>
    |
    v
IntentMatcher::match_intent(input) -> IntentMatch { command, confidence, matched_phrase }
    |
    v
JesterController::execute(command) -> DeviceAction(s) -> VaicomClient UDP
```

### Schema Changes Required

**`intent_definitions/jester.json`** gains two optional fields per intent:

```json
{
  "id": "JESTER.RADAR_TWS",
  "description": "Set radar to TWS (auto)",
  "phrases": ["track while scan", "track while scanning"],
  "command_type": "direct",
  "direct_command": { "device": 62, "command": 3589, "value": 1.0 }
}
```

```json
{
  "id": "JESTER.WEAPON_PHOENIX",
  "description": "Select AIM-54 Phoenix",
  "phrases": ["phoenix", "aim fife fore"],
  "command_type": "menu",
  "sequence": [2, 1]
}
```

**`contracts/intent-definition.schema.json`** gains:

```json
{
  "command_type": {
    "type": "string",
    "enum": ["direct", "menu", "set"],
    "description": "Execution method: direct device command, menu sequence, or SET command"
  },
  "sequence": {
    "type": "array",
    "items": { "type": "integer", "minimum": 1, "maximum": 8 },
    "description": "Jester wheel menu sequence (e.g., [2, 1] for Weapons > Phoenix)"
  },
  "direct_command": {
    "type": "object",
    "properties": {
      "device": { "type": "integer" },
      "command": { "type": "integer" },
      "value": { "type": "number" }
    },
    "required": ["device", "command", "value"],
    "description": "Direct DCS device command parameters"
  }
}
```

**`src/core/intents/catalog.rs`** `IntentEntry` gains:

```rust
pub struct IntentEntry {
    // ... existing fields ...
    pub sequence: Option<Vec<u8>>,
    pub command_type: Option<String>,       // "direct", "menu", "set"
    pub direct_command: Option<DirectCommand>,
}

pub struct DirectCommand {
    pub device: u32,
    pub command: u32,
    pub value: f64,
}
```

---

## Architecture: Command Execution

### Two-Tier Approach

**Tier 1: Direct Commands** (preferred)

Direct commands bypass the Jester wheel menu entirely. They are sent as a single `DeviceControl` UDP message and execute instantly with no timing dependencies or state desync risk.

Currently implemented direct commands (Device 62):
- `CMD_RADAR_TWS` (3589) - TWS Auto mode
- `CMD_RADAR_RWS` (3590) - RWS mode
- `CMD_RADAR_BREAK_LOCK` (3577) - Break radar lock
- `CMD_JESTER_QUIET` (3564) - Silence/unsilence (value -1/0)

**Tier 2: Menu Sequences** (fallback)

Menu sequences open the Jester wheel, navigate option numbers, then close. They require:
- Precise timing (120ms between steps)
- Menu state tracking (wheel must be closed before opening)
- Close command after completion

Currently 18 commands use menu sequences (all weapons, navigation, datalink, countermeasures, crew).

### Execution Pipeline

Both tiers flow through the same adapter code in `crates/kiki-dcs/src/vaicom/jester/sequences.rs`:

```
JesterCommand.command_type() -> CommandType enum
    |
    |-- Direct { device, command, value }
    |   -> build_direct_action() -> single DeviceAction
    |
    |-- MenuSequence(&[u8])
    |   -> build_menu_sequence() -> [open, opt1, opt2, ..., close]
    |
    |-- SetCommand { command, value }
    |   -> build_direct_action(PROXY_DEVICE_ID, ...) -> single DeviceAction
    |
    v
VaicomCommand::DeviceControl -> UDP to VAICOM on port 33491
```

### SET Commands

SET commands route through Device 1 (PROXY) rather than Device 62 (JESTER). They are used for system-level controls that don't correspond to wheel menu options.

Currently defined SET constants (`crates/kiki-dcs/src/vaicom/jester/commands.rs`):

| Constant | ID | Effect |
|----------|----|--------|
| `CMD_SET_LANTIRN_AUTO` | 10009 | Disable/Enable LANTIRN auto-designate |
| `CMD_SET_SILENCE` | 10010 | Silence/Unsilence Jester |
| `CMD_SET_DISABLE` | 10011 | Disable/Enable Jester completely |
| `CMD_SET_TRACK_UNIT` | 10012 | Track unit by name (value 0.01-1.00) |
| `CMD_SET_TRACK_ZONE` | 10013 | Track zone by name (value 0.01-1.00) |
| `CMD_SET_TUNE_ARC182` | 10015 | Tune ARC-182 to channel preset 1-30 |
| `CMD_SET_TUNE_TACAN` | 10016 | Tune TACAN (encoded channel+band) |

---

## Confirmed Bugs

### BUG-1: RADAR_TWS / RADAR_TWS_AUTO Shadowing

**Location**: `crates/kiki-core/src/jester/intents.rs`, lines 30-46

`JESTER_INTENTS[0]` is `RADAR_TWS_AUTO` with triggers `["tws auto", "track while scan", "tws"]`.
`JESTER_INTENTS[1]` is `RADAR_TWS` with triggers `["track while scan", "tws"]`.

Since `find_intent()` at line 188 uses `.find()` (returns first match), `RADAR_TWS` is **completely unreachable** -- every trigger it has is already consumed by `RADAR_TWS_AUTO`. This works by coincidence because both share sequence `[1, 1]`, but the ID returned is always `JESTER.RADAR_TWS_AUTO` even when `JESTER.RADAR_TWS` was intended.

Meanwhile, `jester.json` only defines `JESTER.RADAR_TWS` (no `_AUTO` variant), creating an ID mismatch between the catalog and the static array.

**Fix**: Remove `RADAR_TWS_AUTO` from the static array. Standardize on `JESTER.RADAR_TWS` as the canonical ID across all sources. If a separate TWS Auto intent is needed, give it distinct triggers.

### BUG-2: RADAR_RWS Phrase Mismatch

**Locations**:
- `intent_definitions/jester.json` line 13: `"range while search"`
- `crates/kiki-core/src/jester/intents.rs` line 50: `"range while scan"`
- `crates/kiki-dcs/src/vaicom/jester/intents.rs` line 26: `"range while search"`

Two of three sources say "search", one says "scan". Since Vosk recognition uses `jester.json` (which says "search") and the runtime fallback uses `crates/kiki-core/src/jester/intents.rs` (which says "scan"), a user saying "range while search" would match in Vosk but could fail to resolve in the static array if matched by trigger text rather than ID.

**Fix**: Standardize on "range while search" (the correct F-14 terminology). Update `crates/kiki-core/src/jester/intents.rs` line 50.

### BUG-3: Silent No-Op on Unknown Jester Intent

**Location**: `src/runtime/mod.rs`, lines 217-264

When a `JESTER.*` intent ID arrives, the runtime:
1. Checks `payload.sequence` for an explicit sequence override
2. Falls back to `find_intent_by_id()` in the static array
3. If both are `None`, prints a log message but the outer `response.executed` is already `true`

The response was already set to `executed: true` by `tool_bridge.execute()` before the Jester dispatch. If the intent ID is unknown and no `payload.sequence` exists, the agent receives `executed: true` but **nothing reaches DCS**. The only evidence is a `println!` (not even `log::warn!`).

**Fix**: Either set `response.executed = false` when no sequence resolves, or (better) resolve execution path before calling `tool_bridge.execute()` so the bridge can block unknown intents.

### BUG-4: Dead Code

**Location**: `crates/kiki-core/src/jester/intents.rs`, line 197

`build_intent_map()` constructs a `HashMap` from `JESTER_INTENTS` but is never called anywhere in the codebase. No callers found via grep.

**Fix**: Remove the function. It will be unnecessary once `JESTER_INTENTS` is eliminated.

---

## Available DCS Commands Reference

### Currently Used (4 direct + 18 menu)

| Command | ID | Type | Current Usage |
|---------|----|------|---------------|
| `CMD_RADAR_TWS` | 3589 | Direct (Dev 62) | `JesterCommand::RadarTws` |
| `CMD_RADAR_RWS` | 3590 | Direct (Dev 62) | `JesterCommand::RadarRws` |
| `CMD_RADAR_BREAK_LOCK` | 3577 | Direct (Dev 62) | `JesterCommand::RadarBreakLock` |
| `CMD_JESTER_QUIET` | 3564 | Direct (Dev 62) | `JesterCommand::Silence` / `Unsilence` |

### Available but Unused -- Device 62 (JESTERAI)

Source: `command_defs.lua` in the DCS F-14 module.

| Lua Name | Likely ID | Purpose | Priority |
|----------|-----------|---------|----------|
| `JESTER_VSL_High` | TBD | Visual scan lock (high) | Medium |
| `JESTER_VSL_Low` | TBD | Visual scan lock (low) | Medium |
| `JESTER_TogglePDorPStt` | TBD | Toggle PD/Pulse STT | High -- replaces 2 menu sequences |
| `JESTER_Range_Auto` | TBD | Radar range auto | High |
| `JESTER_Range_25` | TBD | Radar range 25nm | High |
| `JESTER_Range_50` | TBD | Radar range 50nm | High |
| `JESTER_Range_100` | TBD | Radar range 100nm | High |
| `JESTER_Range_200` | TBD | Radar range 200nm | High |
| `JESTER_Range_400` | TBD | Radar range 400nm | Medium |
| `JESTER_Lock_Ahead` | TBD | Lock target ahead | High |
| `JESTER_Lock_Ahead_Enemy` | TBD | Lock enemy target ahead | High |
| `JESTER_Lock_Ahead_Friendly` | TBD | Lock friendly target ahead | Medium |
| `JESTER_Ground_Stabilize` | TBD | Ground stabilize mode | Low |
| `JESTER_Aircraft_Stabilize` | TBD | Aircraft stabilize mode | Low |
| `JESTER_Radar_CLSN` | TBD | Collision course | Medium |
| `JESTER_Spot` | TBD | Spotlight mode | Medium -- replaces menu [1,5] |
| `JESTER_Check` | 3669 | Jester "Check" response | Low |
| `JESTER_LoudAndClear` | 3670 | Jester "Loud and Clear" | Low |
| `JESTER_Pause` | TBD | Pause Jester | Low |
| `JESTER_CloseMenu` | 3725 | Force close wheel | Already used |
| `JESTER_EnableLandingCallouts` | TBD | Enable landing callouts | Low |

### Available but Unused -- Device 1 PROXY SET Commands (10017-10034)

These are particularly valuable because they provide direct control over systems that would otherwise require multi-step menu navigation.

| ID | Lua Name | Purpose | Priority |
|----|----------|---------|----------|
| 10017 | `PROXY_Jester_DEST_knob` | Destination knob control | Low |
| 10018 | `PROXY_Jester_active_wpt_entry` | Active waypoint entry | Medium |
| 10019 | `PROXY_Jester_active_wpt_from_trigger_zone` | Waypoint from trigger zone | Low |
| 10020 | `PROXY_Jester_WCS` | Weapon control system | Medium |
| 10021 | `PROXY_Jester_RWR_BIT` | RWR built-in test | Low |
| 10022 | `PROXY_Jester_TID_range` | TID range setting | Medium |
| 10023 | `PROXY_Jester_eject_RIO` | Eject RIO | Low (safety) |
| **10024** | **`PROXY_Jester_radar_track_target_id`** | **Direct radar target management** | **Critical** |
| **10025** | **`PROXY_Jester_radar_drop_track`** | **Direct drop track** | **Critical** |
| 10026 | `PROXY_Jester_weapon_station` | Weapon station selection | Medium |
| 10027 | `PROXY_Jester_weapon_delivery` | Weapon delivery mode | Medium |
| 10028 | `PROXY_Jester_weapon_launch_mode` | Weapon launch mode | Medium |
| 10029 | `PROXY_Jester_weapon_option` | Weapon option | Medium |
| 10030 | `PROXY_Jester_radar_azimuth` | Radar azimuth control | High |
| 10031 | `PROXY_Jester_radar_elevation` | Radar elevation control | High |
| 10032-10034 | Various | Additional weapon/radar controls | Medium |

Commands 10024 and 10025 are especially significant: they allow direct radar target lock/drop without any menu interaction, enabling instant BVR workflow automation.

---

## Implementation Roadmap

### Phase 1: Bug Fixes & Cleanup (Critical)

**Goal**: Fix confirmed bugs and remove dead code. No schema changes.

**Deliverables**:

1. **Remove RADAR_TWS_AUTO duplicate** in `crates/kiki-core/src/jester/intents.rs`
   - Remove `JESTER_INTENTS[0]` (`RADAR_TWS_AUTO`)
   - Rename `JESTER_INTENTS[1]` (`RADAR_TWS`) to have triggers that cover both "tws" short form and "track while scan"
   - Update test `find_tws_auto_intent` to use `JESTER.RADAR_TWS`

2. **Fix RADAR_RWS phrase** in `crates/kiki-core/src/jester/intents.rs` line 50
   - Change `"range while scan"` to `"range while search"`

3. **Fix silent no-op** in `src/runtime/mod.rs` lines 259-264
   - When no Jester sequence resolves, set response to indicate failure
   - Replace `println!` with `log::warn!`

4. **Remove dead code** in `crates/kiki-core/src/jester/intents.rs`
   - Delete `build_intent_map()` (line 197-199) and its `use std::collections::HashMap` import

5. **Replace all `println!`** with `log::warn!` or `log::debug!` in Jester dispatch path (`src/runtime/mod.rs` lines 212-263)

**Acceptance Criteria**:
- `JESTER.RADAR_TWS` is the only TWS intent ID in all sources
- "range while search" is consistent across all three files
- Unknown Jester intent IDs produce a visible error (not silent success)
- `build_intent_map()` no longer exists
- `cargo test --workspace` passes
- `cargo clippy --workspace` clean

### Phase 2: Schema Unification

**Goal**: Make `jester.json` the single source of truth by adding execution metadata.

**Deliverables**:

1. **Extend JSON schema** (`contracts/intent-definition.schema.json`)
   - Add `command_type`, `sequence`, `direct_command` properties (Jester-only, via `allOf` conditional)

2. **Extend `IntentEntry`** in `src/core/intents/catalog.rs`
   - Add `sequence: Option<Vec<u8>>`
   - Add `command_type: Option<String>`
   - Add `direct_command: Option<DirectCommand>` struct

3. **Populate `jester.json`** with execution data for all 17 current intents
   - 4 intents get `command_type: "direct"` + `direct_command`
   - 13 intents get `command_type: "menu"` + `sequence`

4. **Add missing intents to `jester.json`**
   - `JESTER.RADAR_MODE_AUTO` (menu [2,5,1])
   - `JESTER.RADAR_BREAK_LOCK` (direct 3577)
   - `JESTER.CM_ECM` (menu [5,3])
   - `JESTER.SILENCE` (direct 3564, value -1)
   - `JESTER.UNSILENCE` (direct 3564, value 0)
   - Total: 22 intents matching VAICOM adapter

5. **Update `runtime/mod.rs`** Jester dispatch
   - Resolve from `IntentCatalog` instead of `find_intent_by_id()`
   - Use `IntentEntry.sequence` and `IntentEntry.direct_command`

6. **Eliminate `JESTER_INTENTS`** static array
   - Delete the body of `crates/kiki-core/src/jester/intents.rs` (keep module for any remaining helper functions or remove entirely)
   - Remove all references to `find_intent_by_id()`

**Acceptance Criteria**:
- `jester.json` contains all 22 intents with execution metadata
- `runtime/mod.rs` resolves Jester intents from `IntentCatalog`
- `crates/kiki-core/src/jester/intents.rs` no longer contains `JESTER_INTENTS`
- All Jester commands still execute correctly (manual DCS test or mock)
- `cargo test --workspace` passes
- Schema validates: `npx ajv validate -s contracts/intent-definition.schema.json -d intent_definitions/jester.json`

### Phase 3: Cross-Source Consistency Testing

**Goal**: Ensure the remaining two sources (VAICOM adapter's `INTENT_PATTERNS` + `JesterCommand`) stay synchronized with `jester.json`.

**Deliverables**:

1. **Compile-time or test-time consistency check**
   - Test that every intent ID in `jester.json` has a corresponding `JesterCommand` variant
   - Test that every `JesterCommand` variant has a corresponding `jester.json` entry
   - Test that phrases in `jester.json` match phrases in `INTENT_PATTERNS`

2. **CI gate** for phrase divergence
   - Script or test that compares `jester.json` phrases against `INTENT_PATTERNS` phrases
   - Fails CI on mismatch

**Acceptance Criteria**:
- Adding an intent to `jester.json` without updating `INTENT_PATTERNS` (or vice versa) causes a test failure
- CI catches phrase drift between sources

### Phase 4: Direct Command Expansion

**Goal**: Add new direct commands from `command_defs.lua`, converting menu sequences to direct commands where possible.

**Deliverables**:

1. **Research command IDs**
   - Extract actual numeric IDs for all `JESTER_*` commands from `command_defs.lua`
   - Verify via live DCS testing

2. **High-priority additions** (radar workflow):
   - `JESTER.RADAR_RANGE_AUTO` / `_25` / `_50` / `_100` / `_200` -- direct range control
   - `JESTER.RADAR_LOCK_AHEAD` / `_ENEMY` -- direct target lock
   - `JESTER.RADAR_DROP_TRACK` (PROXY 10025) -- direct drop track
   - `JESTER.RADAR_TRACK_TARGET` (PROXY 10024) -- direct target management
   - `JESTER.RADAR_AZIMUTH` (PROXY 10030) -- radar azimuth
   - `JESTER.RADAR_ELEVATION` (PROXY 10031) -- radar elevation

3. **Convert existing menu commands to direct** where `command_defs.lua` provides alternatives:
   - `RadarSpotlight` (currently menu [1,5]) -> direct if `JESTER_Spot` provides command ID
   - `RadarPulseStt` / `RadarPdStt` -> direct via `JESTER_TogglePDorPStt` if applicable

4. **Update all four data sources** (or three, if Phase 2 eliminated one)

**Acceptance Criteria**:
- Radar range commands work via direct device control
- Target lock/drop commands work via PROXY SET
- At least 2 former menu-sequence commands converted to direct
- All new commands have tests

### Phase 5: Adapter Simplification ✓ COMPLETE

**Goal**: Reduce VAICOM adapter complexity now that catalog is authoritative.

**Completed**: 2026-02-26 (Branch: `feature/jester`)

**Deliverables**:

1. ✅ **Generated intent patterns from catalog** — `IntentMatcher::from_catalog(&IntentCatalog)` builds `Vec<OwnedIntentPattern>` with owned `String` data
2. ✅ **Simplified `JesterController`** — Constructor takes `&IntentCatalog`, builds matcher internally. `execute_from_voice()` uses `self.matcher.match_intent()`
3. ✅ **Removed duplicate phrase data** — `INTENT_PATTERNS` static array eliminated. Phrases and keywords live only in `jester.json`
4. ✅ **Added `keywords` field to jester.json** — Hand-curated keywords prevent false-positive matching (consensus revision R1)
5. ✅ **Added `JesterCommand::from_intent_id()`** — Maps 22 catalog intent IDs to enum variants
6. ✅ **Removed dead code** — `execute_from_intent()`, `list_intents()` free functions deleted

**Implementation details**: See `.omc/plans/jester-adapter-simplification-plan.md` for the full consensus-reviewed plan.

**Acceptance Criteria** (all met):
- ✅ Adding a new Jester intent requires editing only `jester.json` and a new `JesterCommand` variant
- ✅ No phrase data duplicated between `jester.json` and Rust source
- ✅ `cargo test --workspace` passes (811 tests)
- ✅ `cargo clippy --workspace -- -D warnings` clean

---

## Testing Strategy

### Unit Tests (per module)

| Module | Test Focus | Location |
|--------|-----------|----------|
| `src/core/intents/catalog.rs` | jester.json loading, new field parsing | Existing + extend |
| `crates/kiki-core/src/jester/intents.rs` | Intent matching, trigger coverage | Existing (remove after Phase 2) |
| `crates/kiki-dcs/src/vaicom/jester/commands.rs` | Command type mapping, device/command IDs | 9 existing tests |
| `crates/kiki-dcs/src/vaicom/jester/intents.rs` | Phrase matching, confidence scoring | 19 existing tests |
| `crates/kiki-dcs/src/vaicom/jester/sequences.rs` | Action building, menu sequence format | 7 existing tests |
| `crates/kiki-dcs/src/vaicom/jester/state.rs` | Chunk10 parsing, redundancy detection | Existing tests |

### Cross-Source Consistency Tests (Phase 3)

```rust
#[test]
fn all_jester_json_intents_have_adapter_command() {
    let catalog = IntentCatalog::load().unwrap();
    let jester_intents = catalog.intents_for_class(RecipientClass::Jester);
    for entry in jester_intents {
        assert!(
            find_jester_command_for_id(&entry.id).is_some(),
            "jester.json intent {} has no JesterCommand mapping", entry.id
        );
    }
}

#[test]
fn all_adapter_commands_exist_in_jester_json() {
    let catalog = IntentCatalog::load().unwrap();
    for pattern in INTENT_PATTERNS {
        let id = pattern.command.intent_id();
        assert!(
            catalog.find_intent(&id).is_some(),
            "JesterCommand {:?} has no jester.json entry", pattern.command
        );
    }
}
```

### Runtime Dispatch Tests

- Test that known JESTER intent IDs produce `DcsCommand::JesterCommand` in the command channel
- Test that unknown JESTER intent IDs produce an error response (not silent success)
- Test that `payload.sequence` override still works

### Manual DCS Testing Checklist

- [ ] Start DCS with F-14B, verify VAICOM connection
- [ ] Test each radar mode command (TWS, RWS, Pulse STT, PD STT, Spotlight)
- [ ] Test break lock
- [ ] Test each weapon selection (Phoenix, Sparrow, Sidewinder, Gun)
- [ ] Test navigation (TACAN, next/prev waypoint)
- [ ] Test countermeasures (chaff, flare, ECM)
- [ ] Test silence/unsilence
- [ ] Verify voice feedback plays for each command
- [ ] Test new direct commands (Phase 4) with timing comparison vs menu

---

## Risk Assessment

| Risk | Severity | Mitigation |
|------|----------|------------|
| **command_defs.lua IDs change between F-14 versions** | Medium | Pin to known Heatblur version; document tested version; test on both F-14A/B |
| **IntentCatalog load failure at startup** | High | Catalog loading is already fail-fast; add specific error message for missing jester.json fields |
| **VAICOM protocol changes break SET commands** | Low | SET command protocol is stable since VAICOM 3.0; monitor VAICOM updates |
| **Menu timing issues during DCS load** | Medium | Already using 120ms delays; configurable timing; close-then-open pattern prevents desync |
| **Removing JESTER_INTENTS breaks downstream code** | Medium | Grep all references before removal; provide migration path through IntentCatalog |
| **Phase 4 command IDs are wrong** | Medium | Verify every ID via live DCS testing before merging; use `Unverified` command type as safety valve |

---

## Current File Structure

### VAICOM Jester Adapter

```
crates/kiki-dcs/src/vaicom/jester/
├── mod.rs          # JesterController (owns IntentMatcher), execute_command(), backward-compat API
├── commands.rs     # JesterCommand enum (22 variants), CommandType, from_intent_id(), device/command constants
├── intents.rs      # IntentMatcher (catalog-driven), OwnedIntentPattern, IntentMatch, match_intent()
├── sequences.rs    # build_command_actions(), build_menu_sequence(), build_direct_action()
└── state.rs        # JesterState, RadarMode, WeaponType, Chunk10 integration
```

### Core Jester Module (ELIMINATED in Phase 2)

The static `JESTER_INTENTS` array formerly in `crates/kiki-core/src/jester/intents.rs` has been removed. All intent data now flows from `jester.json` through `IntentCatalog`.

### Intent Definitions

```
intent_definitions/
└── jester.json     # 22 intents with full execution metadata (phrases, keywords, command_type, sequence/direct_command)
```

### Runtime Dispatch

```
src/runtime/mod.rs  # execute_tool() handles JESTER.* prefix at line 217
```

### Catalog

```
src/core/intents/catalog.rs  # IntentCatalog loads all intent_definitions/*.json
```

---

## Appendix A: Historical Sprint Reports (Condensed)

### Sprint 1 (2026-02-01): Foundation

Established modular `crates/kiki-dcs/src/vaicom/jester/` structure with 5 files. Implemented 10 core intents. Discovered direct command IDs (3589, 3590, 3577, 3564) from VAICOM `Atoms.cs`, replacing incorrect menu sequence assumptions. 39 tests passing.

### Sprint 2 (2026-02-01): Full Coverage

Expanded to 22 intents across all Jester wheel categories. Implemented `JesterController` with `tokio::sync::Mutex` for serialized execution. Added 5 SET command constants (10009-10013). Added RIO state stubs (`RadarMode`, `WeaponType`). 58 tests passing.

### Sprint 3 (2026-02-01): State Awareness

Corrected Chunk 10 (not Chunk 11) as the source of F-14 RIO state. Implemented `TomcatState` parsing with `RadarMode::from_tomcat_state()`. Added redundancy detection with warn-only policy. Integrated with `VaicomState` via `jester_state()`, `is_f14()`, `has_jester()`. 247+ tests passing.

### Sprint 4 (2026-02-01): Voice Pipeline

Connected xAI voice pipeline through Agent Service to Core runtime. Created `JesterHandler` class in agent-service. Added `JESTER.*` routing in `tool_bridge.rs`. End-to-end flow: voice -> xAI -> agent-service -> Core -> VAICOM -> DCS. 80+ core tests, 11 agent tests passing.

### ATC Comms & Radio Tuning (2026-02-15)

Added radio tuning SET commands (10015 ARC-182, 10016 TACAN). Added `vaicom jester tune-radio` and `tune-tacan` CLI commands. Added 24 ATC comm intents (13 airfield + 11 carrier). Key discovery: ARC-182 radio tuning accepts channel presets only (1-30), not frequencies. 302 tests passing.

---

## Appendix B: DCS Command Reference (Full Table)

### Device 62 (JESTERAI) -- Menu Control

| Constant | ID | Value | Purpose |
|----------|----|-------|---------|
| `CMD_MENU_TOGGLE` | 3550 | 1 (toggle) / -1 (open) | Open/close Jester wheel |
| `CMD_MENU_OPTION_1` | 3551 | -1 | Select option 1 |
| `CMD_MENU_OPTION_2` | 3552 | -1 | Select option 2 |
| `CMD_MENU_OPTION_3` | 3553 | -1 | Select option 3 |
| `CMD_MENU_OPTION_4` | 3554 | -1 | Select option 4 |
| `CMD_MENU_OPTION_5` | 3555 | -1 | Select option 5 |
| `CMD_MENU_OPTION_6` | 3556 | -1 | Select option 6 |
| `CMD_MENU_OPTION_7` | 3557 | -1 | Select option 7 |
| `CMD_MENU_OPTION_8` | 3558 | -1 | Select option 8 |
| `CMD_MENU_CLOSE` | 3725 | 1 | Force close wheel |

### Device 62 (JESTERAI) -- Direct Commands

| Constant | ID | Value | Purpose |
|----------|----|-------|---------|
| `CMD_JESTER_QUIET` | 3564 | -1 (quiet) / 0 (talk) | Silence/unsilence Jester |
| `CMD_RADAR_BREAK_LOCK` | 3577 | 1 | Break radar lock |
| `CMD_RADAR_TWS` | 3589 | 1 | Set TWS Auto mode |
| `CMD_RADAR_RWS` | 3590 | 1 | Set RWS mode |
| `JESTER_CHECK` | 3669 | -- | Jester "Check" response |
| `JESTER_LOUD_CLEAR` | 3670 | -- | Jester "Loud and Clear" |

### Device 1 (PROXY) -- SET Commands

| Constant | ID | Value Range | Purpose |
|----------|----|-------------|---------|
| `CMD_SET_LANTIRN_AUTO` | 10009 | 1/0 | Disable/Enable LANTIRN auto-designate |
| `CMD_SET_SILENCE` | 10010 | 1/0 | Silence/Unsilence Jester |
| `CMD_SET_DISABLE` | 10011 | 1/0 | Disable/Enable Jester completely |
| `CMD_SET_TRACK_UNIT` | 10012 | 0.01-1.00 | Track unit LantirnTarget01-100 |
| `CMD_SET_TRACK_ZONE` | 10013 | 0.01-1.00 | Track zone LantirnZone01-100 |
| `CMD_SET_TUNE_ARC182` | 10015 | 0.01-0.30 | Tune ARC-182 to channel 01-30 |
| `CMD_SET_TUNE_TACAN` | 10016 | s0.XXXY | Tune TACAN (sign, channel, band) |
| `PROXY_Jester_DEST_knob` | 10017 | TBD | Destination knob |
| `PROXY_Jester_active_wpt_entry` | 10018 | TBD | Active waypoint entry |
| `PROXY_Jester_active_wpt_from_trigger_zone` | 10019 | TBD | Waypoint from trigger zone |
| `PROXY_Jester_WCS` | 10020 | TBD | Weapon control system |
| `PROXY_Jester_RWR_BIT` | 10021 | TBD | RWR built-in test |
| `PROXY_Jester_TID_range` | 10022 | TBD | TID range setting |
| `PROXY_Jester_eject_RIO` | 10023 | TBD | Eject RIO |
| `PROXY_Jester_radar_track_target_id` | 10024 | TBD | Direct radar target lock |
| `PROXY_Jester_radar_drop_track` | 10025 | TBD | Direct drop track |
| `PROXY_Jester_weapon_station` | 10026 | TBD | Weapon station selection |
| `PROXY_Jester_weapon_delivery` | 10027 | TBD | Weapon delivery mode |
| `PROXY_Jester_weapon_launch_mode` | 10028 | TBD | Weapon launch mode |
| `PROXY_Jester_weapon_option` | 10029 | TBD | Weapon option |
| `PROXY_Jester_radar_azimuth` | 10030 | TBD | Radar azimuth control |
| `PROXY_Jester_radar_elevation` | 10031 | TBD | Radar elevation control |

### Jester Wheel Menu Tree (Legacy Reference)

```
Root Menu (Options 1-8)
├── [1] Radar
│   ├── [1] TWS Auto
│   ├── [2] RWS
│   ├── [3] Pulse STT
│   ├── [4] PD STT
│   └── [5] Spotlight
├── [2] Weapons
│   ├── [1] Phoenix
│   ├── [2] Sparrow
│   ├── [3] Sidewinder
│   └── [4] Gun
├── [3] Navigation
│   ├── [1] TACAN
│   ├── [2] Waypoints
│   │   ├── [1] Next
│   │   └── [2] Previous
│   └── [3] INS
├── [4] Datalink
│   ├── [1] Link-4A On
│   ├── [2] Link-4A Off
│   └── [3] DL Target
├── [5] Countermeasures
│   ├── [1] Chaff
│   ├── [2] Flare
│   └── [3] ECM
├── [6] Crew
│   ├── [1] Eject Warning
│   └── [2] Seat Adjust
├── [7] Radio/ICS
└── [8] Context Menu (varies)
```

---

## Appendix C: References

1. **DCS F-14 Module**: `command_defs.lua` (local DCS installation)
2. **VAICOM Source**: `third_party/VAICOM-Community/` (local submodule)
   - `VAICOM/RIO/Atoms.cs` -- Direct command IDs
   - `VAICOM/Server/ServerStateUpdate.cs` -- Chunk 10 RIO state
3. **Jester SET Commands**: <https://forum.dcs.world/topic/311033-jester-set-commands-full-list/>
4. **VAICOM Integration Report**: [vaicom-integration-report.md](vaicom-integration-report.md)
5. **VAICOM <-> DCS UDP**: [../ipc/vaicom-dcs-udp.md](../ipc/vaicom-dcs-udp.md)
6. **Intent Definition Schema**: [contracts/intent-definition.schema.json](../../contracts/intent-definition.schema.json)

---

## Revision History

| Date | Version | Changes |
|------|---------|---------|
| 2026-01 | 1.0 | Initial plan created |
| 2026-02-01 | 1.1-1.4 | Sprint 1-4 completion reports |
| 2026-02-15 | 1.5 | ATC Comms & Radio Tuning |
| 2026-02-25 | 2.0 | Complete rewrite as architecture document. Quadruple duplication analysis, confirmed bugs, command_defs.lua audit, single-source-of-truth strategy, phased implementation roadmap |
| 2026-02-26 | 3.0 | Phase 5 complete. INTENT_PATTERNS eliminated, IntentMatcher built from IntentCatalog. Updated data flow, file structure, duplication status |
