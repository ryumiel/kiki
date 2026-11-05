use std::fs;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

use super::metadata::load_metadata;
use super::version::get_dcs_version;
use super::wsl::{is_wsl, windows_to_wsl_path};
use crate::patcher::is_dcs_running;
use crate::BackupError;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BackupState {
    Original,
    Patched,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct BackupConfig {
    pub dcs_root: PathBuf,
    pub saved_games: PathBuf,
    pub backup_dir: PathBuf,
    pub state: BackupState,
}

#[derive(Debug)]
pub struct BackupResult {
    pub file_count: usize,
    pub total_size_bytes: u64,
    pub backup_path: PathBuf,
}

/// Detects whether the Scripts directory contains original or VAICOM-patched files.
/// Checks for the `base.vaicom` signature in RadioCommandDialogsPanel.lua.
pub fn detect_backup_state(scripts_dir: &Path) -> BackupState {
    // Check the RadioCommandDialogsPanel.lua file for VAICOM signature
    let panel_path = scripts_dir
        .join("UI")
        .join("RadioCommandDialogPanel")
        .join("RadioCommandDialogsPanel.lua");

    if !panel_path.exists() {
        return BackupState::Unknown;
    }

    match fs::read_to_string(&panel_path) {
        Ok(content) => {
            if content.contains("base.vaicom") {
                BackupState::Patched
            } else {
                BackupState::Original
            }
        }
        Err(_) => BackupState::Unknown,
    }
}

/// Copies files from `source` to `target`, skipping .lua.bak and .dcs-backups paths.
/// If `lua_only` is true, only copies .lua files (for module backups that skip textures/binaries).
/// Returns (file_count, total_size_bytes).
fn copy_dir_recursive(
    source: &Path,
    target: &Path,
    lua_only: bool,
) -> Result<(usize, u64), BackupError> {
    let mut file_count = 0;
    let mut total_size = 0u64;

    for entry in WalkDir::new(source)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| !e.path().to_string_lossy().contains(".dcs-backups"))
    {
        let entry = entry.map_err(|e| BackupError::walk_dir(source, e))?;
        let path = entry.path();

        // Skip .lua.bak files
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.ends_with(".lua.bak"))
            .unwrap_or(false)
        {
            continue;
        }

        // Skip directories
        if !entry.file_type().is_file() {
            continue;
        }

        // If lua_only, skip non-.lua files
        if lua_only {
            let is_lua = path
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.eq_ignore_ascii_case("lua"))
                .unwrap_or(false);
            if !is_lua {
                continue;
            }
        }

        let rel_path = path
            .strip_prefix(source)
            .map_err(|e| BackupError::strip_prefix(path, source, e))?;
        let target_path = target.join(rel_path);

        if let Some(parent) = target_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| BackupError::io("failed to create backup directory", parent, e))?;
        }

        fs::copy(path, &target_path)
            .map_err(|e| BackupError::io("failed to copy backup file", &target_path, e))?;

        file_count += 1;
        if let Ok(metadata) = entry.metadata() {
            total_size += metadata.len();
        }
    }

    Ok((file_count, total_size))
}

