
## Task 2 — Phase and Confidence as First-Class Fields

### Implementation Summary
- Added `phase: FlightPhase` with `#[serde(default)]` to ContextSnapshotV2
- Added `phase_confidence: f32` with `#[serde(default)]` to ContextSnapshotV2
- Changed `update_phase_v2()` return type from `FlightPhase` to `(FlightPhase, f32)`
- Removed `#[allow(dead_code)]` from `update_phase_v2()`

### Confidence Calculation Strategy
- Base confidence: 0.5
- +0.2 if power_state is known (not Unknown)
- +0.15 if gear data available
- +0.15 if IAS data available
- Capped at 1.0 maximum
- Special case: Unpowered (cold-dark) returns 1.0 confidence

### TDD Approach
- RED: Added 3 failing tests before implementation
  1. `test_v2_phase_fields_exist` — verifies fields exist with correct defaults
  2. `test_v2_serde_includes_phase` — verifies JSON serialization includes phase fields
  3. `test_update_phase_v2_returns_confidence` — verifies tuple return and confidence range
- GREEN: Implemented fields and function changes
- All 8 context_v2 tests pass

### Key Design Decisions
- Confidence based on DATA RICHNESS, not phase certainty (matches v1 pattern)
- Tuple return allows caller to decide how to use confidence
- Serde defaults ensure backward compatibility with old JSON
- Helper function `calculate_confidence_v2()` keeps logic isolated and testable

### Files Modified
- `src/core/context_v2.rs` — struct fields, function signature, confidence calculation, tests
- `src/core/ingest.rs` — initialize phase/phase_confidence in ContextSnapshotV2 constructor

### Commit
- `cee19fb feat(core): add phase and phase_confidence as first-class fields on ContextSnapshotV2`
