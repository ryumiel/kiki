# Dual Snapshot in CoreRuntime and WorldModel

## Affected Modules

- `crates/kiki-runtime/src/runtime/mod.rs`
- `crates/kiki-runtime/src/runtime/udp_task.rs`
- `crates/kiki-api/src/world_model/mod.rs`

## Impact

Every DCS-BIOS UDP packet triggers the BIOS extraction and phase
derivation pipeline twice: once in `CoreRuntime.process_telemetry()`
(updating `CoreRuntime.snapshot`) and again in
`WorldModel.update_from_telemetry()`. The `udp_task` also calls
`extract_bios_map()` a second time to pass the map to WorldModel.
This doubles per-packet CPU and allocation cost for HashMap cloning.

## Why It Exists

The dual-snapshot architecture predates the rearchitecture. CoreRuntime
maintains its own `ContextSnapshotV2` for rule evaluation, while
WorldModel maintains a separate one for the HTTP API and SSE stream.
Consolidating them was out of scope for the telemetry rearchitecture
(PR #56).

## Suggested Cleanup Direction

1. Have `process_telemetry()` return the extracted `bios_map` so
   `udp_task` does not need to call `extract_bios_map()` again.
2. Evaluate whether `CoreRuntime.snapshot` can be removed entirely,
   with rule evaluation reading from `WorldModel.snapshot_v2` instead.
3. If both snapshots are needed, share the extraction result rather
   than cloning the HashMap twice.

## Cleanup Trigger

When per-packet performance becomes measurable overhead, or when the
runtime architecture is simplified for multi-aircraft support.

## Priority

Low

## Related Docs

- [API layer WorldModel coupling](api-worldmodel-coupling.md)
