# DCS Backup Module

## Purpose

The `backup` module provides versioned backup and restore functionality for DCS World Lua scripts. It enables:

- Automated backup of DCS `Scripts/` directory with version detection
- Auto-detection of original vs VAICOM-patched script state
- Safe restoration with DCS running checks and safety backups
- WSL/Windows path translation for cross-platform development

## Public API / Entry Points

### Core Functions

```rust
// Backup operations
pub fn backup_scripts(config: &BackupConfig) -> Result<BackupResult, String>
pub fn detect_backup_state(scripts_dir: &Path) -> BackupState

// Restore operations
pub fn restore_scripts(backup_path: &Path, target_dcs_root: &Path) -> Result<RestoreResult, String>

// Metadata management
pub fn save_metadata(dir: &Path, metadata: &BackupMetadata) -> Result<(), String>
pub fn load_metadata(dir: &Path) -> Result<BackupMetadata, String>
pub fn list_backups(backup_root: &Path) -> Vec<BackupMetadata>

// Version detection
pub fn get_dcs_version(dcs_root: &Path) -> Result<DcsVersionInfo, String>
pub fn parse_autoupdate_cfg(path: &Path) -> Result<DcsVersionInfo, String>

// WSL path translation
pub fn is_wsl() -> bool
pub fn windows_to_wsl_path(path: &str) -> PathBuf
pub fn wsl_to_windows_path(path: &Path) -> String
```

### Data Structures

```rust
pub struct BackupConfig {
    pub dcs_root: PathBuf,
    pub saved_games: PathBuf,
    pub backup_dir: PathBuf,
    pub state: BackupState,
}

pub enum BackupState {
    Original,   // Untouched DCS scripts
    Patched,    // Modified by VAICOM or other tools
    Unknown,    // Auto-detect from file signatures
}

pub struct BackupMetadata {
    pub version: String,        // DCS version (e.g., "2.9.10.63439")
    pub branch: String,         // DCS branch (e.g., "openbeta")
    pub state: String,          // "original" or "patched"
    pub timestamp: String,      // ISO 8601 format
    pub file_count: usize,      // Number of files backed up
    pub total_size_bytes: u64,  // Total backup size
    pub source_path: String,    // Original Scripts/ path
}
```

## Dependencies

### Internal
- `jarvis_utils::patcher` - DCS installation detection, `is_dcs_running()` check

### External
- `serde`, `serde_json` - Metadata serialization
- `walkdir` - Recursive directory traversal

## Quickstart

### As a Library

```rust
use jarvis_utils::backup::{backup_scripts, BackupConfig, BackupState};
use std::path::PathBuf;

// Create backup configuration
let config = BackupConfig {
    dcs_root: PathBuf::from("C:\\Program Files\\Eagle Dynamics\\DCS World OpenBeta"),
    saved_games: PathBuf::from("C:\\Users\\YourName\\Saved Games\\DCS.openbeta"),
    backup_dir: PathBuf::from(".dcs-backups"),
    state: BackupState::Unknown, // Auto-detect
};

// Create backup
match backup_scripts(&config) {
    Ok(result) => {
        println!("Backed up {} files to {:?}", 
                 result.file_count, result.backup_path);
    }
    Err(e) => eprintln!("Backup failed: {}", e),
}
```

### As a CLI Tool

See [docs/tools/dcs-backup-cli.md](../../docs/tools/dcs-backup-cli.md) for CLI usage.

## Architecture

See [architecture.md](architecture.md) for design decisions and data flow.

## Testing

Run all backup module tests:
```bash
cargo test -p jarvis-utils backup
```

Run integration tests:
```bash
cargo test -p jarvis-utils --test backup_integration
```

See [tests/README.md](../../tests/README.md) for test coverage details.
