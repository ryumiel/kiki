# DCS Patcher Architecture

This module-local note is the owning architecture document for the
`kiki-tools::patcher` support library and the `dcs-patcher` CLI. It
describes the target v3.1 design for persistent DCS Lua patch management,
including install detection, status, backup ownership, self-elevation, and
transaction recovery.

## Current Status

Today, the workspace ships:

- `kiki-tools::patcher`, which owns the real managed file set and current patch
  operations
- `dcs-patcher`, the user-facing CLI name

The CLI runbook lives at
[docs/tools/dcs-patcher-cli.md](../../../../docs/tools/dcs-patcher-cli.md).

## Why This Module Exists

VAICOM Pro uses a dynamic patching system that modifies DCS scripts at runtime.
Those patches enable:

- `RequestUpdate` command handling (`mission.player.requestupdate`)
- state broadcasting via `sendupdateall()` on port 33492
- radio message interception and relay on port 44111
- AI comm menu automation

Kiki must be able to apply the same patch set without requiring the VAICOM Pro
App to hold the runtime ports Kiki needs.

## Files Managed

The canonical managed file list lives in `lua_files.rs`. At the time of this
design, the intended patch set is:

| File | Location | Operation |
|------|----------|-----------|
| RadioCommandDialogsPanel.lua | DCS Root/Scripts/UI/RadioCommandDialogPanel/ | Append |
| TabSheetBar.lua | DCS Root/Scripts/UI/ | Append |
| speech.lua | DCS Root/Scripts/ | Append |
| common.lua | DCS Root/Scripts/ | Append |
| gameMessages.lua | DCS Root/Scripts/ | Replace |
| Export.lua | Saved Games/Scripts/ | Append |
| VAICOMPRO.export.lua | Saved Games/Scripts/ | Replace |
| KikiExport.lua | Saved Games/Scripts/ | Replace |

## Design Goals

- Make `kiki-tools::patcher` the only implementation of DCS patch install,
  status, and revert behavior.
- Keep detection and status non-elevated.
- Elevate only when the computed operation plan requires protected writes.
- Revert from Kiki-owned exact backups of live files, never from
  `Orig.Core.*`.
- Normalize managed Lua outputs to UTF-8 without BOM so DCS does not fail
  while parsing patched files.
- Keep patching testable through pure planning logic, narrow IO seams, and
  tempdir-backed integration tests.
- Support more than one DCS installation safely.

## Naming

The internal Rust module remains `patcher/`.

The user-facing CLI name is `dcs-patcher`.

## App-Data Ownership

The canonical app-data root comes from `kiki_core::paths::AppPaths::resolve()`.
The patcher must use a dedicated durable subtree under that root rather than
reusing:

- the developer or maintenance backup area (`dcs_backups`)
- the runtime scratch area (`runtime`)

The intended durable layout is:

```text
<app-data>/
  dcs-patcher/
    installations/
      <install-id>/
        state.json
        backups/
          00-radiocommanddialogspanel.bak
          01-tabsheetbar.bak
          ...
    locks/
      <install-id>.lock
```

`<install-id>` is installation-scoped, derived from normalized DCS root plus
branch, so multiple installs do not collide.

## Detection Model

DCS install detection uses a normal non-privileged patcher service with
registry-first Windows detection and default-path fallback.

Detection responsibilities:

- explicit CLI overrides win
- registry-based Windows detection comes next
- default-path fallback follows
- missing installs fail clearly

VAICOM append scripts are embedded from `scripts/vaicom-lua/`. The game
messages replacement reads its verified vanilla baseline from the installed
DCS file or a trusted local baseline supplied by the operator.
The `--vaicom-source` CLI option is an optional developer override that reads
Lua files from a local VAICOM-Community checkout instead of the embedded copies.

## State Model

Durable state belongs to the patcher, not to the elevated launcher. The state
file should record:

- schema version
- transaction state: `preparing` or `committed`
- install metadata
- branch and detected DCS generation markers
- tool version and timestamps
- one entry per managed file

