# Hardcoded Aircraft Name and DCS-BIOS JSON Path

## Affected Modules

- `crates/kiki-runtime/src/runtime/mod.rs`
- `crates/kiki-dcs/src/dcs_bios/replay.rs`

## Impact

`CoreRuntime::new()` hardcodes `"F-14B"` as the aircraft name and uses
a relative path (`third_party/dcs-bios/Scripts/DCS-BIOS/doc/json`) for
the DCS-BIOS JSON directory. If the binary is launched from a directory
other than the repo root (e.g., a Tauri app bundle), the path resolution
fails silently and falls back to empty controls, disabling all BIOS
extraction with no visible error.

## Why It Exists

The F-14B is currently the only supported aircraft. The generic loader
architecture supports any aircraft, but runtime aircraft selection and
path configuration were deferred to keep PR #56 focused on the core
telemetry pipeline.

## Suggested Cleanup Direction

1. Detect the aircraft at runtime via `_ACFT_NAME` from the DCS-BIOS
   MetadataStart memory region, and load the appropriate controls
   dynamically.
2. Resolve the JSON directory via `KIKI_DATA_DIR` environment variable
   or app config paths rather than a relative path.
3. Surface a clear error or health status when controls fail to load,
   rather than silently falling back to empty controls.

## Cleanup Trigger

When multi-aircraft support is implemented, or when the Tauri app
bundle is distributed to users (production path differs from dev).

## Priority

Medium

## Related Docs

- [DCS data source implementation](../arch/dcs-data-source-implementation.md)
