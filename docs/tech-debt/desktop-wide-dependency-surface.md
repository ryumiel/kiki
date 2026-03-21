# Desktop Crate Wide Dependency Surface

## Status

Resolved

## Affected Modules

- `crates/kiki-desktop/Cargo.toml`

## Impact

`kiki-desktop` depends directly on 7 internal crates (`kiki-core`, `kiki-speech`, `kiki-api`, `kiki-dcs`, `kiki-runtime`, `kiki-tools`, plus `kiki-vr` on Windows), even though `kiki-runtime` already depends on most of them. This creates a wide coupling surface where the thin Tauri shell crate has direct access to internals of every subsystem. Changes to any Tier 1 crate's public API can require updates in both `kiki-runtime` and `kiki-desktop`.

## Why It Exists

Tauri command wrappers in `kiki-desktop` need type re-exports from each crate for argument and return types. The simplest approach was to add direct dependencies rather than re-exporting types through `kiki-runtime`.

## Suggested Cleanup Direction

1. Have `kiki-runtime` re-export the types that desktop command wrappers need:
   ```rust
   // kiki-runtime/src/lib.rs
   pub use kiki_core::types::{UnifiedState, FlightPhase};
   pub use kiki_speech::SpeechHandle;
   ```
2. Remove direct `kiki-core`, `kiki-speech`, `kiki-api`, `kiki-dcs` dependencies from `kiki-desktop/Cargo.toml`.
3. Keep only `kiki-runtime` (and `kiki-vr` on Windows) as direct dependencies.

This reduces the desktop crate's dependency surface from 7 to 2 internal crates.

## Resolution

Resolved by adding `pub use` re-exports in `kiki-runtime/src/lib.rs` and
updating `kiki-desktop` imports to use `kiki_runtime::` paths.

- Removed direct deps: `kiki-core`, `kiki-speech`, `kiki-api`, `kiki-dcs`
- Retained: `kiki-runtime`, `kiki-tools`, `kiki-vr` (Windows-only)
- Result: 7 → 3 internal crate dependencies

`kiki-tools` is retained because it depends on `kiki-runtime` (re-exporting
would create a circular dependency) and because its `patcher` module has zero
internal crate dependencies — no transitive coupling.

## Related Docs

- [crates/kiki-desktop/src/README.md](../../crates/kiki-desktop/src/README.md)
- [docs/arch/overview.md](../arch/overview.md)
