# Elevated Helper Testability Gap

## Status

Accepted debt

## Affected Modules

- `crates/kiki-elevated-helper`
- Windows-only install and restore workflow

## Impact

`kiki-elevated-helper` is difficult to test automatically because the binary
embeds a `RequireAdministrator` manifest and performs its real work directly in
`main.rs`. On Windows, `cargo test -p kiki-elevated-helper` cannot launch the
test binary without elevation (`os error 740`), so the crate is effectively
excluded from normal non-elevated workspace test runs.

That leaves the helper with a manual validation path only, even though it
touches privileged filesystem locations and the Windows registry. The gap
reduces confidence in refactors and makes regression detection slower for a
high-scrutiny area.

## Why It Exists

The helper was intentionally kept small and privilege-focused: one elevated
binary that resolves DCS paths, reads patch files, writes Saved Games scripts,
and restores backups. That kept the initial implementation simple, but it also
collapsed privileged process startup, registry lookup, path resolution, and
file mutation into one non-unit-testable surface.

## Suggested Cleanup Direction

- Extract the core install and restore logic into a normal library module that
  does not require an elevated process to execute.
- Keep the elevated binary as a thin wrapper that parses CLI arguments, invokes
  the library, and reports results.
- Introduce narrow abstractions for filesystem and registry access so unit
  tests can exercise path resolution, backup behavior, missing-path handling,
  and patch composition without touching real DCS locations.
- Add fast unit tests for the extracted library logic and reserve a small
  manual or elevated integration check for the true end-to-end privilege path.

## Cleanup Trigger

Address this when changing the elevated helper behavior, expanding the install
or restore workflow, or when CI or local validation needs to include this crate
in a normal automated Rust test pass.

## Priority

Medium

## Related Docs

- [crates/kiki-elevated-helper/src/main.rs](../../crates/kiki-elevated-helper/src/main.rs)
- [docs/guidelines/review-domain.md](../guidelines/review-domain.md)
- [docs/roadmap/README.md](../roadmap/README.md)
