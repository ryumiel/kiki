# Elevated Helper Testability Gap

## Affected Modules

- `crates/kiki-elevated-helper`
- Windows-only install and restore workflow

## Impact

`kiki-elevated-helper` is difficult to test automatically because the binary
embeds a `RequireAdministrator` manifest and performs its real work directly in
`main.rs`. On Windows, `cargo test -p kiki-elevated-helper` cannot launch the
test binary without elevation (`os error 740`), so the crate is effectively
excluded from normal non-elevated workspace test runs.

That leaves the helper with a manual validation path only and keeps the patch
workflow split across an elevated helper crate and a separate patcher module.
The gap reduces confidence in refactors and makes regression detection slower
for a high-scrutiny area.

## Why It Exists

The helper was intentionally kept small and privilege-focused: one elevated
binary that resolves DCS paths, reads patch files, writes scripts, and restores
backups. That kept the initial implementation simple, but it also collapsed
privileged process startup, registry lookup, path resolution, and file mutation
into one non-unit-testable surface.

## Suggested Cleanup Direction

- Consolidate patch install, status, backup ownership, and revert behavior into
  `kiki-tools::patcher` and the planned `dcs-patcher` CLI described in
  [crates/kiki-tools/src/patcher/architecture.md](../../crates/kiki-tools/src/patcher/architecture.md).
- Keep detection and status non-elevated; elevate only the write phase when the
  computed patch plan touches protected DCS install paths.
- Replace revert-from-`Orig.Core.*` with exact Kiki-owned backups stored under a
  dedicated app-data subtree, with installation-scoped state, per-file hashes,
  atomic state updates, and interrupted-operation recovery.
- Add fast unit and tempdir-backed tests for detection, planning, backup, and
  transaction recovery, then retire `crates/kiki-elevated-helper` once the
  replacement path is in place.

## Cleanup Trigger

Address this as part of the `dcs-patcher` consolidation work. The debt is not
resolved yet; it remains open until the new patcher transaction model exists,
tests cover the replacement logic, and `crates/kiki-elevated-helper` is removed.

## Priority

Medium

## Related Docs

- [crates/kiki-elevated-helper/src/main.rs](../../crates/kiki-elevated-helper/src/main.rs)
- [crates/kiki-tools/src/patcher/architecture.md](../../crates/kiki-tools/src/patcher/architecture.md)
- [docs/tools/vaicom-patcher-cli.md](../tools/vaicom-patcher-cli.md)
- [docs/guidelines/review-domain.md](../guidelines/review-domain.md)
- [docs/roadmap/README.md](../roadmap/README.md)
