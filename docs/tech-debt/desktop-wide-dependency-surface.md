# Desktop Crate Wide Dependency Surface

## Status

Accepted debt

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

## Cleanup Trigger

When the Tauri command surface is next refactored, or when a new crate is added and would need yet another direct dependency from desktop.

## Priority

Low

## Related Docs

- [crates/kiki-desktop/src/README.md](../../crates/kiki-desktop/src/README.md)
- [docs/arch/overview.md](../arch/overview.md)