/// Performs a backup of the DCS Scripts directory.
///
/// # Process
/// 1. Acquires a lockfile to prevent concurrent operations
/// 2. Determines DCS version from autoupdate.cfg
/// 3. Creates target backup directory structure
/// 4. Recursively copies all files from Scripts/, skipping:
///    - .lua.bak files
///    - Paths containing .dcs-backups/ (prevents nested backups)
/// 5. Returns statistics about the backup
pub fn backup_scripts(config: &BackupConfig) -> Result<BackupResult, BackupError> {
    // 1. Check/create lockfile
    let lockfile = config.backup_dir.join(".lock");
    if lockfile.exists() {
        return Err(BackupError::ConcurrentOperation);
    }

    fs::create_dir_all(&config.backup_dir)
        .map_err(|e| BackupError::io("failed to create backup directory", &config.backup_dir, e))?;

    // Create lockfile (use Drop guard for cleanup)
    fs::write(&lockfile, "locked")
        .map_err(|e| BackupError::io("failed to create backup lockfile", &lockfile, e))?;
    let _lock_guard = LockGuard::new(lockfile.clone());

    // 2. Get DCS version for directory naming
    let dcs_root = if is_wsl() {
        // Convert Windows path to WSL path if needed
        windows_to_wsl_path(
            config
                .dcs_root
                .to_str()
                .ok_or_else(|| BackupError::invalid_path_encoding(&config.dcs_root))?,
        )
    } else {
        config.dcs_root.clone()
    };

    let version_info = get_dcs_version(&dcs_root)?;

    // Determine state if auto
    let state = match config.state {
        BackupState::Unknown => detect_backup_state(&dcs_root.join("Scripts")),
        s => s,
    };

    let state_str = match state {
        BackupState::Original => "original",
        BackupState::Patched => "patched",
        BackupState::Unknown => "unknown",
    };

    // 3. Create target directory
    let target_dir = config
        .backup_dir
        .join(&version_info.full_version)
        .join(state_str)
        .join("Scripts");

    if target_dir.exists() {
        eprintln!("Skipping: backup already exists at {:?}", target_dir);
        let backup_path = target_dir_parent(&target_dir)?;
        let meta = super::metadata::load_metadata(backup_path).unwrap_or_else(|_| {
            super::metadata::BackupMetadata {
                version: version_info.version,
                branch: version_info.branch,
                state: state_str.to_string(),
                timestamp: String::new(),
                file_count: 0,
                total_size_bytes: 0,
                source_path: config.dcs_root.to_string_lossy().to_string(),
                source_type: "dcs-scripts".to_string(),
            }
        });
        return Ok(BackupResult {
            file_count: meta.file_count,
            total_size_bytes: meta.total_size_bytes,
            backup_path: backup_path.to_path_buf(),
        });
    }

    fs::create_dir_all(&target_dir)
        .map_err(|e| BackupError::io("failed to create backup directory", &target_dir, e))?;

    // 4. Copy files recursively
    let source_scripts = dcs_root.join("Scripts");
    let (file_count, total_size) = copy_dir_recursive(&source_scripts, &target_dir, false)?;

    let metadata = super::metadata::BackupMetadata {
        version: version_info.version,
        branch: version_info.branch,
        state: state_str.to_string(),
        timestamp: super::metadata::generate_timestamp(),
        file_count,
        total_size_bytes: total_size,
        source_path: config.dcs_root.to_string_lossy().to_string(),
        source_type: "dcs-scripts".to_string(),
    };

    let backup_path = target_dir_parent(&target_dir)?;
    super::metadata::save_metadata(backup_path, &metadata)?;

    Ok(BackupResult {
        file_count,
        total_size_bytes: total_size,
        backup_path: backup_path.to_path_buf(),
    })
}

/// Backs up the Saved Games Scripts directory (Export.lua hooks, VAICOM patches).
///
/// Unlike DCS Scripts, there is no original/patched distinction — these are always
/// user-space scripts, so we use state "snapshot".
pub fn backup_saved_games(config: &BackupConfig) -> Result<BackupResult, BackupError> {
    let lockfile = config.backup_dir.join(".lock");
    if lockfile.exists() {
        return Err(BackupError::ConcurrentOperation);
    }

    fs::create_dir_all(&config.backup_dir)
        .map_err(|e| BackupError::io("failed to create backup directory", &config.backup_dir, e))?;

    fs::write(&lockfile, "locked")
        .map_err(|e| BackupError::io("failed to create backup lockfile", &lockfile, e))?;
    let _lock_guard = LockGuard::new(lockfile.clone());

    let dcs_root = if is_wsl() {
        windows_to_wsl_path(
            config
                .dcs_root
                .to_str()
                .ok_or_else(|| BackupError::invalid_path_encoding(&config.dcs_root))?,
        )
    } else {
        config.dcs_root.clone()
    };

    let version_info = get_dcs_version(&dcs_root)?;

    let source = config.saved_games.join("Scripts");
    if !source.exists() {
        return Err(BackupError::MissingPath {
            kind: "Saved Games Scripts directory",
            path: source,
        });
    }

    let target_dir = config
        .backup_dir
        .join(&version_info.full_version)
        .join("saved-games")
        .join("Scripts");

    if target_dir.exists() {
        eprintln!("Skipping: backup already exists at {:?}", target_dir);
        let backup_path = target_dir_parent(&target_dir)?;
        let meta = super::metadata::load_metadata(backup_path).unwrap_or_else(|_| {
            super::metadata::BackupMetadata {
                version: version_info.version.clone(),
                branch: version_info.branch.clone(),
                state: "snapshot".to_string(),
                timestamp: String::new(),
                file_count: 0,
                total_size_bytes: 0,
                source_path: config.saved_games.to_string_lossy().to_string(),
                source_type: "saved-games".to_string(),
            }
        });
        return Ok(BackupResult {
            file_count: meta.file_count,
            total_size_bytes: meta.total_size_bytes,
            backup_path: backup_path.to_path_buf(),
        });
    }

    fs::create_dir_all(&target_dir)
        .map_err(|e| BackupError::io("failed to create backup directory", &target_dir, e))?;

    let (file_count, total_size) = copy_dir_recursive(&source, &target_dir, false)?;

    let metadata = super::metadata::BackupMetadata {
        version: version_info.version,
        branch: version_info.branch,
        state: "snapshot".to_string(),
        timestamp: super::metadata::generate_timestamp(),
        file_count,
        total_size_bytes: total_size,
        source_path: config.saved_games.to_string_lossy().to_string(),
        source_type: "saved-games".to_string(),
    };

    let backup_path = target_dir_parent(&target_dir)?;
    super::metadata::save_metadata(backup_path, &metadata)?;

    Ok(BackupResult {
        file_count,
        total_size_bytes: total_size,
        backup_path: backup_path.to_path_buf(),
    })
}

