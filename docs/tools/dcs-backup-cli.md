# DCS Backup CLI

## Overview

`dcs-backup` is a command-line tool for backing up and restoring DCS World Lua scripts. It provides versioned backups with auto-detection of script state (original vs VAICOM-patched) and safe restoration with multiple safety checks.

## Installation

The tool is built as part of the `kiki-tools` package:

```bash
cargo build -p kiki-tools --bin dcs-backup --release
```

Binary location: `target/release/dcs-backup` (or `target/debug/dcs-backup` for debug builds)

## Quick Start

```bash
# Check DCS installation status
dcs-backup status

# Create backup (auto-detects state)
dcs-backup backup

# Back up Saved Games Scripts
dcs-backup backup-saved-games

# Back up F-14 module (Lua files only)
dcs-backup backup-f14

# Back up everything at once
dcs-backup backup-all

# List all backups
dcs-backup list

# Restore from backup
dcs-backup restore --version 2.9.10.63439_openbeta --state original
```

## Commands

### Version naming

Backup directories use the version from DCS's `autoupdate.cfg`. When that file
contains a non-empty `branch`, the directory is `<version>_<branch>` (for example,
`2.9.10.63439_openbeta`). When `branch` is absent or empty, the directory is the
version alone (for example, `2.9.30.28738`), and backup metadata records an empty
branch string. Restore commands use that same directory name with `--version`.
The `version` field remains required.

### `backup-saved-games`

