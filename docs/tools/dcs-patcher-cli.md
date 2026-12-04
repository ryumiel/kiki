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

1. **DCS World is not running during apply or revert**

2. **Write operations may require elevation**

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
subcommand.

## Behavior

### Status

- runs non-elevated
- reports installation-level status plus per-file diagnostics
- also reports separate scope summaries for `Root` and `Saved Games`

Status exit codes are intentional:

- exit `0` for `Vanilla` and `Patched`
- exit `1` for `UpdateAvailable`, `Partial`, `Drifted`, `UnmanagedPatched`, `Preparing`, and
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

- validated installed files are compared with the current bundle; differing
  desired bytes are reported as `UpdateAvailable` and upgraded by `apply`
- files already matching the desired bytes are left alone
- `Root` files that match the recorded pre-patch baseline are repaired in place
- `Saved Games` append blocks are treated as present-or-absent managed content,
  not as a baseline repair target
- `Saved Games` managed blocks are replaced in place during upgrades, preserving
  surrounding user hooks; managed whole files such as KikiExport are replaced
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

Before fresh apply or scope extension, each newly owned Saved Games whole-file
replacement must be absent, match the current output exactly, or match a
recognized external fingerprint. Unknown existing files, including empty files,
block the complete selection before targets, state, or backups change. Already
managed replacements can upgrade from their recorded older content.

### Upgrades and interrupted updates

After installing a newer patcher binary, close DCS and run `status`, then `apply`.
There is no separate upgrade command. The patcher preserves its original rollback
backups and saves exact pre-update snapshots before changing managed files.
DCS-BIOS is outside its managed file set.

If a managed update is interrupted, run `apply` or `revert` with every scope that
participated in that update (normally `--scope all`). That invocation restores the
pre-update installation and reports recovery. Run `apply` again to install the
current bundle, or `revert` again to remove the managed installation. Recovery
uses the saved journal and snapshots; the previous binary is unnecessary.
Unknown live changes or corrupt recovery data block recovery before writes.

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
  using recorded installed hashes and validated originals, without requiring the
  current bundle or developer override sources to render. Empty or unreadable
  override sources still cause status errors and block apply; they do not block
  an otherwise safe Root revert
- `Saved Games` append scripts remove the managed VAICOM block while preserving
  unrelated user content
- `Saved Games` managed files under `Scripts\VAICOMPRO` are removed when they are
  Kiki-owned created files

`revert` also accepts scope selection:

- `--scope root` drops only Root ownership and restores the Root rollback baseline
- `--scope saved-games` removes only Saved Games managed content and leaves Root alone
- `--scope all` restores captured baselines, removes managed hooks, and removes
  all managed state; a baseline adopted from VAICOM still contains VAICOM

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

The bounded exception is an exact external VAICOM fingerprint recognized by the
patcher. It appears as `UpdateAvailable`; `apply` captures its original bytes and
adopts it. The current compatibility set comes from the captured DCS
2.9.30.28738 / VAICOM 3.0.9.2 installation, including its pre-lifecycle-fix
KikiExport file. Recognition uses file content, not
reported product versions. Other external revisions or edits require inspection
before support can be added; a matching version number alone is insufficient.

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

### VAICOM Lua sources

The patcher embeds the VAICOM append scripts. For the game messages
replacement it reads `Scripts/UI/gameMessages.lua` from the selected DCS
installation. It recognizes the vanilla file corresponding to the
[pinned VAICOM revision](../../scripts/vaicom-lua/UPSTREAM_REV) and its
previously patched form. A SHA-256 check validates the baseline. An
unrecognized installation needs a separately acquired baseline before apply.

`--vaicom-source` selects a trusted local resource root. Place
`Orig.Core.gameMessages.lua` from your authorized copy in its
`VAICOM/Resources/Files` directory to provide the baseline. Other VAICOM
Lua files present there override their embedded counterparts. Supply only
the baseline to keep Kiki's bundled patch revisions.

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
