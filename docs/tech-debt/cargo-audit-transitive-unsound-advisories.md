# Cargo Audit Transitive Unsound Advisories

## Affected Modules

- `.github/workflows/ci.yml`
- `.cargo/audit.toml`
- `crates/kiki-desktop`
- `crates/kiki-runtime`
- `crates/kiki-dcs`

## Impact

`cargo audit` can fail CI on dependency advisories that are currently inherited
through upstream Tauri/Wry and WebSocket stacks rather than through code we
control directly. That blocks otherwise-valid PRs, including lockfile-only
cleanup, until the audit policy is made explicit.

## Why It Exists

As of April 22, 2026, the workspace resolves:

- `glib 0.18.5` via Linux-only GTK/WebKit crates pulled in by Tauri/Wry
- `rand 0.7.3` and `rand 0.8.5` via transitive Tauri tooling and
  `tungstenite`

`cargo audit` flags these as `RUSTSEC-2024-0429` and `RUSTSEC-2026-0097`.
Those advisories are upstream and transitive in the current graph, and the
patch line is not available through a small local change without a broader
dependency upgrade.

## Suggested Cleanup Direction

- Upgrade the Tauri/Wry dependency stack when it pulls in fixed GTK/glib and
  related HTML parsing crates.
- Upgrade the WebSocket stack when a compatible `tungstenite`/`tokio-tungstenite`
  release removes the flagged `rand` path.
- Remove the matching ignores from `.cargo/audit.toml` as each advisory becomes
  unnecessary.

## Cleanup Trigger

Address this debt the next time we do a planned Tauri/Wry or WebSocket
dependency refresh, or immediately when upstream releases make these advisory
paths removable without a larger platform migration.

## Priority

Medium

## Related Docs

- [CI workflow](../../.github/workflows/ci.yml)
- [Dependency Audit Guideline](../guidelines/dependency-audit-guideline.md)
- [PR Title and Description Guideline](../guidelines/pr-guideline.md)