Back up the Saved Games Scripts directory (`%USERPROFILE%\Saved Games\DCS.openbeta\Scripts\`). These are user-space scripts such as Export.lua hooks and VAICOM patches.

**Usage:**
```bash
dcs-backup backup-saved-games [OPTIONS]
```

**Options:**
- `--dcs-root <PATH>` - Override DCS installation path
- `--saved-games <PATH>` - Override Saved Games path
- `--backup-dir <PATH>` - Backup directory (default: `<app-data>/dcs-backups/`)
- `--verbose` - Show detailed progress

**Output:**
```
Backing up Saved Games Scripts...
Saved Games backup complete!
  Location: ".dcs-backups/2.9.10.63439_openbeta/saved-games"
  Files: 12
  Size: 45678 bytes
```

**Notes:**
- No original/patched state detection — always stored as `snapshot`
- Source type in metadata: `saved-games`

---

### `backup-f14`

Back up the F-14 aircraft module (`{DCS_ROOT}\Mods\aircraft\F14\`). Only `.lua` files are copied — textures, models, and DLLs are skipped.

**Usage:**
```bash
dcs-backup backup-f14 [OPTIONS]
```

**Options:**
- `--dcs-root <PATH>` - Override DCS installation path
- `--saved-games <PATH>` - Override Saved Games path
- `--backup-dir <PATH>` - Backup directory (default: `<app-data>/dcs-backups/`)
- `--verbose` - Show detailed progress

**Output:**
```
Backing up F-14 module (Lua files only)...
F-14 module backup complete!
  Location: ".dcs-backups/2.9.10.63439_openbeta/f14-module"
  Files: 187
  Size: 1234567 bytes
```

**Notes:**
- Lua-only filter: only `.lua` files are backed up (cockpit bindings, device/command definitions, radio configs, input mappings)
- Stored as `snapshot` state
- Source type in metadata: `f14-module`

---

### `backup-all`

Run all three backups in sequence: DCS Scripts + Saved Games + F-14 module. Continues on individual failure and reports a summary at the end.

**Usage:**
```bash
dcs-backup backup-all [OPTIONS]
```

**Options:**
- `--dcs-root <PATH>` - Override DCS installation path
- `--saved-games <PATH>` - Override Saved Games path
- `--backup-dir <PATH>` - Backup directory (default: `<app-data>/dcs-backups/`)
- `--dry-run` - Show what would be done (DCS Scripts only)
- `--verbose` - Show detailed progress

**Example:**
```bash
dcs-backup backup-all --verbose
```

**Output:**
```
=== DCS Scripts ===
Creating backup...
Backup complete!
  Location: ".dcs-backups/2.9.10.63439_openbeta/original"
  Files: 487
  Size: 2453678 bytes

=== Saved Games Scripts ===
Backing up Saved Games Scripts...
Saved Games backup complete!
  Location: ".dcs-backups/2.9.10.63439_openbeta/saved-games"
  Files: 12
  Size: 45678 bytes

=== F-14 Module ===
Backing up F-14 module (Lua files only)...
F-14 module backup complete!
  Location: ".dcs-backups/2.9.10.63439_openbeta/f14-module"
  Files: 187
  Size: 1234567 bytes

All backups completed successfully!
```

**Exit Codes:**
- `0` - All backups succeeded
- `1` - One or more backups failed (check individual errors above)

---

### `status`

Show detected DCS installation and current script state.

**Usage:**
```bash
dcs-backup status [OPTIONS]
```

**Options:**
- `--dcs-root <PATH>` - Override DCS installation path
- `--saved-games <PATH>` - Override Saved Games path
- `--verbose` - Show detailed information

**Example Output:**
```
DCS Installation Status
  Root: "C:\Program Files\Eagle Dynamics\DCS World OpenBeta"
  Saved Games: "C:\Users\YourName\Saved Games\DCS.openbeta"
  Version: OpenBeta
  Scripts state: Original (untouched)
```

**Exit Codes:**
- `0` - DCS found, scripts directory exists
- `1` - DCS not found or scripts directory missing

---

### `backup`

Create a versioned backup of DCS Scripts/ directory.

**Usage:**
```bash
dcs-backup backup [OPTIONS]
```

**Options:**
- `--state <STATE>` - Backup state: `original`, `patched`, or `auto` (default: auto)
- `--dcs-root <PATH>` - Override DCS installation path
- `--saved-games <PATH>` - Override Saved Games path
- `--backup-dir <PATH>` - Backup directory (default: `<app-data>/dcs-backups/`)
- `--dry-run` - Show what would be backed up without creating backup
- `--verbose` - Show detailed progress

**Default Backup Location:**
By default, backups are stored in `<app-data>/dcs-backups/` where `<app-data>` is determined by the [App Data Directories](../getting-started.md#app-data-directories) resolution chain:
- Development mode (`KIKI_DEV=1`): `.kiki-dev/dcs-backups/`
- Installed mode: `%APPDATA%\Kiki\dcs-backups/` (Windows) or `$XDG_DATA_HOME/kiki/dcs-backups/` (Unix)
- Custom location: `$KIKI_DATA_DIR/dcs-backups/` (if `KIKI_DATA_DIR` is set)

Development backup data is local operator state and is ignored by Git, including
its directory map. This runbook and the backup module documentation remain the
canonical durable guidance; do not promote backup contents into repository docs.

**Examples:**

```bash
# Auto-detect state and create backup
dcs-backup backup

# Explicitly mark as original (before patching)
dcs-backup backup --state original

# Explicitly mark as patched (after VAICOM patching)
dcs-backup backup --state patched

# Dry run to preview
dcs-backup backup --dry-run

# Custom backup location
dcs-backup backup --backup-dir ~/dcs-backups
```

**Output:**
```
Creating backup...
Backup complete!
  Location: ".dcs-backups/2.9.10.63439_openbeta/original"
  Files: 487
  Size: 2453678 bytes
  Size (MB): 2.34
```

**Backup Structure:**
```
.dcs-backups/
├── {version}/
│   ├── {state}/
│   │   ├── Scripts/          # Complete Scripts/ directory copy
│   │   └── backup_meta.json  # Metadata
│   ├── saved-games/          # Saved Games Scripts (via backup-saved-games)
│   │   ├── Scripts/
│   │   └── backup_meta.json
│   ├── f14-module/           # F-14 Lua files (via backup-f14)
│   │   ├── Cockpit/
│   │   ├── Input/
│   │   ├── Entry/
│   │   ├── entry.lua
│   │   └── backup_meta.json
│   └── ...
└── .lock                     # Lockfile (auto-managed)
```

**State Detection:**
- `auto` - Scans files for `base.vaicom` signature
  - Found → state = `patched`
  - Not found → state = `original`
- `original` - Forces state to original (use before patching)
- `patched` - Forces state to patched (use after patching)

**Exit Codes:**
- `0` - Backup created successfully
- `1` - Backup failed (DCS not found, permission denied, disk full)

---

### `list`

List all available backups.

**Usage:**
```bash
dcs-backup list [OPTIONS]
```

**Options:**
- `--backup-dir <PATH>` - Backup directory (default: `.dcs-backups/`)

**Example Output:**
```
Available Backups
Version              Branch     State        Source         Files      Size (MB)
------------------------------------------------------------------------------------
2.9.10.63439_openbeta openbeta  original     dcs-scripts    487          2.34
2.9.10.63439_openbeta openbeta  patched      dcs-scripts    487          2.38
2.9.10.63439_openbeta openbeta  snapshot     saved-games     12          0.04
2.9.10.63439_openbeta openbeta  snapshot     f14-module     187          1.18
```

**No Backups:**
```
No backups found at ".dcs-backups"
```

**Exit Codes:**
- `0` - Success (regardless of whether backups exist)

---

### `restore`

Restore DCS scripts from a backup.

**Usage:**
```bash
dcs-backup restore --version <VERSION> --state <STATE> [OPTIONS]
```

**Required Arguments:**
- `--version <VERSION>` - DCS version to restore (e.g., `2.9.10.63439_openbeta`)
- `--state <STATE>` - State to restore: `original` or `patched`

**Options:**
- `--force` - Skip confirmation prompt
- `--dcs-root <PATH>` - Override DCS installation path
- `--saved-games <PATH>` - Override Saved Games path
- `--backup-dir <PATH>` - Backup directory (default: `.dcs-backups/`)

**Examples:**

```bash
# Restore original scripts (with confirmation)
dcs-backup restore --version 2.9.10.63439_openbeta --state original

# Restore patched scripts (skip confirmation)
dcs-backup restore --version 2.9.10.63439_openbeta --state patched --force
```

**Interactive Confirmation:**
```
WARNING: This will overwrite current DCS Scripts with backup from:
  Version: 2.9.10.63439_openbeta
  State: original
  Path: ".dcs-backups/2.9.10.63439_openbeta/original"

A safety backup will be created before restoration.

Continue? (yes/no): yes
```

**Output:**
```
Restoring scripts...
Restore complete!
  Files restored: 487
  From: ".dcs-backups/2.9.10.63439_openbeta/original"

Safety backup created at: C:\Program Files\Eagle Dynamics\.dcs-restore-safety/
```

**Safety Mechanisms:**

1. **DCS Running Check:**
   - Aborts if DCS World is running
   - Error: "DCS is running. Close DCS before restoring scripts."

2. **Metadata Validation:**
   - Verifies `backup_meta.json` exists and is valid
   - Error: "Invalid backup (missing or corrupted metadata)"

3. **Safety Backup:**
   - Creates timestamped backup of current state before restore
   - Location: `{DCS_ROOT}/../.dcs-restore-safety/pre-restore-{timestamp}/`
   - Allows recovery if restore goes wrong

4. **User Confirmation:**
   - Interactive prompt (unless `--force` is used)
   - Shows what will be overwritten

**Exit Codes:**
- `0` - Restore completed successfully (or user cancelled)
- `1` - Restore failed (DCS running, backup not found, permission denied)

---

## Global Options

These options apply to all commands:

| Option | Description | Default |
|--------|-------------|---------|
| `--dcs-root <PATH>` | DCS installation root path | Auto-detected |
| `--saved-games <PATH>` | Saved Games DCS folder | Auto-detected |
| `--backup-dir <PATH>` | Backup directory | `.dcs-backups/` |
| `--verbose` | Verbose output | Off |
| `--dry-run` | Show what would be done (backup only) | Off |
| `-h, --help` | Print help | - |
| `-V, --version` | Print version | - |

## WSL Usage

The tool automatically detects WSL and translates Windows paths:

```bash
# From WSL, paths are auto-translated
dcs-backup status
# Detects: /mnt/c/Program Files/Eagle Dynamics/DCS World OpenBeta

# Manual path override works from WSL
dcs-backup --dcs-root "/mnt/c/Program Files/Eagle Dynamics/DCS World OpenBeta" status
```

**Path Translation:**
- `C:\foo\bar` → `/mnt/c/foo/bar` (Windows → WSL)
- `/mnt/c/foo/bar` → `C:\foo\bar` (WSL → Windows)
- Handles custom WSL mount points via `/etc/wsl.conf`

## Common Workflows

### Before VAICOM Patching

```bash
# 1. Check current state
dcs-backup status

# 2. Create original backup
dcs-backup backup --state original

# 3. Apply VAICOM patches
dcs-patcher apply

# 4. Create patched backup
dcs-backup backup --state patched

# 5. Verify both backups exist
dcs-backup list
```

### Restore After Troubleshooting

```bash
# 1. List available backups
dcs-backup list

# 2. Restore original scripts
dcs-backup restore --version 2.9.10.63439_openbeta --state original

# 3. Verify restoration
dcs-backup status
```

### DCS Update Workflow

```bash
# Before updating DCS
dcs-backup backup --state patched

# After DCS update
# New version detected automatically
dcs-backup backup --state original

# Re-apply VAICOM patches
dcs-patcher apply

# Backup new patched version
dcs-backup backup --state patched
```

## Troubleshooting

### "Could not auto-detect DCS installation"

**Cause:** DCS not installed or not in standard location

**Solution:** Provide paths manually:
```bash
dcs-backup --dcs-root "C:\Path\To\DCS" --saved-games "C:\Path\To\Saved Games\DCS" status
```

### "DCS is running. Close DCS before restoring"

**Cause:** DCS World process is running

**Solution:** Exit DCS World completely, then retry restore

### "Backup not found"

**Cause:** Invalid version string or backup doesn't exist

**Solution:** Run `dcs-backup list` to see available backups, use exact version string

### "Permission denied" Errors

**Cause:** DCS installed in `C:\Program Files` (requires admin)

**Solution:** Run terminal as Administrator, or change DCS installation location

### Corrupted Backup

**Cause:** Incomplete backup or corrupted `backup_meta.json`

**Solution:** Delete corrupted backup directory, create fresh backup

## Advanced Usage

### Custom Backup Location

```bash
# Development: Local directory
dcs-backup --backup-dir ./.dcs-backups backup

# Production: User AppData
dcs-backup --backup-dir "%LOCALAPPDATA%/Kiki/dcs-backups" backup
```

### Scripting / Automation

```bash
#!/bin/bash
# Auto-backup script

# Exit on error
set -e

# Create backup
dcs-backup backup --state patched

# Verify backup exists
if dcs-backup list | grep -q "$(date +%Y-%m-%d)"; then
  echo "Backup created successfully"
else
  echo "ERROR: Backup verification failed"
  exit 1
fi
```

### Integration with VAICOM Patcher

```bash
# Safe patching workflow
dcs-backup backup --state original
dcs-patcher apply
dcs-backup backup --state patched
```

## Environment Variables

Currently, `dcs-backup` does not use environment variables. All configuration is via command-line flags.

## Exit Codes

| Code | Meaning |
|------|---------|
| 0 | Success |
| 1 | User error (invalid args, DCS running, backup not found) |
| Panic | Programmer error (bug - please report) |

## Related Documentation

- Module API: [kiki-tools/src/backup/README.md](../../crates/kiki-tools/src/backup/README.md)
- Architecture: [kiki-tools/src/backup/architecture.md](../../crates/kiki-tools/src/backup/architecture.md)
- DCS Patcher: [dcs-patcher-cli.md](dcs-patcher-cli.md)
