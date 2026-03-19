# CI and Contract Confidence Roadmap

> **Status:** Complete
> **Affected areas:** `.github/workflows/`, `contracts/`, `rio/`, `crates/kiki-core/`, `crates/kiki-runtime/`, `crates/kiki-dcs/`

## Goal

Ensure CI exercises all workspace crates on every merge and that cross-module contracts between
Core and the rio are validated automatically, so regressions in untested code paths are
caught before they affect real missions.

## Why This Is A Roadmap Item

The contract layer has a gap that workspace test coverage alone does not close. Binary wire
fixtures are already shared between Rust and TypeScript test suites, which is the right pattern.
But the unified-state schema — the largest and most important cross-module schema — has no
automated drift detection. TypeScript types for state structures in the rio are
hand-maintained against `contracts/` rather than generated from them, and the capability stream
envelope types have no standalone schema at all.

Any future work on telemetry expansion, the provider voice path, or VR improvements assumes these
code paths are sound. Without contract drift detection and schema validation in CI, silent
regressions can still accumulate as the system grows.

## Current Status

The largest gap — workspace test coverage — is now closed. CI runs
`cargo test --workspace --exclude kiki-elevated-helper` (10 of 11 crates) on every merge as of
commit 4ae3ab4. What remains is contract validation and test infrastructure:

- TypeScript tests (~300) run in CI and the `validate-contracts.js` script runs against the
  `contracts/` directory on every push
- binary wire contract fixtures in `contracts/fixtures/` are consumed by both Rust and TypeScript
  test suites — this is the established exemplary pattern for cross-language contract testing
- ~~`unified-state.schema.json` has no automated validation that its shape matches Rust structs~~ —
  **closed in PR #20**: `test_build_unified_state_matches_contract_schema` validates a
  representative `WorldModel` against the contract schema in Rust tests
- ~~`CoreStateClient.fetchFullState()` has no end-to-end integration test exercising the full
  Rust serialization → HTTP → TypeScript deserialization path~~ — **closed**: Rust test
  generates a fixture from `build_unified_state_typed()`, CI passes it to the
  `contract-validation` job for schema validation and TS consumption testing
- `stream-frame.schema.json` treats `stateFrame` and `telemetryFrame` payloads generically
  (`"additionalProperties": true`); it does not constrain state frame payloads against the
  comms contract shape or reference `unified-state.schema.json`
- TypeScript state types in `rio/src/core/state-client.ts` are hand-maintained rather than
  generated from `contracts/` schemas
- capability stream envelope types (`CapabilitySnapshot`, `CapabilityDelta`, `CapabilityRequest`)
  are code-only with no standalone schema in `contracts/`
- ~~`ToolSchemaValidator` in `crates/kiki-core/src/contracts/schema.rs` loads and compiles tool
  schemas at runtime but has no unit tests covering valid or invalid payloads~~ — **done**:
  18 inline tests added in `schema.rs` covering positive, negative, and struct round-trip
  validation; format enforcement enabled via `should_validate_formats(true)`; `ToolResponse`
  struct aligned with schema (`suggestions` field added)
- ~~32 speech integration tests in `crates/kiki-runtime/tests/speech_integration.rs` silently skip
  when a Vosk model is absent and never execute in CI~~ — **done**: path resolution fixed to
  use `workspace_root()` and existing unified resolvers; tests hard-fail if model is absent

## Pilot-Visible Outcomes

When this roadmap item closes:

- regressions in speech, comms, VR, and telemetry processing are caught at the merge gate, not
  discovered after a mission failure
- contract changes between Core and the rio fail CI rather than causing silent
  deserialization errors at runtime
- the system can be trusted not to silently accumulate schema drift between what Core serializes
  and what the rio deserializes

## Technical Enablers

- a Rust-side test that serializes a representative `WorldModel` or `UnifiedState` to JSON and
  validates the output against `unified-state.schema.json`, using the same fixture-based pattern
  already established in `contracts/fixtures/`
- standalone schemas for capability stream envelopes (`CapabilitySnapshot`, `CapabilityDelta`,
  `CapabilityRequest`) added to `contracts/`, making them first-class contract artifacts
