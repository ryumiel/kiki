# Desktop Crate Wide Dependency Surface

## Status

Resolved

## Affected Modules

- `crates/kiki-desktop/Cargo.toml`

## Impact (historical)

`kiki-desktop` previously depended directly on 7 internal crates (`kiki-core`,
`kiki-speech`, `kiki-api`, `kiki-dcs`, `kiki-runtime`, `kiki-tools`, plus
`kiki-vr` on Windows), even though `kiki-runtime` already depends on most of
them. This created a wide coupling surface where the thin Tauri shell crate had
direct access to internals of every subsystem.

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
