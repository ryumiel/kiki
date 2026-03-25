use super::config::{DcsVersion, PatcherConfig};
use super::lua_files::{LuaFileType, CORE_LUA_FILES};
use super::state::{install_id, DcsPatcherPaths};
use kiki_core::paths::AppPaths;
use std::io;
use std::path::PathBuf;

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
        let vaicom_files = config.vaicom_files_path();
        let files: Vec<PlannedPatchFile> = CORE_LUA_FILES
            .iter()
            .map(|lua_file| PlannedPatchFile {
                file_id: lua_file.name,
                scope: if lua_file.is_root {
                    PatchScope::Root
                } else {
                    PatchScope::SavedGames
                },
                target_path: lua_file.target_path(&config.dcs.root, &config.dcs.saved_games),
                orig_source_path: lua_file.orig_source_path(&vaicom_files),
                append_source_path: lua_file.append_source_path(&vaicom_files),
                operation: lua_file.file_type,
                writes_protected_path: lua_file.is_root,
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
    use super::{branch_key, PatchPlan, PatchScope};
    use crate::patcher::{DcsInstallation, DcsVersion, PatcherConfig};
    use serial_test::serial;
    use std::env;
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

    fn sample_config(root: &str) -> PatcherConfig {
        PatcherConfig {
            dcs: DcsInstallation {
                root: PathBuf::from(root),
                saved_games: PathBuf::from(r"C:\Users\Test\Saved Games\DCS.openbeta"),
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
    fn patch_plan_marks_root_files_as_requiring_elevation() {
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", r"D:\tmp\kiki-data");
        let config = sample_config(r"C:\Program Files\Eagle Dynamics\DCS World OpenBeta");
        let plan = PatchPlan::from_config(&config, super::resolve_patcher_paths());

        assert!(plan.requires_elevation);
        assert_eq!(plan.files.len(), 7);
        assert!(plan.files.iter().any(|file| file.writes_protected_path));
        assert!(plan.files.iter().any(|file| file.scope == PatchScope::Root));
        assert!(plan
            .files
            .iter()
            .any(|file| file.scope == PatchScope::SavedGames));
        assert!(plan.state_file.is_some());
        assert!(plan.backups_dir.is_some());
        assert!(plan.lock_file.is_some());
    }
}
