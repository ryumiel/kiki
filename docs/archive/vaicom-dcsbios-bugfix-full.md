# VAICOM & DCS-BIOS Bug Fix Plan

## TL;DR

> **Quick Summary**: Fix three bug groups: (1) VAICOM state chunks never arrive because `RequestUpdate` is missing the `debug` field, (2) mission start is never detected because the code looks for a nonexistent beacon string instead of comparing state fields, and (3) DCS-BIOS telemetry is wildly inaccurate due to linear mapping of a non-linear airspeed gauge, `floor()` instead of `round()` for altitude drums, missing AoA conversion, and phase detection that ignores altitude/speed.
> 
> **Deliverables**:
> - VAICOM state chunks flowing on UDP 33492
> - Mission start/end lifecycle events firing correctly
> - Accurate airspeed (piecewise-linear calibration), altitude (round+modulo), AoA units, and phase detection
> - TDD tests for every fix
> 
> **Estimated Effort**: Medium
> **Parallel Execution**: YES — 2 waves
> **Critical Path**: Task 1 → Task 2 (sequential); Tasks 3–6 are independent and parallel

---

## Context

### Original Request
Fix three issue groups documented in `.context/vaicom-dcsbios-bug-report.md`:
1. **Issue 1 (BLOCKER)**: VAICOM state chunks never arrive on UDP 33492
2. **Issue 2**: Mission start never detected (blocked by Issue 1)
3. **Issue 3**: DCS-BIOS telemetry wildly inaccurate (airspeed, altitude, AoA, phase detection)

### Interview Summary
**Key Discussions**:
- **VAICOM coexistence**: User confirmed "Jarvis replaces VAICOM" — Jarvis owns port 33492 exclusively, no proxy/multicast needed
- **AoA display format**: User chose "Units only" — keep 0-30 units scale, rename struct field from `angle_of_attack` to `aoa_units`
- **Issue 3e (per-value staleness)**: User chose "Exclude for now" — out of scope
- **Test strategy**: User chose "TDD (Recommended)" — RED-GREEN-REFACTOR for each fix

**Research Findings**:
- DCS-BIOS F-14 gauge defs: All gauges are `defineFloat` with {0,1} range — no direct IAS/altitude exports
- Drum counter best practice: DCS-BIOS `Module.lua` uses `Module.round(val * 10) % 10`, not `floor()`
- AoA formula from ED Forums: `DegreesAoA = (UnitsAoA - 6) / 0.6` — but user wants units, not degrees
- `PLT_AIRSPEED_NEEDLE` described as "Inner Disc" in catalog — may be Mach disc, not IAS needle. Plan includes verification step.
- No `angle_of_attack` references in `contracts/` or `agent-service/` — rename is safe for wire format with `#[serde(rename)]`

### Metis Review
**Identified Gaps** (addressed):
- **PLT_AIRSPEED_NEEDLE identity**: May be Mach disc, not IAS needle → Task 3 includes verification step before implementing calibration
- **Altitude round() carry propagation**: `round(9.97*10)=100` → resolved: `round(n*10.0) % 10.0` naturally clips to 0-9, no carry needed (matches Module.lua pattern)
- **AoA rename wire format**: `#[serde(rename = "angle_of_attack")]` preserves JSON key while renaming Rust field
- **Mission detection first boot**: First state arrival with no previous = always emit `MissionStart`
- **Phase detection with None values**: Fallback to current behavior (gear/flaps alone) when altitude/speed are `None`

---

## Work Objectives

### Core Objective
Fix the three bug groups so that VAICOM state flows correctly, missions are detected, and DCS-BIOS telemetry values match cockpit instruments.

### Concrete Deliverables
- `src/adapters/vaicom/protocol.rs`: `RequestUpdate` includes `debug: false`
- `src/adapters/vaicom/state.rs`: `parse_beacon()` fixed, mission detection via state comparison
- `src/runtime.rs`: `DetectNewMission` logic in `state_rx.recv()` handler
- `src/adapters/dcs_bios/telemetry.rs`: Piecewise-linear airspeed, `round()+%10` altitude, AoA units field
- `src/core/ingest.rs`: Field renamed from `angle_of_attack` to `aoa_units`
- `src/core/context.rs`: `update_phase()` adds altitude/speed thresholds for Approach
- All downstream `angle_of_attack` references updated with serde compatibility

### Definition of Done
- [ ] `cargo test --workspace` passes with all new tests
- [ ] VAICOM `RequestUpdate` payload includes `"debug": false`
- [ ] `parse_beacon()` no longer looks for `"beacon.lock"`
- [ ] Mission start detected via state field comparison in `runtime.rs`
- [ ] Airspeed uses piecewise-linear calibration table
- [ ] Altitude uses `round()` + `% 10.0` instead of `floor()`
- [ ] AoA field renamed with serde compat, value is `normalized * 30.0` (units)
- [ ] Phase detection requires altitude < 10,000 ft AND speed < 250 kt for Approach (when values available)

### Must Have
- TDD: failing test before each implementation
- `#[serde(rename = "angle_of_attack")]` on renamed field for wire compat
- Airspeed verification step: confirm `PLT_AIRSPEED_NEEDLE` is the correct export before building calibration table
- First-boot mission detection: first state arrival = emit `MissionStart`

### Must NOT Have (Guardrails)
- Do NOT modify any files in `third_party/`
- Do NOT set `debug: true` in production code (only `false`)
- Do NOT implement per-value staleness detection (Issue 3e — excluded)
- Do NOT expand scope to other aircraft modules (F-14 only)
- Do NOT change VAICOM port numbers (33491, 33492, 33334)
- Do NOT add conversion to AoA degrees — keep units only
- Do NOT touch DCS Lua scripts or VAICOM patches
- Do NOT create abstractions or utilities beyond what's needed for the fix

---

## Verification Strategy (MANDATORY)

> **UNIVERSAL RULE: ZERO HUMAN INTERVENTION**
>
> ALL tasks in this plan MUST be verifiable WITHOUT any human action.
> ALL verification is executed by the agent using tools (Bash for cargo test, etc.).

