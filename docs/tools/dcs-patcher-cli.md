# dcs-patcher CLI

This document is the runbook for the `dcs-patcher` CLI backed by
`kiki-tools::patcher`.

## Current Status

The owning architecture is documented in
[crates/kiki-tools/src/patcher/architecture.md](../../crates/kiki-tools/src/patcher/architecture.md).

## Purpose

`dcs-patcher` is the durable DCS Lua patch manager for Kiki. Its role is to:

- detect a DCS installation and matching Saved Games location
- report patch status without requiring elevation
- apply the managed patch set persistently
- revert using exact Kiki-owned backups of the live files
- recover safely from interrupted patch transactions

The CLI scope is broader than the older VAICOM-specific name while still
remaining specific to DCS patch management.

## Prerequisites

1. **VAICOM-Community source is available locally**

   Expected layouts include the documented repo submodule:

   ```text
   third_party/VAICOM-Community/
   ```

   If the submodule is missing, initialize it with:

   ```powershell
   git submodule update --init --recursive
   ```

2. **DCS World is not running during apply or revert**

3. **Write operations may require elevation**

   Status and detection are intended to remain non-elevated. Apply and revert
   are expected to self-elevate only when the computed operation plan touches
   protected paths under the DCS installation root.

## Command Model

The target command shape is:

```text
dcs-patcher [OPTIONS] <COMMAND>

Commands:
  status    Inspect current patch state without modifying files
  apply     Apply the managed DCS patch set
  revert    Revert using exact Kiki-owned backups
```

Top-level options are global. They may appear either before or after the
subcommand. For example, these forms are equivalent:

```powershell
dcs-patcher --vaicom-source .\third_party\VAICOM-Community -v status
dcs-patcher status --vaicom-source .\third_party\VAICOM-Community -v
```

## Behavior

### Status

- runs non-elevated
- reports installation-level status plus per-file diagnostics

Status exit codes are intentional:

- exit `0` for `Vanilla` and `Patched`
- exit `1` for `Partial`, `Drifted`, `UnmanagedPatched`, `Preparing`, and
  `Unknown`

This makes `status` suitable for scripting when a non-healthy patch state
should fail the calling workflow.

### Apply

- resolves install paths and patch inputs
- performs a non-elevated safety preflight before any UAC prompt or write phase
- computes whether elevation is required from the plan
- captures exact backups before modifying any file
- uses transaction state so interrupted operations can be recovered safely

If the current installation is already partially patched, unmanaged, drifted,
or otherwise not safe to adopt, `apply` refuses before elevation instead of
prompting for UAC and failing later.

### Revert

- uses Kiki-owned backups as the only rollback source
- removes files that did not exist before patching
- refuses unsafe rollback when the live install no longer matches recorded
  expectations

### Unmanaged Patched Installs

- `status` reports `UnmanagedPatched` when patch signatures exist without
  Kiki-owned state
- `apply` refuses blind adoption by default
- `revert` refuses because no Kiki-managed restore baseline exists

## Detection Notes

### VAICOM source autodetection

If `--vaicom-source` is omitted, `dcs-patcher` looks for a VAICOM-Community
repo root that contains `VAICOM/Resources/Files`.

Current candidate roots include:

- the repo submodule location under `third_party/VAICOM-Community`
- a sibling `VAICOM-Community` directory near the current working directory
- `D:\workspace\VAICOM-Community`
- `C:\VAICOM-Community`

Use `status -v` to print the resolved DCS paths, the resolved VAICOM source,
or the candidate roots searched when autodetection fails.

If autodetection still fails, pass the repo root explicitly:

```powershell
dcs-patcher status --vaicom-source .\third_party\VAICOM-Community -v
```

The `--vaicom-source` value must point at the VAICOM-Community repo root, not
directly at `VAICOM/Resources/Files`.

For the full transaction, backup, recovery, and status model, see the owning
architecture note:
[crates/kiki-tools/src/patcher/architecture.md](../../crates/kiki-tools/src/patcher/architecture.md).

## Managed Files

The intended managed file set is owned by `kiki-tools::patcher`:

| File | Location | Operation |
|------|----------|-----------|
| RadioCommandDialogsPanel.lua | DCS Root | Append |
| TabSheetBar.lua | DCS Root | Append |
| speech.lua | DCS Root | Append |
| common.lua | DCS Root | Append |
| gameMessages.lua | DCS Root | Replace |
| Export.lua | Saved Games | Append |
| VAICOMPRO.export.lua | Saved Games | Replace |

See the owning architecture note for the canonical design and transaction model.

## Commands

```powershell
cargo run -p kiki-tools --bin dcs-patcher -- status
cargo run -p kiki-tools --bin dcs-patcher -- status -v
cargo run -p kiki-tools --bin dcs-patcher -- status --vaicom-source .\third_party\VAICOM-Community -v
cargo run -p kiki-tools --bin dcs-patcher -- apply
cargo run -p kiki-tools --bin dcs-patcher -- revert
```

## Verification Guidance

Current practical verification still includes:

1. Close DCS and VAICOM Pro App.
2. Apply the patch set.
3. Start DCS.
4. Run `vaicom-live-test` to verify the Lua-side protocol path is available.
5. Revert when done testing.

Verification should also include:

- checking installation-level status before and after apply
- confirming backup state exists under app data
- validating recovery behavior after interrupted patch attempts

## Related Docs

- [crates/kiki-tools/src/patcher/architecture.md](../../crates/kiki-tools/src/patcher/architecture.md)
- [docs/tools/vaicom-live-test.md](vaicom-live-test.md)
- [docs/tools/dcs-backup-cli.md](dcs-backup-cli.md)
