# Hardcoded Aircraft Name ~~and DCS-BIOS JSON Path~~

## Affected Modules

- `crates/kiki-runtime/src/runtime/mod.rs`
- `crates/kiki-dcs/src/dcs_bios/replay.rs`

## Current Status

**JSON path resolution: RESOLVED** (PR #59). The DCS-BIOS JSON directory
is now resolved at runtime via a settings/env cascade in
`kiki_dcs::dcs_bios::resolve::resolve_dcs_bios_dir`:

1. Explicit `DcsSettings.saved_games_path` override from user config.
2. `USERPROFILE`-based auto-detection of DCS Saved Games directories.
3. `None` fallback with `warn!()` — no longer silent.

**Hardcoded aircraft name: OPEN.** `CoreRuntime::new()` still hardcodes
`"F-14B"` as the aircraft name passed to `IngestCoordinator::for_aircraft`.

## Impact (remaining)

The hardcoded `"F-14B"` means BIOS control definitions are only loaded
for the F-14B. When multi-aircraft support is needed, the aircraft must
be detected at runtime.

## Observed Failure Mode (historical)

In April 2026 the now-fixed JSON path issue showed up in Kiki Desktop as:

- `dcs_bios` transport reported as connected and its epoch advanced.
- The Core State Inspector still showed an empty `bios` object.
- Desktop therefore rendered no BIOS data even though DCS and the F-14B
   mission were running.

The key distinction is that transport health stayed green while the
control catalog was empty, so this presented as "BIOS connected but no
data" rather than an obvious ingest outage.

## Why It Exists

The F-14B is currently the only supported aircraft. The generic loader
architecture supports any aircraft, but runtime aircraft selection was
deferred to keep PR #56 focused on the core telemetry pipeline.

## Suggested Cleanup Direction

1. Detect the aircraft at runtime via `_ACFT_NAME` from the DCS-BIOS
   MetadataStart memory region, and load the appropriate controls
   dynamically.
2. ~~Resolve the JSON directory via `KIKI_DATA_DIR` environment variable
   or app config paths rather than a relative path.~~ *(Done in PR #59.)*
3. ~~Surface a clear error or health status when controls fail to load,
   rather than silently falling back to empty controls.~~ *(Done in PR #59 —
   `warn!()` messages now emitted for all failure paths.)*
4. Keep the Desktop/Core health view able to distinguish "transport is
   connected" from "control catalog failed to load" so the inspector can
   point at the real cause.

## Cleanup Trigger

When multi-aircraft support is implemented.

## Priority

Low (reduced from Medium — the critical silent-failure path is resolved)

## Related Docs

- [DCS data source implementation](../arch/dcs-data-source-implementation.md)

## Related Findings

The same April 2026 investigation also confirmed a separate Lua-side
issue: `KikiExport.lua` was not being installed and chain-loaded by the
canonical DCS patch flow. That is a patcher/install concern rather than
the BIOS catalog debt described here.
