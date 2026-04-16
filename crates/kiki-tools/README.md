# kiki-tools

## Purpose

`kiki-tools` groups operational CLIs and support libraries that are useful for development, maintenance, and DCS or VAICOM workflows but are not part of the main desktop or headless runtime loop.

The crate is intentionally a toolbox rather than a single runtime subsystem. Crate-level docs should help a reader find the right binary or submodule quickly, while deeper workflow details stay in module-local docs.

## Main Entry Points

- `src/cli/main.rs` — `kiki-cli` for runtime-backed status, recipients, intents, radio, transcript, briefing, and monitor commands plus standalone doctor, trace, replay, and config actions.
- `src/bin/dcs_backup.rs` — DCS script backup and restore CLI.
- `src/bin/vaicom_patcher.rs` — `dcs-patcher`, the DCS Lua patch install, status, and revert CLI.
- `src/bin/vaicom_live_test.rs` — VAICOM live-test runner and expectations loader.
- `src/bin/terrain_preset_export.rs` — terrain preset export utility.
- `src/bin/generate_catalog/main.rs` — DCS-BIOS catalog generation helper.

`kiki-cli` is slightly unusual: when run with no subcommand it falls back to `kiki_runtime::runtime::run(network)` rather than behaving like a pure admin tool. The `network` argument is the single `NetworkConfig` snapshot produced by `kiki_core::bootstrap::resolve_network_config()` at the process edge — see ADR-016 for the single-resolve discipline.

## Library Modules

- `backup/` — versioned DCS script backup and restore. See the local README and architecture doc.
- `patcher/` — DCS Lua patch detection, planning, state, backup, and file operations.
- `live_test/` — live VAICOM state capture, expectation loading, and result reporting.
- `vaicom/` — UDP protocol and state helpers shared by the binaries.
- `terrain_presets.rs` — terrain preset export helpers.

## Error Boundaries

- Backup, CLI, live-test, and patcher **validation** flows use typed errors (`ToolsError` + sub-enums). Broader patcher operations in `src/patcher/operations.rs` still return `Result<_, String>` — tracked as tech debt (issue [#TBD-B]).
- Binary entrypoints currently use `Box<dyn std::error::Error>`; migration to `anyhow` for log-and-die composition is tracked by issue [#TBD-C]. See [error-handling.md §3](../../docs/guidelines/error-handling.md).
- See [docs/guidelines/error-handling.md](../../docs/guidelines/error-handling.md) for the full policy.

## Quickstart

```powershell
cargo run -p kiki-tools --bin kiki-cli -- --help
cargo run -p kiki-tools --bin dcs-backup -- --help
cargo test -p kiki-tools
```

## Related Docs

- [crates/kiki-tools/src/backup/README.md](src/backup/README.md)
- [crates/kiki-tools/src/backup/architecture.md](src/backup/architecture.md)
- [crates/kiki-tools/src/patcher/architecture.md](src/patcher/architecture.md)
- [docs/tools/dcs-backup-cli.md](../../docs/tools/dcs-backup-cli.md)
- [docs/tools/dcs-patcher-cli.md](../../docs/tools/dcs-patcher-cli.md)
- [docs/tools/vaicom-live-test.md](../../docs/tools/vaicom-live-test.md)
- [crates/kiki-dcs/src/vaicom/README.md](../kiki-dcs/src/vaicom/README.md)