The important ownership rule is that `state.json` records only the files Kiki
currently owns for that installation. It is not an all-files snapshot. A
Root-only apply records only Root entries. A later Saved Games apply extends
the same install-scoped state with Saved Games entries, and a scope-limited
revert removes only the entries for the selected scope.

Each managed-file entry should include at least:

- `file_id`
- `target_path`
- `operation`
- `existed_before`
- `backup_rel_path`
- `sha256_before`
- optional `sha256_after`
- `backup_written`
- `patch_applied`

Per-file hashes are baseline requirements. State updates should always use
temp-file-plus-rename semantics so interrupted writes do not corrupt recovery
metadata.

## Backup and Revert Model

The patcher owns its exact rollback data.

Rules:

- backups are exact copies of current live target bytes
- backups are written before any target is modified
- files that did not exist before patching are tracked explicitly and removed on
  revert
- apply must fail before touching targets if any required backup cannot be
  written durably

This design intentionally does not rely on `Orig.Core.*` as the truth for
revert. Those files may still be useful as patch input references, but not as
the canonical rollback source.

## Transaction Model

Apply and revert are explicit transactions, not best-effort loops.

### Desired content and upgrades

`apply` converges the selected scope to the bundled Lua (or explicit developer
override). Recorded installed hashes establish integrity; they do not establish
that content is up to date. A validated file whose desired bytes differ is
`UpdateAvailable`. Unknown edits remain `Drifted` and block the selected write.
Managed append blocks are replaced without changing unrelated content. Root
outputs are derived from the verified original backup. KikiExport is a managed
whole file; DCS-BIOS remains outside patcher ownership.

An upgrade retains the original rollback backups. Before any target write, it
also saves exact pre-update target snapshots and a durable update journal with
the previous state and expected output hashes. Interrupted updates are recovered
to their pre-update state before another apply; recovery refuses unknown live
bytes or invalid snapshots. Recovery and ordinary revert must not require the
previous patcher binary or its Lua bundle. Completed update snapshots remain
available in the installation's backup directory until full revert removes its
managed state.

External VAICOM adoption is limited to explicitly recognized content
fingerprints. It captures exact originals before replacing identified VAICOM
append content or owned export files. Recognition never authorizes generic
merging, stripping an arbitrary VAICOM suffix, or accepting an edited file.

### Apply

1. Resolve install, Saved Games, and VAICOM source.
2. Build a pure patch plan.
3. Validate all inputs and targets.
4. Build a write subset from the current scoped status.
5. Determine whether elevation is required from the pending protected writes.
6. If needed, self-elevate and re-enter.
7. Acquire an install-scoped lock.
8. For a fresh unmanaged install, write all backups and persist `state.json` as
    `preparing` before modifying targets.
9. For a managed repair, reuse the recorded rollback baseline and rewrite only
    the `Root` files that currently match the recorded pre-patch bytes.
10. If the selected scope includes files that are not yet managed, capture
  backups only for those newly adopted files and extend the install-scoped
  state.
11. Compare validated installed bytes with desired content. Upgrade differing
    files through the update journal; leave matching files alone. For Saved
    Games, preserve unrelated append content and reapply missing managed files.
    Partial or malformed managed content blocks automation.
12. Manage `Export.lua` as a block set so VAICOM and Kiki export hooks can be
  inspected and repaired independently while still sharing one target file.
13. Apply writes while updating durable progress when a new baseline is being
    created.
14. Atomically mark the transaction `committed`.

No target file should be modified until all required backups exist and the
transaction state is durably recorded.

Before fresh apply or scope extension, every newly owned Saved Games replacement
must be absent, match the desired output exactly, or match an explicit external
compatibility fingerprint. An existing empty file is unknown content unless it
matches valid desired output. Admission covers the entire selected new-ownership
set before target or state writes, orphan-backup removal, backup capture, or
journal creation. Already managed replacements use installed-integrity checks
and may upgrade from older recorded content.

### Revert

