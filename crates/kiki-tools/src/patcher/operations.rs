use super::backup::{
    capture_plan_backups, expected_patched_bytes, resolve_existing_backup_path, sha256_hex,
    validate_captured_backups, BackupStoreError,
};
use super::config::PatcherConfig;
use super::plan::{branch_key, PatchPlan, PlannedPatchFile};
use super::state::{
    acquire_install_lock, load_install_state, write_file_atomic, write_install_state_atomic,
    InstallState, ManagedFileOperation, ManagedFileState, TransactionState,
};
use super::status::{
    build_status_report, build_status_report_from_plan, PatchStatus, PatchStatusReport,
};
use std::fs;
use std::path::Path;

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
        self.status_report().status
    }

    pub fn status_report(&self) -> PatchStatusReport {
        build_status_report(&self.config)
    }

    pub fn apply(&self) -> Vec<PatchResult> {
        let plan = PatchPlan::from_config(&self.config);

        if self.config.dry_run {
            return plan
                .files
                .iter()
                .map(|file| PatchResult {
                    file_name: file.file_id.to_string(),
                    success: true,
                    message: format!("[DRY RUN] Would patch {:?}", file.target_path),
                })
                .collect();
        }

        let state_file = match plan.state_file.as_ref() {
            Some(path) => path,
            None => {
                return vec![transaction_failure(
                    "apply",
                    plan.state_path_error
                        .as_deref()
                        .unwrap_or("patch plan did not resolve a usable state path"),
                )];
            }
        };
        let lock_file = match plan.lock_file.as_ref() {
            Some(path) => path,
            None => {
                return vec![transaction_failure(
                    "apply",
                    plan.state_path_error
                        .as_deref()
                        .unwrap_or("patch plan did not resolve a usable install lock path"),
                )];
            }
        };
        let _install_lock = match acquire_install_lock(lock_file) {
            Ok(lock) => lock,
            Err(error) => {
                return vec![transaction_failure(
                    "apply",
                    &format!("failed to acquire install-scoped lock: {error}"),
                )];
            }
        };

        let status_report = build_status_report_from_plan(plan.clone());
        if matches!(
            status_report.status,
            PatchStatus::UnmanagedPatched | PatchStatus::Partial
        ) {
            return vec![transaction_failure(
                "apply",
                "install already contains unmanaged patch signatures; refusing to adopt a modified install without an explicit migration flow",
            )];
        }

        let install_dir = state_file
            .parent()
            .expect("state files should have an install directory");
        if install_dir.exists() {
            if state_file.exists() {
                return match load_install_state(state_file) {
                    Ok(_) => vec![transaction_failure(
                        "apply",
                        "managed patcher state already exists for this installation; refusing to overwrite the rollback baseline",
                    )],
                    Err(error) => vec![transaction_failure(
                        "apply",
                        &format!(
                            "existing install state is unreadable; refusing to overwrite the rollback baseline: {error}"
                        ),
                    )],
                };
            }
            if let Err(error) = fs::remove_dir_all(install_dir) {
                return vec![transaction_failure(
                    "apply",
                    &format!(
                        "install-scoped patcher state directory exists without a state file, but cleanup failed: {error}"
                    ),
                )];
            }
        }

        let entries = match capture_plan_backups(&plan) {
            Ok(entries) => entries,
            Err(error) => {
                return vec![cleanup_apply_install_dir_on_failure(
                    install_dir,
                    backup_failure("apply", error),
                )]
            }
        };
        if let Err(error) = validate_captured_backups(&plan, &entries) {
            return vec![cleanup_apply_install_dir_on_failure(
                install_dir,
                backup_failure("apply", error),
            )];
        }

        let mut state = InstallState::new(
            self.config.dcs.root.clone(),
            self.config.dcs.saved_games.clone(),
            branch_key(self.config.dcs.version),
        );
        state.tool_version = Some(env!("CARGO_PKG_VERSION").to_string());
        state.entries = entries;

        if let Err(error) = write_install_state_atomic(state_file, &state) {
            return vec![cleanup_apply_install_dir_on_failure(
                install_dir,
                transaction_failure(
                    "apply",
                    &format!("failed to persist preparing state: {error}"),
                ),
            )];
        }

        let backups_dir = plan
            .backups_dir
            .as_ref()
            .expect("state path and backups path should align");
        let mut results = Vec::with_capacity(plan.files.len());
        for (index, file) in plan.files.iter().enumerate() {
            match apply_planned_file(file, &state.entries[index], backups_dir) {
                Ok(message) => {
                    state.entries[index].patch_applied = true;
                    if let Err(error) = write_install_state_atomic(state_file, &state) {
                        results.push(PatchResult {
                            file_name: file.file_id.to_string(),
                            success: false,
                            message: format!(
                                "patched target but failed to persist patch state: {error}"
                            ),
                        });
                        return results;
                    }
                    results.push(PatchResult {
                        file_name: file.file_id.to_string(),
                        success: true,
                        message,
                    });
                }
                Err(error) => {
                    results.push(PatchResult {
                        file_name: file.file_id.to_string(),
                        success: false,
                        message: error,
                    });
                    return results;
                }
            }
        }

        state.transaction_state = TransactionState::Committed;
        if let Err(error) = write_install_state_atomic(state_file, &state) {
            results.push(transaction_failure(
                "apply",
                &format!("patches were written but commit state could not be finalized: {error}"),
            ));
            return results;
        }

        results
    }

    pub fn revert(&self) -> Vec<PatchResult> {
        let plan = PatchPlan::from_config(&self.config);

        if self.config.dry_run {
            return plan
                .files
                .iter()
                .map(|file| PatchResult {
                    file_name: file.file_id.to_string(),
                    success: true,
                    message: format!("[DRY RUN] Would revert {:?}", file.target_path),
                })
                .collect();
        }

        let state_file = match plan.state_file.as_ref() {
            Some(path) => path,
            None => {
                return vec![transaction_failure(
                    "revert",
                    plan.state_path_error
                        .as_deref()
                        .unwrap_or("patch plan did not resolve a usable state path"),
                )];
            }
        };
        let lock_file = match plan.lock_file.as_ref() {
            Some(path) => path,
            None => {
                return vec![transaction_failure(
                    "revert",
                    plan.state_path_error
                        .as_deref()
                        .unwrap_or("patch plan did not resolve a usable install lock path"),
                )];
            }
        };
        let _install_lock = match acquire_install_lock(lock_file) {
            Ok(lock) => lock,
            Err(error) => {
                return vec![transaction_failure(
                    "revert",
                    &format!("failed to acquire install-scoped lock: {error}"),
                )];
            }
        };

        let mut state = match load_install_state(state_file) {
            Ok(state) => state,
            Err(error) => {
                return vec![transaction_failure(
                    "revert",
                    &format!("failed to load install state: {error}"),
                )];
            }
        };

        if let Err(message) = verify_state_matches_plan(&state, &plan) {
            return vec![transaction_failure("revert", &message)];
        }
        if let Err(error) = validate_captured_backups(&plan, &state.entries) {
            return vec![backup_failure("revert", error)];
        }

        if state.transaction_state == TransactionState::Committed {
            state.transaction_state = TransactionState::Preparing;
            if let Err(error) = write_install_state_atomic(state_file, &state) {
                return vec![transaction_failure(
                    "revert",
                    &format!("failed to persist preparing revert state: {error}"),
                )];
            }
        }

        let backups_dir = plan
            .backups_dir
            .as_ref()
            .expect("state path and backups path should align");
        let mut results = Vec::with_capacity(state.entries.len());
        for index in 0..state.entries.len() {
            let planned = match find_planned_file(&plan, &state.entries[index].file_id) {
                Some(planned) => planned,
                None => {
                    results.push(PatchResult {
                        file_name: state.entries[index].file_id.clone(),
                        success: false,
                        message: "managed state entry did not match any planned file".to_string(),
                    });
                    return results;
                }
            };

            match revert_planned_file(planned, &state.entries[index], backups_dir) {
                Ok(message) => {
                    state.entries[index].patch_applied = false;
                    if let Err(error) = write_install_state_atomic(state_file, &state) {
                        results.push(PatchResult {
                            file_name: planned.file_id.to_string(),
                            success: false,
                            message: format!(
                                "reverted target but failed to persist patch state: {error}"
                            ),
                        });
                        return results;
                    }
                    results.push(PatchResult {
                        file_name: planned.file_id.to_string(),
                        success: true,
                        message,
                    });
                }
                Err(error) => {
                    results.push(PatchResult {
                        file_name: planned.file_id.to_string(),
                        success: false,
                        message: error,
                    });
                    return results;
                }
            }
        }

        if let Some(install_dir) = state_file.parent() {
            if let Err(error) = fs::remove_dir_all(install_dir) {
                results.push(transaction_failure(
                    "revert",
                    &format!("revert succeeded but failed to clean patcher state: {error}"),
                ));
            }
        }

        results
    }
}