/// Backs up the F-14 aircraft module (Lua files only).
///
/// The F-14 module directory contains cockpit bindings, device/command definitions,
/// radio configs, and input mappings. Only `.lua` files are backed up — textures,
/// models, and DLLs are skipped since we only need the Lua sources for bindings,
/// mocking, and migration tracking.
pub fn backup_f14_module(config: &BackupConfig) -> Result<BackupResult, BackupError> {
    let lockfile = config.backup_dir.join(".lock");
    if lockfile.exists() {
        return Err(BackupError::ConcurrentOperation);
    }

    fs::create_dir_all(&config.backup_dir)
        .map_err(|e| BackupError::io("failed to create backup directory", &config.backup_dir, e))?;

    fs::write(&lockfile, "locked")
        .map_err(|e| BackupError::io("failed to create backup lockfile", &lockfile, e))?;
    let _lock_guard = LockGuard::new(lockfile.clone());

    let dcs_root = if is_wsl() {
        windows_to_wsl_path(
            config
                .dcs_root
                .to_str()
                .ok_or_else(|| BackupError::invalid_path_encoding(&config.dcs_root))?,
        )
    } else {
        config.dcs_root.clone()
    };

    let version_info = get_dcs_version(&dcs_root)?;

    let source = dcs_root.join("Mods").join("aircraft").join("F14");
    if !source.exists() {
        return Err(BackupError::MissingPath {
            kind: "F-14 module directory",
            path: source.clone(),
        });
    }

    let target_dir = config
        .backup_dir
        .join(&version_info.full_version)
        .join("f14-module");

    if target_dir.exists() {
        eprintln!("Skipping: backup already exists at {:?}", target_dir);
        let meta = super::metadata::load_metadata(&target_dir).unwrap_or_else(|_| {
            super::metadata::BackupMetadata {
                version: version_info.version.clone(),
                branch: version_info.branch.clone(),
                state: "snapshot".to_string(),
                timestamp: String::new(),
                file_count: 0,
                total_size_bytes: 0,
                source_path: source.to_string_lossy().to_string(),
                source_type: "f14-module".to_string(),
            }
        });
        return Ok(BackupResult {
            file_count: meta.file_count,
            total_size_bytes: meta.total_size_bytes,
            backup_path: target_dir,
        });
    }

    fs::create_dir_all(&target_dir)
        .map_err(|e| BackupError::io("failed to create backup directory", &target_dir, e))?;

    let (file_count, total_size) = copy_dir_recursive(&source, &target_dir, true)?;

    let metadata = super::metadata::BackupMetadata {
        version: version_info.version,
        branch: version_info.branch,
        state: "snapshot".to_string(),
        timestamp: super::metadata::generate_timestamp(),
        file_count,
        total_size_bytes: total_size,
        source_path: source.to_string_lossy().to_string(),
        source_type: "f14-module".to_string(),
    };

    super::metadata::save_metadata(&target_dir, &metadata)?;

    Ok(BackupResult {
        file_count,
        total_size_bytes: total_size,
        backup_path: target_dir,
    })
}

#[derive(Debug)]
pub struct RestoreResult {
    pub file_count: usize,
    pub restored_from: PathBuf,
}

