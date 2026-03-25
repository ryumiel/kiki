use super::backup::{
    capture_plan_backups, count_append_signature_occurrences, expected_patched_bytes,
    has_append_partial_markers, has_append_signature_bytes, read_existing_backup_bytes,
    resolve_existing_backup_path, sha256_hex, strip_append_signature_bytes,
    validate_captured_backups, BackupStoreError,
};
use super::config::PatcherConfig;
use super::plan::{branch_key, resolve_patcher_paths, PatchPlan, PatchScope, PlannedPatchFile};
use super::state::{
    acquire_install_lock, load_install_state, write_file_atomic, write_install_state_atomic,
    InstallState, ManagedFileOperation, ManagedFileState, TransactionState,
};
use super::status::{
    build_status_report, build_status_report_from_plan, PatchStatus, PatchStatusReport,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct PatchResult {
    pub file_name: String,
    pub success: bool,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyMode {
    FreshInstall,
    ManagedRepair,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingFileAction {
    pub plan_index: usize,
    pub file_id: String,
    pub scope: PatchScope,
    pub target_path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingWritePlan {
    pub files: Vec<PendingFileAction>,
    pub requires_elevation: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyPreflight {
    Ready {
        report: PatchStatusReport,
        pending: PendingWritePlan,
        mode: ApplyMode,
    },
    Noop {
        report: PatchStatusReport,
        message: String,
    },
    Blocked {
        report: PatchStatusReport,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RevertPreflight {
    Ready {
        report: PatchStatusReport,
        pending: PendingWritePlan,
        cleanup_state_only: bool,
    },
    Noop {
        report: PatchStatusReport,
        message: String,
    },
    Blocked {
        report: PatchStatusReport,
        message: String,
    },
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

    pub fn preview_apply(&self) -> ApplyPreflight {
        let plan = build_patch_plan(&self.config);
        self.preview_apply_selection(&plan)
    }

    pub fn preview_revert(&self) -> RevertPreflight {
        let plan = build_patch_plan(&self.config);
        self.preview_revert_selection(&plan)
    }

    pub fn apply(&self) -> Vec<PatchResult> {
        let plan = build_patch_plan(&self.config);
        let preflight = self.preview_apply_selection(&plan);

        if self.config.dry_run {
            return dry_run_apply_results(preflight);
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

        match preflight {
            ApplyPreflight::Blocked { message, .. } => vec![transaction_failure("apply", &message)],
            ApplyPreflight::Noop { message, .. } => vec![PatchResult {
                file_name: "__apply__".to_string(),
                success: true,
                message,
            }],
            ApplyPreflight::Ready { pending, mode, .. } => {
                let indices = match pending_file_indices(&plan, &pending) {
                    Ok(indices) => indices,
                    Err(message) => return vec![transaction_failure("apply", &message)],
                };
                match mode {
                    ApplyMode::FreshInstall => {
                        self.apply_fresh_install(&plan, state_file, &indices)
                    }
                    ApplyMode::ManagedRepair => {
                        self.apply_managed_repair(&plan, state_file, &indices)
                    }
                }
            }
        }
    }

    pub fn revert(&self) -> Vec<PatchResult> {
        let plan = build_patch_plan(&self.config);
        let preflight = self.preview_revert_selection(&plan);

        if self.config.dry_run {
            return dry_run_revert_results(preflight);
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

        match preflight {
            RevertPreflight::Blocked { message, .. } => {
                vec![transaction_failure("revert", &message)]
            }
            RevertPreflight::Noop { message, .. } => vec![PatchResult {
                file_name: "__revert__".to_string(),
                success: true,
                message,
            }],
            RevertPreflight::Ready {
                pending,
                cleanup_state_only,
                ..
            } => {
                let indices = match pending_file_indices(&plan, &pending) {
                    Ok(indices) => indices,
                    Err(message) => return vec![transaction_failure("revert", &message)],
                };
                self.revert_managed_install(&plan, state_file, &indices, cleanup_state_only)
            }
        }
    }

    fn preview_apply_selection(&self, plan: &PatchPlan) -> ApplyPreflight {
        let report = build_status_report_from_plan(plan.clone());

        match report.transaction_state {
            None => preview_unmanaged_apply_selection(plan, report),
            Some(TransactionState::Preparing) => ApplyPreflight::Blocked {
                report,
                message: "apply refused: an interrupted managed patch transaction is still recorded. Inspect status and recover or revert before applying again.".to_string(),
            },
            Some(TransactionState::Committed) => {
                let state = match load_expected_install_state(plan) {
                    Ok(state) => state,
                    Err(message) => return ApplyPreflight::Blocked { report, message },
                };
                if let Err(message) = verify_state_matches_plan(&state, plan) {
                    return ApplyPreflight::Blocked { report, message };
                }

                let mut indices = Vec::new();
                for (index, diagnostic) in report.files.iter().enumerate() {
                    if diagnostic.is_internal {
                        continue;
                    }
                    match diagnostic.state {
                        super::status::PatchFileState::Patched => {}
                        super::status::PatchFileState::Vanilla
                        | super::status::PatchFileState::Missing => indices.push(index),
                        super::status::PatchFileState::Drifted => {
                            return ApplyPreflight::Blocked {
                                report,
                                message: "apply refused: managed patch state exists but one or more files drifted from the recorded before/after hashes. Revert or repair the drift explicitly before applying again.".to_string(),
                            };
                        }
                        super::status::PatchFileState::Error => {
                            return ApplyPreflight::Blocked {
                                report,
                                message: "apply refused: dcs-patcher could not validate the managed rollback baseline.".to_string(),
                            };
                        }
                    }
                }

                if indices.is_empty() {
                    return ApplyPreflight::Noop {
                        report,
                        message: "apply skipped: this installation is already managed and patched.".to_string(),
                    };
                }

                if let Err(error) = validate_selected_root_entries(plan, &state.entries, &indices)
                {
                    return ApplyPreflight::Blocked {
                        report,
                        message: format!(
                            "apply refused: managed Root repair requires intact rollback data for the files that need repair: {error}"
                        ),
                    };
                }

                ApplyPreflight::Ready {
                    report,
                    pending: pending_write_plan(plan, &indices),
                    mode: ApplyMode::ManagedRepair,
                }
            }
        }
    }

    fn preview_revert_selection(&self, plan: &PatchPlan) -> RevertPreflight {
        let report = build_status_report_from_plan(plan.clone());

        match report.transaction_state {
            None => match report.status {
                PatchStatus::Vanilla => RevertPreflight::Noop {
                    report,
                    message: "revert skipped: this installation is already vanilla and has no managed patch state.".to_string(),
                },
                PatchStatus::Partial | PatchStatus::UnmanagedPatched | PatchStatus::Patched => {
                    RevertPreflight::Blocked {
                        report,
                        message: "revert refused: no Kiki-managed rollback baseline exists for the current installation state.".to_string(),
                    }
                }
                PatchStatus::Preparing | PatchStatus::Drifted | PatchStatus::Unknown => {
                    RevertPreflight::Blocked {
                        report,
                        message: "revert refused: dcs-patcher could not establish a safe managed rollback plan.".to_string(),
                    }
                }
            },
            Some(_) => {
                let state = match load_expected_install_state(plan) {
                    Ok(state) => state,
                    Err(message) => return RevertPreflight::Blocked { report, message },
                };
                if let Err(message) = verify_state_matches_plan(&state, plan) {
                    return RevertPreflight::Blocked { report, message };
                }

                let mut indices = Vec::new();
                for (index, diagnostic) in report.files.iter().enumerate() {
                    if diagnostic.is_internal {
                        continue;
                    }
                    match diagnostic.state {
                        super::status::PatchFileState::Patched => indices.push(index),
                        super::status::PatchFileState::Vanilla
                        | super::status::PatchFileState::Missing => {}
                        super::status::PatchFileState::Drifted => {
                            return RevertPreflight::Blocked {
                                report,
                                message: "revert refused: one or more managed files no longer match the recorded patched bytes or original baseline.".to_string(),
                            };
                        }
                        super::status::PatchFileState::Error => {
                            return RevertPreflight::Blocked {
                                report,
                                message: "revert refused: dcs-patcher could not validate the current managed install state.".to_string(),
                            };
                        }
                    }
                }

                if indices.is_empty() {
                    return RevertPreflight::Ready {
                        report,
                        pending: pending_write_plan(plan, &indices),
                        cleanup_state_only: true,
                    };
                }

                if let Err(error) = validate_selected_root_entries(plan, &state.entries, &indices)
                {
                    return RevertPreflight::Blocked {
                        report,
                        message: format!(
                            "revert refused: managed Root rollback data for the files that still need revert is incomplete or invalid: {error}"
                        ),
                    };
                }

                RevertPreflight::Ready {
                    report,
                    pending: pending_write_plan(plan, &indices),
                    cleanup_state_only: false,
                }
            }
        }
    }

    fn apply_fresh_install(
        &self,
        plan: &PatchPlan,
        state_file: &Path,
        indices: &[usize],
    ) -> Vec<PatchResult> {
        let install_dir = match install_dir_from_state_file(state_file) {
            Ok(path) => path,
            Err(message) => return vec![transaction_failure("apply", &message)],
        };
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

        let entries = match capture_plan_backups(plan) {
            Ok(entries) => entries,
            Err(error) => {
                return vec![cleanup_apply_install_dir_on_failure(
                    install_dir,
                    backup_failure("apply", error),
                )]
            }
        };
        if let Err(error) = validate_captured_backups(plan, &entries) {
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

        let backups_dir = match plan_backups_dir(plan, "apply") {
            Ok(path) => path,
            Err(result) => return vec![result],
        };
        let mut results = Vec::with_capacity(indices.len());
        for &index in indices {
            let file = &plan.files[index];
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

    fn apply_managed_repair(
        &self,
        plan: &PatchPlan,
        state_file: &Path,
        indices: &[usize],
    ) -> Vec<PatchResult> {
        let state = match load_install_state(state_file) {
            Ok(state) => state,
            Err(error) => {
                return vec![transaction_failure(
                    "apply",
                    &format!("failed to load managed patch state: {error}"),
                )];
            }
        };
        if let Err(message) = verify_state_matches_plan(&state, plan) {
            return vec![transaction_failure("apply", &message)];
        }
        let state_index = match build_state_entry_index(&state) {
            Ok(index) => index,
            Err(message) => return vec![transaction_failure("apply", &message)],
        };
        if let Err(error) = validate_selected_root_entries(plan, &state.entries, indices) {
            return vec![transaction_failure("apply", &error)];
        }

        let backups_dir = match plan_backups_dir(plan, "apply") {
            Ok(path) => path,
            Err(result) => return vec![result],
        };
        let mut results = Vec::with_capacity(indices.len());
        for &index in indices {
            let file = &plan.files[index];
            let Some(&state_entry_index) = state_index.get(file.file_id) else {
                return vec![transaction_failure(
                    "apply",
                    &format!(
                        "managed patch state did not contain an entry for '{}' during repair",
                        file.file_id
                    ),
                )];
            };
            match apply_planned_file(file, &state.entries[state_entry_index], backups_dir) {
                Ok(message) => results.push(PatchResult {
                    file_name: file.file_id.to_string(),
                    success: true,
                    message,
                }),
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

        results
    }

    fn revert_managed_install(
        &self,
        plan: &PatchPlan,
        state_file: &Path,
        indices: &[usize],
        cleanup_state_only: bool,
    ) -> Vec<PatchResult> {
        let mut state = match load_install_state(state_file) {
            Ok(state) => state,
            Err(error) => {
                return vec![transaction_failure(
                    "revert",
                    &format!("failed to load install state: {error}"),
                )];
            }
        };

        if let Err(message) = verify_state_matches_plan(&state, plan) {
            return vec![transaction_failure("revert", &message)];
        }
        let state_index = match build_state_entry_index(&state) {
            Ok(index) => index,
            Err(message) => return vec![transaction_failure("revert", &message)],
        };
        if !cleanup_state_only {
            if let Err(error) = validate_selected_root_entries(plan, &state.entries, indices) {
                return vec![transaction_failure("revert", &error)];
            }
        }

        if cleanup_state_only {
            return finalize_revert_cleanup(state_file);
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

        let backups_dir = match plan_backups_dir(plan, "revert") {
            Ok(path) => path,
            Err(result) => return vec![result],
        };
        let mut results = Vec::with_capacity(indices.len());
        for &index in indices {
            let planned = &plan.files[index];
            let Some(&state_entry_index) = state_index.get(planned.file_id) else {
                return vec![transaction_failure(
                    "revert",
                    &format!(
                        "managed patch state did not contain an entry for '{}' during revert",
                        planned.file_id
                    ),
                )];
            };
            match revert_planned_file(planned, &state.entries[state_entry_index], backups_dir) {
                Ok(message) => {
                    state.entries[state_entry_index].patch_applied = false;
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

fn pending_write_plan(plan: &PatchPlan, indices: &[usize]) -> PendingWritePlan {
    PendingWritePlan {
        requires_elevation: plan.requires_elevation_for_indices(indices),
        files: indices
            .iter()
            .copied()
            .map(|index| PendingFileAction {
                plan_index: index,
                file_id: plan.files[index].file_id.to_string(),
                scope: plan.files[index].scope,
                target_path: plan.files[index].target_path.clone(),
            })
            .collect(),
    }
}

fn pending_file_indices(
    plan: &PatchPlan,
    pending: &PendingWritePlan,
) -> Result<Vec<usize>, String> {
    pending
        .files
        .iter()
        .map(|file| {
            let planned = plan.files.get(file.plan_index).ok_or_else(|| {
                format!(
                    "patch plan did not contain pending index {} for '{}'",
                    file.plan_index, file.file_id
                )
            })?;
            if planned.file_id != file.file_id
                || planned.scope != file.scope
                || planned.target_path != file.target_path
            {
                return Err(format!(
                    "pending file action for '{}' no longer matches the current patch plan",
                    file.file_id
                ));
            }
            Ok(file.plan_index)
        })
        .collect()
}

fn build_patch_plan(config: &PatcherConfig) -> PatchPlan {
    PatchPlan::from_config(config, resolve_patcher_paths())
}

fn install_dir_from_state_file(state_file: &Path) -> Result<&Path, String> {
    state_file
        .parent()
        .ok_or_else(|| "patcher state file had no install directory".to_string())
}

fn plan_backups_dir<'a>(plan: &'a PatchPlan, operation: &str) -> Result<&'a Path, PatchResult> {
    plan.backups_dir.as_deref().ok_or_else(|| {
        transaction_failure(
            operation,
            plan.state_path_error
                .as_deref()
                .unwrap_or("patch plan did not resolve a usable backups path"),
        )
    })
}

fn dry_run_apply_results(preflight: ApplyPreflight) -> Vec<PatchResult> {
    match preflight {
        ApplyPreflight::Ready { pending, .. } => pending
            .files
            .into_iter()
            .map(|file| PatchResult {
                file_name: file.file_id,
                success: true,
                message: format!("[DRY RUN] Would patch {:?}", file.target_path),
            })
            .collect(),
        ApplyPreflight::Noop { message, .. } => vec![PatchResult {
            file_name: "__apply__".to_string(),
            success: true,
            message,
        }],
        ApplyPreflight::Blocked { message, .. } => vec![transaction_failure("apply", &message)],
    }
}

fn dry_run_revert_results(preflight: RevertPreflight) -> Vec<PatchResult> {
    match preflight {
        RevertPreflight::Ready {
            pending,
            cleanup_state_only,
            ..
        } => {
            if cleanup_state_only {
                return vec![PatchResult {
                    file_name: "__revert__".to_string(),
                    success: true,
                    message: "[DRY RUN] Would remove stale managed patch state without modifying live files"
                        .to_string(),
                }];
            }
            pending
                .files
                .into_iter()
                .map(|file| PatchResult {
                    file_name: file.file_id,
                    success: true,
                    message: format!("[DRY RUN] Would revert {:?}", file.target_path),
                })
                .collect()
        }
        RevertPreflight::Noop { message, .. } => vec![PatchResult {
            file_name: "__revert__".to_string(),
            success: true,
            message,
        }],
        RevertPreflight::Blocked { message, .. } => vec![transaction_failure("revert", &message)],
    }
}

fn load_expected_install_state(plan: &PatchPlan) -> Result<InstallState, String> {
    let state_file = plan.state_file.as_ref().ok_or_else(|| {
        plan.state_path_error
            .clone()
            .unwrap_or_else(|| "patch plan did not resolve a usable state path".to_string())
    })?;
    load_install_state(state_file).map_err(|error| format!("failed to load install state: {error}"))
}

fn preview_unmanaged_apply_selection(
    plan: &PatchPlan,
    report: PatchStatusReport,
) -> ApplyPreflight {
    let mut indices = Vec::new();

    for (index, diagnostic) in report.files.iter().enumerate() {
        if diagnostic.is_internal {
            continue;
        }

        let planned = &plan.files[index];
        match planned.scope {
            PatchScope::Root => match diagnostic.state {
                super::status::PatchFileState::Vanilla | super::status::PatchFileState::Missing => {
                    indices.push(index)
                }
                super::status::PatchFileState::Patched => {
                    return ApplyPreflight::Blocked {
                        report,
                        message: "apply refused: DCS Root files already contain unmanaged patch signatures. Restore a vanilla root baseline before running dcs-patcher apply.".to_string(),
                    }
                }
                super::status::PatchFileState::Drifted => {
                    return ApplyPreflight::Blocked {
                        report,
                        message: "apply refused: DCS Root files contain drifted unmanaged patch content without a safe rollback baseline.".to_string(),
                    }
                }
                super::status::PatchFileState::Error => {
                    return ApplyPreflight::Blocked {
                        report,
                        message: "apply refused: dcs-patcher could not inspect the DCS Root files safely.".to_string(),
                    }
                }
            },
            PatchScope::SavedGames => match diagnostic.state {
                super::status::PatchFileState::Vanilla | super::status::PatchFileState::Missing => {
                    indices.push(index)
                }
                super::status::PatchFileState::Patched => {}
                super::status::PatchFileState::Drifted => {
                    return ApplyPreflight::Blocked {
                        report,
                        message: "apply refused: Saved Games files contain partial or drifted VAICOM content. Clean up the Saved Games scripts before applying.".to_string(),
                    }
                }
                super::status::PatchFileState::Error => {
                    return ApplyPreflight::Blocked {
                        report,
                        message: "apply refused: dcs-patcher could not inspect the Saved Games scripts safely.".to_string(),
                    }
                }
            },
        }
    }

    ApplyPreflight::Ready {
        report,
        pending: pending_write_plan(plan, &indices),
        mode: ApplyMode::FreshInstall,
    }
}

fn build_state_entry_index(state: &InstallState) -> Result<BTreeMap<String, usize>, String> {
    let mut index = BTreeMap::new();
    for (entry_index, entry) in state.entries.iter().enumerate() {
        if index.insert(entry.file_id.clone(), entry_index).is_some() {
            return Err(format!(
                "install state contained duplicate managed entries for '{}'",
                entry.file_id
            ));
        }
    }
    Ok(index)
}

fn validate_selected_root_entries(
    plan: &PatchPlan,
    entries: &[ManagedFileState],
    indices: &[usize],
) -> Result<(), String> {
    let entry_index = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| (entry.file_id.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    let mut selected = Vec::with_capacity(indices.len());
    for &index in indices {
        let file = plan.files.get(index).ok_or_else(|| {
            format!("patch plan did not contain file index {index} for subset validation")
        })?;
        if file.scope != PatchScope::Root {
            continue;
        }
        let entry_index = entry_index.get(file.file_id).copied().ok_or_else(|| {
            format!(
                "managed patch state did not contain an entry for '{}' during subset validation",
                file.file_id
            )
        })?;
        selected.push(entries[entry_index].clone());
    }
    validate_captured_backups(plan, &selected).map_err(|error| error.to_string())
}

fn finalize_revert_cleanup(state_file: &Path) -> Vec<PatchResult> {
    let mut results = Vec::new();
    if let Some(install_dir) = state_file.parent() {
        match fs::remove_dir_all(install_dir) {
            Ok(()) => results.push(PatchResult {
                file_name: "__revert__".to_string(),
                success: true,
                message:
                    "managed patch state was already reconciled; removed stale rollback metadata"
                        .to_string(),
            }),
            Err(error) => results.push(transaction_failure(
                "revert",
                &format!("revert succeeded logically but failed to clean patcher state: {error}"),
            )),
        }
    }
    results
}

fn apply_planned_file(
    file: &PlannedPatchFile,
    entry: &ManagedFileState,
    backups_dir: &Path,
) -> Result<String, String> {
    if file.scope == PatchScope::SavedGames {
        let _ = (entry, backups_dir);
        return apply_saved_games_file(file);
    }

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
    if file.scope == PatchScope::SavedGames {
        return revert_saved_games_file(file, entry, backups_dir);
    }

    let current_bytes = read_target_bytes(&file.target_path)
        .map_err(|error| format!("failed to read current target: {error}"))?;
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

fn apply_saved_games_file(file: &PlannedPatchFile) -> Result<String, String> {
    let current_bytes = read_target_bytes(&file.target_path)
        .map_err(|error| format!("failed to read current target: {error}"))?;

    match file.operation {
        super::lua_files::LuaFileType::Append => {
            if let Some(bytes) = current_bytes.as_deref() {
                match count_append_signature_occurrences(file, bytes) {
                    Ok(occurrences) if occurrences > 1 => {
                        return Err(format!(
                            "Saved Games append target contains {occurrences} managed VAICOM blocks for {:?}; remove the duplicate managed block manually before applying",
                            file.target_path,
                        ));
                    }
                    Ok(_) => {}
                    Err(error) => return Err(error.to_string()),
                }

                if matches!(has_append_signature_bytes(file, bytes), Ok(true)) {
                    return Ok(format!("Already applied {:?}", file.target_path));
                }
                if matches!(has_append_partial_markers(file, bytes), Ok(true)) {
                    return Err(format!(
                        "Saved Games append target contains a partial or malformed VAICOM block for {:?}; remove or repair the managed VAICOM block manually before applying",
                        file.target_path
                    ));
                }
            }

            let patched_bytes = expected_patched_bytes(file, current_bytes.as_deref())
                .map_err(|error| error.to_string())?;
            if let Some(parent) = file.target_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|error| format!("failed to create target directory: {error}"))?;
            }
            write_file_atomic(&file.target_path, &patched_bytes)
                .map_err(|error| format!("failed to write patched target atomically: {error}"))?;
            Ok(format!("Patched {:?}", file.target_path))
        }
        super::lua_files::LuaFileType::Replace => {
            let expected = expected_patched_bytes(file, None).map_err(|error| error.to_string())?;
            if let Some(bytes) = current_bytes.as_deref() {
                if bytes == expected.as_slice() {
                    return Ok(format!("Already applied {:?}", file.target_path));
                }
                return Err(format!(
                    "Saved Games managed file exists but differs from expected content for {:?}",
                    file.target_path
                ));
            }

            if let Some(parent) = file.target_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|error| format!("failed to create target directory: {error}"))?;
            }
            write_file_atomic(&file.target_path, &expected)
                .map_err(|error| format!("failed to write patched target atomically: {error}"))?;
            Ok(format!("Patched {:?}", file.target_path))
        }
    }
}

fn revert_saved_games_file(
    file: &PlannedPatchFile,
    entry: &ManagedFileState,
    backups_dir: &Path,
) -> Result<String, String> {
    let current_bytes = read_target_bytes(&file.target_path)
        .map_err(|error| format!("failed to read current target: {error}"))?;

    match file.operation {
        super::lua_files::LuaFileType::Append => {
            let Some(bytes) = current_bytes.as_deref() else {
                return Ok(format!("Already removed {:?}", file.target_path));
            };

            match count_append_signature_occurrences(file, bytes) {
                Ok(occurrences) if occurrences > 1 => {
                    return Err(format!(
                        "Saved Games append target contains {occurrences} managed VAICOM blocks for {:?}; remove the duplicate managed block manually before reverting",
                        file.target_path,
                    ));
                }
                Ok(_) => {}
                Err(error) => return Err(error.to_string()),
            }

            if matches!(has_append_signature_bytes(file, bytes), Ok(true)) {
                if entry.existed_before {
                    let stripped = strip_append_signature_bytes(file, bytes)
                        .map_err(|error| error.to_string())?
                        .ok_or_else(|| {
                            format!(
                                "failed to remove the managed Saved Games append block from {:?}",
                                file.target_path
                            )
                        })?;
                    if let Some(parent) = file.target_path.parent() {
                        fs::create_dir_all(parent).map_err(|error| {
                            format!("failed to create target directory: {error}")
                        })?;
                    }
                    write_file_atomic(&file.target_path, &stripped).map_err(|error| {
                        format!("failed to write Saved Games target atomically: {error}")
                    })?;
                    return Ok(format!("Removed {:?}", file.target_path));
                }

                fs::remove_file(&file.target_path)
                    .map_err(|error| format!("failed to remove created target: {error}"))?;
                cleanup_empty_parent(file.target_path.parent());
                return Ok(format!("Removed {:?}", file.target_path));
            }

            if matches!(has_append_partial_markers(file, bytes), Ok(true)) {
                return Err(format!(
                    "Saved Games append target contains a partial or malformed VAICOM block for {:?}; remove or repair the managed VAICOM block manually before reverting",
                    file.target_path
                ));
            }

            Ok(format!("Already removed {:?}", file.target_path))
        }
        super::lua_files::LuaFileType::Replace => {
            let expected = expected_patched_bytes(file, None).map_err(|error| error.to_string())?;
            let Some(bytes) = current_bytes.as_deref() else {
                return Ok(format!("Already removed {:?}", file.target_path));
            };
            if bytes != expected.as_slice() {
                return Err(format!(
                    "Saved Games managed file no longer matches expected content for {:?}",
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
                return Ok(format!("Removed {:?}", file.target_path));
            }

            fs::remove_file(&file.target_path)
                .map_err(|error| format!("failed to remove created target: {error}"))?;
            cleanup_empty_parent(file.target_path.parent());
            Ok(format!("Removed {:?}", file.target_path))
        }
    }
}

fn read_backup_bytes(
    backups_dir: &Path,
    entry: &ManagedFileState,
) -> Result<Option<Vec<u8>>, BackupStoreError> {
    match &entry.backup_rel_path {
        Some(rel_path) => {
            let backup_path = resolve_existing_backup_path(backups_dir, rel_path)?;
            read_existing_backup_bytes(&backup_path).map(Some)
        }
        None => Ok(None),
    }
}

fn read_target_bytes(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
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
        load_install_state, write_install_state_atomic, ApplyMode, ApplyPreflight, DcsInstallation,
        DcsVersion, PatchPlan, PatcherConfig, RevertPreflight, TransactionState,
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

    fn write_live_install_from_orig(config: &PatcherConfig) {
        for file in crate::patcher::CORE_LUA_FILES {
            if !file.is_root && matches!(file.file_type, crate::patcher::LuaFileType::Replace) {
                continue;
            }
            let target = file.target_path(&config.dcs.root, &config.dcs.saved_games);
            let orig =
                fs::read_to_string(file.orig_source_path(&config.vaicom_files_path())).unwrap();
            write_target(&target, &orig);
        }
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
        let plan = PatchPlan::from_config(&config, super::resolve_patcher_paths());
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
        let plan = PatchPlan::from_config(&config, super::resolve_patcher_paths());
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
        let plan = PatchPlan::from_config(&config, super::resolve_patcher_paths());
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
        let plan = PatchPlan::from_config(&config, super::resolve_patcher_paths());
        let panel = &plan.files[0];
        write_target(&panel.target_path, "live panel");

        let op = PatchOperation::new(config.clone());
        assert!(op.apply().iter().all(|result| result.success));
        write_target(&panel.target_path, "edited after patch");

        let results = op.revert();
        assert!(results.iter().any(|result| !result.success));
        assert!(results[0].message.contains("managed files no longer match"));
        assert!(plan.state_file.as_ref().unwrap().exists());
    }

    #[test]
    #[serial]
    fn second_apply_becomes_a_noop_when_managed_state_is_already_patched() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config, super::resolve_patcher_paths());
        let panel = &plan.files[0];
        write_target(&panel.target_path, "live panel");

        let op = PatchOperation::new(config.clone());
        assert!(op.apply().iter().all(|result| result.success));

        let second = op.apply();
        assert_eq!(second.len(), 1);
        assert!(second[0].success);
        assert!(second[0].message.contains("already managed and patched"));
        assert!(plan.state_file.as_ref().unwrap().exists());
    }

    #[test]
    #[serial]
    fn apply_adopts_already_patched_saved_games_and_only_writes_root() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        write_live_install_from_orig(&config);
        for file in crate::patcher::CORE_LUA_FILES
            .iter()
            .filter(|file| !file.is_root)
        {
            let target = file.target_path(&config.dcs.root, &config.dcs.saved_games);
            let orig =
                fs::read_to_string(file.orig_source_path(&config.vaicom_files_path())).unwrap();
            let append =
                fs::read_to_string(file.append_source_path(&config.vaicom_files_path())).unwrap();
            if file.name == "Export" {
                write_target(&target, &format!("{orig}\n{append}\nuser-after"));
            } else {
                write_target(&target, &format!("{orig}\n{append}"));
            }
        }

        let op = PatchOperation::new(config.clone());
        let preview = op.preview_apply();
        match preview {
            ApplyPreflight::Ready { pending, mode, .. } => {
                assert_eq!(mode, ApplyMode::FreshInstall);
                assert!(!pending.requires_elevation);
                assert!(pending
                    .files
                    .iter()
                    .all(|file| file.scope == crate::patcher::PatchScope::Root));
            }
            other => panic!("expected unmanaged Root-only apply plan, got {other:?}"),
        }

        let results = op.apply();
        assert!(results.iter().all(|result| result.success));
        assert!(results.iter().all(|result| result.file_name != "Export"));
        assert!(results
            .iter()
            .all(|result| result.file_name != "VAICOMPRO.export"));

        let report = op.status_report();
        assert_eq!(report.status, crate::patcher::PatchStatus::Patched);
    }

    #[test]
    #[serial]
    fn apply_repairs_only_root_scope_when_saved_games_is_still_patched() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        write_live_install_from_orig(&config);
        let op = PatchOperation::new(config.clone());
        assert!(op.apply().iter().all(|result| result.success));

        for file in crate::patcher::CORE_LUA_FILES
            .iter()
            .filter(|file| file.is_root)
        {
            let target = file.target_path(&config.dcs.root, &config.dcs.saved_games);
            let orig =
                fs::read_to_string(file.orig_source_path(&config.vaicom_files_path())).unwrap();
            write_target(&target, &orig);
        }

        let preview = op.preview_apply();
        match preview {
            ApplyPreflight::Ready { pending, mode, .. } => {
                assert_eq!(mode, ApplyMode::ManagedRepair);
                assert!(!pending.requires_elevation);
                assert!(pending
                    .files
                    .iter()
                    .all(|file| file.scope == crate::patcher::PatchScope::Root));
            }
            other => panic!("expected managed repair preflight, got {other:?}"),
        }

        let results = op.apply();
        assert!(results.iter().all(|result| result.success));
        assert!(results.iter().all(|result| result.file_name != "Export"));

        let report = op.status_report();
        assert_eq!(report.status, crate::patcher::PatchStatus::Patched);
    }

    #[test]
    #[serial]
    fn revert_only_targets_saved_games_scope_when_root_is_already_vanilla() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        write_live_install_from_orig(&config);
        let op = PatchOperation::new(config.clone());
        assert!(op.apply().iter().all(|result| result.success));

        for file in crate::patcher::CORE_LUA_FILES
            .iter()
            .filter(|file| file.is_root)
        {
            let target = file.target_path(&config.dcs.root, &config.dcs.saved_games);
            let orig =
                fs::read_to_string(file.orig_source_path(&config.vaicom_files_path())).unwrap();
            write_target(&target, &orig);
        }

        let preview = op.preview_revert();
        match preview {
            RevertPreflight::Ready {
                pending,
                cleanup_state_only,
                ..
            } => {
                assert!(!cleanup_state_only);
                assert!(!pending.requires_elevation);
                assert!(pending
                    .files
                    .iter()
                    .all(|file| file.scope == crate::patcher::PatchScope::SavedGames));
            }
            other => panic!("expected scoped revert preflight, got {other:?}"),
        }

        let results = op.revert();
        assert!(results.iter().all(|result| result.success));

        for file in crate::patcher::CORE_LUA_FILES
            .iter()
            .filter(|file| file.is_root)
        {
            let target = file.target_path(&config.dcs.root, &config.dcs.saved_games);
            let orig =
                fs::read_to_string(file.orig_source_path(&config.vaicom_files_path())).unwrap();
            assert_eq!(fs::read_to_string(&target).unwrap(), orig);
        }
        assert!(
            !PatchPlan::from_config(&config, super::resolve_patcher_paths())
                .state_file
                .as_ref()
                .unwrap()
                .exists()
        );
    }

    #[test]
    #[serial]
    fn revert_saved_games_append_preserves_other_user_content() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        write_live_install_from_orig(&config);
        let export_target = crate::patcher::CORE_LUA_FILES
            .iter()
            .find(|file| file.name == "Export")
            .unwrap()
            .target_path(&config.dcs.root, &config.dcs.saved_games);

        let op = PatchOperation::new(config.clone());
        assert!(op.apply().iter().all(|result| result.success));

        let export_after_apply = fs::read_to_string(&export_target).unwrap();
        write_target(
            &export_target,
            &(export_after_apply + "\n-- user custom hook"),
        );

        let results = op.revert();
        assert!(results.iter().all(|result| result.success));

        let export_after_revert = fs::read_to_string(&export_target).unwrap();
        assert_eq!(export_after_revert, "orig-export\n-- user custom hook");
    }

    #[test]
    #[serial]
    fn revert_saved_games_replace_restores_preexisting_file() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        write_live_install_from_orig(&config);
        let replace_target = crate::patcher::CORE_LUA_FILES
            .iter()
            .find(|file| file.name == "VAICOMPRO.export")
            .unwrap()
            .target_path(&config.dcs.root, &config.dcs.saved_games);
        let expected_replace = "orig-vaicom-export\n-- patch vaicom export";
        write_target(&replace_target, expected_replace);

        let op = PatchOperation::new(config.clone());
        assert!(op.apply().iter().all(|result| result.success));
        assert!(op.revert().iter().all(|result| result.success));

        let replace_after_revert = fs::read_to_string(&replace_target).unwrap();
        assert_eq!(replace_after_revert, expected_replace);
    }

    #[test]
    #[serial]
    fn revert_fails_when_managed_target_cannot_be_read() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config, super::resolve_patcher_paths());
        let panel = plan
            .files
            .iter()
            .find(|file| file.file_id == "RadioCommandDialogsPanel")
            .unwrap();
        write_target(&panel.target_path, "live panel");

        let op = PatchOperation::new(config.clone());
        assert!(op.apply().iter().all(|result| result.success));

        let state = load_install_state(plan.state_file.as_ref().unwrap()).unwrap();
        let panel_entry = state
            .entries
            .iter()
            .find(|entry| entry.file_id == "RadioCommandDialogsPanel")
            .unwrap();
        let backups_dir = plan.backups_dir.as_ref().unwrap();

        fs::remove_file(&panel.target_path).unwrap();
        fs::create_dir_all(&panel.target_path).unwrap();

        let error = super::revert_planned_file(panel, panel_entry, backups_dir).unwrap_err();
        assert!(error.contains("failed to read current target"));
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
        let plan = PatchPlan::from_config(&config, super::resolve_patcher_paths());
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
        let plan = PatchPlan::from_config(&config, super::resolve_patcher_paths());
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
            .contains("DCS Root files already contain unmanaged patch signatures"));
        let plan = PatchPlan::from_config(&config, super::resolve_patcher_paths());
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
        let plan = PatchPlan::from_config(&config, super::resolve_patcher_paths());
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
        let plan = PatchPlan::from_config(&config, super::resolve_patcher_paths());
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
