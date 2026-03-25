use super::config::{DcsVersion, PatcherConfig};
use super::lua_files::{LuaFileType, CORE_LUA_FILES};
use super::state::{install_id, DcsPatcherPaths};
use kiki_core::paths::AppPaths;
use std::fs::OpenOptions;
use std::io;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchScope {
    Root,
    SavedGames,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedPatchFile {
    pub file_id: &'static str,
    pub scope: PatchScope,
    pub target_path: PathBuf,
    pub orig_source_path: PathBuf,
    pub append_source_path: PathBuf,
    pub operation: LuaFileType,
    pub writes_protected_path: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchPlan {
    pub install_id: String,
    pub branch: &'static str,
    pub dcs_root: PathBuf,
    pub saved_games: PathBuf,
    pub state_file: Option<PathBuf>,
    pub backups_dir: Option<PathBuf>,
    pub lock_file: Option<PathBuf>,
    pub state_path_error: Option<String>,
    pub files: Vec<PlannedPatchFile>,
    pub requires_elevation: bool,
}

impl PatchPlan {
    pub fn from_config(config: &PatcherConfig, state_paths: io::Result<DcsPatcherPaths>) -> Self {
        Self::from_config_with_probe(config, state_paths, has_non_elevated_write_access)
    }

    pub(crate) fn from_config_with_probe<F>(
        config: &PatcherConfig,
        state_paths: io::Result<DcsPatcherPaths>,
        has_non_elevated_write_access: F,
    ) -> Self
    where
        F: Fn(&std::path::Path) -> bool,
    {
        let vaicom_files = config.vaicom_files_path();
        let files: Vec<PlannedPatchFile> = CORE_LUA_FILES
            .iter()
            .map(|lua_file| {
                let target_path = lua_file.target_path(&config.dcs.root, &config.dcs.saved_games);
                PlannedPatchFile {
                    file_id: lua_file.name,
                    scope: if lua_file.is_root {
                        PatchScope::Root
                    } else {
                        PatchScope::SavedGames
                    },
                    target_path: target_path.clone(),
                    orig_source_path: lua_file.orig_source_path(&vaicom_files),
                    append_source_path: lua_file.append_source_path(&vaicom_files),
                    operation: lua_file.file_type,
                    writes_protected_path: !has_non_elevated_write_access(&target_path),
                }
            })
            .collect();
        let branch = branch_key(config.dcs.version);
        let install_id = install_id(&config.dcs.root, branch);
        let state_paths = state_paths.map(|paths| {
            (
                paths.state_file(&config.dcs.root, branch),
                paths.backups_dir(&config.dcs.root, branch),
                paths.lock_file(&config.dcs.root, branch),
            )
        });
        let (state_file, backups_dir, lock_file, state_path_error) = match state_paths {
            Ok((state_file, backups_dir, lock_file)) => {
                (Some(state_file), Some(backups_dir), Some(lock_file), None)
            }
            Err(error) => (None, None, None, Some(error.to_string())),
        };

        Self {
            install_id,
            branch,
            dcs_root: config.dcs.root.clone(),
            saved_games: config.dcs.saved_games.clone(),
            state_file,
            backups_dir,
            lock_file,
            state_path_error,
            requires_elevation: files.iter().any(|file| file.writes_protected_path),
            files,
        }
    }

    pub fn file(&self, file_id: &str) -> Option<&PlannedPatchFile> {
        self.files.iter().find(|file| file.file_id == file_id)
    }

    pub fn requires_elevation_for_indices(&self, indices: &[usize]) -> bool {
        indices
            .iter()
            .copied()
            .filter_map(|index| self.files.get(index))
            .any(|file| file.writes_protected_path)
    }
}

fn has_non_elevated_write_access(target_path: &std::path::Path) -> bool {
    has_non_elevated_write_access_with_checks(
        target_path.exists(),
        can_open_existing_target_for_write(target_path),
        can_create_temp_file_in_parent(target_path),
    )
}

fn has_non_elevated_write_access_with_checks(
    target_exists: bool,
    can_open_existing_target: bool,
    can_create_temp_in_parent: bool,
) -> bool {
    if !can_create_temp_in_parent {
        return false;
    }

    if !target_exists {
        return true;
    }

    can_open_existing_target
}

fn can_open_existing_target_for_write(target_path: &std::path::Path) -> bool {
    OpenOptions::new().write(true).open(target_path).is_ok()
}

fn can_create_temp_file_in_parent(target_path: &std::path::Path) -> bool {
    let Some(parent) = existing_ancestor_directory(target_path) else {
        return false;
    };

    for attempt in 0..4 {
        let temp_path = parent.join(format!(
            ".kiki-write-probe-{}-{}-{attempt}.tmp",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
        {
            Ok(file) => {
                drop(file);
                let _ = std::fs::remove_file(&temp_path);
                return true;
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(_) => return false,
        }
    }

    false
}

fn existing_ancestor_directory(path: &std::path::Path) -> Option<&std::path::Path> {
    let mut current = path.parent();
    while let Some(candidate) = current {
        if candidate.is_dir() {
            return Some(candidate);
        }
        current = candidate.parent();
    }
    None
}

pub fn branch_key(version: DcsVersion) -> &'static str {
    match version {
        DcsVersion::Stable => "stable",
        DcsVersion::OpenBeta => "openbeta",
        DcsVersion::Steam => "steam",
    }
}

pub(crate) fn resolve_patcher_paths() -> io::Result<DcsPatcherPaths> {
    let app_paths = AppPaths::resolve()?;
    Ok(DcsPatcherPaths::from_app_paths(&app_paths))
}

#[cfg(test)]
mod tests {
    use super::{branch_key, has_non_elevated_write_access_with_checks, PatchPlan, PatchScope};
    use crate::patcher::{DcsInstallation, DcsVersion, PatcherConfig};
    use serial_test::serial;
    use std::env;
    use std::path::Path;
    use std::path::PathBuf;

    struct EnvGuard {
        key: &'static str,
        old: Option<String>,
    }

    impl EnvGuard {
        fn set(key: &'static str, value: &str) -> Self {
            let old = env::var(key).ok();
            env::set_var(key, value);
            Self { key, old }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            if let Some(value) = &self.old {
                env::set_var(self.key, value);
            } else {
                env::remove_var(self.key);
            }
        }
    }

    fn sample_config(root: &str, saved_games: &str) -> PatcherConfig {
        PatcherConfig {
            dcs: DcsInstallation {
                root: PathBuf::from(root),
                saved_games: PathBuf::from(saved_games),
                version: DcsVersion::OpenBeta,
            },
            vaicom_source: PathBuf::from(r"D:\workspace\kiki\third_party\VAICOM-Community"),
            dry_run: false,
            verbose: false,
        }
    }

    #[test]
    #[serial]
    fn branch_key_matches_expected_labels() {
        assert_eq!(branch_key(DcsVersion::OpenBeta), "openbeta");
        assert_eq!(branch_key(DcsVersion::Stable), "stable");
        assert_eq!(branch_key(DcsVersion::Steam), "steam");
    }

    #[test]
    #[serial]
    fn patch_plan_uses_actual_writability_for_elevation() {
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", r"D:\tmp\kiki-data");
        let dcs_root = tempfile::TempDir::new().unwrap();
        let saved_games = tempfile::TempDir::new().unwrap();
        let config = sample_config(
            dcs_root.path().to_string_lossy().as_ref(),
            saved_games.path().to_string_lossy().as_ref(),
        );
        let plan = PatchPlan::from_config(&config, super::resolve_patcher_paths());

        assert!(!plan.requires_elevation);
        assert_eq!(plan.files.len(), 7);
        assert!(plan.files.iter().all(|file| !file.writes_protected_path));
        assert!(plan.files.iter().any(|file| file.scope == PatchScope::Root));
        assert!(plan
            .files
            .iter()
            .any(|file| file.scope == PatchScope::SavedGames));
        assert!(plan.state_file.is_some());
        assert!(plan.backups_dir.is_some());
        assert!(plan.lock_file.is_some());
    }

    #[test]
    #[serial]
    fn patch_plan_marks_root_scope_as_protected_when_probe_denies_root_writes() {
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", r"D:\tmp\kiki-data");
        let dcs_root = tempfile::TempDir::new().unwrap();
        let saved_games = tempfile::TempDir::new().unwrap();
        let dcs_root_path = dcs_root.path().to_path_buf();
        let config = sample_config(
            dcs_root.path().to_string_lossy().as_ref(),
            saved_games.path().to_string_lossy().as_ref(),
        );
        let plan = PatchPlan::from_config_with_probe(
            &config,
            super::resolve_patcher_paths(),
            |path: &Path| !path.starts_with(&dcs_root_path),
        );

        assert!(plan.requires_elevation);
        assert!(plan
            .files
            .iter()
            .filter(|file| file.scope == PatchScope::Root)
            .all(|file| file.writes_protected_path));
        assert!(plan
            .files
            .iter()
            .filter(|file| file.scope == PatchScope::SavedGames)
            .all(|file| !file.writes_protected_path));
    }

    #[test]
    fn write_access_probe_requires_atomic_directory_permissions_for_existing_files() {
        assert!(!has_non_elevated_write_access_with_checks(
            true, true, false
        ));
        assert!(!has_non_elevated_write_access_with_checks(
            true, false, true
        ));
        assert!(has_non_elevated_write_access_with_checks(true, true, true));
        assert!(has_non_elevated_write_access_with_checks(
            false, false, true
        ));
    }
}