fn apply_planned_file(
    file: &PlannedPatchFile,
    entry: &ManagedFileState,
    backups_dir: &Path,
) -> Result<String, String> {
    let backup_bytes = read_backup_bytes(backups_dir, entry).map_err(|error| error.to_string())?;
    let patched_bytes =
        expected_patched_bytes(file, backup_bytes.as_deref()).map_err(|error| error.to_string())?;

    if let Some(parent) = file.target_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("failed to create target directory: {error}"))?;
    }

    write_file_atomic(&file.target_path, &patched_bytes)
        .map_err(|error| format!("failed to write patched target atomically: {error}"))?;

    Ok(format!("Patched {:?}", file.target_path))
}

fn revert_planned_file(
    file: &PlannedPatchFile,
    entry: &ManagedFileState,
    backups_dir: &Path,
) -> Result<String, String> {
    let current_bytes = fs::read(&file.target_path).ok();
    let current_hash = current_bytes.as_deref().map(sha256_hex);
    let before_hash = entry.sha256_before.clone();
    let after_hash = entry.sha256_after.clone();

    let looks_original = if entry.existed_before {
        current_hash == before_hash
    } else {
        current_bytes.is_none()
    };
    let looks_patched = current_hash == after_hash;

    if looks_original {
        return Ok(format!("Already reverted {:?}", file.target_path));
    }

    if !looks_patched {
        return Err(format!(
            "current target no longer matches recorded patched state for {:?}",
            file.target_path
        ));
    }

    if entry.existed_before {
        let backup_bytes = read_backup_bytes(backups_dir, entry)
            .map_err(|error| format!("failed to read backup bytes: {error}"))?
            .ok_or_else(|| "existing file was missing its captured backup".to_string())?;
        if let Some(parent) = file.target_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("failed to create target directory: {error}"))?;
        }
        write_file_atomic(&file.target_path, &backup_bytes)
            .map_err(|error| format!("failed to restore backup atomically: {error}"))?;
        return Ok(format!("Reverted {:?}", file.target_path));
    }

    if file.target_path.exists() {
        fs::remove_file(&file.target_path)
            .map_err(|error| format!("failed to remove created target: {error}"))?;
        cleanup_empty_parent(file.target_path.parent());
    }
    Ok(format!("Removed {:?}", file.target_path))
}

