# CI and Contract Confidence Roadmap

> **Status:** Complete
> **Affected areas:** `.github/workflows/`, `contracts/`, `rio/`, `crates/kiki-core/`, `crates/kiki-runtime/`, `crates/kiki-dcs/`

## Goal

Ensure CI exercises all workspace crates on every merge and that cross-module contracts between
Core and Rio are validated automatically, so regressions in untested code paths are caught before
they affect real missions.

## Why This Is A Roadmap Item

The contract layer needed more than workspace test coverage: unified-state validation, capability
stream schemas, stream-frame constraints, generated Rio state types, cross-language fixture checks,
and speech integration coverage all crossed module boundaries.

## Current Status

Complete. Durable validation conventions now live in the owning contract, CI, IPC, and contributor
docs:

- workspace Rust tests run in CI
- tool schemas, unified state, capability streams, stream frames, and generated Rio state types are
  covered by contract validation
- cross-language fixtures exercise Core serialization and Rio consumption
- speech integration tests execute through the deterministic validation path

## Pilot-Visible Outcomes

- regressions in speech, comms, VR, and telemetry processing are caught at the merge gate
- contract changes between Core and Rio fail validation rather than causing silent runtime drift
- schema ownership is clear enough for future telemetry, provider voice, and VR work to build on it

## Technical Enablers

Delivered enablers now owned elsewhere:

- contract schemas and fixtures in [../../contracts/](../../contracts/)
- generated TypeScript contract types and validation commands in [../arch/contracts.md](../arch/contracts.md)
- validation workflow expectations in [../../CONTRIBUTING.md](../../CONTRIBUTING.md)
- IPC contract narratives in [../ipc/core-rio.md](../ipc/core-rio.md)

## Key Risks / Unknowns

No active roadmap risks remain. Future contract gaps should be documented in the owning contract or
tech-debt docs instead of reopening this roadmap item.

## Dependencies

- [../../contracts/](../../contracts/)
- [../../.github/workflows/ci.yml](../../.github/workflows/ci.yml)
- [../arch/contracts.md](../arch/contracts.md)
- [../ipc/core-rio.md](../ipc/core-rio.md)

## Exit Criteria

Complete:

- workspace tests run in CI
- unified-state and stream-frame schema drift is mechanically checked
- capability stream envelopes are first-class contract artifacts
- Rio TypeScript state types are generated from contracts
- Core-to-Rio fixture validation covers representative unified state
- speech pipeline tests execute in CI

## Non-Goals

- enforcing coverage thresholds or introducing mutation testing
- CI performance benchmarking

## Closeout Rule

No further progress should be tracked here. Update the owning contract, CI, IPC, or contributor docs
when validation behavior changes.
