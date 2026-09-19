# ADR-018: Single BIOS Write Path via WorldModel

## Context

DCS-BIOS extraction ran twice per UDP packet: once inside
`CoreRuntime.process_telemetry()` (populating `CoreRuntime.snapshot`)
and once in `udp_task.rs` to feed `WorldModel.update_from_telemetry()`.
Phase derivation (`derive_power_state`, `update_phase_v2`) also ran
twice. This doubled per-packet CPU cost and created ambiguity about
which snapshot was authoritative.

The Lua and VAICOM telemetry paths already followed the clean
single-write pattern: they write exclusively to `WorldModel` without
touching `CoreRuntime`.

## Decision

Eliminate `CoreRuntime.snapshot` and make `WorldModel.snapshot_v2` the
single authoritative state. `process_telemetry()` returns the extracted
`HashMap<String, ControlValue>` so `udp_task.rs` can pass it to
`WorldModel.update_from_telemetry()` without a second extraction.

Rule evaluation (`evaluate_rules`) now accepts a `&ContextSnapshotV2`
parameter and reads from `WorldModel.snapshot_v2` via a reference
passed by `udp_task.rs`.

## Rationale

One extraction and state owner avoids duplicate work and removes ambiguity over
which telemetry snapshot governs downstream behavior.

## Rejected alternatives

No rejected alternatives were recorded in the source decision; this migration
does not infer any.

## Consequences

- Single extraction and derivation per packet instead of double
- `WorldModel.snapshot_v2` is the single source of truth for all
  telemetry-derived state (BIOS, Lua, VAICOM)
- Rule evaluation acquires a second lock cycle (`runtime.write()` then
  `world_model.read()`) after the main processing cycle completes;
  lock ordering (runtime → world_model) is preserved
- `CoreRuntime.get_snapshot()` is removed; all external readers use
  `WorldModel.get_snapshot_v2()`
- Clears the path for domain-scoped events, which need a single
  emission point

## Decision history

- 2026-04-20 — created — [PR #178](https://github.com/ryumiel/kiki/pull/178)
- 2026-09-19 — Restructured this record into the AFDS decision-record format — preserve its decision and history under the current documentation standard — [commit 6ff8113](https://github.com/ryumiel/kiki/commit/6ff8113ab8a5aad887245bf23a9cb1b573fdf136)
- 2026-09-19 — renamed from `adr-018-single-bios-write-path.md` — [migration commit 5b82bef](https://github.com/ryumiel/kiki/commit/5b82befc7a50c5b0e2629ac392c0fe0383843baf)