fn read_backup_bytes(
    backups_dir: &Path,
    entry: &ManagedFileState,
) -> Result<Option<Vec<u8>>, BackupStoreError> {
    match &entry.backup_rel_path {
        Some(rel_path) => {
            let backup_path = resolve_existing_backup_path(backups_dir, rel_path)?;
            fs::read(&backup_path).map(Some).map_err(|source| {
                BackupStoreError::io("failed to read captured backup", &backup_path, source)
            })
        }
        None => Ok(None),
    }
}

fn verify_state_matches_plan(state: &InstallState, plan: &PatchPlan) -> Result<(), String> {
    if state.install_id != plan.install_id {
        return Err("install state did not match the current patch plan".to_string());
    }
    if state.dcs_root != plan.dcs_root {
        return Err("install state was recorded for a different DCS root".to_string());
    }
    if state.saved_games != plan.saved_games {
        return Err("install state was recorded for a different Saved Games path".to_string());
    }
    if state.branch != plan.branch {
        return Err("install state was recorded for a different DCS branch".to_string());
    }
    if state.entries.len() != plan.files.len() {
        return Err("install state did not contain the expected managed file count".to_string());
    }

    for entry in &state.entries {
        let planned = find_planned_file(plan, &entry.file_id).ok_or_else(|| {
            format!(
                "install state contained an unexpected managed entry '{}'",
                entry.file_id
            )
        })?;

        if entry.target_path != planned.target_path {
            return Err(format!(
                "install state entry '{}' targeted a different path than the current patch plan",
                entry.file_id
            ));
        }

        if entry.operation != managed_operation(planned) {
            return Err(format!(
                "install state entry '{}' recorded a different operation than the current patch plan",
                entry.file_id
            ));
        }
    }

    Ok(())
}

