# CI and Contract Confidence Roadmap

> **Status:** Planned
> **Affected areas:** `.github/workflows/`, `contracts/`, `rio/`, `crates/kiki-core/`, `crates/kiki-runtime/`, `crates/kiki-dcs/`

## Goal

Ensure CI exercises all workspace crates on every merge and that cross-module contracts between
Core and the Agent Service are validated automatically, so regressions in untested code paths are
caught before they affect real missions.

## Why This Is A Roadmap Item

CI currently builds and tests only one of eleven Rust crates. The remaining workspace — VAICOM
protocol handling, PTT event loop concurrency, audio mixing, VR pipeline integration, world model
logic, and more — runs only when a developer manually invokes `cargo test --workspace`. That is
roughly 1,390 of 1,560 Rust tests that are invisible to the merge gate.

The contract layer has a similar gap. Binary wire fixtures are already shared between Rust and
TypeScript test suites, which is the right pattern. But the unified-state schema — the largest
and most important cross-module schema — has no automated drift detection. TypeScript types for
state structures in the Agent Service are hand-maintained against `contracts/` rather than
generated from them, and the capability stream envelope types have no standalone schema at all.

Any future work on telemetry expansion, the provider voice path, or VR improvements assumes these
code paths are sound. Without CI coverage and contract drift detection, they are not, and the cost
of a silent regression compounds as the system grows.

## Current Status

Today's CI picture:

- the `rust-core-tests` job runs `cargo test -p kiki-core` only; clippy covers all workspace
  crates for static analysis but not test execution
- TypeScript tests (~300) run in CI and the `validate-contracts.js` script runs against the
  `contracts/` directory on every push
- binary wire contract fixtures in `contracts/fixtures/` are consumed by both Rust and TypeScript
  test suites — this is the established exemplary pattern for cross-language contract testing
- `unified-state.schema.json` (9.3 KB, the schema with the widest usage) has no automated
  validation that its shape matches Rust structs or TypeScript types
- TypeScript state types in `rio/src/core/state-client.ts` are hand-maintained rather than
  generated from `contracts/` schemas
- capability stream envelope types (`CapabilitySnapshot`, `CapabilityDelta`, `CapabilityRequest`)
  are code-only with no standalone schema in `contracts/`
- `ToolSchemaValidator` in `crates/kiki-core/src/contracts/schema.rs` loads and compiles tool
  schemas at runtime but has no unit tests covering valid or invalid payloads
- 32 speech integration tests in `crates/kiki-runtime/tests/speech_integration.rs` silently skip
  when a Vosk model is absent and never execute in CI

## Pilot-Visible Outcomes

When this roadmap item closes:

- regressions in speech, comms, VR, and telemetry processing are caught at the merge gate, not
  discovered after a mission failure
- contract changes between Core and the Agent Service fail CI rather than causing silent
  deserialization errors at runtime
- the system can be trusted not to silently accumulate schema drift between what Core serializes
  and what the Agent Service deserializes

## Technical Enablers

- CI expanded to run `cargo test --workspace`, or equivalent parallel per-crate jobs, so all
  crates with tests participate in the merge gate
- a Rust-side test that serializes a representative `WorldModel` or `UnifiedState` to JSON and
  validates the output against `unified-state.schema.json`, using the same fixture-based pattern
  already established in `contracts/fixtures/`
- standalone schemas for capability stream envelopes (`CapabilitySnapshot`, `CapabilityDelta`,
  `CapabilityRequest`) added to `contracts/`, making them first-class contract artifacts
- TypeScript type generation for Agent Service state types driven from `contracts/` schemas,
  consistent with the existing intent and blocked-reason codegen pattern in `rio/`
- unit tests for `ToolSchemaValidator` covering known-good and known-bad payloads, making the
  runtime schema compiler observable through the test suite
- speech integration tests running in CI, either by provisioning the required Vosk model or by
  standing up a parallel `MockBackend` test suite that exercises the same code paths without a
  real model present

## Key Risks / Unknowns

- expanding to `cargo test --workspace` may surface pre-existing test failures in crates that
  have not been exercised in CI; those failures need triage before the full workspace gate can
  go green
- generating TypeScript types from JSON schemas requires selecting a codegen tool and integrating
  it into the existing `rio/` build pipeline without disrupting the current Agent Service build
- running speech integration tests against a real Vosk model in CI requires either downloading a
  ~50 MB model on each run or caching it as an LFS asset, both of which add CI complexity

## Dependencies

- [../../contracts/](../../contracts/) — authoritative schema directory and fixture pattern
- [../../.github/workflows/ci.yml](../../.github/workflows/ci.yml)
- [../../rio/scripts/validate-contracts.js](../../rio/scripts/validate-contracts.js)
- [../ipc/core-agent.md](../ipc/core-agent.md) — capability stream contract definition

## Exit Criteria

- CI runs `cargo test` for all workspace crates that have tests, and every such crate is green on
  the merge gate
- `unified-state.schema.json` has automated Rust-side validation that fails CI on schema drift
- capability stream envelopes have standalone schemas in `contracts/`
- Agent Service TypeScript state types are generated from `contracts/` schemas rather than
  maintained by hand
- `ToolSchemaValidator` has positive and negative unit tests
- speech pipeline tests execute in CI against a real or mock backend

## Non-Goals

- rewriting existing tests or migrating to a different test framework
- enforcing coverage thresholds or introducing mutation testing
- CI performance benchmarking

## Closeout Rule

When CI covers the full workspace and contract drift is automatically detectable, retire this file.
Move any durable patterns — codegen conventions, CI job structure, fixture organization rules —
into `docs/guidelines/` or `CONTRIBUTING.md` so they outlive the roadmap item.
