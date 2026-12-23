# Hardcoded Aircraft Name

## Affected Modules

- [Runtime construction](../../crates/kiki-runtime/src/runtime/mod.rs)
- [Runtime startup](../../crates/kiki-runtime/src/runtime/startup.rs)
- `crates/kiki-dcs/src/dcs_bios/`

## Impact

`CoreRuntime::new()` still passes `"F-14B"` to `IngestCoordinator::for_aircraft`, so BIOS control
definitions are loaded for the F-14B at runtime. `CoreRuntime::start_core` also passes
`"F-14B"` to `StreamBroadcaster::new` and `DcsControlCatalog::for_aircraft`, using the
controls loaded by ingest to build the catalog. The generic aircraft definition and loader
architecture exists, but runtime aircraft selection is not yet data-driven.

## Why It Exists

The F-14B is currently the only supported aircraft. Runtime aircraft detection was deferred while
the telemetry pipeline and per-aircraft contract structure were established.

## Suggested Cleanup Direction

Detect the aircraft at runtime via `_ACFT_NAME` from the DCS-BIOS metadata region or another
authoritative world-model source, then load the appropriate aircraft controls and gauge LUTs through
the existing aircraft definition path.

Keep desktop and Core health views able to distinguish transport connectivity from aircraft/control
catalog load failures so operators can diagnose "connected but no data" scenarios.

## Cleanup Trigger

When adding or validating a second aircraft type.

## Priority

Low

## Related Docs

- [DCS data source implementation](../arch/dcs-data-source-implementation.md)
- [ADR-009: Aircraft Data Architecture](../adr/aircraft-data-architecture.md)