fn find_planned_file<'a>(plan: &'a PatchPlan, file_id: &str) -> Option<&'a PlannedPatchFile> {
    plan.files.iter().find(|file| file.file_id == file_id)
}

fn managed_operation(file: &PlannedPatchFile) -> ManagedFileOperation {
    match file.operation {
        super::lua_files::LuaFileType::Append => ManagedFileOperation::Append,
        super::lua_files::LuaFileType::Replace => ManagedFileOperation::Replace,
    }
}

fn cleanup_empty_parent(parent: Option<&Path>) {
    if let Some(parent) = parent {
        let is_empty = parent
            .read_dir()
            .ok()
            .and_then(|mut entries| entries.next().transpose().ok())
            .flatten()
            .is_none();
        if is_empty {
            let _ = fs::remove_dir(parent);
        }
    }
}

fn transaction_failure(action: &str, message: &str) -> PatchResult {
    PatchResult {
        file_name: format!("__{action}__"),
        success: false,
        message: message.to_string(),
    }
}

fn backup_failure(action: &str, error: BackupStoreError) -> PatchResult {
    transaction_failure(action, &error.to_string())
}

fn cleanup_apply_install_dir_on_failure(install_dir: &Path, failure: PatchResult) -> PatchResult {
    if !install_dir.exists() {
        return failure;
    }

    match fs::remove_dir_all(install_dir) {
        Ok(()) => failure,
        Err(error) => PatchResult {
            message: format!(
                "{} Cleanup of incomplete install-scoped patcher state also failed: {}",
                failure.message, error
            ),
            ..failure
        },
    }
}