1. Resolve install or locate install-scoped state.
2. Load `state.json`.
3. Verify the live install still satisfies revert safety checks.
4. Build a revert subset from the files that still match the recorded patched
    bytes.
5. Determine whether elevation is required from the pending protected writes.
6. If needed, self-elevate and re-enter.
7. Acquire an install-scoped lock.
8. If state is `committed`, restore exact backups or remove files that did not
    exist before patching for the pending subset only.
9. If state is `preparing` and backups are complete, recover or revert using the
    per-entry progress markers.
10. For `Saved Games` append scripts, remove the managed content block while
    preserving unrelated user content.
11. If every selected file is already back at the recorded baseline, clean stale
  managed state for the selected scope without touching live files.
12. If required rollback data for a still-patched `Root` file is missing, refuse and
    surface manual repair guidance.
13. Remove install-scoped state after successful full revert, or prune only the
  selected managed entries after a scope-limited revert.

Root revert validates recorded live hashes and original backup metadata without
rendering desired patch sources. Empty or unreadable developer override sources
still surface errors in status and block apply, but do not prevent exact Root
restore or removal of a recorded created file. Drift, corrupt backups, and unsafe
state still refuse rollback; the force rules below remain unchanged.

### Force Root Revert

`revert --force-root-revert` is a deliberate escape hatch for Root only.

Rules:

- it applies only to files already managed by Kiki
- it still requires a valid Kiki-owned backup for every selected Root file
- it does not bypass path or metadata validation
- it may restore the recorded backup even when the live Root file no longer
  matches the recorded patched hash

This is appropriate when an operator explicitly wants to restore the captured
Root baseline after drift, but it is intentionally not a general unmanaged-file
adoption or recovery path.

## Status Semantics

Status remains non-elevated. The intended installation-level states are:

- `Vanilla`
- `Patched`
- `UpdateAvailable`
- `Drifted`
- `Partial`
- `UnmanagedPatched`
- `Preparing`

The CLI should also return per-file diagnostics so an operator can see:

- which file drifted
- which backup is missing
- which file is mid-transaction
- whether revert is currently safe

The installation-level status is backed by two scope-level summaries:

- `Root`
- `Saved Games`

Those scope summaries guide write planning. Root revert uses installed-integrity
diagnostics independently of desired-content rendering.

Rules:

- unmanaged installs refuse foreign patch signatures unless each affected file
  matches an explicit compatibility fingerprint
- managed installs may be `Partial` without being unsafe if every unpatched file
  still matches the correct safety model for its scope:
  - `Root`: recorded pre-patch hash
  - `Saved Games`: managed content absent or present without partial corruption
- a committed install may own only one scope; files in the other scope are
  inspected as unmanaged files until that scope is explicitly applied
- `Drifted` means at least one managed file no longer matches either recorded
  safety rule for its scope and therefore blocks managed repair or revert
- self-elevation decisions are derived from the pending write subset, so a
  Saved Games-only repair or revert can remain non-elevated even when the full
  patch set includes Root files

`Saved Games` intentionally does not have the same notion of a repair point as
the DCS installation root. It is user-owned script space. The patcher therefore
treats Saved Games as apply/remove managed content rather than as a product
baseline that should be restored byte-for-byte during repair.

There is no separate `adopt` command. Recognized external content enters through
`apply`, which captures its exact bytes as the rollback baseline. Unknown foreign
content remains blocked and requires inspection before adding compatibility.

## Marker-Based Append Management

Append-mode files use structured markers as the primary block detection
mechanism, with legacy byte-matching as a read-only fallback.

### Envelope Format

Each managed append block is wrapped with Kiki markers during apply:

```
-- KIKI:PATCH:BEGIN block=<id> v=1 sha256=<hash>
<payload>
-- KIKI:PATCH:END block=<id>
```

- `block=<id>`: identifies the managed block (e.g., `vaicom-export`,
  `kiki-export`). Block IDs are defined in `lua_files.rs` via `ManagedBlock`.