pub fn restore_scripts(
    backup_path: &Path,
    target_dcs_root: &Path,
) -> Result<RestoreResult, BackupError> {
    if is_dcs_running() {
        return Err(BackupError::DcsRunning);
    }

    if !backup_path.exists() {
        return Err(BackupError::backup_not_found(backup_path));
    }

    load_metadata(backup_path).map_err(|_| BackupError::invalid_backup_metadata(backup_path))?;

    let scripts_source = backup_path.join("Scripts");
    if !scripts_source.exists() {
        return Err(BackupError::MissingPath {
            kind: "backup Scripts directory",
            path: scripts_source.clone(),
        });
    }

    let scripts_target = target_dcs_root.join("Scripts");

    let safety_backup_dir = target_dcs_root
        .parent()
        .unwrap_or(target_dcs_root)
        .join(".dcs-restore-safety");
    if scripts_target.exists() {
        fs::create_dir_all(&safety_backup_dir).map_err(|e| {
            BackupError::io(
                "failed to create safety backup directory",
                &safety_backup_dir,
                e,
            )
        })?;

        let safety_backup_path = safety_backup_dir.join(format!(
            "pre-restore-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs()
        ));

        for entry in WalkDir::new(&scripts_target)
            .follow_links(false)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
        {
            let rel_path = match entry.path().strip_prefix(&scripts_target) {
                Ok(rel_path) => rel_path,
                Err(_) => continue,
            };
            let safety_target = safety_backup_path.join(rel_path);
            if let Some(parent) = safety_target.parent() {
                fs::create_dir_all(parent).ok();
            }
            fs::copy(entry.path(), &safety_target).ok();
        }
    }

    let mut file_count = 0;
    for entry in WalkDir::new(&scripts_source)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
    {
        let rel_path = entry
            .path()
            .strip_prefix(&scripts_source)
            .map_err(|e| BackupError::strip_prefix(entry.path(), &scripts_source, e))?;
        let target_path = scripts_target.join(rel_path);

        if let Some(parent) = target_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| BackupError::io("failed to create restore directory", parent, e))?;
        }

        fs::copy(entry.path(), &target_path)
            .map_err(|e| BackupError::io("failed to restore backup file", &target_path, e))?;

        file_count += 1;
    }

    Ok(RestoreResult {
        file_count,
        restored_from: backup_path.to_path_buf(),
    })
}

/// RAII guard for lockfile cleanup
struct LockGuard {
    path: PathBuf,
}

