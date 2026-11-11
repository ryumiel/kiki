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

`kiki-cli` is slightly unusual: when run with no subcommand it falls back to `kiki_runtime::runtime::run(network)` rather than behaving like a pure admin tool. The `network` argument is the single `NetworkConfig` snapshot produced by `kiki_core::bootstrap::resolve_network_config()` at the process edge — see [ADR-016](../../docs/adr/network-configuration-resolution.md) for the single-resolve discipline.

## Configuration CLI custody

`kiki-cli config set --offline <key> <value>` explicitly acquires exclusive
configuration-root ownership and uses the runtime owner without starting DCS.
It rejects a live owner, stale/invalid resource or failed persistence. A plain
`config set` requires the live Integration adapter; until that binding is present
it reports unavailable and never falls back to direct writes.

`config get` and `config list` inspect persisted settings while the writer is
running. They can read supported older settings without converting them and
label defaults when the settings file is absent. Invalid or unsafe settings
are unavailable. The list can still show readable environment entries, with
secrets shown by presence only. See
[configuration semantics](../../docs/specs/application-roles-and-lifecycle.md#app-02--one-configuration-authority)
for application/restart results and aircraft-format downgrade limits. The CLI
prints saved status separately from application/restart state.
`cargo test -p kiki-tools --test configuration_owner` exercises the actual CLI
process, exclusive offline admission and refusal to bypass a live owner.

## Library Modules

- `backup/` — versioned DCS script backup and restore. See the local README and architecture doc.
- `patcher/` — DCS Lua patch detection, planning, state, backup, and file operations.
- `live_test/` — live VAICOM state capture, expectation loading, and result reporting.
- `vaicom/` — UDP protocol and state helpers shared by the binaries.
- `terrain_presets.rs` — terrain preset export helpers.

## Error Boundaries

- Backup, CLI, live-test, and patcher flows use typed errors (`ToolsError` + sub-enums).
- Log-and-die binary entrypoints (`kiki-cli`, `terrain_preset_export`) use `anyhow::Result<()>`. Other binaries (`dcs-backup`, `dcs-patcher`, `vaicom-live-test`) use `ExitCode` directly with typed error handling.
- See [docs/guidelines/error-handling.md](../../docs/guidelines/error-handling.md) for the full policy.

## Quickstart

```powershell
cargo run -p kiki-tools --bin kiki-cli -- --help
cargo run -p kiki-tools --bin dcs-backup -- --help
cargo test -p kiki-tools
```

## Runtime features

Normal tools builds enable `scenario-yaml`, `audio-hardware`, `gamepad` and
`vosk-recognition`. The last three forward to the corresponding
`kiki-runtime` features. The runtime dependency disables its implicit defaults,
so selecting tools with `--no-default-features` also omits those hardware
capabilities unless another selected package enables them.

```bash
cargo build --locked -p kiki-tools --bin kiki-cli --no-default-features
cargo build --locked -p kiki-tools --bin kiki-cli --no-default-features --features kiki-tools/vosk-recognition
```

The first command builds the CLI without audio hardware, gamepad or Vosk; the
second enables Vosk alone. Default builds retain all three capabilities and
scenario YAML support. Cargo feature labels differ from the old implicit
runtime-default selection, so compiler evidence must match the current
manifest even when the enabled capabilities are unchanged. See the
[portable validation guide](../../docs/getting-started.md#portable-rust-feature-selection).

## Related Docs

- [crates/kiki-tools/src/backup/README.md](src/backup/README.md)
- [crates/kiki-tools/src/backup/architecture.md](src/backup/architecture.md)
- [crates/kiki-tools/src/patcher/architecture.md](src/patcher/architecture.md)
- [docs/tools/dcs-backup-cli.md](../../docs/tools/dcs-backup-cli.md)
- [docs/tools/dcs-patcher-cli.md](../../docs/tools/dcs-patcher-cli.md)
- [docs/tools/vaicom-live-test.md](../../docs/tools/vaicom-live-test.md)
- [crates/kiki-dcs/src/vaicom/README.md](../kiki-dcs/src/vaicom/README.md)


## Jester channel tuning

Operator preconditions, examples, verification and recovery live in the
[Jester tuning CLI runbook](../../docs/tools/kiki-cli-jester-tuning.md).
[Clap definitions](src/cli/vaicom.rs) and command help own flags and defaults.

The CLI and Core runtime reuse the
[shared numeric encoder](../kiki-dcs/src/vaicom/jester/tuning.rs) and aircraft
catalog. Standalone CLI commands send directly to VAICOM; normal voice requests
retain Core eligibility and serial queue admission.