- `v=1`: marker format version.
- `sha256=<hash>`: SHA-256 of the payload after CRLF-to-LF normalization.

### Hash Domain

The hash covers only the payload content between the marker lines (exclusive
of marker lines and their surrounding newlines), after normalizing all CRLF
sequences to LF. Both the writer and verifier normalize before hashing, so
the hash is stable across line-ending conventions.

### Dual-Read Dispatch

Status detection uses a marker-first, legacy-fallback strategy implemented
in `classify_append_content` (`markers.rs`):

1. Parse the target file for `-- KIKI:PATCH:BEGIN` / `-- KIKI:PATCH:END`
   lines matching the file's expected block IDs.
2. If any Kiki markers are found: classify via marker parse (hash
   verification, present/missing block analysis). Do NOT fall through to
   legacy.
3. If no Kiki markers are found: fall through to legacy byte-matching
   (`append_blocks_present_once`, `has_append_partial_markers`, etc.).
4. If neither method finds content: classify as `Absent`.

This ensures that marker parse and legacy detection are never both run on
the same file.

### Migration Strategy

Migration from legacy to marker format is implicit on apply:

- `expected_patched_bytes` strips any legacy (non-marker-wrapped) copies of
  each block and appends the marker-wrapped version.
- A file classified as `Patched` via legacy detection gets re-wrapped with
  markers during repair. Content is semantically identical.
- Legacy files without markers remain readable indefinitely via the fallback
  path. No forced migration.

### State Recording

`ManagedFileState.marker_format` records whether a file was written with
markers (`Some(MarkerFormat::KikiV1)`) or predates marker support (`None`).
The field uses `#[serde(default)]` so existing `state.json` files
deserialize without error.

## Self-Elevation

`dcs-patcher` should remain non-manifest-elevated. Detection and status must
not trigger UAC.

When a computed apply or revert plan touches protected paths, the CLI should
self-elevate on Windows and re-enter the write phase. Because `runas` makes
stdout, stderr, and exit-code propagation awkward, the design uses a small
internal result contract for parent or child coordination.

This result contract is:

- unique per invocation
- private implementation detail of `dcs-patcher`
- structured enough to report success, failure, and file-level results

It is not an external installer API.

## Recovery and Safety

Revert safety should not rely on branch or version strings alone. The patcher
must compare recorded metadata and per-file hashes so it does not blindly roll
newer or externally modified DCS files back to stale bytes.

The design therefore treats the following as first-class recovery concerns:

- interrupted apply
- interrupted revert
- drift after a committed patch
- unmanaged patched installs
- missing or incomplete backup state

## Testability

The design is intentionally testability-driven.

Exact captured-baseline compatibility remains unverified for the installation
identified in [compatibility.rs](compatibility.rs). Its private snapshot is
unavailable; synthetic tests and ordinary Windows CI do not establish that
the captured adoption and byte-for-byte revert path passes. The optional ignored
regression in [operations.rs](operations.rs) remains while the production
fingerprints are supported. [Issue #427](https://github.com/ryumiel/kiki/issues/427)
records this limitation; closing its execution task as not planned does not
establish compatibility or retire the production behavior. Revisit only for a
concrete support need with matching input available.

Expected test layers:

- pure unit tests for detection fallback order
- pure unit tests for install ID generation and plan creation
- tempdir-backed tests for backup creation, apply, and revert
- interrupted transaction recovery tests
- multi-install isolation tests
- unmanaged patched refusal tests
- self-elevation decision tests at the CLI boundary

The library layer should not know about UAC. Elevation decisions stay at the
CLI boundary so patch planning and backup logic remain unit-testable.

## Key Reference Inputs

These VAICOM Lua source files, embedded from `scripts/vaicom-lua/`, remain
important references for patch composition:

| File | Purpose |
|------|---------|
| `Append.Core.RadioCommandDialogsPanel.lua` | Main protocol handler, `sendupdateall()`, state management |
| `Append.Core.VAICOMPRO.export.lua` | Export environment hooks |
