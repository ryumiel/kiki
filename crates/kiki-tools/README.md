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

Standalone tuning commands send catalogued PROXY actions directly to VAICOM:

```powershell
cargo run --bin kiki-cli -- vaicom jester tune-radio 5
cargo run --bin kiki-cli -- vaicom jester tune-tacan 63
cargo run --bin kiki-cli -- vaicom jester tune-tacan 8 --mode A --band Y
cargo run --bin kiki-cli -- vaicom jester tune-tacan 8 --aa --band Y
```

`tune-radio` accepts preset channels 1–30, not MHz frequencies. `tune-tacan`
accepts channels 1–126. `--mode T` selects T/R (default); `--mode A` or `--aa`
selects A/A. `--band X` is the default; `--band Y` selects Y. Existing `--aa`
behavior takes precedence over a valid T/A mode selection. Invalid channels,
modes or bands are rejected before transport creation or sending.

The [shared encoder](../kiki-dcs/src/vaicom/jester/tuning.rs) supplies numeric
values for CLI and runtime paths. The CLI reports a sent request, which does
not confirm DCS acceptance. Normal voice requests retain Core eligibility gates
and require explicit band/mode fields; see the [Jester behavior spec](../../docs/specs/comms-intents/flight-ground-jester-jtac.md#jester-channel-tuning).
