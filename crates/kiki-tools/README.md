# kiki-tools

## Purpose

`kiki-tools` groups operational CLIs and support libraries that are useful for development, maintenance, and DCS or VAICOM workflows but are not part of the main desktop or headless runtime loop.

The crate is intentionally a toolbox rather than a single runtime subsystem. Crate-level docs should help a reader find the right binary or submodule quickly, while deeper workflow details stay in module-local docs.

## Main Entry Points

- `src/bin/dcs_backup.rs` — DCS script backup and restore CLI.
- `src/bin/vaicom_patcher.rs` — `dcs-patcher`, the DCS Lua patch install, status, and revert CLI.
- `src/bin/vaicom_live_test.rs` — VAICOM live-test runner and expectations loader.
- `src/bin/terrain_preset_export.rs` — terrain preset export utility.
- `src/bin/generate_catalog/main.rs` — DCS-BIOS catalog generation helper.

The Runtime-backed [`kiki-cli`](../kiki-cli/README.md) lives in its own package.

## Library Modules

- `backup/` — versioned DCS script backup and restore. See the local README and architecture doc.
- `patcher/` — DCS Lua patch detection, planning, state, backup, and file operations.
- `live_test/` — live VAICOM state capture, expectation loading, and result reporting.
- `vaicom/` — UDP protocol and state helpers shared by the binaries.
- `terrain_presets.rs` — terrain preset export helpers.

## Error Boundaries

- Backup, live-test, and patcher flows use typed errors (`ToolsError` + sub-enums).
- The `terrain-preset-export` binary uses `anyhow::Result<()>`. Other binaries (`dcs-backup`, `dcs-patcher`, `vaicom-live-test`) use `ExitCode` directly with typed error handling.
- See [docs/guidelines/error-handling.md](../../docs/guidelines/error-handling.md) for the full policy.

## Quickstart

```powershell
cargo run -p kiki-tools --bin dcs-backup -- --help
cargo test -p kiki-tools
```

## Dependencies

The tools use [kiki-core](../kiki-core/src/README.md) for application paths
and the intent catalog. [kiki-dcs](../kiki-dcs/src/vaicom/README.md) supplies
the VAICOM client, protocol and state re-exported by [the adapter](src/vaicom/mod.rs).

## Features

The default `scenario-yaml` feature enables YAML-backed VAICOM expectations.

## Related Docs

- [crates/kiki-tools/src/backup/README.md](src/backup/README.md)
- [crates/kiki-tools/src/backup/architecture.md](src/backup/architecture.md)
- [crates/kiki-tools/src/patcher/architecture.md](src/patcher/architecture.md)
- [docs/tools/dcs-backup-cli.md](../../docs/tools/dcs-backup-cli.md)
- [docs/tools/dcs-patcher-cli.md](../../docs/tools/dcs-patcher-cli.md)
- [docs/tools/vaicom-live-test.md](../../docs/tools/vaicom-live-test.md)
- [crates/kiki-dcs/src/vaicom/README.md](../kiki-dcs/src/vaicom/README.md)
