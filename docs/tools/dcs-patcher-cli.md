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
  are expected to self-elevate only when the computed operation plan includes
  files the current user cannot modify without elevation.

## Command Model

The target command shape is:

```text
dcs-patcher [OPTIONS] <COMMAND>

Commands:
  status    Inspect current patch state without modifying files
  apply     Apply the managed DCS patch set
  revert    Revert using exact Kiki-owned backups
```

Scope-aware write operations are available through global options:

```text
dcs-patcher [OPTIONS] <COMMAND>

Options:
  --scope <all|root|saved-games>   Limit apply/revert to one patch scope
  --force-root-revert              Allow Root revert when live Root files drifted but a verified Kiki backup still exists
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
- also reports separate scope summaries for `Root` and `Saved Games`

Status exit codes are intentional:

- exit `0` for `Vanilla` and `Patched`
- exit `1` for `Partial`, `Drifted`, `UnmanagedPatched`, `Preparing`, and
  `Unknown`

This makes `status` suitable for scripting when a non-healthy patch state
should fail the calling workflow.

### Apply

- resolves install paths and patch inputs
- performs a non-elevated safety preflight before any UAC prompt or write phase
- computes whether elevation is required from the pending writes the current user
  cannot modify without elevation
- captures exact backups before modifying any file
- uses transaction state so interrupted operations can be recovered safely

If the current installation is already partially patched, unmanaged, drifted,
or otherwise not safe to adopt, `apply` refuses before elevation instead of
prompting for UAC and failing later.

If Kiki-managed state already exists, `apply` no longer treats every mixed state
as a hard failure. Instead it evaluates the DCS Root and Saved Games scopes
independently:

- `Root` files that still match the recorded patched bytes are left alone
- `Root` files that match the recorded pre-patch baseline are repaired in place
- `Saved Games` append blocks are treated as present-or-absent managed content,
  not as a baseline repair target
- `Saved Games` managed files that are already present are left alone
- `Saved Games` managed files that are absent are applied again
- files with partial or drifted managed content still block safe automation

This allows a common DCS update or repair flow where Root scripts are reset to
vanilla while Saved Games remains correctly patched.

`apply` now accepts scope selection:

- `--scope root` applies or repairs only DCS Root files
- `--scope saved-games` applies or repairs only Saved Games files
- `--scope all` remains the default full install behavior

The patcher state is now a managed subset, not an all-files snapshot. If only
one scope is patched, the state records only that owned scope. A later apply on
the other scope extends the same install-scoped state with new managed entries
instead of rebuilding the rollback baseline from scratch.

### Revert

- uses Kiki-owned backups as the only rollback source
- removes files that did not exist before patching
- refuses unsafe rollback when the live install no longer matches recorded
  expectations
- reverts only the files that still match the recorded patched bytes
- cleans stale managed state without touching live files when everything is
  already back at the recorded baseline

`Root` and `Saved Games` do not revert the same way:

- `Root` reverts to the Kiki-captured rollback baseline
- `Saved Games` append scripts remove the managed VAICOM block while preserving
  unrelated user content
- `Saved Games` managed files under `Scripts\VAICOMPRO` are removed when they are
  Kiki-owned created files

`revert` also accepts scope selection:

- `--scope root` drops only Root ownership and restores the Root rollback baseline
- `--scope saved-games` removes only Saved Games managed content and leaves Root alone
- `--scope all` fully returns the install to vanilla and removes all managed state

Revert now drops ownership for the entire selected scope, not only for the
files that still needed live writes. If some selected files were already back at
their recorded baseline, the revert still prunes their managed state entries so
the selected scope is fully disowned.

`--force-root-revert` is intentionally narrow:

- it applies only to DCS Root files
- it does not bypass backup validation
- it does not adopt or repair unmanaged files
- it allows restore when the live Root file drifted away from the recorded
  patched hash but the Kiki-owned backup is still present and valid

This is the intended recovery path after manual edits or partial DCS repair
when you still want to restore the exact Kiki-captured Root baseline.

### Unmanaged Patched Installs

- `status` reports `UnmanagedPatched` when patch signatures exist without
  Kiki-owned state
- `apply` refuses blind adoption by default
- `revert` refuses because no Kiki-managed restore baseline exists

## Scope-Aware Repair Model

`dcs-patcher` treats DCS Root and Saved Games as separate operational scopes.

- `Root` is the protected install tree that DCS update and repair commonly
  resets
- `Saved Games` is the user-writable companion tree that often survives those
  operations

Status still returns one installation-level summary, but that summary is now
backed by two scope summaries:

- `Root`
- `Saved Games`

Examples:

- `Root = Vanilla`, `Saved Games = Patched` means Kiki can repair only the Root
  scope
- `Root = Patched`, `Saved Games = Vanilla` means Kiki can apply only the Saved
  Games scope and should not need elevation
- any scope in `Drifted` blocks managed repair or revert for that installation

The scope summaries are the source of truth for write planning, dry-run output,
and self-elevation decisions.

Elevation is not derived from scope alone. `Root` files often require elevation,
but `dcs-patcher` decides from the actual writability of the pending target
files on the current machine.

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
| KikiExport.lua | Saved Games | Replace |

See the owning architecture note for the canonical design and transaction model.

## Commands

```powershell
cargo run -p kiki-tools --bin dcs-patcher -- status
cargo run -p kiki-tools --bin dcs-patcher -- status -v
cargo run -p kiki-tools --bin dcs-patcher -- status --vaicom-source .\third_party\VAICOM-Community -v
cargo run -p kiki-tools --bin dcs-patcher -- apply
cargo run -p kiki-tools --bin dcs-patcher -- apply --scope root
cargo run -p kiki-tools --bin dcs-patcher -- apply --scope saved-games
cargo run -p kiki-tools --bin dcs-patcher -- revert
cargo run -p kiki-tools --bin dcs-patcher -- revert --scope root --force-root-revert
cargo run -p kiki-tools --bin dcs-patcher -- revert --scope saved-games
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
- confirming patched Lua files are written as UTF-8 without BOM
- confirming `Saved Games\...\Scripts\KikiExport.lua` is installed and `Export.lua`
  contains the Kiki managed export block
- validating recovery behavior after interrupted patch attempts

## Related Docs

- [crates/kiki-tools/src/patcher/architecture.md](../../crates/kiki-tools/src/patcher/architecture.md)
- [docs/tools/vaicom-live-test.md](vaicom-live-test.md)
- [docs/tools/dcs-backup-cli.md](dcs-backup-cli.md)
