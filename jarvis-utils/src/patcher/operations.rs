use super::config::PatcherConfig;
use super::lua_files::{LuaFile, LuaFileType, CORE_LUA_FILES};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PatchStatus {
    Patched,
    Vanilla,
    Unknown,
}

#[derive(Debug)]
pub struct PatchResult {
    pub file_name: String,
    pub success: bool,
    pub message: String,
}

pub struct PatchOperation {
    config: PatcherConfig,
}

impl PatchOperation {
    pub fn new(config: PatcherConfig) -> Self {
        Self { config }
    }

    pub fn check_status(&self) -> PatchStatus {
        let panel_file = CORE_LUA_FILES
            .iter()
            .find(|f| f.name == "RadioCommandDialogsPanel")
            .expect("RadioCommandDialogsPanel must be in CORE_LUA_FILES");

        let target = panel_file.target_path(&self.config.dcs.root, &self.config.dcs.saved_games);

        if !target.exists() {
            return PatchStatus::Unknown;
        }

        match fs::read_to_string(&target) {
            Ok(content) => {
                if content.contains("base.vaicom") {
                    PatchStatus::Patched
                } else {
                    PatchStatus::Vanilla
                }
            }
            Err(_) => PatchStatus::Unknown,
        }
    }

    pub fn apply(&self) -> Vec<PatchResult> {
        let vaicom_files = self.config.vaicom_files_path();
        let mut results = Vec::new();

        for lua_file in CORE_LUA_FILES {
            let result = self.apply_single(lua_file, &vaicom_files);
            results.push(result);
        }

        results
    }

    pub fn revert(&self) -> Vec<PatchResult> {
        let vaicom_files = self.config.vaicom_files_path();
        let mut results = Vec::new();

        for lua_file in CORE_LUA_FILES {
            let result = self.revert_single(lua_file, &vaicom_files);
            results.push(result);
        }

        results
    }

    fn apply_single(&self, lua_file: &LuaFile, vaicom_files: &Path) -> PatchResult {
        let target = lua_file.target_path(&self.config.dcs.root, &self.config.dcs.saved_games);
        let orig_source = lua_file.orig_source_path(vaicom_files);
        let append_source = lua_file.append_source_path(vaicom_files);

        if !orig_source.exists() {
            return PatchResult {
                file_name: lua_file.name.to_string(),
                success: false,
                message: format!("Original source not found: {:?}", orig_source),
            };
        }

        if !append_source.exists() {
            return PatchResult {
                file_name: lua_file.name.to_string(),
                success: false,
                message: format!("Append source not found: {:?}", append_source),
            };
        }

        let orig_content = match fs::read_to_string(&orig_source) {
            Ok(c) => c,
            Err(e) => {
                return PatchResult {
                    file_name: lua_file.name.to_string(),
                    success: false,
                    message: format!("Failed to read original: {}", e),
                }
            }
        };

        let append_content = match fs::read_to_string(&append_source) {
            Ok(c) => c,
            Err(e) => {
                return PatchResult {
                    file_name: lua_file.name.to_string(),
                    success: false,
                    message: format!("Failed to read append source: {}", e),
                }
            }
        };

        let patched_content = match lua_file.file_type {
            LuaFileType::Append => format!("{}\n{}", orig_content, append_content),
            LuaFileType::Replace => format!("{}\n{}", orig_content, append_content),
        };

        if self.config.dry_run {
            return PatchResult {
                file_name: lua_file.name.to_string(),
                success: true,
                message: format!("[DRY RUN] Would patch {:?}", target),
            };
        }

        if let Some(parent) = target.parent() {
            if !parent.exists() {
                if let Err(e) = fs::create_dir_all(parent) {
                    return PatchResult {
                        file_name: lua_file.name.to_string(),
                        success: false,
                        message: format!("Failed to create directory: {}", e),
                    };
                }
            }
        }

        self.backup_if_exists(&target);

        match fs::write(&target, patched_content) {
            Ok(_) => PatchResult {
                file_name: lua_file.name.to_string(),
                success: true,
                message: format!("Patched: {:?}", target),
            },
            Err(e) => PatchResult {
                file_name: lua_file.name.to_string(),
                success: false,
                message: format!("Failed to write: {}", e),
            },
        }
    }

    fn revert_single(&self, lua_file: &LuaFile, vaicom_files: &Path) -> PatchResult {
        let target = lua_file.target_path(&self.config.dcs.root, &self.config.dcs.saved_games);
        let orig_source = lua_file.orig_source_path(vaicom_files);

        if !orig_source.exists() {
            return PatchResult {
                file_name: lua_file.name.to_string(),
                success: false,
                message: format!("Original source not found: {:?}", orig_source),
            };
        }

        let orig_content = match fs::read_to_string(&orig_source) {
            Ok(c) => c,
            Err(e) => {
                return PatchResult {
                    file_name: lua_file.name.to_string(),
                    success: false,
                    message: format!("Failed to read original: {}", e),
                }
            }
        };

        if self.config.dry_run {
            return PatchResult {
                file_name: lua_file.name.to_string(),
                success: true,
                message: format!("[DRY RUN] Would revert {:?}", target),
            };
        }

        if lua_file.name == "VAICOMPRO.export" {
            if let Some(parent) = target.parent() {
                if parent.exists() {
                    let _ = fs::remove_dir_all(parent);
                }
            }
            return PatchResult {
                file_name: lua_file.name.to_string(),
                success: true,
                message: "Removed VAICOMPRO directory".to_string(),
            };
        }

        match fs::write(&target, orig_content) {
            Ok(_) => PatchResult {
                file_name: lua_file.name.to_string(),
                success: true,
                message: format!("Reverted: {:?}", target),
            },
            Err(e) => PatchResult {
                file_name: lua_file.name.to_string(),
                success: false,
                message: format!("Failed to write: {}", e),
            },
        }
    }

    fn backup_if_exists(&self, path: &PathBuf) {
        if path.exists() {
            let backup_path = path.with_extension("lua.bak");
            let _ = fs::copy(path, backup_path);
        }
    }
}

pub fn is_dcs_running() -> bool {
    let skip_check = std::env::var("JARVIS_SKIP_DCS_RUNNING_CHECK")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    if skip_check {
        return false;
    }

    #[cfg(windows)]
    {
        use std::process::Command;
        let output = Command::new("tasklist")
            .args(["/FI", "IMAGENAME eq DCS.exe", "/NH"])
            .output();

        match output {
            Ok(o) => {
                let stdout = String::from_utf8_lossy(&o.stdout);
                stdout.contains("DCS.exe")
            }
            Err(_) => false,
        }
    }

    #[cfg(not(windows))]
    {
        false
    }
}
