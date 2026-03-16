# Unstructured Error Types Roadmap

> **Status:** Active follow-through
> **Affected areas:** `crates/kiki-core/`, `crates/kiki-speech/`, `crates/kiki-dcs/`, `crates/kiki-api/`, `crates/kiki-runtime/`, `desktop/`, `crates/kiki-tools/`, `crates/kiki-elevated-helper/`, `crates/kiki-headless/`

## Goal

Replace stringly-typed error propagation across the workspace with structured error types so that
error paths are machine-inspectable, testable, and meaningful to callers without parsing strings.

## Why This Is A Roadmap Item

The workspace currently has 215 `Result<_, String>` return types across 55 files and 49
`Box<dyn Error>` across 24 files, with zero use of `thiserror` or `anyhow`. This is not a
single-crate problem - it is workspace-wide and affects every crate in the call stack. Callers
cannot programmatically distinguish error categories, tests cannot assert on error variants, and
the Agent Service cannot surface structured failure reasons to the operator. Any future work on
diagnostics, retry logic, or operator-visible error reporting depends on error types being
structured at the point of origin.

## Current Status

Phases 1 through 5 are complete on `main`. This Phase 6 branch/PR completes the `kiki-tools`
and leaf-crate portion of the migration.

- `kiki-core` exposes `CoreError` and no longer uses `Result<_, String>` in its catalog or
  config validation surfaces.
- `kiki-speech` and `kiki-dcs` expose typed crate errors and propagate them through recognizer,
  VAICOM, transport, replay, and grammar flows.
- `kiki-runtime` uses typed runtime and wiring errors instead of `Box<dyn Error>` at interior
  bootstrap boundaries.
- `kiki-desktop` keeps `String` only at the Tauri boundary as a presentation shim over
  structured upstream errors.
- In this Phase 6 branch/PR, `kiki-tools` now uses `ToolsError` with focused sub-enums for
  backup, CLI, live-test, and patcher validation paths; `kiki-elevated-helper` uses a small
  `ElevatedError`; and `kiki-headless` intentionally keeps `Box<dyn Error>` only on `main()`.

The remaining planned cleanup is Phase 7 in `kiki-api`: convert the hand-rolled
`SubscriptionError` to `thiserror`.

Migration order (dependency-safe):

1. `kiki-core` - completed
2. `kiki-speech` and `kiki-dcs` - completed
3. `kiki-api` - remaining
4. `kiki-runtime` - completed
5. `kiki-desktop` - completed
6. `kiki-tools` + leaf crates - in this Phase 6 branch/PR

## Pilot-Visible Outcomes

When this roadmap item closes:

- failures surfaced to the operator are categorized rather than freeform strings
- error paths are testable with variant-level assertions rather than substring matching
- structured errors can be serialized and included in health or debug responses where useful

## Technical Enablers

- `thiserror` (or equivalent) added to each crate in migration order as errors are structured
- `Result<_, String>` return types replaced with typed error enums at public and internal
  boundaries, starting from `kiki-core`
- `Box<dyn Error>` replaced with concrete or `anyhow::Error` types where full erasure is
  genuinely appropriate
- existing tests updated to assert on error variants rather than string content

## Key Risks / Unknowns

- `kiki-core` error types become part of the contract seen by all downstream crates; getting
  the granularity right before downstream crates depend on them matters for later refactor cost
- the migration touches many files across the workspace; without careful sequencing it can
  produce a large number of intermediate compilation failures
- some `Box<dyn Error>` sites may be consuming third-party errors that resist structured wrapping
  without an intermediate wrapper type

## Dependencies

- [../tech-debt/README.md](../tech-debt/README.md) - originated as tech debt before promotion
- [../arch/overview.md](../arch/overview.md) - crate dependency graph governs migration order

## Exit Criteria

- zero `Result<_, String>` in public function signatures across the workspace
- zero untyped `Box<dyn Error>` where a typed variant is feasible; any remaining erasure is
  explicitly documented
- `thiserror` or `anyhow` is present in each migrated crate's `Cargo.toml`
- error variant tests exist for the major failure paths in `kiki-core`
- this roadmap item no longer carries implementation detail that belongs in module docs

## Non-Goals

- introducing a unified cross-crate error enum or global error hierarchy
- migrating CLI tool output formatting or user-facing message text as part of this pass
- adding `tracing` instrumentation to error sites (that belongs to Operational Infrastructure
  Maturity)

## Closeout Rule

When the migration is complete, move any durable error-design conventions into
`docs/guidelines/` or the relevant module docs, then delete or reduce this file so it only
reflects any still-open follow-up work.