### Test Decision
- **Infrastructure exists**: YES — existing tests in `telemetry.rs`, `context.rs`, `state.rs`, `ingest.rs`
- **Automated tests**: TDD (RED-GREEN-REFACTOR)
- **Framework**: `cargo test` (built-in Rust test framework)
- **Test command**: `cargo test --workspace`

### TDD Workflow Per Task

Each TODO follows RED-GREEN-REFACTOR:

1. **RED**: Write failing test first
   - Test command: `cargo test -p naval-aviation-core --lib [test_name]`
   - Expected: FAIL (test exists, implementation doesn't)
2. **GREEN**: Implement minimum code to pass
   - Command: `cargo test -p naval-aviation-core --lib [test_name]`
   - Expected: PASS
3. **REFACTOR**: Clean up while keeping green
   - Command: `cargo test --workspace`
   - Expected: PASS (all tests, including existing)

### Agent-Executed QA Scenarios (MANDATORY — ALL tasks)

> Every task includes QA scenarios using `cargo test` as the primary verification tool.
> No browser/UI verification needed — this is all backend Rust code.

**Verification Tool by Deliverable Type:**

| Type | Tool | How Agent Verifies |
|------|------|-------------------|
| **Rust library code** | Bash (`cargo test`) | Run specific test, assert PASS/FAIL |
| **Compilation** | Bash (`cargo build`) | Assert zero errors |
| **Full workspace** | Bash (`cargo test --workspace`) | All tests pass |

---

## Execution Strategy

### Parallel Execution Waves

```
Wave 1 (Start Immediately — all independent):
├── Task 1: Add debug field to RequestUpdate [VAICOM protocol]
├── Task 3: Fix airspeed calibration [DCS-BIOS telemetry]
├── Task 4: Fix altitude drum extraction [DCS-BIOS telemetry]
├── Task 5: Rename AoA field + fix value [ingest + context]
└── Task 6: Fix phase detection thresholds [context]

Wave 2 (After Task 1):
└── Task 2: Implement DetectNewMission + fix parse_beacon [VAICOM state + runtime]
    (depends on Task 1 for RequestUpdate fix to be in place)

Critical Path: Task 1 → Task 2
Parallel Speedup: ~50% faster than sequential
```

### Dependency Matrix

| Task | Depends On | Blocks | Can Parallelize With |
|------|------------|--------|---------------------|
| 1 | None | 2 | 3, 4, 5, 6 |
| 2 | 1 | None | 3, 4, 5, 6 |
| 3 | None | None | 1, 4, 5, 6 |
| 4 | None | None | 1, 3, 5, 6 |
| 5 | None | None | 1, 3, 4, 6 |
| 6 | None | None | 1, 3, 4, 5 |

### Agent Dispatch Summary

| Wave | Tasks | Recommended Dispatch |
|------|-------|---------------------|
| 1 | 1, 3, 4, 5, 6 | Dispatch all in parallel. Tasks 3+4 touch same file (`telemetry.rs`) but different functions — merge into single agent or dispatch sequentially within wave. Tasks 5+6 touch different files, safe to parallelize. |
| 2 | 2 | After Task 1 completes |

**IMPORTANT — File Conflict Note**: Tasks 3 and 4 both modify `src/adapters/dcs_bios/telemetry.rs`. To avoid merge conflicts, dispatch them to the **same agent** or run them **sequentially**. All other tasks touch different files and are safe to parallelize.

---

## TODOs

- [x] 1. Add `debug` field to VAICOM `RequestUpdate`

  **What to do**:
  - **RED**: Write a test in `src/adapters/vaicom/protocol.rs` (or a new test module) that serializes `VaicomCommand::RequestUpdate` and asserts the JSON output contains `"debug": false`
  - **GREEN**: Add `debug: bool` field to `RequestUpdate` variant in `VaicomCommand` enum. Default to `false`. Update the construction site in `client.rs` to pass `debug: false`.
  - **REFACTOR**: Ensure `cargo test --workspace` passes

  **Implementation detail**:
  ```
  // protocol.rs line 38-39 — BEFORE:
  #[serde(rename = "mission.player.requestupdate")]
  RequestUpdate { client: String },

  // AFTER:
  #[serde(rename = "mission.player.requestupdate")]
  RequestUpdate { client: String, debug: bool },
  ```

  Then in `client.rs` where `RequestUpdate` is constructed (around line 64-68), add `debug: false`.

  **Must NOT do**:
  - Do NOT set `debug: true`
  - Do NOT add other VAICOM fields (command, etc.) — minimal fix only

  **Recommended Agent Profile**:
  - **Category**: `quick`
    - Reason: Single-field addition to a struct + one construction site update. Very small scope.
  - **Skills**: [`git-master`]
    - `git-master`: For clean atomic commit

  **Parallelization**:
  - **Can Run In Parallel**: YES
  - **Parallel Group**: Wave 1 (with Tasks 3, 4, 5, 6)
  - **Blocks**: Task 2
  - **Blocked By**: None

  **References**:

  **Pattern References**:
  - `src/adapters/vaicom/protocol.rs:38-39` — Current `RequestUpdate` variant definition (only has `client: String`)
  - `src/adapters/vaicom/protocol.rs:26-36` — `SendIntent` variant shows pattern for multi-field enum variants with serde attributes
  - `src/adapters/vaicom/client.rs:64-68` — Where `RequestUpdate` is constructed (needs `debug: false` added)

  **Documentation References**:
  - `.context/vaicom-dcsbios-bug-report.md:69-71` — Explains why `debug` field is needed: DCS UI `ApplySettings()` calls `debugmode(message.debug)`, `nil` causes Lua error

  **WHY Each Reference Matters**:
  - `protocol.rs:38-39`: This is the exact line to modify — add `debug: bool` field
  - `client.rs:64-68`: This is where the variant is instantiated — must add `debug: false` to the construction
  - Bug report line 69-71: Explains the root cause so the executor understands WHY this field matters

  **Acceptance Criteria**:

  - [ ] Test file: test in `src/adapters/vaicom/protocol.rs` (in existing `#[cfg(test)] mod tests` if present, or create one)
  - [ ] Test: serialize `VaicomCommand::RequestUpdate { client: "JARVIS".into(), debug: false }` → assert JSON contains `"debug":false`
  - [ ] `cargo test -p naval-aviation-core --lib` → PASS

  **Agent-Executed QA Scenarios:**

  ```
  Scenario: RequestUpdate serializes with debug field
    Tool: Bash (cargo test)
    Preconditions: Code changes applied
    Steps:
      1. Run: cargo test -p naval-aviation-core --lib request_update -- --nocapture
      2. Assert: test passes (exit code 0)
      3. Run: cargo build -p naval-aviation-core
      4. Assert: zero compilation errors
    Expected Result: RequestUpdate JSON includes "debug": false
    Evidence: Test output captured

  Scenario: Workspace tests still pass
    Tool: Bash (cargo test)
    Preconditions: Changes applied
    Steps:
      1. Run: cargo test --workspace
      2. Assert: exit code 0, no test failures
    Expected Result: All existing tests pass
    Evidence: Test output captured
  ```

  **Commit**: YES
  - Message: `fix(vaicom): add debug field to RequestUpdate payload`
  - Files: `src/adapters/vaicom/protocol.rs`, `src/adapters/vaicom/client.rs`
  - Pre-commit: `cargo test --workspace`

---

- [x] 2. Implement `DetectNewMission` + fix `parse_beacon`

  **What to do**:

  **Part A — Fix `parse_beacon()`**:
  - **RED**: Write test: `parse_beacon("missiondata.update.beacon.lock")` should return `None` (not `MissionStart`)
  - **GREEN**: Remove the `"beacon.lock"` branch from `parse_beacon()`. Keep `"beacon.unlock"` → `MissionEnd`.
  - **REFACTOR**: Clean up, ensure existing beacon tests pass

  **Part B — Implement DetectNewMission in runtime**:
  - **RED**: Write test for a `detect_new_mission()` function that compares two `VaicomState` values and returns `bool`. Test: different `chunk2.id` → `true`; same fields → `false`; first state (no previous) → `true`.
  - **GREEN**: Implement `detect_new_mission(prev: Option<&VaicomState>, current: &VaicomState) -> bool` that compares four fields: `chunk2.id`, `chunk2.playerunitid`, `chunk3.missiontitle`, `chunk1.easycomms`. If any differ (or `prev` is `None`), return `true`.
  - Wire into `runtime.rs` at line 527 (`Some(state) = state_rx.recv()` branch): before updating world model, call `detect_new_mission()` with stored previous state. If `true`, send `MissionLifecycleEvent::MissionStart` via `lifecycle_tx`. Store current state identity for next comparison.
  - **REFACTOR**: Ensure `cargo test --workspace` passes

  **Implementation detail for detect_new_mission**:
  The function should live in `src/adapters/vaicom/state.rs` (near `parse_beacon`) as a free function or method. It compares:
  ```
  prev.chunk2.id != current.chunk2.id
  || prev.chunk2.playerunitid != current.chunk2.playerunitid
  || prev.chunk3.missiontitle != current.chunk3.missiontitle
  || prev.chunk1.easycomms != current.chunk1.easycomms
  ```
  This mirrors VAICOM C# `MissionStart.cs:20-26`.

  **Implementation detail for runtime wiring**:
  In `runtime.rs` around line 527, add a local variable `let mut prev_mission_identity: Option<MissionIdentity> = None;` before the loop. Inside `Some(state) = state_rx.recv()`:
  ```
  if detect_new_mission(prev_mission_identity.as_ref(), &state) {
      if let Some(lifecycle_tx) = &lifecycle_tx {
          let _ = lifecycle_tx.send(MissionLifecycleEvent::MissionStart).await;
      }
  }
  prev_mission_identity = Some(MissionIdentity::from(&state));
  ```
  Use a small struct `MissionIdentity { id, playerunitid, missiontitle, easycomms }` to avoid cloning the full state.

  **Must NOT do**:
  - Do NOT remove `beacon.unlock` handling (MissionEnd still uses it)
  - Do NOT store the full `VaicomState` as previous — extract only the 4 identity fields
  - Do NOT change the lifecycle channel type or event enum

  **Recommended Agent Profile**:
  - **Category**: `deep`
    - Reason: Touches runtime event loop (async tokio select!), requires understanding of state lifecycle flow, and wiring across 3 files.
  - **Skills**: [`git-master`]
    - `git-master`: For clean atomic commit

  **Parallelization**:
  - **Can Run In Parallel**: NO (sequential after Task 1)
  - **Parallel Group**: Wave 2
  - **Blocks**: None
  - **Blocked By**: Task 1 (RequestUpdate must include `debug` before state chunks can flow)

  **References**:

  **Pattern References**:
  - `src/adapters/vaicom/state.rs:175-187` — Current `parse_beacon()` function (the buggy `beacon.lock` check to remove)
  - `src/adapters/vaicom/state.rs:21-35` — `VaicomState` struct definition with chunk fields
  - `src/adapters/vaicom/state.rs:37-95` — `VaicomState` impl with convenience methods (`theatre()`, `mission_title()`, `is_f14()`)
  - `src/runtime.rs:527-541` — `state_rx.recv()` handler where `DetectNewMission` logic should be wired
  - `src/runtime.rs:562-586` — `lifecycle_rx.recv()` handler showing how `MissionStart`/`MissionEnd` events are processed downstream

  **API/Type References**:
  - `src/adapters/vaicom/chunks.rs:49-67` — `Chunk1Payload` with `easycomms: Option<bool>` field
  - `src/adapters/vaicom/chunks.rs:70-88` — `Chunk2Payload` with `id: Option<String>` and `playerunitid: Option<u64>` fields
  - `src/adapters/vaicom/chunks.rs:110-117` — `Chunk3Payload` with `missiontitle: Option<String>` field
  - `src/adapters/vaicom/state.rs:13` — `MissionLifecycleEvent` import path

  **Test References**:
  - `src/adapters/vaicom/state.rs:374-570` — Existing tests for `StateBuffer`, `VaicomState`, beacon parsing

  **Documentation References**:
  - `.context/vaicom-dcsbios-bug-report.md:114-122` — VAICOM's `DetectNewMission()` C# logic (the four fields to compare)
  - `.context/vaicom-dcsbios-bug-report.md:132-138` — Proposed fix location in `runtime.rs`

  **WHY Each Reference Matters**:
  - `state.rs:175-187`: The exact function to modify — remove `beacon.lock`, keep `beacon.unlock`
  - `chunks.rs:49-88,110-117`: The chunk payload types containing the four identity fields to compare
  - `runtime.rs:527-541`: The exact location to wire mission detection — inside the `state_rx.recv()` arm of `tokio::select!`
  - `runtime.rs:562-586`: Shows downstream handling pattern to understand how lifecycle events flow
  - Bug report lines 114-122: The authoritative C# source showing the exact comparison logic to replicate

  **Acceptance Criteria**:

  - [ ] Test: `parse_beacon("missiondata.update.beacon.lock")` → `None`
  - [ ] Test: `parse_beacon("missiondata.update.beacon.unlock")` → `Some(MissionEnd)` (unchanged)
  - [ ] Test: `detect_new_mission(None, &state)` → `true` (first boot)
  - [ ] Test: `detect_new_mission(Some(&prev), &curr)` with different `id` → `true`
  - [ ] Test: `detect_new_mission(Some(&prev), &curr)` with same fields → `false`
  - [ ] `cargo test -p naval-aviation-core --lib` → PASS
  - [ ] `cargo test --workspace` → PASS

  **Agent-Executed QA Scenarios:**

  ```
  Scenario: parse_beacon no longer detects beacon.lock as MissionStart
    Tool: Bash (cargo test)
    Preconditions: Code changes applied
    Steps:
      1. Run: cargo test -p naval-aviation-core --lib parse_beacon -- --nocapture
      2. Assert: test passes, beacon.lock returns None
      3. Assert: beacon.unlock still returns Some(MissionEnd)
    Expected Result: beacon.lock is no longer a mission start signal
    Evidence: Test output captured

  Scenario: DetectNewMission correctly identifies mission changes
    Tool: Bash (cargo test)
    Preconditions: detect_new_mission function implemented
    Steps:
      1. Run: cargo test -p naval-aviation-core --lib detect_new_mission -- --nocapture
      2. Assert: all 3 test cases pass (first boot, changed id, same fields)
    Expected Result: Mission detection logic matches VAICOM C# behavior
    Evidence: Test output captured

  Scenario: Full workspace compiles and tests pass
    Tool: Bash (cargo test)
    Preconditions: All changes applied
    Steps:
      1. Run: cargo test --workspace
      2. Assert: exit code 0, zero failures
    Expected Result: No regressions
    Evidence: Test output captured
  ```

  **Commit**: YES
  - Message: `fix(vaicom): detect mission start via state comparison, remove beacon.lock`
  - Files: `src/adapters/vaicom/state.rs`, `src/runtime.rs`
  - Pre-commit: `cargo test --workspace`

---

- [x] 3. Fix airspeed: piecewise-linear calibration table

  **What to do**:

  **Step 0 — Verify PLT_AIRSPEED_NEEDLE identity**:
  - Check `contracts/f14-catalog.json` entry for `PLT_AIRSPEED_NEEDLE` (address 0x1302). The catalog says "PILOT Airspeed Inner Disc" which might be the Mach number disc, not the IAS needle.
  - Also check `PLT_AIRSPEED_POINTER1` (arg 2130) and `PLT_AIRSPEED_POINTER2` (arg 2131) — these are "Outer Needle" and "Outer Fixed" respectively.
  - **Decision rule**: If `PLT_AIRSPEED_NEEDLE` is confirmed as the Mach disc, switch to `PLT_AIRSPEED_POINTER1` for IAS. The calibration table approach remains the same regardless.
  - Cross-reference with `third_party/dcs-bios/Scripts/DCS-BIOS/lib/modules/aircraft_modules/F-14.lua` to verify argument numbers and gauge names.
  - If unclear, add a comment documenting the ambiguity and proceed with `PLT_AIRSPEED_NEEDLE` (current address), noting it may need future correction after live testing.

  **Step 1 — RED**: Write tests for a new `airspeed_from_needle_position(normalized: f32) -> f32` function:
  - Test known calibration points from the F-14B ASI dial:
    - `0.0` → `0 kt` (bottom of range)
    - Needle position for `100 kt` → `100.0` (low-speed compressed region)
    - Needle position for `200 kt` → `200.0`
    - Needle position for `400 kt` → `400.0` (mid-range linear region)
    - Needle position for `850 kt` → `850.0` (top of range)
  - Test interpolation: a value between two calibration points returns linearly interpolated result
  - Test bounds: values below 0.0 clamp to 0, values above 1.0 clamp to 850

  **Step 2 — GREEN**: Implement piecewise-linear lookup table in `telemetry.rs`:
  ```
  const AIRSPEED_CALIBRATION: &[(f32, f32)] = &[
      // (normalized_position, knots)
      // Derived from F-14B Airspeed/Mach Indicator dial markings
      // The dial is compressed at low speeds (60-200 kt takes ~20% of sweep)
      // and more linear at higher speeds
      (0.0, 0.0),
      // ... calibration points from F-14B ASI reference ...
      (1.0, 850.0),
  ];

  pub fn airspeed_from_needle_position(normalized: f32) -> f32 {
      let n = normalized.clamp(0.0, 1.0);
      // binary search or linear scan for bracket, then interpolate
  }
  ```
  Replace `to_indicated_airspeed_kts()` body with call to this function.

  **Calibration data source**: The F-14B Pilot's ASI (Airspeed/Mach Indicator) dial face. The executor should reference Heatblur F-14 documentation or the DCS-BIOS community for known calibration points. Key reference points from the physical dial: 60, 100, 150, 200, 250, 300, 350, 400, 450, 500, 550, 600, 700, 800, 850 knots. Map each to approximate normalized needle position.

  **Step 3 — REFACTOR**: Clean up, ensure all tests pass

  **Must NOT do**:
  - Do NOT hardcode a single linear multiplier (that's the current bug)
  - Do NOT guess calibration points — use documented F-14B dial markings or leave TODO for empirical calibration
  - Do NOT modify `f14_addresses.rs` unless switching to a different address (Step 0 result)
  - Do NOT remove the existing `to_indicated_airspeed_kts()` method — refactor its body

  **Recommended Agent Profile**:
  - **Category**: `deep`
    - Reason: Requires research into F-14B ASI dial geometry, implementing a calibration table with interpolation, and verifying against known data points. Non-trivial domain knowledge needed.
  - **Skills**: [`git-master`]
    - `git-master`: For clean atomic commit

  **Parallelization**:
  - **Can Run In Parallel**: YES (but shares `telemetry.rs` with Task 4 — dispatch together or sequentially)
  - **Parallel Group**: Wave 1 (with Tasks 1, 4, 5, 6) — **pair with Task 4 in same agent**
  - **Blocks**: None
  - **Blocked By**: None

  **References**:

  **Pattern References**:
  - `src/adapters/dcs_bios/telemetry.rs:112-117` — Current `to_indicated_airspeed_kts()` method (the buggy `n * 850.0` linear mapping)
  - `src/adapters/dcs_bios/telemetry.rs:48` — Where `airspeed_normalized` is populated from `PLT_AIRSPEED_NEEDLE`

  **API/Type References**:
  - `src/adapters/dcs_bios/f14_addresses.rs:13-18` — `PLT_AIRSPEED_NEEDLE` address definition (0x1302, mask 0xFFFF, shift 0, max 65535)
  - `src/core/ingest.rs:40` — Where `to_indicated_airspeed_kts()` is called: `indicated_airspeed_kt: telemetry.to_indicated_airspeed_kts()`

  **Test References**:
  - `src/adapters/dcs_bios/telemetry.rs:132-171` — Existing test module with `create_test_memory()` helper

  **Documentation References**:
  - `.context/vaicom-dcsbios-bug-report.md:167-186` — Full analysis of the airspeed bug with example calculation
  - `contracts/f14-catalog.json` (search for `PLT_AIRSPEED_NEEDLE`) — Catalog entry: "PILOT Airspeed Inner Disc", address 0x1302

  **External References**:
  - DCS-BIOS F-14 module: `third_party/dcs-bios/Scripts/DCS-BIOS/lib/modules/aircraft_modules/F-14.lua` — Gauge argument numbers and definitions
  - F-14B NATOPS: Airspeed/Mach indicator dial face markings (for calibration points)

  **WHY Each Reference Matters**:
  - `telemetry.rs:112-117`: The exact function to replace — the linear `n * 850.0` mapping
  - `f14_addresses.rs:13-18`: Needed to verify/change which DCS-BIOS export we're reading
  - `f14-catalog.json`: Critical for Step 0 — verifying whether "Inner Disc" is Mach or IAS
  - Bug report lines 167-186: Shows the math proving why linear mapping is wrong (0.058 * 850 = 49 kt, actual 220 kt)

  **Acceptance Criteria**:

  - [ ] Step 0 documented: Comment in code stating which export is used and why
  - [ ] Test: `airspeed_from_needle_position(0.0)` → `0.0`
  - [ ] Test: `airspeed_from_needle_position(1.0)` → `850.0`
  - [ ] Test: at least 3 intermediate calibration points verified
  - [ ] Test: clamping works for out-of-range inputs
  - [ ] `to_indicated_airspeed_kts()` calls the new calibration function
  - [ ] `cargo test -p naval-aviation-core --lib airspeed` → PASS
  - [ ] `cargo test --workspace` → PASS

  **Agent-Executed QA Scenarios:**

  ```
  Scenario: Airspeed calibration produces correct values at known points
    Tool: Bash (cargo test)
    Preconditions: Calibration table implemented
    Steps:
      1. Run: cargo test -p naval-aviation-core --lib airspeed -- --nocapture
      2. Assert: all calibration point tests pass
      3. Assert: interpolation between points produces reasonable values
      4. Assert: clamping at 0.0 and 1.0 boundaries works
    Expected Result: Piecewise-linear interpolation matches F-14B dial
    Evidence: Test output captured

  Scenario: No regressions in telemetry extraction
    Tool: Bash (cargo test)
    Preconditions: Changes applied
    Steps:
      1. Run: cargo test -p naval-aviation-core --lib telemetry -- --nocapture
      2. Assert: all existing telemetry tests still pass
    Expected Result: Gear, WOW, AoA indexer tests unaffected
    Evidence: Test output captured
  ```

  **Commit**: YES (group with Task 4 if same agent)
  - Message: `fix(dcs-bios): implement piecewise-linear airspeed calibration for F-14B ASI`
  - Files: `src/adapters/dcs_bios/telemetry.rs`
  - Pre-commit: `cargo test --workspace`

---

- [x] 4. Fix altitude: `round()` + `% 10.0` instead of `floor()`

  **What to do**:

  - **RED**: Write tests for `extract_altitude()`:
    - Test: drums at (2.7, 7.2, 2.7) → altitude = 27,200 ft (not 33,000 ft or 22,200 ft)
    - Test: drums at (0.0, 0.0, 0.0) → 0 ft
    - Test: drums at (9.97, 9.97, 9.97) → 0 ft (round to 10, mod 10 = 0 for each drum → 0 ft, which is the rollover point)
    - Test: drums at (3.0, 5.0, 8.0) → 35,800 ft
    - Test: drums at (2.5, 0.5, 0.5) → 20,000 ft (round = 2/0/0 → not 30,100)
    - Edge: drums at (0.95, 0.0, 0.0) → 10,000 ft (round(0.95*10)=round(9.5)=10, 10%10=0 → 0. Hmm, this edge case needs thought. Actually: normalized 0.95 * 10.0 = 9.5, round = 10, % 10 = 0, so 10k drum reads 0. But 0.95 means the 10k drum is almost at "0" position rolling to the next full revolution. The correct altitude depends on whether the 100k drum exists. Since F-14 only has 10k/1k/100 drums, the 10k wrapping to 0 means rollover past 99,999 ft. For practical purposes this edge doesn't matter — F-14 service ceiling is ~54,000 ft.)

  - **GREEN**: Replace `floor()` with `round()` + `% 10.0` in `extract_altitude()`:
    ```
    fn extract_altitude(memory: &[u8]) -> Option<f32> {
        let ten_k = F14Addresses::PLT_ALT_METER_10000.extract_normalized(memory)? * 10.0;
        let one_k = F14Addresses::PLT_ALT_METER_1000.extract_normalized(memory)? * 10.0;
        let hund = F14Addresses::PLT_ALT_METER_100.extract_normalized(memory)? * 10.0;

        let altitude =
            (ten_k.round() % 10.0) * 10000.0
            + (one_k.round() % 10.0) * 1000.0
            + (hund.round() % 10.0) * 100.0;
        Some(altitude)
    }
    ```

  - **REFACTOR**: Ensure all tests pass

  **Must NOT do**:
  - Do NOT add a "carry propagation" system — the `% 10.0` handles the rollover naturally
  - Do NOT change the address definitions in `f14_addresses.rs`
  - Do NOT add a barometric altimeter needle cross-check (out of scope)

  **Recommended Agent Profile**:
  - **Category**: `quick`
    - Reason: Simple `floor()` → `round() % 10.0` replacement. Well-defined change.
  - **Skills**: [`git-master`]
    - `git-master`: For clean atomic commit

  **Parallelization**:
  - **Can Run In Parallel**: YES (but shares `telemetry.rs` with Task 3 — **pair with Task 3 in same agent**)
  - **Parallel Group**: Wave 1 — **same agent as Task 3**
  - **Blocks**: None
  - **Blocked By**: None

  **References**:

  **Pattern References**:
  - `src/adapters/dcs_bios/telemetry.rs:65-73` — Current `extract_altitude()` function with `floor()` bug

  **API/Type References**:
  - `src/adapters/dcs_bios/f14_addresses.rs:38-59` — Altimeter drum address definitions (PLT_ALT_METER_10000, _1000, _100)

  **Test References**:
  - `src/adapters/dcs_bios/telemetry.rs:132-171` — Existing test module (add altitude tests here)

  **Documentation References**:
  - `.context/vaicom-dcsbios-bug-report.md:190-210` — Full analysis of altitude bug with drum math examples
  - DCS-BIOS `Module.lua` pattern: `Module.round(dev0:get_argument_value(value) * 10) % 10`

  **External References**:
  - `third_party/dcs-bios/Scripts/DCS-BIOS/lib/modules/aircraft_modules/F-14.lua` — Drum gauge definitions using `build_gauge_from_arguments`

  **WHY Each Reference Matters**:
  - `telemetry.rs:65-73`: The exact function to fix — change `floor()` to `round() % 10.0`
  - `f14_addresses.rs:38-59`: Confirms the three drum addresses and their properties
  - Bug report lines 190-210: Shows the math proving how `floor()` causes 27,271→33,000 misread
  - Module.lua pattern: Authoritative source showing DCS-BIOS itself uses `round() % 10`

  **Acceptance Criteria**:

  - [ ] Test: normalized (0.27, 0.72, 0.27) → altitude = 27,200 ft
  - [ ] Test: normalized (0.0, 0.0, 0.0) → altitude = 0 ft
  - [ ] Test: normalized (0.30, 0.50, 0.80) → altitude = 35,800 ft
  - [ ] Test: `floor()` no longer used in `extract_altitude()`
  - [ ] `cargo test -p naval-aviation-core --lib altitude` → PASS
  - [ ] `cargo test --workspace` → PASS

  **Agent-Executed QA Scenarios:**

  ```
  Scenario: Altitude extraction uses round+modulo correctly
    Tool: Bash (cargo test)
    Preconditions: extract_altitude updated
    Steps:
      1. Run: cargo test -p naval-aviation-core --lib altitude -- --nocapture
      2. Assert: all drum digit tests pass
      3. Verify 27,271 ft scenario no longer reads as 33,000 ft
    Expected Result: Drum values round correctly at transition boundaries
    Evidence: Test output captured

  Scenario: Existing telemetry tests unaffected
    Tool: Bash (cargo test)
    Preconditions: Changes applied
    Steps:
      1. Run: cargo test -p naval-aviation-core --lib telemetry
      2. Assert: all existing tests pass
    Expected Result: No regressions
    Evidence: Test output captured
  ```

  **Commit**: YES (group with Task 3 if same agent)
  - Message: `fix(dcs-bios): use round+modulo for altitude drum digit extraction`
  - Files: `src/adapters/dcs_bios/telemetry.rs`
  - Pre-commit: `cargo test --workspace`

---

- [x] 5. Rename `angle_of_attack` to `aoa_units` + fix value semantics

  **What to do**:

  - **RED**: Write test: create a `ContextSnapshot` with `aoa_units: Some(15.0)`, serialize to JSON, assert JSON key is `"angle_of_attack"` (wire compat) and value is `15.0` (units, not degrees).

  - **GREEN**:
    1. In `src/core/context.rs:27`: Rename field `angle_of_attack` to `aoa_units`, add `#[serde(rename = "angle_of_attack")]` attribute for JSON wire compatibility
    2. In `src/core/ingest.rs:43`: Update field name from `angle_of_attack` to `aoa_units`. Keep the value as `telemetry.aoa_units.map(|a| a * 30.0)` (0-30 units scale, which is correct for "units only")
    3. Update all references in downstream files:
       - `src/core/world_model.rs:233` — test fixture: `angle_of_attack: Some(7.0)` → `aoa_units: Some(7.0)`
       - `src/core/context.rs:135` — test fixture: `angle_of_attack: None` → `aoa_units: None`
       - `src/ui-desktop/main.rs:576` — JSON construction: access as `.aoa_units` (JSON key stays `"angle_of_attack"` via serde)
       - `src/api/stream.rs:754` — JSON construction: access as `.aoa_units`
       - `src/api/server.rs:219` — JSON construction: access as `.aoa_units`
       - `src/cli/main.rs:938` — JSON parsing: keep looking for `"angle_of_attack"` key in JSON (serde rename handles this)

  - **REFACTOR**: Ensure `cargo test --workspace` passes

  **Important**: The `cli/main.rs:938` reads from JSON output (`kin["angle_of_attack"]`), which will still work because `#[serde(rename)]` serializes as `"angle_of_attack"`. No change needed there unless it accesses the struct field directly.

  **Must NOT do**:
  - Do NOT change the JSON wire format key (must stay `"angle_of_attack"` for backwards compat)
  - Do NOT add degree conversion — user chose "units only"
  - Do NOT modify `contracts/` (no `angle_of_attack` references found there)
  - Do NOT modify `agent-service/` (no references found there)

  **Recommended Agent Profile**:
  - **Category**: `quick`
    - Reason: Mechanical rename with serde attribute. All references are known and listed.
  - **Skills**: [`git-master`]
    - `git-master`: For clean atomic commit

  **Parallelization**:
  - **Can Run In Parallel**: YES
  - **Parallel Group**: Wave 1 (with Tasks 1, 3, 4, 6)
  - **Blocks**: None
  - **Blocked By**: None

  **References**:

  **Pattern References**:
  - `src/core/context.rs:22-28` — `Kinematics` struct definition with `angle_of_attack: Option<f32>` field to rename
  - `src/core/ingest.rs:43` — Where the value is set: `angle_of_attack: telemetry.aoa_units.map(|a| a * 30.0)`

  **API/Type References**:
  - `src/adapters/dcs_bios/telemetry.rs:7` — `aoa_units: Option<f32>` in `F14Telemetry` struct (source field, already named correctly)
  - `src/adapters/dcs_bios/telemetry.rs:50` — Where `aoa_units` is extracted from memory

  **All downstream references** (exhaustive grep results):
  - `src/ui-desktop/main.rs:576` — `"angle_of_attack": snapshot.kinematics.angle_of_attack`
  - `src/api/stream.rs:754` — `"angle_of_attack": snapshot.kinematics.angle_of_attack`
  - `src/api/server.rs:219` — `"angle_of_attack": snapshot.kinematics.angle_of_attack`
  - `src/core/world_model.rs:233` — `angle_of_attack: Some(7.0)` (test fixture)
  - `src/cli/main.rs:938` — `kin["angle_of_attack"].as_f64()` (reads from JSON, unaffected by Rust rename)

  **WHY Each Reference Matters**:
  - `context.rs:22-28`: The struct field definition — primary change location
  - `ingest.rs:43`: Where the value flows in — must update field name
  - All downstream files: Must update Rust field access from `.angle_of_attack` to `.aoa_units`
  - `cli/main.rs:938`: Reads from JSON key, NOT struct field — verify it still works (should, via serde rename)

  **Acceptance Criteria**:

  - [ ] `Kinematics` struct has field `aoa_units` with `#[serde(rename = "angle_of_attack")]`
  - [ ] Test: serialize `Kinematics { aoa_units: Some(15.0), .. }` → JSON contains `"angle_of_attack": 15.0`
  - [ ] All 5 downstream files compile with updated field name
  - [ ] `cargo test --workspace` → PASS (all existing tests pass)
  - [ ] No references to `.angle_of_attack` remain in Rust source (except serde attribute string)

  **Agent-Executed QA Scenarios:**

  ```
  Scenario: AoA field renamed with serde wire compatibility
    Tool: Bash (cargo test)
    Preconditions: Rename applied with serde attribute
    Steps:
      1. Run: cargo build --workspace
      2. Assert: zero compilation errors (all references updated)
      3. Run: cargo test -p naval-aviation-core --lib aoa -- --nocapture
      4. Assert: serialization test passes (JSON key is "angle_of_attack")
    Expected Result: Rust field is aoa_units, JSON key is angle_of_attack
    Evidence: Test and build output captured

  Scenario: Full workspace compiles and passes
    Tool: Bash (cargo test)
    Preconditions: All rename changes applied
    Steps:
      1. Run: cargo test --workspace
      2. Assert: exit code 0
    Expected Result: No regressions from rename
    Evidence: Test output captured
  ```

  **Commit**: YES
  - Message: `refactor(core): rename angle_of_attack to aoa_units with serde compat`
  - Files: `src/core/context.rs`, `src/core/ingest.rs`, `src/core/world_model.rs`, `src/ui-desktop/main.rs`, `src/api/stream.rs`, `src/api/server.rs`
  - Pre-commit: `cargo test --workspace`

---

- [x] 6. Fix phase detection: add altitude/speed thresholds for Approach

  **What to do**:

  - **RED**: Write tests in `src/core/context.rs` existing test module:
    - Test: airborne, gear down, altitude 27,000 ft, speed 220 kt → `Enroute` (NOT Approach)
    - Test: airborne, gear down, altitude 5,000 ft, speed 150 kt → `Approach` (correct)
    - Test: airborne, flaps extended, altitude 3,000 ft, speed 130 kt → `Approach` (correct)
    - Test: airborne, gear down, altitude `None`, speed `None` → `Approach` (fallback to current behavior when telemetry unavailable)
    - Test: airborne, gear down, altitude 8,000 ft, speed 200 kt → `Approach` (within thresholds)
    - Test: airborne, gear down, altitude 12,000 ft, speed 150 kt → `Enroute` (altitude too high)
    - Test: airborne, gear down, altitude 5,000 ft, speed 280 kt → `Enroute` (speed too high)

  - **GREEN**: Modify `update_phase()` in `context.rs:99-100`:
    ```
    // BEFORE:
    } else if !weight_on_wheels && (gear_down || flaps_extended) {
        (FlightPhase::Approach, 0.6)

    // AFTER:
    } else if !weight_on_wheels && (gear_down || flaps_extended) {
        let alt = self.kinematics.altitude_ft;
        let spd = self.kinematics.indicated_airspeed_kt;
        let alt_ok = alt.map(|a| a < 10_000.0).unwrap_or(true); // fallback: assume OK
        let spd_ok = spd.map(|s| s < 250.0).unwrap_or(true);    // fallback: assume OK
        if alt_ok && spd_ok {
            (FlightPhase::Approach, 0.6)
        } else {
            (FlightPhase::Enroute, 0.5)
        }
    ```

  - **REFACTOR**: Update existing tests that may now fail due to new thresholds:
    - `test_approach_airborne_gear_down` (line 180): Currently uses speed=150, gear=true. No altitude set → `None` → `unwrap_or(true)` → still Approach. ✅ Should still pass.
    - `test_approach_airborne_flaps_extended` (line 187): Speed=150, flaps=FULL, no altitude. ✅ Should still pass.
    - `test_approach_gear_and_flaps` (line 194): Speed=130, gear+flaps, no altitude. ✅ Should still pass.
    - **All existing tests should pass unchanged** because they don't set altitude (defaults to `None` → fallback `true`).

  **Must NOT do**:
  - Do NOT change thresholds for Startup/Taxi/Takeoff phases
  - Do NOT add new phases (BFM, Refuel, Landing are defined but not detection logic — out of scope)
  - Do NOT make thresholds configurable (hardcode for now)

  **Recommended Agent Profile**:
  - **Category**: `quick`
    - Reason: Simple conditional addition to existing function. All tests are clear.
  - **Skills**: [`git-master`]
    - `git-master`: For clean atomic commit

  **Parallelization**:
  - **Can Run In Parallel**: YES
  - **Parallel Group**: Wave 1 (with Tasks 1, 3, 4, 5)
  - **Blocks**: None
  - **Blocked By**: None

  **References**:

  **Pattern References**:
  - `src/core/context.rs:82-109` — Full `update_phase()` method (the function to modify)
  - `src/core/context.rs:93-104` — Specific phase detection logic with existing thresholds for Startup/Taxi/Takeoff

  **API/Type References**:
  - `src/core/context.rs:22-28` — `Kinematics` struct with `indicated_airspeed_kt` and `altitude_ft` fields
  - `src/core/context.rs:4-14` — `FlightPhase` enum (Approach and Enroute variants)

  **Test References**:
  - `src/core/context.rs:124-267` — Existing test module with `snapshot_with()` helper function
  - `src/core/context.rs:128-148` — `snapshot_with()` helper — note it only sets IAS, not altitude. New tests need to also set altitude.

  **Documentation References**:
  - `.context/vaicom-dcsbios-bug-report.md:226-237` — Phase detection bug analysis: gear down at 27,000 ft / 220 kt triggers "Approach"

  **WHY Each Reference Matters**:
  - `context.rs:99-100`: The exact two lines to modify — add altitude/speed check before assigning Approach
  - `context.rs:128-148`: The test helper needs altitude parameter for new tests. Either extend `snapshot_with()` or create new helper.
  - Bug report lines 226-237: Shows the real-world scenario (27,000 ft, 220 kt, gear down → wrong phase)

  **Acceptance Criteria**:

  - [ ] Test: airborne, gear down, 27,000 ft, 220 kt → `Enroute`
  - [ ] Test: airborne, gear down, 5,000 ft, 150 kt → `Approach`
  - [ ] Test: airborne, gear down, `None` altitude, `None` speed → `Approach` (fallback)
  - [ ] All 10 existing phase tests still pass
  - [ ] Thresholds: altitude < 10,000 ft AND speed < 250 kt
  - [ ] `cargo test -p naval-aviation-core --lib context` → PASS
  - [ ] `cargo test --workspace` → PASS

  **Agent-Executed QA Scenarios:**

  ```
  Scenario: High altitude with gear down is Enroute, not Approach
    Tool: Bash (cargo test)
    Preconditions: Phase detection thresholds added
    Steps:
      1. Run: cargo test -p naval-aviation-core --lib phase -- --nocapture
      2. Assert: 27,000 ft / 220 kt / gear down → Enroute
      3. Assert: 5,000 ft / 150 kt / gear down → Approach
      4. Assert: None altitude / None speed / gear down → Approach (fallback)
    Expected Result: Phase correctly considers altitude and speed
    Evidence: Test output captured

  Scenario: All existing context tests still pass
    Tool: Bash (cargo test)
    Preconditions: Changes applied
    Steps:
      1. Run: cargo test -p naval-aviation-core --lib context
      2. Assert: all 10+ existing tests pass
      3. Assert: exit code 0
    Expected Result: No regressions
    Evidence: Test output captured
  ```

  **Commit**: YES
  - Message: `fix(core): add altitude/speed thresholds to Approach phase detection`
  - Files: `src/core/context.rs`
  - Pre-commit: `cargo test --workspace`

---

## Commit Strategy

| After Task | Message | Files | Verification |
|------------|---------|-------|--------------|
| 1 | `fix(vaicom): add debug field to RequestUpdate payload` | protocol.rs, client.rs | `cargo test --workspace` |
| 2 | `fix(vaicom): detect mission start via state comparison, remove beacon.lock` | state.rs, runtime.rs | `cargo test --workspace` |
| 3 | `fix(dcs-bios): implement piecewise-linear airspeed calibration for F-14B ASI` | telemetry.rs | `cargo test --workspace` |
| 4 | `fix(dcs-bios): use round+modulo for altitude drum digit extraction` | telemetry.rs | `cargo test --workspace` |
| 5 | `refactor(core): rename angle_of_attack to aoa_units with serde compat` | context.rs, ingest.rs, world_model.rs, main.rs, stream.rs, server.rs | `cargo test --workspace` |
| 6 | `fix(core): add altitude/speed thresholds to Approach phase detection` | context.rs | `cargo test --workspace` |

**Note**: Tasks 3 and 4 can be combined into a single commit if dispatched to the same agent:
- Combined message: `fix(dcs-bios): fix airspeed calibration and altitude drum extraction`

---

## Success Criteria

### Verification Commands
```bash
cargo test --workspace        # Expected: all tests pass, including new TDD tests
cargo build --workspace       # Expected: zero compilation errors
```

### Final Checklist
- [ ] All "Must Have" present:
  - [ ] `debug: false` in RequestUpdate
  - [ ] `DetectNewMission` logic in runtime
  - [ ] `parse_beacon` no longer matches `beacon.lock`
  - [ ] Piecewise-linear airspeed calibration
  - [ ] `round() % 10.0` altitude extraction
  - [ ] `aoa_units` field with `#[serde(rename)]`
  - [ ] Phase detection altitude/speed thresholds
- [ ] All "Must NOT Have" absent:
  - [ ] No `debug: true` anywhere
  - [ ] No `floor()` in altitude extraction
  - [ ] No degree conversion for AoA
  - [ ] No per-value staleness detection
  - [ ] No modifications to `third_party/`
  - [ ] No changes to port numbers
- [ ] All tests pass: `cargo test --workspace`
