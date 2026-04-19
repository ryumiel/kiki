# Dual Snapshot in CoreRuntime and WorldModel

**Status: Resolved**

Resolved by eliminating `CoreRuntime.snapshot` and consolidating to a
single authoritative write path through `WorldModel.snapshot_v2`.
`process_telemetry()` now returns the extracted `bios_map` directly,
and rule evaluation reads from `WorldModel.snapshot_v2` via a passed
reference.

See ADR-018 for the design decision.

## Original Affected Modules

- `crates/kiki-runtime/src/runtime/mod.rs`
- `crates/kiki-runtime/src/runtime/udp_task.rs`
- `crates/kiki-api/src/world_model/mod.rs`