- TypeScript type generation for rio state types driven from `contracts/` schemas,
  consistent with the existing intent and blocked-reason codegen pattern in `rio/`
- unit tests for `ToolSchemaValidator` covering known-good and known-bad payloads, making the
  runtime schema compiler observable through the test suite
- speech integration tests running in CI, either by provisioning the required Vosk model or by
  standing up a parallel `MockBackend` test suite that exercises the same code paths without a
  real model present

## Key Risks / Unknowns

- generating TypeScript types from JSON schemas requires selecting a codegen tool and integrating
  it into the existing `rio/` build pipeline without disrupting the current rio build
- running speech integration tests against a real Vosk model in CI requires either downloading a
  ~50 MB model on each run or caching it as an LFS asset, both of which add CI complexity

## Dependencies

- [../../contracts/](../../contracts/) — authoritative schema directory and fixture pattern
- [../../.github/workflows/ci.yml](../../.github/workflows/ci.yml)
- [../../rio/scripts/validate-contracts.js](../../rio/scripts/validate-contracts.js)
- [../ipc/core-agent.md](../ipc/core-agent.md) — capability stream contract definition

## Exit Criteria

Remaining items are sequenced by dependency chain — each step unblocks or stabilizes the next:

1. ~~`unified-state.schema.json` has automated Rust-side validation that fails CI on schema drift~~ — **done** (PR #20)
2. ~~`ToolSchemaValidator` has positive and negative unit tests~~ — **done** (added inline tests in `schema.rs`)
3. ~~capability stream envelopes have standalone schemas in `contracts/`~~ — **done**: schemas added in `contracts/capability-snapshot.schema.json`, `capability-delta.schema.json`, `capability-request.schema.json`, and `contracts/schemas/callability-entry.schema.json`; Rust validation tests added in `crates/kiki-dcs/src/transport/ws.rs`
4. ~~`stream-frame.schema.json` state/telemetry payloads are constrained against their respective
   contract schemas instead of accepting any object~~ — **done**: telemetry payload uses
   `$ref` to `urn:kiki:telemetry-payload`; state payload uses discriminated `oneOf` with
   `urn:kiki:state-comms-payload` and `urn:kiki:state-delta-payload`; `kind` discriminator
   added to Rust emitters; TS consumer dispatches by `payload.kind`; Rust + TS + fixture
   validation tests added
5. ~~Rio TypeScript state types are generated from `contracts/` schemas rather than
   maintained by hand~~ — **done** (PR #24): modular codegen pipeline in `scripts/codegen/`
   generates `rio/src/contracts/generated-types.ts` from JSON Schemas via
   `json-schema-to-typescript`; 14 inline schema types promoted to `$defs` for native JSTS
   generation; GearState nullable mismatch resolved; phantom `lastSeenAt` removed;
   `--check` mode wired into CI `contract-validation` job to detect drift on every push
6. ~~`CoreStateClient.fetchFullState()` has an end-to-end integration test covering the Rust → HTTP
   → TS deserialization path~~ — **done**: Rust test `test_write_unified_state_fixture` generates
   `contracts/fixtures/unified-state-full.json` from `build_unified_state_typed()` with a
   representative `WorldModel`; CI uploads the fixture as an artifact to the
   `contract-validation` job where `validate-contracts.js` validates it against
   `unified-state.schema.json` and a TS integration test proves `normalizeUnifiedState()` +
   `buildStateContextPrompt()` consume the Rust output correctly
7. ~~speech pipeline tests execute in CI against a real or mock backend~~ — **done**: speech
   integration tests now use `workspace_root()` + `kiki_speech::resolve_model_path()` +
   `IntentCatalog::load_default()` to resolve paths correctly from the crate directory;
   Vosk model was already provisioned in CI via Git LFS; 32 tests converted from graceful
   skip to hard-fail

## Non-Goals

- rewriting existing tests or migrating to a different test framework
- enforcing coverage thresholds or introducing mutation testing
- CI performance benchmarking

## Closeout Rule

When CI covers the full workspace and contract drift is automatically detectable, retire this file.
Move any durable patterns — codegen conventions, CI job structure, fixture organization rules —
into `docs/guidelines/` or `CONTRIBUTING.md` so they outlive the roadmap item.