impl LockGuard {
    fn new(path: PathBuf) -> Self {
        LockGuard { path }
    }
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn target_dir_parent(path: &Path) -> Result<&Path, BackupError> {
    path.parent()
        .ok_or_else(|| BackupError::missing_parent(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn test_detect_patched_state() {
        let temp = TempDir::new().unwrap();
        let scripts = temp.path();
        let panel_dir = scripts.join("UI").join("RadioCommandDialogPanel");
        fs::create_dir_all(&panel_dir).unwrap();

        // Create patched file
        let panel_file = panel_dir.join("RadioCommandDialogsPanel.lua");
        fs::write(
            &panel_file,
            "-- VAICOM patch\nbase.vaicom = {}\nfunction vaicom_loop() end",
        )
        .unwrap();

        assert_eq!(detect_backup_state(scripts), BackupState::Patched);
    }

    #[test]
    fn test_detect_original_state() {
        let temp = TempDir::new().unwrap();
        let scripts = temp.path();
        let panel_dir = scripts.join("UI").join("RadioCommandDialogPanel");
        fs::create_dir_all(&panel_dir).unwrap();

        // Create original file (no VAICOM signature)
        let panel_file = panel_dir.join("RadioCommandDialogsPanel.lua");
        fs::write(
            &panel_file,
            "-- Original DCS file\nfunction initialize() end",
        )
        .unwrap();

        assert_eq!(detect_backup_state(scripts), BackupState::Original);
    }

    #[test]
    fn test_detect_unknown_state() {
        let temp = TempDir::new().unwrap();
        // Empty directory - no RadioCommandDialogsPanel.lua
        assert_eq!(detect_backup_state(temp.path()), BackupState::Unknown);
    }

    #[test]
    fn test_copy_dir_recursive_copies_all_files() {
        let source = TempDir::new().unwrap();
        let target = TempDir::new().unwrap();

        // Create mixed file types
        fs::write(source.path().join("script.lua"), "lua content").unwrap();
        fs::write(source.path().join("texture.png"), "png content").unwrap();
        fs::write(source.path().join("model.dll"), "dll content").unwrap();
        fs::write(source.path().join("old.lua.bak"), "bak content").unwrap();

        let (count, _size) = copy_dir_recursive(source.path(), target.path(), false).unwrap();

        // Should copy all except .lua.bak
        assert_eq!(count, 3);
        assert!(target.path().join("script.lua").exists());
        assert!(target.path().join("texture.png").exists());
        assert!(target.path().join("model.dll").exists());
        assert!(!target.path().join("old.lua.bak").exists());
    }

    #[test]
    fn test_copy_dir_recursive_lua_only() {
        let source = TempDir::new().unwrap();
        let target = TempDir::new().unwrap();

        // Create mixed file types
        fs::write(source.path().join("script.lua"), "lua content").unwrap();
        fs::write(source.path().join("UPPER.LUA"), "upper lua").unwrap();
        fs::write(source.path().join("texture.png"), "png content").unwrap();
        fs::write(source.path().join("model.dll"), "dll content").unwrap();
        fs::write(source.path().join("config.txt"), "text content").unwrap();

        let (count, _size) = copy_dir_recursive(source.path(), target.path(), true).unwrap();

        // Should only copy .lua files (case-insensitive)
        assert_eq!(count, 2);
        assert!(target.path().join("script.lua").exists());
        assert!(target.path().join("UPPER.LUA").exists());
        assert!(!target.path().join("texture.png").exists());
        assert!(!target.path().join("model.dll").exists());
        assert!(!target.path().join("config.txt").exists());
    }

    #[test]
    fn test_copy_dir_recursive_preserves_subdirs() {
        let source = TempDir::new().unwrap();
        let target = TempDir::new().unwrap();

        let subdir = source.path().join("Cockpit").join("Scripts");
        fs::create_dir_all(&subdir).unwrap();
        fs::write(subdir.join("devices.lua"), "devices").unwrap();
        fs::write(source.path().join("entry.lua"), "entry").unwrap();

        let (count, _size) = copy_dir_recursive(source.path(), target.path(), true).unwrap();

        assert_eq!(count, 2);
        assert!(target.path().join("entry.lua").exists());
        assert!(target
            .path()
            .join("Cockpit")
            .join("Scripts")
            .join("devices.lua")
            .exists());
    }

    #[test]
    fn test_backup_skips_bak_files() {
        let source = TempDir::new().unwrap();
        let target = TempDir::new().unwrap();

        // Create source structure
        let scripts = source.path().join("Scripts");
        fs::create_dir_all(&scripts).unwrap();
        fs::write(scripts.join("test.lua"), "content").unwrap();
        fs::write(scripts.join("test.lua.bak"), "backup content").unwrap();

        // Create minimal autoupdate.cfg
        fs::write(
            source.path().join("autoupdate.cfg"),
            r#"{"version": "2.9.0", "branch": "test"}"#,
        )
        .unwrap();

        let config = BackupConfig {
            dcs_root: source.path().to_path_buf(),
            saved_games: source.path().to_path_buf(),
            backup_dir: target.path().to_path_buf(),
            state: BackupState::Original,
        };

        let result = backup_scripts(&config);
        assert!(result.is_ok(), "Backup should succeed");

        let backup_result = result.unwrap();
        // Should only copy test.lua, not test.lua.bak
        assert_eq!(backup_result.file_count, 1);

        // Verify .bak file was NOT copied
        let backup_scripts = backup_result.backup_path.join("Scripts");
        assert!(backup_scripts.join("test.lua").exists());
        assert!(!backup_scripts.join("test.lua.bak").exists());
    }

    #[test]
    fn test_all_backup_sources_without_branch() {
        let source = TempDir::new().unwrap();
        let target = TempDir::new().unwrap();
        let saved_games = source.path().join("SavedGames");
        for dir in [
            source.path().join("Scripts"),
            saved_games.join("Scripts"),
            source.path().join("Mods/aircraft/F14"),
        ] {
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("test.lua"), "snapshot content").unwrap();
        }
        fs::write(
            source.path().join("autoupdate.cfg"),
            r#"{"version": "2.9.30.28738"}"#,
        )
        .unwrap();
        let config = BackupConfig {
            dcs_root: source.path().to_path_buf(),
            saved_games,
            backup_dir: target.path().to_path_buf(),
            state: BackupState::Patched,
        };
        let version_dir = target.path().join("2.9.30.28738");

        for (result, relative_dir, relative_file) in [
            (backup_scripts(&config), "patched", "Scripts/test.lua"),
            (
                backup_saved_games(&config),
                "saved-games",
                "Scripts/test.lua",
            ),
            (backup_f14_module(&config), "f14-module", "test.lua"),
        ] {
            let backup = result.unwrap();
            assert_eq!(backup.backup_path, version_dir.join(relative_dir));
            assert_eq!(backup.file_count, 1);
            assert_eq!(
                fs::read_to_string(backup.backup_path.join(relative_file)).unwrap(),
                "snapshot content"
            );
            let metadata = super::super::metadata::load_metadata(&backup.backup_path).unwrap();
            assert_eq!(metadata.version, "2.9.30.28738");
            assert_eq!(metadata.branch, "");
        }
        let backups = super::super::metadata::list_backups(target.path());
        assert_eq!(backups.len(), 3);
    }
}