pub fn is_dcs_running() -> bool {
    let skip_check = std::env::var("KIKI_SKIP_DCS_RUNNING_CHECK")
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

#[cfg(test)]
mod tests {
    use super::PatchOperation;
    use crate::patcher::{
        load_install_state, write_install_state_atomic, DcsInstallation, DcsVersion, PatchPlan,
        PatcherConfig, TransactionState,
    };
    use serial_test::serial;
    use std::env;
    use std::fs;
    use std::path::Path;
    use tempfile::TempDir;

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

    fn sample_config(root: &Path, saved_games: &Path, vaicom_source: &Path) -> PatcherConfig {
        PatcherConfig {
            dcs: DcsInstallation {
                root: root.to_path_buf(),
                saved_games: saved_games.to_path_buf(),
                version: DcsVersion::OpenBeta,
            },
            vaicom_source: vaicom_source.to_path_buf(),
            dry_run: false,
            verbose: false,
        }
    }

    fn write_patch_sources(base: &Path) {
        let files = base.join("VAICOM").join("Resources").join("Files");
        fs::create_dir_all(&files).unwrap();
        let fixtures = [
            ("Orig.Core.RadioCommandDialogsPanel.lua", "orig-panel"),
            (
                "Append.Core.RadioCommandDialogsPanel.lua",
                "-- patch panel\nbase.vaicom = {}",
            ),
            ("Orig.Core.TabSheetBar.lua", "orig-tab"),
            ("Append.Core.TabSheetBar.lua", "-- patch tab"),
            ("Orig.Core.speech.lua", "orig-speech"),
            ("Append.Core.speech.lua", "-- patch speech"),
            ("Orig.Core.common.lua", "orig-common"),
            ("Append.Core.common.lua", "-- patch common"),
            ("Orig.Core.gameMessages.lua", "orig-game"),
            ("Append.Core.gameMessages.lua", "-- patch game"),
            ("Orig.Core.Export.lua", "orig-export"),
            ("Append.Core.Export.lua", "-- patch export"),
            ("Orig.Core.VAICOMPRO.export.lua", "orig-vaicom-export"),
            ("Append.Core.VAICOMPRO.export.lua", "-- patch vaicom export"),
        ];
        for (name, content) in fixtures {
            fs::write(files.join(name), content).unwrap();
        }
    }

    fn write_target(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    #[test]
    #[serial]
    fn apply_writes_committed_state() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config);
        let panel = &plan.files[0];
        write_target(&panel.target_path, "live panel");

        let op = PatchOperation::new(config.clone());
        let results = op.apply();
        assert!(results.iter().all(|result| result.success));

        let state = load_install_state(plan.state_file.as_ref().unwrap()).unwrap();
        assert_eq!(state.transaction_state, TransactionState::Committed);
        assert!(state.entries.iter().all(|entry| entry.patch_applied));

        let panel_after = fs::read_to_string(&panel.target_path).unwrap();
        assert_eq!(panel_after, "live panel\n-- patch panel\nbase.vaicom = {}");
    }

    #[test]
    #[serial]
    fn revert_restores_backups_and_removes_state() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config);
        let panel = &plan.files[0];
        write_target(&panel.target_path, "live panel");

        let op = PatchOperation::new(config.clone());
        assert!(op.apply().iter().all(|result| result.success));
        assert!(op.revert().iter().all(|result| result.success));

        let panel_after = fs::read_to_string(&panel.target_path).unwrap();
        assert_eq!(panel_after, "live panel");
        assert!(!plan.state_file.as_ref().unwrap().exists());
    }

    #[test]
    #[serial]
    fn revert_from_preparing_recovers_patched_files() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config);
        let panel = &plan.files[0];
        write_target(&panel.target_path, "live panel");

        let op = PatchOperation::new(config.clone());
        assert!(op.apply().iter().all(|result| result.success));

        let mut state = load_install_state(plan.state_file.as_ref().unwrap()).unwrap();
        state.transaction_state = TransactionState::Preparing;
        write_install_state_atomic(plan.state_file.as_ref().unwrap(), &state).unwrap();

        assert!(op.revert().iter().all(|result| result.success));
        let panel_after = fs::read_to_string(&panel.target_path).unwrap();
        assert_eq!(panel_after, "live panel");
    }

    #[test]
    #[serial]
    fn revert_reports_drift_when_target_no_longer_matches_expected_hash() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config);
        let panel = &plan.files[0];
        write_target(&panel.target_path, "live panel");

        let op = PatchOperation::new(config.clone());
        assert!(op.apply().iter().all(|result| result.success));
        write_target(&panel.target_path, "edited after patch");

        let results = op.revert();
        assert!(results.iter().any(|result| !result.success));
        assert!(results[0]
            .message
            .contains("current target no longer matches recorded patched state"));
        assert!(plan.state_file.as_ref().unwrap().exists());
    }

    #[test]
    #[serial]
    fn second_apply_refuses_when_managed_state_already_exists() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config);
        let panel = &plan.files[0];
        write_target(&panel.target_path, "live panel");

        let op = PatchOperation::new(config.clone());
        assert!(op.apply().iter().all(|result| result.success));

        let second = op.apply();
        assert_eq!(second.len(), 1);
        assert!(!second[0].success);
        assert!(second[0]
            .message
            .contains("refusing to overwrite the rollback baseline"));
        assert!(plan.state_file.as_ref().unwrap().exists());
    }

    #[test]
    #[serial]
    fn apply_refuses_when_existing_state_file_is_invalid() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config);
        let panel = &plan.files[0];
        write_target(&panel.target_path, "live panel");

        let state_file = plan.state_file.as_ref().unwrap();
        if let Some(parent) = state_file.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(state_file, "{bad-json").unwrap();

        let op = PatchOperation::new(config);
        let results = op.apply();
        assert_eq!(results.len(), 1);
        assert!(!results[0].success);
        assert!(results[0]
            .message
            .contains("existing install state is unreadable"));
    }

    #[test]
    #[serial]
    fn apply_recovers_from_orphaned_install_directory_without_state_file() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config);
        let panel = &plan.files[0];
        write_target(&panel.target_path, "live panel");

        let install_dir = plan.state_file.as_ref().unwrap().parent().unwrap();
        fs::create_dir_all(install_dir.join("backups")).unwrap();
        fs::write(install_dir.join("backups").join("stale.bak"), "stale").unwrap();
        assert!(!plan.state_file.as_ref().unwrap().exists());

        let op = PatchOperation::new(config.clone());
        let results = op.apply();

        assert!(results.iter().all(|result| result.success));
        assert!(plan.state_file.as_ref().unwrap().exists());
        let panel_after = fs::read_to_string(&panel.target_path).unwrap();
        assert_eq!(panel_after, "live panel\n-- patch panel\nbase.vaicom = {}");
    }

    #[test]
    #[serial]
    fn apply_refuses_unmanaged_patched_install() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        for file in crate::patcher::CORE_LUA_FILES {
            let target = file.target_path(&config.dcs.root, &config.dcs.saved_games);
            let orig =
                fs::read_to_string(file.orig_source_path(&config.vaicom_files_path())).unwrap();
            let append =
                fs::read_to_string(file.append_source_path(&config.vaicom_files_path())).unwrap();
            write_target(&target, &format!("{orig}\n{append}"));
        }

        let op = PatchOperation::new(config.clone());
        let results = op.apply();

        assert_eq!(results.len(), 1);
        assert!(!results[0].success);
        assert!(results[0]
            .message
            .contains("refusing to adopt a modified install"));
        let plan = PatchPlan::from_config(&config);
        assert!(!plan.state_file.as_ref().unwrap().exists());
    }

    #[test]
    #[serial]
    fn revert_refuses_state_entry_with_mismatched_target_path() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config);
        let panel = &plan.files[0];
        write_target(&panel.target_path, "live panel");

        let op = PatchOperation::new(config.clone());
        assert!(op.apply().iter().all(|result| result.success));

        let mut state = load_install_state(plan.state_file.as_ref().unwrap()).unwrap();
        state.entries[0].target_path = dcs_root.path().join("tampered.lua");
        write_install_state_atomic(plan.state_file.as_ref().unwrap(), &state).unwrap();

        let results = op.revert();
        assert_eq!(results.len(), 1);
        assert!(!results[0].success);
        assert!(results[0]
            .message
            .contains("targeted a different path than the current patch plan"));
    }

    #[test]
    #[serial]
    fn revert_refuses_state_entry_with_escape_backup_path() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config);
        let panel = &plan.files[0];
        write_target(&panel.target_path, "live panel");

        let op = PatchOperation::new(config.clone());
        assert!(op.apply().iter().all(|result| result.success));

        let mut state = load_install_state(plan.state_file.as_ref().unwrap()).unwrap();
        let entry = state
            .entries
            .iter_mut()
            .find(|entry| entry.existed_before)
            .unwrap();
        entry.backup_rel_path = Some(std::path::PathBuf::from("..\\escape.bak"));
        write_install_state_atomic(plan.state_file.as_ref().unwrap(), &state).unwrap();

        let results = op.revert();
        assert_eq!(results.len(), 1);
        assert!(!results[0].success);
        assert!(results[0].message.contains("invalid backup path"));
    }
}
