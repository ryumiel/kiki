use super::backup::{
    expected_patched_bytes, read_existing_backup_bytes, resolve_existing_backup_path, sha256_hex,
    strip_append_signature_bytes, validate_captured_backups, validate_root_revert_backups,
    BackupStoreError,
};
use super::config::PatcherConfig;
use super::markers::{classify_append_content, AppendBlockStatus, MarkerFormat};
use super::plan::{branch_key, resolve_patcher_paths, PatchPlan, PatchScope, PlannedPatchFile};
use super::state::{
    acquire_install_lock, load_install_state, write_file_atomic, write_install_state_atomic,
    InstallState, ManagedFileOperation, ManagedFileState, TransactionState,
};
use super::status::{
    build_status_report, build_status_report_from_plan, PatchStatus, PatchStatusReport,
};
use crate::error::{
    PatcherOperationError, PlanResolutionTarget, SavedGamesMarkerFault, StateMismatchField,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScopeSelection {
    pub root: bool,
    pub saved_games: bool,
}

impl ScopeSelection {
    pub const fn all() -> Self {
        Self {
            root: true,
            saved_games: true,
        }
    }

    pub const fn root_only() -> Self {
        Self {
            root: true,
            saved_games: false,
        }
    }

    pub const fn saved_games_only() -> Self {
        Self {
            root: false,
            saved_games: true,
        }
    }

    pub const fn includes(self, scope: PatchScope) -> bool {
        match scope {
            PatchScope::Root => self.root,
            PatchScope::SavedGames => self.saved_games,
        }
    }

    pub const fn is_all(self) -> bool {
        self.root && self.saved_games
    }

    pub const fn is_empty(self) -> bool {
        !self.root && !self.saved_games
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevertSafety {
    Strict,
    ForceRootWithBackup,
}

#[derive(Debug)]
pub struct PatchResult {
    pub file_name: String,
    pub success: bool,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyMode {
    FreshInstall,
    ManagedExtend,
    ManagedRepair,
    ManagedUpgrade,
    RecoverUpdate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingFileAction {
    pub plan_index: usize,
    pub file_id: String,
    pub scope: PatchScope,
    pub target_path: PathBuf,
    pub state_entry_exists: bool,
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
        self.preview_apply_for_selection(ScopeSelection::all())
    }

    pub fn preview_apply_for_selection(&self, selection: ScopeSelection) -> ApplyPreflight {
        let plan = build_patch_plan(&self.config);
        self.preview_apply_selection(&plan, selection)
    }

    pub fn preview_revert(&self) -> RevertPreflight {
        self.preview_revert_for_selection(ScopeSelection::all(), RevertSafety::Strict)
    }

    pub fn preview_revert_for_selection(
        &self,
        selection: ScopeSelection,
        safety: RevertSafety,
    ) -> RevertPreflight {
        let plan = build_patch_plan(&self.config);
        self.preview_revert_selection(&plan, selection, safety)
    }

    pub fn apply(&self) -> Vec<PatchResult> {
        self.apply_for_selection(ScopeSelection::all())
    }

    pub fn apply_for_selection(&self, selection: ScopeSelection) -> Vec<PatchResult> {
        let plan = build_patch_plan(&self.config);
        let preflight = self.preview_apply_selection(&plan, selection);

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

        let preflight = self.preview_apply_selection(&plan, selection);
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
                    Err(error) => return vec![transaction_failure("apply", &error.to_string())],
                };
                match mode {
                    ApplyMode::FreshInstall => {
                        self.apply_fresh_install(&plan, state_file, &indices)
                    }
                    ApplyMode::ManagedExtend
                    | ApplyMode::ManagedRepair
                    | ApplyMode::ManagedUpgrade
                    | ApplyMode::RecoverUpdate => {
                        let result = load_expected_install_state(&plan)
                            .map_err(std::io::Error::other)
                            .and_then(|state| {
                                if mode == ApplyMode::RecoverUpdate {
                                    super::upgrade::recover(&plan, state_file, state, selection)
                                } else {
                                    super::upgrade::apply(&plan, state_file, state, &indices)
                                }
                            });
                        match result {
                            Ok(()) => vec![PatchResult {
                                file_name: "__apply__".into(),
                                success: true,
                                message: match mode {
                                    ApplyMode::RecoverUpdate => "Interrupted update recovered to its pre-update state; run apply again to install the selected bundle.",
                                    ApplyMode::ManagedUpgrade => "Selected scripts upgraded to the current bundle and verified.",
                                    ApplyMode::ManagedExtend => "Selected scripts added to the managed installation and verified.",
                                    ApplyMode::ManagedRepair => "Selected scripts repaired and verified.",
                                    ApplyMode::FreshInstall => unreachable!(),
                                }.into(),
                            }],
                            Err(error) => vec![transaction_failure("apply", &error.to_string())],
                        }
                    }
                }
            }
        }
    }

    pub fn revert(&self) -> Vec<PatchResult> {
        self.revert_for_selection(ScopeSelection::all(), RevertSafety::Strict)
    }

    pub fn revert_for_selection(
        &self,
        selection: ScopeSelection,
        safety: RevertSafety,
    ) -> Vec<PatchResult> {
        let plan = build_patch_plan(&self.config);
        let preflight = self.preview_revert_selection(&plan, selection, safety);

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

        let preflight = self.preview_revert_selection(&plan, selection, safety);
        if matches!(preflight, RevertPreflight::Ready { .. }) {
            if let Ok(state) = load_expected_install_state(&plan) {
                if state.pending_update.is_some() {
                    return match super::upgrade::recover(&plan, state_file, state, selection) {
                        Ok(()) => vec![PatchResult { file_name: "__revert__".into(), success: true, message: "Interrupted update restored to its pre-update state; run revert again to remove patches.".into() }],
                        Err(error) => vec![transaction_failure("revert", &error.to_string())],
                    };
                }
            }
        }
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
                    Err(error) => return vec![transaction_failure("revert", &error.to_string())],
                };
                self.revert_managed_install(
                    &plan,
                    state_file,
                    &pending,
                    &indices,
                    cleanup_state_only,
                    selection,
                    safety,
                )
            }
        }
    }

    fn preview_apply_selection(
        &self,
        plan: &PatchPlan,
        selection: ScopeSelection,
    ) -> ApplyPreflight {
        if selection.is_empty() {
            let report = build_status_report_from_plan(plan.clone());
            return ApplyPreflight::Blocked {
                report,
                message: "apply refused: no patch scope was selected.".to_string(),
            };
        }

        let report = build_status_report_from_plan(plan.clone());

        match report.transaction_state {
            None => preview_unmanaged_apply_selection(plan, report, selection),
            Some(TransactionState::Preparing) => {
                let recovery = load_expected_install_state(plan)
                    .map_err(std::io::Error::other)
                    .and_then(|state| {
                        super::upgrade::recovery_indices(plan, &state, selection)
                            .map(|indices| (state, indices))
                    });
                match recovery {
                    Ok((state, indices)) => ApplyPreflight::Ready {
                        report,
                        pending: pending_write_plan(plan, &indices, Some(&state)),
                        mode: ApplyMode::RecoverUpdate,
                    },
                    Err(error) => ApplyPreflight::Blocked {
                        report,
                        message: format!(
                            "apply refused: interrupted transaction requires recovery: {error}"
                        ),
                    },
                }
            }
            Some(TransactionState::Committed) => {
                let state = match load_expected_install_state(plan) {
                    Ok(state) => state,
                    Err(error) => {
                        return ApplyPreflight::Blocked {
                            report,
                            message: error.to_string(),
                        };
                    }
                };
                if let Err(error) = verify_state_matches_plan(&state, plan) {
                    return ApplyPreflight::Blocked {
                        report,
                        message: error.to_string(),
                    };
                }

                let mut indices = Vec::new();
                let state_index = match build_state_entry_index(&state) {
                    Ok(index) => index,
                    Err(error) => {
                        return ApplyPreflight::Blocked {
                            report,
                            message: error.to_string(),
                        };
                    }
                };
                let mut needs_state_extension = false;
                let mut needs_upgrade = false;
                for (index, diagnostic) in report.files.iter().enumerate() {
                    if diagnostic.is_internal {
                        continue;
                    }
                    let planned = &plan.files[index];
                    if !selection.includes(planned.scope) {
                        continue;
                    }
                    let is_managed = state_index.contains_key(planned.file_id);
                    if !is_managed {
                        if let Err(error) = validate_new_replacement_target(plan, planned) {
                            return ApplyPreflight::Blocked {
                                report,
                                message: format!("apply refused: {error}"),
                            };
                        }
                    }
                    match diagnostic.state {
                        super::status::PatchFileState::Patched => {
                            if !is_managed && planned.scope == PatchScope::Root {
                                return ApplyPreflight::Blocked {
                                    report,
                                    message: format!(
                                        "apply refused: selected {} scope already contains unmanaged patch content for '{}'. Restore a vanilla baseline before applying.",
                                        scope_label(planned.scope),
                                        planned.file_id,
                                    ),
                                };
                            }
                        }
                        super::status::PatchFileState::UpdateAvailable => {
                            indices.push(index);
                            needs_upgrade = true;
                            needs_state_extension |= !is_managed;
                        }
                        super::status::PatchFileState::Vanilla
                        | super::status::PatchFileState::Missing => {
                            indices.push(index);
                            needs_state_extension |= !is_managed;
                        }
                        super::status::PatchFileState::Drifted => {
                            return ApplyPreflight::Blocked {
                                report,
                                message: format!(
                                    "apply refused: selected {} scope contains drifted content for '{}'. Revert or repair that scope explicitly before applying again.",
                                    scope_label(planned.scope),
                                    planned.file_id,
                                ),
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
                        message: "apply skipped: this installation is already managed and patched."
                            .to_string(),
                    };
                }

                // Only validate root entries that already have state records
                // (repair candidates). Extension candidates (new files not yet
                // in state) have backups captured by the managed update transaction.
                let repair_indices: Vec<usize> = indices
                    .iter()
                    .copied()
                    .filter(|&i| state_index.contains_key(plan.files[i].file_id))
                    .collect();
                if let Err(error) =
                    validate_selected_rollback_entries(plan, &state.entries, &repair_indices)
                {
                    return ApplyPreflight::Blocked {
                        report,
                        message: format!(
                            "apply refused: managed repair requires intact rollback data for the files that need repair: {error}"
                        ),
                    };
                }

                ApplyPreflight::Ready {
                    report,
                    pending: pending_write_plan(plan, &indices, Some(&state)),
                    mode: if needs_upgrade {
                        ApplyMode::ManagedUpgrade
                    } else if needs_state_extension {
                        ApplyMode::ManagedExtend
                    } else {
                        ApplyMode::ManagedRepair
                    },
                }
            }
        }
    }

    fn preview_revert_selection(
        &self,
        plan: &PatchPlan,
        selection: ScopeSelection,
        safety: RevertSafety,
    ) -> RevertPreflight {
        if selection.is_empty() {
            let report = super::status::build_revert_report_from_plan(plan.clone());
            return RevertPreflight::Blocked {
                report,
                message: "revert refused: no patch scope was selected.".to_string(),
            };
        }

        let report = super::status::build_revert_report_from_plan(plan.clone());

        match report.transaction_state {
            None => match report.status {
                PatchStatus::Vanilla => RevertPreflight::Noop {
                    report,
                    message: "revert skipped: this installation is already vanilla and has no managed patch state.".to_string(),
                },
                PatchStatus::Partial | PatchStatus::UnmanagedPatched | PatchStatus::Patched | PatchStatus::UpdateAvailable => {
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
                    Err(error) => {
                        return RevertPreflight::Blocked {
                            report,
                            message: error.to_string(),
                        };
                    }
                };
                if let Err(error) = verify_state_matches_plan(&state, plan) {
                    return RevertPreflight::Blocked {
                        report,
                        message: error.to_string(),
                    };
                }

                if state.pending_update.is_some() {
                    return match super::upgrade::recovery_indices(plan, &state, selection) {
                        Ok(indices) => RevertPreflight::Ready { report, pending: pending_write_plan(plan, &indices, Some(&state)), cleanup_state_only: false },
                        Err(error) => RevertPreflight::Blocked { report, message: format!("update recovery refused: {error}") },
                    };
                }

                let mut indices = Vec::new();
                let state_index = match build_state_entry_index(&state) {
                    Ok(index) => index,
                    Err(error) => {
                        return RevertPreflight::Blocked {
                            report,
                            message: error.to_string(),
                        };
                    }
                };
                for (index, diagnostic) in report.files.iter().enumerate() {
                    if diagnostic.is_internal {
                        continue;
                    }
                    let planned = &plan.files[index];
                    if !selection.includes(planned.scope) {
                        continue;
                    }
                    let is_managed = state_index.contains_key(planned.file_id);
                    if !is_managed {
                        continue;
                    }
                    match diagnostic.state {
                        super::status::PatchFileState::Patched | super::status::PatchFileState::UpdateAvailable => indices.push(index),
                        super::status::PatchFileState::Vanilla
                        | super::status::PatchFileState::Missing => {}
                        super::status::PatchFileState::Drifted => {
                            if safety == RevertSafety::ForceRootWithBackup
                                && planned.scope == PatchScope::Root
                                && state_index.get(planned.file_id).is_some_and(|&entry_index| state.entries[entry_index].existed_before)
                            {
                                indices.push(index);
                                continue;
                            }
                            return RevertPreflight::Blocked {
                                report,
                                message: format!(
                                    "revert refused: selected {} scope contains drifted content for '{}'.",
                                    scope_label(planned.scope),
                                    planned.file_id,
                                ),
                            };
                        }
                        super::status::PatchFileState::Error => {
                            let message = format!("revert refused: invalid managed install state: {}", diagnostic.detail);
                            return RevertPreflight::Blocked {
                                report,
                                message,
                            };
                        }
                    }
                }

                if indices.is_empty() {
                    if !has_selected_state_entries(&state, plan, selection) {
                        return RevertPreflight::Noop {
                            report,
                            message: "revert skipped: the selected scope has no managed rollback state.".to_string(),
                        };
                    }
                    return RevertPreflight::Ready {
                        report,
                        pending: pending_write_plan(plan, &indices, Some(&state)),
                        cleanup_state_only: true,
                    };
                }

                if let Err(error) =
                    validate_selected_rollback_entries(plan, &state.entries, &indices)
                {
                    return RevertPreflight::Blocked {
                        report,
                        message: format!(
                            "revert refused: managed rollback data for the files that still need revert is incomplete or invalid: {error}"
                        ),
                    };
                }

                RevertPreflight::Ready {
                    report,
                    pending: pending_write_plan(plan, &indices, Some(&state)),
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
            Err(error) => return vec![transaction_failure("apply", &error.to_string())],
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

        let entries = match capture_selected_backups(plan, indices) {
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
        let state_index = match build_state_entry_index(&state) {
            Ok(index) => index,
            Err(error) => {
                return vec![cleanup_apply_install_dir_on_failure(
                    install_dir,
                    transaction_failure("apply", &error.to_string()),
                )]
            }
        };
        let mut results = Vec::with_capacity(indices.len());
        for &index in indices {
            let file = &plan.files[index];
            let Some(&state_entry_index) = state_index.get(file.file_id) else {
                return vec![cleanup_apply_install_dir_on_failure(
                    install_dir,
                    transaction_failure(
                        "apply",
                        &format!(
                            "managed patch state did not contain an entry for '{}' during fresh apply",
                            file.file_id
                        ),
                    ),
                )];
            };
            match apply_planned_file(
                file,
                &state.entries[state_entry_index],
                backups_dir,
                plan.override_dir.as_deref(),
            ) {
                Ok(message) => {
                    state.entries[state_entry_index].patch_applied = true;
                    if file.operation == super::lua_files::LuaFileType::Append {
                        state.entries[state_entry_index].marker_format = Some(MarkerFormat::KikiV1);
                    }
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
                        message: error.to_string(),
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

    // This operation coordinates plan, state file, pending writes, indices,
    // cleanup mode, scope selection, and safety flags at a single transaction
    // boundary; grouping them here avoids introducing an intermediate struct
    // that would only be used at one call site.
    #[allow(clippy::too_many_arguments)]
    fn revert_managed_install(
        &self,
        plan: &PatchPlan,
        state_file: &Path,
        pending: &PendingWritePlan,
        indices: &[usize],
        cleanup_state_only: bool,
        selection: ScopeSelection,
        safety: RevertSafety,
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

        if let Err(error) = verify_state_matches_plan(&state, plan) {
            return vec![transaction_failure("revert", &error.to_string())];
        }
        if !cleanup_state_only {
            if let Err(error) = validate_selected_rollback_entries(plan, &state.entries, indices) {
                return vec![transaction_failure("revert", &error.to_string())];
            }
        }

        if cleanup_state_only {
            return finalize_revert_cleanup(state_file, &mut state, plan, selection);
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
        for file in &pending.files {
            let planned = &plan.files[file.plan_index];
            let Some(state_entry_index) = state
                .entries
                .iter()
                .position(|entry| entry.file_id == planned.file_id)
            else {
                return vec![transaction_failure(
                    "revert",
                    &format!(
                        "managed patch state did not contain an entry for '{}' during revert",
                        planned.file_id
                    ),
                )];
            };
            match revert_planned_file(
                planned,
                &state.entries[state_entry_index],
                backups_dir,
                safety,
                plan.override_dir.as_deref(),
            ) {
                Ok(message) => {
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
                        message: error.to_string(),
                    });
                    return results;
                }
            }
        }

        prune_selected_entries(&mut state, plan, selection);

        if state.entries.is_empty() {
            if let Some(install_dir) = state_file.parent() {
                if let Err(error) = fs::remove_dir_all(install_dir) {
                    results.push(transaction_failure(
                        "revert",
                        &format!("revert succeeded but failed to clean patcher state: {error}"),
                    ));
                }
            }
        } else {
            state.transaction_state = TransactionState::Committed;
            if let Err(error) = write_install_state_atomic(state_file, &state) {
                results.push(transaction_failure(
                    "revert",
                    &format!(
                        "revert succeeded but failed to persist remaining managed state: {error}"
                    ),
                ));
            }
        }

        results
    }
}

fn pending_write_plan(
    plan: &PatchPlan,
    indices: &[usize],
    state: Option<&InstallState>,
) -> PendingWritePlan {
    let state_index = state.and_then(|state| build_state_entry_index(state).ok());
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
                state_entry_exists: state_index
                    .as_ref()
                    .map(|entries| entries.contains_key(plan.files[index].file_id))
                    .unwrap_or(false),
            })
            .collect(),
    }
}

fn pending_file_indices(
    plan: &PatchPlan,
    pending: &PendingWritePlan,
) -> Result<Vec<usize>, PatcherOperationError> {
    pending
        .files
        .iter()
        .map(|file| {
            let planned = plan.files.get(file.plan_index).ok_or_else(|| {
                PatcherOperationError::PendingIndexOutOfBounds {
                    plan_index: file.plan_index,
                    file_id: file.file_id.clone(),
                }
            })?;
            if planned.file_id != file.file_id
                || planned.scope != file.scope
                || planned.target_path != file.target_path
            {
                return Err(PatcherOperationError::PendingPlanMismatch {
                    file_id: file.file_id.clone(),
                });
            }
            Ok(file.plan_index)
        })
        .collect()
}

fn build_patch_plan(config: &PatcherConfig) -> PatchPlan {
    PatchPlan::from_config(config, resolve_patcher_paths())
}

fn install_dir_from_state_file(state_file: &Path) -> Result<&Path, PatcherOperationError> {
    state_file.parent().ok_or_else(|| {
        PatcherOperationError::plan_path_unresolved(PlanResolutionTarget::InstallDir, None)
    })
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
        ApplyPreflight::Ready { pending, mode, .. } => pending
            .files
            .into_iter()
            .map(|file| PatchResult {
                file_name: file.file_id,
                success: true,
                message: if mode == ApplyMode::RecoverUpdate {
                    format!(
                        "[DRY RUN] Would restore pre-update snapshot for {:?}",
                        file.target_path
                    )
                } else {
                    format!("[DRY RUN] Would patch {:?}", file.target_path)
                },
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

fn load_expected_install_state(plan: &PatchPlan) -> Result<InstallState, PatcherOperationError> {
    let state_file = plan.state_file.as_ref().ok_or_else(|| {
        PatcherOperationError::plan_path_unresolved(
            PlanResolutionTarget::StateFile,
            plan.state_path_error.clone(),
        )
    })?;
    Ok(load_install_state(state_file)?)
}

/// Admission applies only to new ownership; managed revisions use integrity checks.
pub(crate) fn validate_new_replacement(
    file: &PlannedPatchFile,
    current: Option<&[u8]>,
    override_dir: Option<&Path>,
) -> Result<(), PatcherOperationError> {
    if file.scope != PatchScope::SavedGames
        || file.operation != super::lua_files::LuaFileType::Replace
    {
        return Ok(());
    }
    let desired = expected_patched_bytes(file, None, override_dir)?;
    if let Some(bytes) = current {
        if bytes != desired && !super::compatibility::recognized(file, bytes) {
            return Err(PatcherOperationError::saved_games_marker(
                &file.target_path,
                SavedGamesMarkerFault::ContentDiffersFromExpected,
            ));
        }
    }
    Ok(())
}

fn validate_new_replacement_target(
    plan: &PatchPlan,
    file: &PlannedPatchFile,
) -> Result<(), PatcherOperationError> {
    let current = read_target_bytes(&file.target_path).map_err(|source| {
        PatcherOperationError::io("failed to read current target", &file.target_path, source)
    })?;
    validate_new_replacement(file, current.as_deref(), plan.override_dir.as_deref())
}

fn preview_unmanaged_apply_selection(
    plan: &PatchPlan,
    report: PatchStatusReport,
    selection: ScopeSelection,
) -> ApplyPreflight {
    let mut indices = Vec::new();

    for (index, diagnostic) in report.files.iter().enumerate() {
        if diagnostic.is_internal {
            continue;
        }

        let planned = &plan.files[index];
        if !selection.includes(planned.scope) {
            continue;
        }
        if let Err(error) = validate_new_replacement_target(plan, planned) {
            return ApplyPreflight::Blocked {
                report,
                message: format!("apply refused: {error}"),
            };
        }
        match planned.scope {
            PatchScope::Root => match diagnostic.state {
                super::status::PatchFileState::Vanilla | super::status::PatchFileState::Missing | super::status::PatchFileState::UpdateAvailable => {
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
                super::status::PatchFileState::Vanilla | super::status::PatchFileState::Missing | super::status::PatchFileState::UpdateAvailable => {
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
        pending: pending_write_plan(plan, &indices, None),
        mode: ApplyMode::FreshInstall,
    }
}

fn build_state_entry_index(
    state: &InstallState,
) -> Result<BTreeMap<String, usize>, PatcherOperationError> {
    let mut index = BTreeMap::new();
    for (entry_index, entry) in state.entries.iter().enumerate() {
        if index.insert(entry.file_id.clone(), entry_index).is_some() {
            return Err(PatcherOperationError::DuplicateStateEntry {
                file_id: entry.file_id.clone(),
            });
        }
    }
    Ok(index)
}

fn validate_selected_rollback_entries(
    plan: &PatchPlan,
    entries: &[ManagedFileState],
    indices: &[usize],
) -> Result<(), PatcherOperationError> {
    let entry_index = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| (entry.file_id.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    let mut selected = Vec::with_capacity(indices.len());
    for &index in indices {
        let file = plan
            .files
            .get(index)
            .ok_or(PatcherOperationError::PlanIndexOutOfBounds {
                plan_index: index,
                context: "subset validation",
            })?;
        let entry_index = entry_index.get(file.file_id).copied().ok_or_else(|| {
            PatcherOperationError::state_mismatch(
                StateMismatchField::MissingEntry,
                Some(file.file_id.to_string()),
            )
        })?;
        let entry = &entries[entry_index];
        if file.scope == PatchScope::Root {
            selected.push(entry.clone());
        } else if file.operation == super::lua_files::LuaFileType::Replace && entry.existed_before {
            let backups =
                plan.backups_dir
                    .as_deref()
                    .ok_or_else(|| BackupStoreError::MissingBackupsDir {
                        reason: "selected rollback has no backups directory".into(),
                    })?;
            read_backup_bytes(backups, entry)?;
        }
    }
    validate_root_revert_backups(plan, &selected)?;
    Ok(())
}

fn finalize_revert_cleanup(
    state_file: &Path,
    state: &mut InstallState,
    plan: &PatchPlan,
    selection: ScopeSelection,
) -> Vec<PatchResult> {
    let mut results = Vec::new();
    prune_selected_entries(state, plan, selection);

    if state.entries.is_empty() {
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
        return results;
    }

    state.transaction_state = TransactionState::Committed;
    match write_install_state_atomic(state_file, state) {
        Ok(()) => results.push(PatchResult {
            file_name: "__revert__".to_string(),
            success: true,
            message: "managed patch state was already reconciled for the selected scope"
                .to_string(),
        }),
        Err(error) => results.push(transaction_failure(
            "revert",
            &format!(
                "revert succeeded logically but failed to update remaining managed state: {error}"
            ),
        )),
    }
    results
}

fn apply_planned_file(
    file: &PlannedPatchFile,
    entry: &ManagedFileState,
    backups_dir: &Path,
    override_dir: Option<&Path>,
) -> Result<String, PatcherOperationError> {
    if file.scope == PatchScope::SavedGames {
        let _ = (entry, backups_dir);
        return apply_saved_games_file(file, override_dir);
    }

    let backup_bytes = read_backup_bytes(backups_dir, entry)?;
    let patched_bytes = expected_patched_bytes(file, backup_bytes.as_deref(), override_dir)?;

    if let Some(parent) = file.target_path.parent() {
        fs::create_dir_all(parent).map_err(|source| {
            PatcherOperationError::io("failed to create target directory", parent, source)
        })?;
    }

    write_file_atomic(&file.target_path, &patched_bytes).map_err(|source| {
        PatcherOperationError::io(
            "failed to write patched target atomically",
            &file.target_path,
            source,
        )
    })?;

    Ok(format!("Patched {:?}", file.target_path))
}

fn revert_planned_file(
    file: &PlannedPatchFile,
    entry: &ManagedFileState,
    backups_dir: &Path,
    safety: RevertSafety,
    override_dir: Option<&Path>,
) -> Result<String, PatcherOperationError> {
    if file.scope == PatchScope::SavedGames {
        return revert_saved_games_file(file, entry, backups_dir, override_dir);
    }

    let current_bytes = read_target_bytes(&file.target_path).map_err(|source| {
        PatcherOperationError::io("failed to read current target", &file.target_path, source)
    })?;
    let current_hash = current_bytes.as_deref().map(sha256_hex);
    let before_hash = entry.sha256_before.clone();
    let after_hash = entry.sha256_after.clone();

    let looks_original = if entry.existed_before {
        current_hash == before_hash
    } else {
        current_bytes.is_none()
    };
    let looks_patched = current_hash == after_hash;
    let force_restoring_drift = !looks_patched && safety == RevertSafety::ForceRootWithBackup;

    if looks_original {
        return Ok(format!("Already reverted {:?}", file.target_path));
    }

    if !looks_patched && safety != RevertSafety::ForceRootWithBackup {
        return Err(PatcherOperationError::TargetDrifted {
            path: file.target_path.clone(),
        });
    }

    if !looks_patched && safety == RevertSafety::ForceRootWithBackup && !entry.existed_before {
        return Err(PatcherOperationError::ForceRevertRequiresBackup {
            path: file.target_path.clone(),
        });
    }

    if entry.existed_before {
        let backup_bytes = read_backup_bytes(backups_dir, entry)?.ok_or_else(|| {
            PatcherOperationError::MissingBackupForExisting {
                path: file.target_path.clone(),
            }
        })?;
        if entry
            .sha256_before
            .as_deref()
            .is_some_and(|expected| sha256_hex(&backup_bytes) != expected)
        {
            return Err(PatcherOperationError::BackupHashMismatch {
                path: file.target_path.clone(),
            });
        }
        if let Some(parent) = file.target_path.parent() {
            fs::create_dir_all(parent).map_err(|source| {
                PatcherOperationError::io("failed to create target directory", parent, source)
            })?;
        }
        write_file_atomic(&file.target_path, &backup_bytes).map_err(|source| {
            PatcherOperationError::io(
                "failed to restore backup atomically",
                &file.target_path,
                source,
            )
        })?;
        return Ok(if force_restoring_drift {
            format!(
                "Force-reverted {:?} using the recorded backup",
                file.target_path
            )
        } else {
            format!("Reverted {:?}", file.target_path)
        });
    }

    if file.target_path.exists() {
        fs::remove_file(&file.target_path).map_err(|source| {
            PatcherOperationError::io("failed to remove created target", &file.target_path, source)
        })?;
        cleanup_empty_parent(file.target_path.parent());
    }
    Ok(if force_restoring_drift {
        format!(
            "Force-removed {:?} using the recorded rollback baseline",
            file.target_path
        )
    } else {
        format!("Removed {:?}", file.target_path)
    })
}

fn apply_saved_games_file(
    file: &PlannedPatchFile,
    override_dir: Option<&Path>,
) -> Result<String, PatcherOperationError> {
    let current_bytes = read_target_bytes(&file.target_path).map_err(|source| {
        PatcherOperationError::io("failed to read current target", &file.target_path, source)
    })?;

    match file.operation {
        super::lua_files::LuaFileType::Append => {
            if let Some(bytes) = current_bytes.as_deref() {
                match classify_append_content(file, bytes, override_dir)? {
                    AppendBlockStatus::MarkerDetected {
                        blocks,
                        all_valid,
                        has_duplicates,
                        missing_ids,
                        ..
                    } => {
                        if has_duplicates {
                            return Err(PatcherOperationError::saved_games_marker(
                                &file.target_path,
                                SavedGamesMarkerFault::DuplicateMarkerBlocks,
                            ));
                        }
                        if all_valid && missing_ids.is_empty() {
                            return Ok(format!("Already applied {:?}", file.target_path));
                        }
                        if !all_valid {
                            let fault = if blocks.is_empty() {
                                SavedGamesMarkerFault::MalformedMarkerContent
                            } else {
                                SavedGamesMarkerFault::MarkerInvalidHash
                            };
                            return Err(PatcherOperationError::saved_games_marker(
                                &file.target_path,
                                fault,
                            ));
                        }
                        // Missing blocks → fall through to expected_patched_bytes
                    }
                    AppendBlockStatus::LegacyDetected {
                        has_duplicates,
                        present_once,
                        has_partial,
                        ..
                    } => {
                        if has_duplicates {
                            return Err(PatcherOperationError::saved_games_marker(
                                &file.target_path,
                                SavedGamesMarkerFault::DuplicateLegacyBlocks,
                            ));
                        }
                        if present_once {
                            // Legacy content present — fall through to
                            // expected_patched_bytes which migrates to markers.
                        } else if has_partial {
                            return Err(PatcherOperationError::saved_games_marker(
                                &file.target_path,
                                SavedGamesMarkerFault::PartialLegacyBlock,
                            ));
                        }
                        // Partial or absent legacy → fall through
                    }
                    AppendBlockStatus::Absent => {}
                }
            }

            let patched_bytes =
                expected_patched_bytes(file, current_bytes.as_deref(), override_dir)?;
            if let Some(parent) = file.target_path.parent() {
                fs::create_dir_all(parent).map_err(|source| {
                    PatcherOperationError::io("failed to create target directory", parent, source)
                })?;
            }
            write_file_atomic(&file.target_path, &patched_bytes).map_err(|source| {
                PatcherOperationError::io(
                    "failed to write patched target atomically",
                    &file.target_path,
                    source,
                )
            })?;
            Ok(format!("Patched {:?}", file.target_path))
        }
        super::lua_files::LuaFileType::Replace => {
            let expected = expected_patched_bytes(file, None, override_dir)?;
            if let Some(bytes) = current_bytes.as_deref() {
                if bytes == expected.as_slice() {
                    return Ok(format!("Already applied {:?}", file.target_path));
                }
                if !super::compatibility::recognized(file, bytes) {
                    return Err(PatcherOperationError::saved_games_marker(
                        &file.target_path,
                        SavedGamesMarkerFault::ContentDiffersFromExpected,
                    ));
                }
            }

            if let Some(parent) = file.target_path.parent() {
                fs::create_dir_all(parent).map_err(|source| {
                    PatcherOperationError::io("failed to create target directory", parent, source)
                })?;
            }
            write_file_atomic(&file.target_path, &expected).map_err(|source| {
                PatcherOperationError::io(
                    "failed to write patched target atomically",
                    &file.target_path,
                    source,
                )
            })?;
            Ok(format!("Patched {:?}", file.target_path))
        }
    }
}

fn revert_saved_games_file(
    file: &PlannedPatchFile,
    entry: &ManagedFileState,
    backups_dir: &Path,
    override_dir: Option<&Path>,
) -> Result<String, PatcherOperationError> {
    let current_bytes = read_target_bytes(&file.target_path).map_err(|source| {
        PatcherOperationError::io("failed to read current target", &file.target_path, source)
    })?;

    match file.operation {
        super::lua_files::LuaFileType::Append => {
            let Some(bytes) = current_bytes.as_deref() else {
                return Ok(format!("Already removed {:?}", file.target_path));
            };

            let has_content = match classify_append_content(file, bytes, override_dir)? {
                AppendBlockStatus::MarkerDetected { .. } => true,
                AppendBlockStatus::LegacyDetected {
                    has_duplicates,
                    has_any,
                    present_once,
                    has_partial,
                } => {
                    if has_duplicates {
                        return Err(PatcherOperationError::saved_games_marker(
                            &file.target_path,
                            SavedGamesMarkerFault::DuplicateLegacyBlocks,
                        ));
                    }
                    if present_once || has_any {
                        true
                    } else if has_partial {
                        return Err(PatcherOperationError::saved_games_marker(
                            &file.target_path,
                            SavedGamesMarkerFault::PartialLegacyBlock,
                        ));
                    } else {
                        false
                    }
                }
                AppendBlockStatus::Absent => false,
            };

            if has_content {
                if entry.existed_before {
                    let stripped = strip_append_signature_bytes(file, bytes, override_dir)?
                        .ok_or_else(|| {
                            PatcherOperationError::saved_games_marker(
                                &file.target_path,
                                SavedGamesMarkerFault::MissingAppendBlock,
                            )
                        })?;
                    if let Some(parent) = file.target_path.parent() {
                        fs::create_dir_all(parent).map_err(|source| {
                            PatcherOperationError::io(
                                "failed to create target directory",
                                parent,
                                source,
                            )
                        })?;
                    }
                    write_file_atomic(&file.target_path, &stripped).map_err(|source| {
                        PatcherOperationError::io(
                            "failed to write Saved Games target atomically",
                            &file.target_path,
                            source,
                        )
                    })?;
                    return Ok(format!("Removed {:?}", file.target_path));
                }

                fs::remove_file(&file.target_path).map_err(|source| {
                    PatcherOperationError::io(
                        "failed to remove created target",
                        &file.target_path,
                        source,
                    )
                })?;
                cleanup_empty_parent(file.target_path.parent());
                return Ok(format!("Removed {:?}", file.target_path));
            }

            Ok(format!("Already removed {:?}", file.target_path))
        }
        super::lua_files::LuaFileType::Replace => {
            let Some(bytes) = current_bytes.as_deref() else {
                return Ok(format!("Already removed {:?}", file.target_path));
            };
            if entry.sha256_after.as_deref() != Some(sha256_hex(bytes).as_str()) {
                return Err(PatcherOperationError::saved_games_marker(
                    &file.target_path,
                    SavedGamesMarkerFault::ContentDiffersFromExpected,
                ));
            }

            if entry.existed_before {
                let backup_bytes = read_backup_bytes(backups_dir, entry)?.ok_or_else(|| {
                    PatcherOperationError::MissingBackupForExisting {
                        path: file.target_path.clone(),
                    }
                })?;
                if let Some(parent) = file.target_path.parent() {
                    fs::create_dir_all(parent).map_err(|source| {
                        PatcherOperationError::io(
                            "failed to create target directory",
                            parent,
                            source,
                        )
                    })?;
                }
                write_file_atomic(&file.target_path, &backup_bytes).map_err(|source| {
                    PatcherOperationError::io(
                        "failed to restore backup atomically",
                        &file.target_path,
                        source,
                    )
                })?;
                return Ok(format!("Removed {:?}", file.target_path));
            }

            fs::remove_file(&file.target_path).map_err(|source| {
                PatcherOperationError::io(
                    "failed to remove created target",
                    &file.target_path,
                    source,
                )
            })?;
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
            let bytes = read_existing_backup_bytes(&backup_path)?;
            if entry.sha256_before.as_deref() != Some(sha256_hex(&bytes).as_str()) {
                return Err(BackupStoreError::InvalidBackupMetadata {
                    path: backup_path,
                    reason: "backup hash does not match recorded sha256_before".into(),
                });
            }
            Ok(Some(bytes))
        }
        None if entry.existed_before => Err(BackupStoreError::InvalidBackupMetadata {
            path: entry.target_path.clone(),
            reason: "existing original has no recorded backup path".into(),
        }),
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

pub(crate) fn verify_state_matches_plan(
    state: &InstallState,
    plan: &PatchPlan,
) -> Result<(), PatcherOperationError> {
    if state.install_id != plan.install_id {
        return Err(PatcherOperationError::state_mismatch(
            StateMismatchField::InstallId,
            None,
        ));
    }
    if state.dcs_root != plan.dcs_root {
        return Err(PatcherOperationError::state_mismatch(
            StateMismatchField::DcsRoot,
            None,
        ));
    }
    if state.saved_games != plan.saved_games {
        return Err(PatcherOperationError::state_mismatch(
            StateMismatchField::SavedGames,
            None,
        ));
    }
    if state.branch != plan.branch {
        return Err(PatcherOperationError::state_mismatch(
            StateMismatchField::Branch,
            None,
        ));
    }
    for entry in &state.entries {
        let planned = find_planned_file(plan, &entry.file_id).ok_or_else(|| {
            PatcherOperationError::state_mismatch(
                StateMismatchField::UnexpectedEntry,
                Some(entry.file_id.clone()),
            )
        })?;

        if entry.target_path != planned.target_path {
            return Err(PatcherOperationError::state_mismatch(
                StateMismatchField::EntryTargetPath,
                Some(entry.file_id.clone()),
            ));
        }

        if entry.operation != managed_operation(planned) {
            return Err(PatcherOperationError::state_mismatch(
                StateMismatchField::EntryOperation,
                Some(entry.file_id.clone()),
            ));
        }
    }

    Ok(())
}

fn capture_selected_backups(
    plan: &PatchPlan,
    indices: &[usize],
) -> Result<Vec<ManagedFileState>, BackupStoreError> {
    let subset = plan
        .files
        .iter()
        .enumerate()
        .filter(|(index, _)| indices.contains(index))
        .map(|(index, file)| super::backup::capture_file_backup_at_index(plan, index, file))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(subset)
}

fn has_selected_state_entries(
    state: &InstallState,
    plan: &PatchPlan,
    selection: ScopeSelection,
) -> bool {
    state.entries.iter().any(|entry| {
        find_planned_file(plan, &entry.file_id)
            .map(|planned| selection.includes(planned.scope))
            .unwrap_or(false)
    })
}

fn prune_selected_entries(state: &mut InstallState, plan: &PatchPlan, selection: ScopeSelection) {
    state.entries.retain(|entry| {
        !find_planned_file(plan, &entry.file_id)
            .map(|planned| selection.includes(planned.scope))
            .unwrap_or(false)
    });
}

fn scope_label(scope: PatchScope) -> &'static str {
    match scope {
        PatchScope::Root => "Root",
        PatchScope::SavedGames => "Saved Games",
    }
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
    use crate::error::{PatcherOperationError, StateMismatchField};
    use crate::patcher::{
        load_install_state, write_install_state_atomic, ApplyMode, ApplyPreflight, DcsInstallation,
        DcsVersion, InstallState, ManagedFileOperation, ManagedFileState, PatchPlan, PatcherConfig,
        RevertPreflight, TransactionState,
    };
    use serial_test::serial;
    use std::env;
    use std::fs;
    use std::path::Path;
    use std::path::PathBuf;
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
            vaicom_source: Some(vaicom_source.to_path_buf()),
            dry_run: false,
            verbose: false,
        }
    }

    fn write_patch_sources(base: &Path) {
        let files = base.join("VAICOM").join("Resources").join("Files");
        fs::create_dir_all(&files).unwrap();
        // Only files with a matching resource_name in LuaSource are read
        // by the override mechanism. Orig.Core.* baselines (except
        // gameMessages) are no longer referenced — DCS install is truth.
        let fixtures = [
            (
                "Append.Core.RadioCommandDialogsPanel.lua",
                "-- patch panel\nbase.vaicom = {}",
            ),
            ("Append.Core.TabSheetBar.lua", "-- patch tab"),
            ("Append.Core.speech.lua", "-- patch speech"),
            ("Append.Core.common.lua", "-- patch common"),
            ("Orig.Core.gameMessages.lua", "orig-game"),
            ("Append.Core.gameMessages.lua", "-- patch game"),
            ("Append.Core.Export.lua", "-- patch export"),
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

    fn render_base_text(file: &crate::patcher::LuaFile, config: &PatcherConfig) -> String {
        String::from_utf8(
            crate::patcher::lua_files::render_file_vanilla_content(
                file,
                config.vaicom_files_path().as_deref(),
            )
            .unwrap(),
        )
        .unwrap()
    }

    fn render_patched_text(file: &crate::patcher::LuaFile, config: &PatcherConfig) -> String {
        String::from_utf8(
            crate::patcher::lua_files::render_file_replace_content(
                file,
                config.vaicom_files_path().as_deref(),
            )
            .unwrap(),
        )
        .unwrap()
    }

    /// Write a placeholder target for every root-scoped file so that
    /// `capture_plan_backups` does not fail with "DCS root file missing".
    fn write_root_targets(plan: &PatchPlan) {
        for file in &plan.files {
            if file.scope == super::PatchScope::Root {
                write_target(&file.target_path, "root-placeholder");
            }
        }
    }

    fn write_live_install_from_orig(config: &PatcherConfig) {
        for file in crate::patcher::CORE_LUA_FILES {
            if !file.is_root && matches!(file.file_type, crate::patcher::LuaFileType::Replace) {
                continue;
            }
            let target = file.target_path(&config.dcs.root, &config.dcs.saved_games);
            let orig = render_base_text(file, config);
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
        write_root_targets(&plan);
        let panel = &plan.files[0];
        write_target(&panel.target_path, "live panel");

        let op = PatchOperation::new(config.clone());
        let results = op.apply();
        assert!(results.iter().all(|result| result.success));

        let state = load_install_state(plan.state_file.as_ref().unwrap()).unwrap();
        assert_eq!(state.transaction_state, TransactionState::Committed);
        assert!(state.entries.iter().all(|entry| entry.patch_applied));

        let panel_after = fs::read_to_string(&panel.target_path).unwrap();
        let wrapped_panel = String::from_utf8(crate::patcher::markers::wrap_block_with_markers(
            "vaicom-rcdp",
            b"-- patch panel\nbase.vaicom = {}",
        ))
        .unwrap();
        assert_eq!(panel_after, format!("live panel\n{wrapped_panel}"));
    }

    #[test]
    #[serial]
    fn apply_writes_bom_free_outputs_and_installs_kiki_export() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let files = vaicom.path().join("VAICOM").join("Resources").join("Files");
        fs::write(
            files.join("Orig.Core.gameMessages.lua"),
            b"\xEF\xBB\xBForig-game",
        )
        .unwrap();

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config, super::resolve_patcher_paths());
        write_root_targets(&plan);
        let op = PatchOperation::new(config.clone());

        assert!(op.apply().iter().all(|result| result.success));

        let game_messages = plan
            .files
            .iter()
            .find(|file| file.file_id == "gameMessages")
            .unwrap();
        let game_messages_bytes = fs::read(&game_messages.target_path).unwrap();
        // gameMessages is a Replace file — the expected output is the embedded content,
        // which no longer uses synthetic "orig-game\n-- patch game" strings.
        let expected_game_messages = crate::patcher::lua_files::render_file_replace_content(
            game_messages.definition,
            config.vaicom_files_path().as_deref(),
        )
        .unwrap();
        assert!(!game_messages_bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
        assert_eq!(game_messages_bytes, expected_game_messages);

        let kiki_export = plan
            .files
            .iter()
            .find(|file| file.file_id == "KikiExport")
            .unwrap();
        let expected_kiki_export = crate::patcher::lua_files::render_file_replace_content(
            kiki_export.definition,
            config.vaicom_files_path().as_deref(),
        )
        .unwrap();
        assert_eq!(
            fs::read(&kiki_export.target_path).unwrap(),
            expected_kiki_export
        );

        let export = plan
            .files
            .iter()
            .find(|file| file.file_id == "Export")
            .unwrap();
        let export_text = fs::read_to_string(&export.target_path).unwrap();
        assert!(export_text.contains("KIKI BEGIN EXPORT BLOCK"));
        assert!(export_text.contains("Scripts\\KikiExport.lua"));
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
        write_root_targets(&plan);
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
        write_root_targets(&plan);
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
        write_root_targets(&plan);
        let panel = &plan.files[0];
        write_target(&panel.target_path, "live panel");

        let op = PatchOperation::new(config.clone());
        assert!(op.apply().iter().all(|result| result.success));
        write_target(&panel.target_path, "edited after patch");

        let results = op.revert();
        assert!(results.iter().any(|result| !result.success));
        assert!(results[0].message.contains("drifted content"));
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
        write_root_targets(&plan);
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
            if file.name == "Export" {
                write_target(
                    &target,
                    &(render_patched_text(file, &config) + "\nuser-after"),
                );
            } else {
                write_target(&target, &render_patched_text(file, &config));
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
            let orig = render_base_text(file, &config);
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
    fn apply_root_scope_only_tracks_root_entries() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        write_live_install_from_orig(&config);
        let op = PatchOperation::new(config.clone());

        let results = op.apply_for_selection(super::ScopeSelection::root_only());
        assert!(results.iter().all(|result| result.success));
        assert!(results
            .iter()
            .all(|result| result.file_name != "Export" && result.file_name != "KikiExport"));

        let plan = PatchPlan::from_config(&config, super::resolve_patcher_paths());
        let state = load_install_state(plan.state_file.as_ref().unwrap()).unwrap();
        assert!(state.entries.iter().all(|entry| {
            plan.file(&entry.file_id)
                .map(|file| file.scope == crate::patcher::PatchScope::Root)
                .unwrap_or(false)
        }));

        let export = plan
            .files
            .iter()
            .find(|file| file.file_id == "Export")
            .unwrap();
        // Export is SavedGames-scoped and was not touched by root-only apply.
        // Its content should still be the vanilla base written by
        // write_live_install_from_orig (empty for EMPTY_SOURCES).
        let export_vanilla = render_base_text(export.definition, &config);
        assert_eq!(
            fs::read_to_string(&export.target_path).unwrap(),
            export_vanilla
        );

        let report = op.status_report();
        assert_eq!(
            report.root_scope.status,
            crate::patcher::PatchStatus::Patched
        );
        assert_eq!(
            report.saved_games_scope.status,
            crate::patcher::PatchStatus::Vanilla
        );
        assert_eq!(report.status, crate::patcher::PatchStatus::Partial);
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
            let orig = render_base_text(file, &config);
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
            let orig = render_base_text(file, &config);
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
    fn force_root_revert_restores_backup_when_root_drifted() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        write_live_install_from_orig(&config);
        let op = PatchOperation::new(config.clone());
        assert!(op
            .apply_for_selection(super::ScopeSelection::root_only())
            .iter()
            .all(|result| result.success));

        let plan = PatchPlan::from_config(&config, super::resolve_patcher_paths());
        let panel = plan
            .files
            .iter()
            .find(|file| file.file_id == "RadioCommandDialogsPanel")
            .unwrap();
        write_target(&panel.target_path, "operator drift");

        let strict = op.revert_for_selection(
            super::ScopeSelection::root_only(),
            super::RevertSafety::Strict,
        );
        assert!(strict.iter().any(|result| !result.success));

        let forced = op.revert_for_selection(
            super::ScopeSelection::root_only(),
            super::RevertSafety::ForceRootWithBackup,
        );
        assert!(forced.iter().all(|result| result.success));
        // The backup contains the vanilla content written by write_live_install_from_orig,
        // which is the empty base_when_missing for root Append files.
        let vanilla = render_base_text(
            plan.files
                .iter()
                .find(|f| f.file_id == "RadioCommandDialogsPanel")
                .unwrap()
                .definition,
            &config,
        );
        assert_eq!(fs::read_to_string(&panel.target_path).unwrap(), vanilla);
        assert!(!plan.state_file.as_ref().unwrap().exists());
    }

    #[test]
    #[serial]
    fn force_root_revert_allows_stale_recorded_after_hash_when_backup_is_valid() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        write_live_install_from_orig(&config);
        let op = PatchOperation::new(config.clone());
        assert!(op
            .apply_for_selection(super::ScopeSelection::root_only())
            .iter()
            .all(|result| result.success));

        let plan = PatchPlan::from_config(&config, super::resolve_patcher_paths());
        let state_path = plan.state_file.as_ref().unwrap();
        let mut state = load_install_state(state_path).unwrap();
        let panel_entry = state
            .entries
            .iter_mut()
            .find(|entry| entry.file_id == "RadioCommandDialogsPanel")
            .unwrap();
        panel_entry.sha256_after = Some("stale-after-hash".to_string());
        write_install_state_atomic(state_path, &state).unwrap();

        match op.preview_revert_for_selection(
            super::ScopeSelection::root_only(),
            super::RevertSafety::ForceRootWithBackup,
        ) {
            RevertPreflight::Ready { .. } => {}
            other => panic!("expected forced root revert preflight to stay ready, got {other:?}"),
        }

        let forced = op.revert_for_selection(
            super::ScopeSelection::root_only(),
            super::RevertSafety::ForceRootWithBackup,
        );
        assert!(forced.iter().all(|result| result.success));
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
        // After revert, managed blocks are stripped, leaving the user-added hook.
        // The original base was empty (EMPTY_SOURCES for SavedGames Append),
        // so the revert result is the user hook with a preceding newline.
        assert!(export_after_revert.contains("-- user custom hook"));
        assert!(!export_after_revert.contains("KIKI"));
        assert!(!export_after_revert.contains("VAICOM"));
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
        let vaicom_export_def = crate::patcher::CORE_LUA_FILES
            .iter()
            .find(|file| file.name == "VAICOMPRO.export")
            .unwrap();
        let replace_target =
            vaicom_export_def.target_path(&config.dcs.root, &config.dcs.saved_games);
        // Write the expected managed content so apply treats it as pre-existing
        // (it will capture a backup and mark it as already-applied).
        let expected_content = render_patched_text(vaicom_export_def, &config);
        write_target(&replace_target, &expected_content);

        let op = PatchOperation::new(config.clone());
        assert!(op.apply().iter().all(|result| result.success));
        assert!(op.revert().iter().all(|result| result.success));

        // After revert, the pre-existing backup is restored.
        let replace_after_revert = fs::read_to_string(&replace_target).unwrap();
        assert_eq!(replace_after_revert, expected_content);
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
        write_root_targets(&plan);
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

        let error = super::revert_planned_file(
            panel,
            panel_entry,
            backups_dir,
            super::RevertSafety::Strict,
            plan.override_dir.as_deref(),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            crate::error::PatcherOperationError::Io {
                action: "failed to read current target",
                ..
            }
        ));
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
        write_root_targets(&plan);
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
        write_root_targets(&plan);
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
        let wrapped_panel = String::from_utf8(crate::patcher::markers::wrap_block_with_markers(
            "vaicom-rcdp",
            b"-- patch panel\nbase.vaicom = {}",
        ))
        .unwrap();
        assert_eq!(panel_after, format!("live panel\n{wrapped_panel}"));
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
            write_target(&target, &render_patched_text(file, &config));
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
        write_root_targets(&plan);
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
            .contains("diverged from current patch plan at entry target path"));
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
        write_root_targets(&plan);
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
        let target_path = entry.target_path.clone();
        let target_before = fs::read(&target_path).unwrap();
        entry.backup_rel_path = Some(std::path::PathBuf::from("..").join("escape.bak"));
        write_install_state_atomic(plan.state_file.as_ref().unwrap(), &state).unwrap();

        let results = op.revert();
        assert_eq!(results.len(), 1);
        assert!(!results[0].success);
        assert!(results[0].message.contains("invalid backup path"));
        assert_eq!(fs::read(&target_path).unwrap(), target_before);
    }

    #[test]
    #[serial]
    fn apply_extends_after_scope_limited_revert_with_orphaned_backups() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        write_live_install_from_orig(&config);
        let op = PatchOperation::new(config.clone());

        // Step 1: full apply (both scopes)
        assert!(op.apply().iter().all(|result| result.success));
        let report = op.status_report();
        assert_eq!(report.status, crate::patcher::PatchStatus::Patched);

        // Step 2: revert root scope only — leaves saved-games entries in state
        // and orphaned .bak files for root files on disk
        let revert_results = op.revert_for_selection(
            super::ScopeSelection::root_only(),
            super::RevertSafety::Strict,
        );
        assert!(revert_results.iter().all(|result| result.success));

        let report = op.status_report();
        assert_eq!(report.status, crate::patcher::PatchStatus::Partial);
        assert_eq!(
            report.root_scope.status,
            crate::patcher::PatchStatus::Vanilla
        );
        assert_eq!(
            report.saved_games_scope.status,
            crate::patcher::PatchStatus::Patched
        );

        // Verify orphaned backup files still exist on disk.
        // Backup files are named `{index:02}-{sanitized_file_id}.bak`.
        let plan = PatchPlan::from_config(&config, super::resolve_patcher_paths());
        let backups_dir = plan.backups_dir.as_ref().unwrap();
        let backup_entries: Vec<std::fs::DirEntry> = std::fs::read_dir(backups_dir)
            .expect("failed to read backups_dir when checking for orphaned backup files")
            .filter_map(Result::ok)
            .collect();
        let has_orphaned_backups = crate::patcher::CORE_LUA_FILES
            .iter()
            .enumerate()
            .filter(|(_, file)| file.is_root)
            .any(|(index, _)| {
                let prefix = format!("{index:02}-");
                backup_entries.iter().any(|entry| {
                    entry
                        .file_name()
                        .to_str()
                        .map(|name| name.starts_with(&prefix) && name.ends_with(".bak"))
                        .unwrap_or(false)
                })
            });
        assert!(
            has_orphaned_backups,
            "expected orphaned backup files after root revert"
        );

        // Step 3: re-apply should succeed via ManagedExtend, cleaning up
        // orphaned backups and capturing fresh ones
        let preview = op.preview_apply();
        match preview {
            ApplyPreflight::Ready { mode, .. } => {
                assert_eq!(mode, ApplyMode::ManagedExtend);
            }
            other => panic!("expected ManagedExtend preflight, got {other:?}"),
        }

        let results = op.apply();
        assert!(
            results.iter().all(|result| result.success),
            "re-apply after root revert failed: {results:?}"
        );

        let report = op.status_report();
        assert_eq!(report.status, crate::patcher::PatchStatus::Patched);
    }

    struct UpgradeFixture {
        _guard: EnvGuard,
        _data: TempDir,
        _root: TempDir,
        _saved: TempDir,
        sources: TempDir,
        plan: PatchPlan,
        op: PatchOperation,
    }

    impl UpgradeFixture {
        fn new() -> Self {
            Self::with_missing_root_replace(false)
        }

        fn with_missing_root_replace(missing: bool) -> Self {
            let data = TempDir::new().unwrap();
            let guard = EnvGuard::set("KIKI_DATA_DIR", data.path().to_str().unwrap());
            let root = TempDir::new().unwrap();
            let saved = TempDir::new().unwrap();
            let sources = TempDir::new().unwrap();
            write_patch_sources(sources.path());
            let config = sample_config(root.path(), saved.path(), sources.path());
            let plan = PatchPlan::from_config(&config, super::resolve_patcher_paths());
            write_root_targets(&plan);
            if missing {
                fs::remove_file(&plan.file("gameMessages").unwrap().target_path).unwrap();
            }
            write_target(
                &plan.file("Export").unwrap().target_path,
                "-- user export hook\n",
            );
            let op = PatchOperation::new(config);
            let results = op.apply();
            assert!(results.iter().all(|r| r.success), "{results:?}");
            Self {
                _guard: guard,
                _data: data,
                _root: root,
                _saved: saved,
                sources,
                plan,
                op,
            }
        }

        fn change_sources(&self) {
            for name in ["RadioCommandDialogsPanel", "Export", "VAICOMPRO.export"] {
                let path = self
                    .sources
                    .path()
                    .join("VAICOM/Resources/Files")
                    .join(format!("Append.Core.{name}.lua"));
                let old = fs::read_to_string(&path).unwrap();
                fs::write(path, format!("{old}\n-- revision two\n")).unwrap();
            }
        }

        fn state(&self) -> InstallState {
            load_install_state(self.plan.state_file.as_ref().unwrap()).unwrap()
        }

        fn record_adopted_export_original(&self) -> PathBuf {
            // Model the persisted result of exact external adoption; the
            // captured-baseline test separately exercises fingerprint matching.
            let mut state = self.state();
            let entry = state
                .entries
                .iter_mut()
                .find(|e| e.file_id == "VAICOMPRO.export")
                .unwrap();
            let original = b"-- original external VAICOM export\n";
            let relative = PathBuf::from("adopted-export-original.bak");
            let backup = self.plan.backups_dir.as_ref().unwrap().join(&relative);
            fs::write(&backup, original).unwrap();
            entry.existed_before = true;
            entry.backup_written = true;
            entry.backup_rel_path = Some(relative);
            entry.sha256_before = Some(crate::patcher::backup::sha256_hex(original));
            write_install_state_atomic(self.plan.state_file.as_ref().unwrap(), &state).unwrap();
            backup
        }

        fn targets(&self) -> Vec<Option<Vec<u8>>> {
            self.plan
                .files
                .iter()
                .map(|f| super::read_target_bytes(&f.target_path).unwrap())
                .collect()
        }

        fn interrupt_update(&self) {
            self.change_sources();
            let pending = match self.op.preview_apply() {
                ApplyPreflight::Ready {
                    pending,
                    mode: ApplyMode::ManagedUpgrade,
                    ..
                } => pending,
                other => panic!("expected upgrade: {other:?}"),
            };
            let indices = pending
                .files
                .iter()
                .map(|f| f.plan_index)
                .collect::<Vec<_>>();
            let mut writes = 0;
            let result = crate::patcher::upgrade::apply_with_writer(
                &self.plan,
                self.plan.state_file.as_ref().unwrap(),
                self.state(),
                &indices,
                |path, bytes| {
                    writes += 1;
                    if writes == 2 {
                        return Err(std::io::Error::other("injected interrupted write"));
                    }
                    crate::patcher::state::write_file_atomic(path, bytes)
                },
            );
            assert!(result.is_err());
            assert_eq!(writes, 2);
            assert!(self.state().pending_update.is_some());
        }
    }

    fn backup_tree(path: &Path) -> std::collections::BTreeMap<PathBuf, Option<Vec<u8>>> {
        fn visit(
            root: &Path,
            path: &Path,
            out: &mut std::collections::BTreeMap<PathBuf, Option<Vec<u8>>>,
        ) {
            for entry in fs::read_dir(path).unwrap() {
                let path = entry.unwrap().path();
                let bytes = if path.is_dir() {
                    None
                } else {
                    Some(fs::read(&path).unwrap())
                };
                out.insert(path.strip_prefix(root).unwrap().to_path_buf(), bytes);
                if path.is_dir() {
                    visit(root, &path, out);
                }
            }
        }
        let mut out = std::collections::BTreeMap::new();
        visit(path, path, &mut out);
        out
    }

    #[test]
    #[serial]
    fn extension_rejects_unknown_replacements_before_any_mutation() {
        for id in ["VAICOMPRO.export", "KikiExport"] {
            for content in [b"-- custom user script\n".as_slice(), b"".as_slice()] {
                let f = UpgradeFixture::new();
                let result = f.op.revert_for_selection(
                    super::ScopeSelection::saved_games_only(),
                    super::RevertSafety::Strict,
                );
                assert!(result.iter().all(|r| r.success), "{result:?}");
                write_target(
                    &f.plan.file(id).unwrap().target_path,
                    std::str::from_utf8(content).unwrap(),
                );
                let targets = f.targets();
                let state = fs::read(f.plan.state_file.as_ref().unwrap()).unwrap();
                let backups = backup_tree(f.plan.backups_dir.as_ref().unwrap());
                // Exercise the transaction boundary too: bypassing preflight
                // must still reject the last replacement before capturing Export.
                let indices = f
                    .plan
                    .files
                    .iter()
                    .enumerate()
                    .filter(|(_, file)| file.scope == super::PatchScope::SavedGames)
                    .map(|(index, _)| index)
                    .collect::<Vec<_>>();
                assert!(crate::patcher::upgrade::apply(
                    &f.plan,
                    f.plan.state_file.as_ref().unwrap(),
                    f.state(),
                    &indices
                )
                .is_err());
                assert!(
                    matches!(f.op.preview_apply(), ApplyPreflight::Blocked { .. }),
                    "unknown {id} must fail preflight"
                );
                let result = f.op.apply();
                assert!(result.iter().any(|r| !r.success), "{result:?}");
                assert_eq!(targets, f.targets());
                assert_eq!(
                    state,
                    fs::read(f.plan.state_file.as_ref().unwrap()).unwrap()
                );
                assert_eq!(backups, backup_tree(f.plan.backups_dir.as_ref().unwrap()));
            }
        }
    }

    #[test]
    #[serial]
    fn extension_accepts_missing_and_exact_output_replacements() {
        for exact_output in [false, true] {
            let f = UpgradeFixture::new();
            let installed = f.targets();
            let result = f.op.revert_for_selection(
                super::ScopeSelection::saved_games_only(),
                super::RevertSafety::Strict,
            );
            assert!(result.iter().all(|r| r.success), "{result:?}");
            if exact_output {
                for file in f.plan.files.iter().filter(|file| {
                    file.scope == super::PatchScope::SavedGames
                        && file.operation == crate::patcher::LuaFileType::Replace
                }) {
                    let desired =
                        super::expected_patched_bytes(file, None, f.plan.override_dir.as_deref())
                            .unwrap();
                    fs::create_dir_all(file.target_path.parent().unwrap()).unwrap();
                    fs::write(&file.target_path, desired).unwrap();
                }
            }
            assert!(matches!(f.op.preview_apply(), ApplyPreflight::Ready { .. }));
            let result = f.op.apply();
            assert!(result.iter().all(|r| r.success), "{result:?}");
            for (index, file) in f.plan.files.iter().enumerate() {
                if file.scope == super::PatchScope::Root
                    || file.operation == crate::patcher::LuaFileType::Replace
                {
                    assert_eq!(
                        installed[index],
                        super::read_target_bytes(&file.target_path).unwrap(),
                        "{}",
                        file.file_id
                    );
                }
            }
            assert_eq!(f.op.check_status(), crate::patcher::PatchStatus::Patched);
            assert!(
                fs::read_to_string(&f.plan.file("Export").unwrap().target_path)
                    .unwrap()
                    .starts_with("-- user export hook\n")
            );
        }
    }

    #[test]
    #[serial]
    fn invalid_desired_source_does_not_bypass_root_rollback_safety() {
        for fault in ["drift", "backup", "metadata"] {
            let f = UpgradeFixture::new();
            let panel = f.plan.file("RadioCommandDialogsPanel").unwrap();
            let mut state = f.state();
            let entry = state
                .entries
                .iter_mut()
                .find(|entry| entry.file_id == panel.file_id)
                .unwrap();
            match fault {
                "drift" => fs::write(&panel.target_path, "-- external edit").unwrap(),
                "backup" => fs::write(
                    f.plan
                        .backups_dir
                        .as_ref()
                        .unwrap()
                        .join(entry.backup_rel_path.as_ref().unwrap()),
                    "corrupt original",
                )
                .unwrap(),
                "metadata" => {
                    entry.target_path = f._root.path().join("wrong-target.lua");
                    write_install_state_atomic(f.plan.state_file.as_ref().unwrap(), &state)
                        .unwrap();
                }
                _ => unreachable!(),
            }
            fs::write(
                f.sources
                    .path()
                    .join("VAICOM/Resources/Files/Append.Core.RadioCommandDialogsPanel.lua"),
                "",
            )
            .unwrap();
            let targets = f.targets();
            let state = fs::read(f.plan.state_file.as_ref().unwrap()).unwrap();
            let backups = backup_tree(f.plan.backups_dir.as_ref().unwrap());
            assert!(matches!(
                f.op.preview_revert_for_selection(
                    super::ScopeSelection::root_only(),
                    super::RevertSafety::Strict
                ),
                super::RevertPreflight::Blocked { .. }
            ));
            let result = f.op.revert_for_selection(
                super::ScopeSelection::root_only(),
                super::RevertSafety::Strict,
            );
            assert!(result.iter().any(|r| !r.success), "{result:?}");
            assert_eq!(targets, f.targets());
            assert_eq!(
                state,
                fs::read(f.plan.state_file.as_ref().unwrap()).unwrap()
            );
            assert_eq!(backups, backup_tree(f.plan.backups_dir.as_ref().unwrap()));
        }
    }

    #[test]
    #[serial]
    fn root_revert_ignores_invalid_desired_append_sources() {
        for unreadable in [false, true] {
            for missing_replace in [false, true] {
                let f = UpgradeFixture::with_missing_root_replace(missing_replace);
                let state = f.state();
                let originals = state
                    .entries
                    .iter()
                    .filter(|e| f.plan.file(&e.file_id).unwrap().scope == super::PatchScope::Root)
                    .map(|e| {
                        (
                            e.target_path.clone(),
                            e.backup_rel_path.as_ref().map(|p| {
                                fs::read(f.plan.backups_dir.as_ref().unwrap().join(p)).unwrap()
                            }),
                        )
                    })
                    .collect::<Vec<_>>();
                let source = f
                    .sources
                    .path()
                    .join("VAICOM/Resources/Files/Append.Core.RadioCommandDialogsPanel.lua");
                if unreadable {
                    fs::remove_file(&source).unwrap();
                    fs::create_dir(&source).unwrap();
                } else {
                    fs::write(&source, "").unwrap();
                }
                let report = f.op.status_report();
                assert_eq!(
                    report.files[0].state,
                    crate::patcher::status::PatchFileState::Error
                );
                assert!(matches!(
                    f.op.preview_apply_for_selection(super::ScopeSelection::root_only()),
                    ApplyPreflight::Blocked { .. }
                ));
                assert!(matches!(
                    f.op.preview_revert_for_selection(
                        super::ScopeSelection::root_only(),
                        super::RevertSafety::Strict
                    ),
                    super::RevertPreflight::Ready { .. }
                ));
                let result = f.op.revert_for_selection(
                    super::ScopeSelection::root_only(),
                    super::RevertSafety::Strict,
                );
                assert!(result.iter().all(|r| r.success), "{result:?}");
                for (target, original) in originals {
                    assert_eq!(super::read_target_bytes(&target).unwrap(), original);
                }
                assert!(f.state().entries.iter().all(
                    |e| f.plan.file(&e.file_id).unwrap().scope == super::PatchScope::SavedGames
                ));
            }
        }
    }

    #[test]
    #[serial]
    fn upgrades_changed_content_preserves_originals_and_is_idempotent() {
        let f = UpgradeFixture::new();
        let original_state = f.state();
        let old_targets = f.targets();
        let export = &f.plan.file("Export").unwrap().target_path;
        let mut user_export = fs::read(export).unwrap();
        user_export.extend_from_slice(b"\n-- later user hook\n");
        fs::write(export, &user_export).unwrap();
        f.change_sources();
        assert_eq!(
            f.op.check_status(),
            crate::patcher::PatchStatus::UpdateAvailable
        );
        let results = f.op.apply();
        assert!(results.iter().all(|r| r.success), "{results:?}");
        assert_eq!(f.op.check_status(), crate::patcher::PatchStatus::Patched);
        let state = f.state();
        for before in &original_state.entries {
            let after = state
                .entries
                .iter()
                .find(|e| e.file_id == before.file_id)
                .unwrap();
            assert_eq!(before.sha256_before, after.sha256_before);
            assert_eq!(before.backup_rel_path, after.backup_rel_path);
        }
        for name in ["RadioCommandDialogsPanel", "Export", "VAICOMPRO.export"] {
            let text = fs::read_to_string(&f.plan.file(name).unwrap().target_path).unwrap();
            assert_eq!(text.matches("-- revision two").count(), 1);
        }
        let text = fs::read_to_string(export).unwrap();
        assert!(text.starts_with("-- user export hook\n"));
        assert!(text.ends_with("\n-- later user hook\n"));
        let journal_path = fs::read_dir(f.plan.backups_dir.as_ref().unwrap())
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().is_some_and(|e| e == "json"))
            .unwrap();
        let journal: crate::patcher::upgrade::UpdateJournal =
            serde_json::from_slice(&fs::read(journal_path).unwrap()).unwrap();
        for entry in journal.files {
            let snapshot = fs::read(
                f.plan
                    .backups_dir
                    .as_ref()
                    .unwrap()
                    .join(entry.snapshot.unwrap()),
            )
            .unwrap();
            let index = f
                .plan
                .files
                .iter()
                .position(|p| p.file_id == entry.file_id)
                .unwrap();
            let expected = if entry.file_id == "Export" {
                &user_export
            } else {
                old_targets[index].as_ref().unwrap()
            };
            assert_eq!(&snapshot, expected);
        }
        let upgraded = f.targets();
        assert!(matches!(f.op.preview_apply(), ApplyPreflight::Noop { .. }));
        assert!(f.op.apply().iter().all(|r| r.success));
        assert_eq!(upgraded, f.targets());
        // Newer sources do not invalidate rollback of the installed revision.
        f.change_sources();
        let results = f.op.revert();
        assert!(results.iter().all(|r| r.success), "{results:?}");
        assert_eq!(
            fs::read_to_string(&f.plan.file("RadioCommandDialogsPanel").unwrap().target_path)
                .unwrap(),
            "root-placeholder"
        );
        assert!(fs::read_to_string(export)
            .unwrap()
            .contains("-- later user hook"));
    }

    #[test]
    #[serial]
    fn upgrade_scope_and_drift_preflight_prevent_unselected_or_partial_writes() {
        let f = UpgradeFixture::new();
        f.change_sources();
        let before = f.targets();
        let results = f.op.apply_for_selection(super::ScopeSelection::root_only());
        assert!(results.iter().all(|r| r.success), "{results:?}");
        for (i, file) in f.plan.files.iter().enumerate() {
            if file.scope == super::PatchScope::SavedGames {
                assert_eq!(
                    before[i],
                    super::read_target_bytes(&file.target_path).unwrap()
                );
            }
        }
        let replace = &f.plan.file("VAICOMPRO.export").unwrap().target_path;
        fs::write(replace, "unknown user edit").unwrap();
        let drifted = f.targets();
        assert!(matches!(
            f.op.preview_apply(),
            ApplyPreflight::Blocked { .. }
        ));
        assert!(f.op.apply().iter().any(|r| !r.success));
        assert_eq!(drifted, f.targets());
    }

    #[test]
    #[serial]
    fn interrupted_upgrade_recovers_exact_previous_files_then_can_upgrade() {
        let f = UpgradeFixture::new();
        let previous = f.targets();
        let previous_entries = f.state().entries;
        f.interrupt_update();
        assert_ne!(previous, f.targets());
        assert!(matches!(
            f.op.preview_apply_for_selection(super::ScopeSelection::root_only()),
            ApplyPreflight::Blocked { .. }
        ));
        let result = f.op.apply();
        assert!(result.iter().all(|r| r.success), "{result:?}");
        assert_eq!(previous, f.targets());
        assert_eq!(previous_entries, f.state().entries);
        let result = f.op.apply();
        assert!(result.iter().all(|r| r.success), "{result:?}");
        assert_eq!(f.op.check_status(), crate::patcher::PatchStatus::Patched);
    }

    #[test]
    #[serial]
    fn interrupted_upgrade_refuses_tampered_snapshot_before_any_recovery_write() {
        let f = UpgradeFixture::new();
        f.interrupt_update();
        let state = f.state();
        let journal = state.pending_update.unwrap();
        let snapshot = f
            .plan
            .backups_dir
            .as_ref()
            .unwrap()
            .join(journal.files[1].snapshot.as_ref().unwrap());
        fs::write(snapshot, "corrupted snapshot").unwrap();
        let before = f.targets();
        assert!(matches!(
            f.op.preview_revert(),
            RevertPreflight::Blocked { .. }
        ));
        assert!(f.op.apply().iter().any(|r| !r.success));
        assert_eq!(before, f.targets());
    }

    #[test]
    #[serial]
    fn interrupted_upgrade_revert_restores_previous_installation() {
        let f = UpgradeFixture::new();
        let previous = f.targets();
        f.interrupt_update();
        let result = f.op.revert();
        assert!(result.iter().all(|r| r.success), "{result:?}");
        assert_eq!(previous, f.targets());
        let result = f.op.revert();
        assert!(result.iter().all(|r| r.success), "{result:?}");
    }

    #[test]
    #[serial]
    fn upgrade_refuses_corrupt_original_and_recovery_refuses_external_edits() {
        let f = UpgradeFixture::new();
        f.change_sources();
        let entry = f
            .state()
            .entries
            .into_iter()
            .find(|e| e.file_id == "RadioCommandDialogsPanel")
            .unwrap();
        let backup = f
            .plan
            .backups_dir
            .as_ref()
            .unwrap()
            .join(entry.backup_rel_path.unwrap());
        let original = fs::read(&backup).unwrap();
        fs::write(&backup, "corrupt original").unwrap();
        let before = f.targets();
        assert!(f.op.apply().iter().any(|r| !r.success));
        assert_eq!(before, f.targets());
        fs::write(backup, original).unwrap();
        f.interrupt_update();
        fs::write(
            &f.plan.file("Export").unwrap().target_path,
            "external edit after interruption",
        )
        .unwrap();
        let interrupted = f.targets();
        assert!(f.op.revert().iter().any(|r| !r.success));
        assert_eq!(interrupted, f.targets());
    }

    #[test]
    #[serial]
    fn recovery_refuses_changed_rollback_ownership() {
        let f = UpgradeFixture::new();
        f.interrupt_update();
        let mut state = f.state();
        state
            .pending_update
            .as_mut()
            .unwrap()
            .previous_entries
            .pop();
        write_install_state_atomic(f.plan.state_file.as_ref().unwrap(), &state).unwrap();
        let before = f.targets();
        assert!(f.op.apply().iter().any(|r| !r.success));
        assert_eq!(before, f.targets());
    }

    #[test]
    #[serial]
    fn adopted_export_revert_refuses_corrupt_backup_before_any_target_write() {
        let f = UpgradeFixture::new();
        let backup = f.record_adopted_export_original();
        fs::write(&backup, "corrupt original").unwrap();
        let before = f.targets();
        let state_before = f.state();
        let results = f.op.revert();
        assert!(results.iter().any(|r| !r.success), "{results:?}");
        assert_eq!(before, f.targets());
        assert_eq!(state_before, f.state());
        assert!(backup.exists());
    }

    #[test]
    #[serial]
    fn adopted_export_revert_resumes_after_original_was_restored() {
        let f = UpgradeFixture::new();
        let backup = f.record_adopted_export_original();
        let original = fs::read(&backup).unwrap();
        let export = &f.plan.file("VAICOMPRO.export").unwrap().target_path;
        let mut state = f.state();
        state.transaction_state = TransactionState::Preparing;
        write_install_state_atomic(f.plan.state_file.as_ref().unwrap(), &state).unwrap();
        fs::write(export, &original).unwrap();
        // Revert may stop after any restored target, before ownership cleanup.
        let results = f.op.revert();
        assert!(results.iter().all(|r| r.success), "{results:?}");
        assert_eq!(fs::read(export).unwrap(), original);
        assert!(!f.plan.state_file.as_ref().unwrap().exists());
    }

    fn captured_snapshot_file(
        snapshot: &Path,
        file: &crate::patcher::plan::PlannedPatchFile,
    ) -> PathBuf {
        let folder = if file.scope == super::PatchScope::Root {
            "dcs-scripts"
        } else {
            "saved-games-scripts"
        };
        // Catalog folders use Windows separators even on Unix fixture hosts.
        // Snapshot layout is relative to Scripts, independent of target paths.
        let mut components = file.definition.install_folder.split(['\\', '/']);
        assert_eq!(components.next(), Some("Scripts"));
        components
            .fold(snapshot.join(folder), |path, component| {
                path.join(component)
            })
            .join(file.definition.filename)
    }

    #[test]
    fn captured_snapshot_paths_follow_catalog_on_unix_and_windows() {
        let root = TempDir::new().unwrap();
        let saved = TempDir::new().unwrap();
        let snapshot = TempDir::new().unwrap();
        let config = sample_config(root.path(), saved.path(), root.path());
        let plan = PatchPlan::from_config(&config, super::resolve_patcher_paths());
        let paths = [
            "dcs-scripts/UI/RadioCommandDialogPanel/RadioCommandDialogsPanel.lua",
            "dcs-scripts/UI/RadioCommandDialogPanel/TabSheetBar.lua",
            "dcs-scripts/Speech/speech.lua",
            "dcs-scripts/Speech/common.lua",
            "dcs-scripts/UI/gameMessages.lua",
            "saved-games-scripts/Export.lua",
            "saved-games-scripts/VAICOMPRO/VAICOMPRO.export.lua",
            "saved-games-scripts/KikiExport.lua",
        ];
        assert_eq!(plan.files.len(), paths.len());
        for (file, relative) in plan.files.iter().zip(paths) {
            let expected = snapshot.path().join(relative);
            fs::create_dir_all(expected.parent().unwrap()).unwrap();
            fs::write(&expected, file.file_id.as_bytes()).unwrap();
            let actual = captured_snapshot_file(snapshot.path(), file);
            assert_eq!(actual, expected);
            assert_eq!(fs::read(actual).unwrap(), file.file_id.as_bytes());
        }
    }

    /// Exercises the exact compatibility fingerprints without distributing DCS source.
    #[test]
    #[ignore = "requires KIKI_TEST_DCS_BASELINE pointing at a captured snapshot directory"]
    #[serial]
    fn captured_vaicom_baseline_adopts_and_reverts_exactly() {
        let snapshot =
            PathBuf::from(std::env::var("KIKI_TEST_DCS_BASELINE").expect("baseline snapshot path"));
        let data = TempDir::new().unwrap();
        let _guard = EnvGuard::set("KIKI_DATA_DIR", data.path().to_str().unwrap());
        let root = TempDir::new().unwrap();
        let saved = TempDir::new().unwrap();
        let mut config = sample_config(root.path(), saved.path(), root.path());
        config.vaicom_source = None;
        let plan = PatchPlan::from_config(&config, super::resolve_patcher_paths());
        let mut originals = Vec::new();
        for file in &plan.files {
            let bytes = fs::read(captured_snapshot_file(&snapshot, file)).unwrap();
            fs::create_dir_all(file.target_path.parent().unwrap()).unwrap();
            fs::write(&file.target_path, &bytes).unwrap();
            if [
                "RadioCommandDialogsPanel",
                "TabSheetBar",
                "speech",
                "common",
                "VAICOMPRO.export",
                "KikiExport",
            ]
            .contains(&file.file_id)
            {
                assert!(
                    crate::patcher::compatibility::recognized(file, &bytes),
                    "{}",
                    file.file_id
                );
                let mut edited = bytes.clone();
                edited.push(b' ');
                assert!(!crate::patcher::compatibility::recognized(file, &edited));
            }
            originals.push(bytes);
        }
        let op = PatchOperation::new(config);
        let results = op.apply();
        assert!(results.iter().all(|r| r.success), "{results:?}");
        assert_eq!(op.check_status(), crate::patcher::PatchStatus::Patched);
        let preview = op.preview_apply();
        assert!(
            matches!(preview, ApplyPreflight::Noop { .. }),
            "{preview:?}"
        );
        let state = load_install_state(plan.state_file.as_ref().unwrap()).unwrap();
        for entry in &state.entries {
            let index = plan
                .files
                .iter()
                .position(|f| f.file_id == entry.file_id)
                .unwrap();
            assert_eq!(
                fs::read(
                    plan.backups_dir
                        .as_ref()
                        .unwrap()
                        .join(entry.backup_rel_path.as_ref().unwrap())
                )
                .unwrap(),
                originals[index]
            );
        }
        let results = op.revert();
        assert!(results.iter().all(|r| r.success), "{results:?}");
        for (file, original) in plan.files.iter().zip(originals) {
            assert_eq!(
                fs::read(&file.target_path).unwrap(),
                original,
                "{}",
                file.file_id
            );
        }
    }

    #[test]
    #[serial]
    fn created_root_replace_can_upgrade_and_revert_without_original_backup() {
        for selection in [
            super::ScopeSelection::root_only(),
            super::ScopeSelection::all(),
        ] {
            let f = UpgradeFixture::with_missing_root_replace(true);
            let target = &f.plan.file("gameMessages").unwrap().target_path;
            let entry = f
                .state()
                .entries
                .into_iter()
                .find(|e| e.file_id == "gameMessages")
                .unwrap();
            assert!(!entry.existed_before);
            assert!(entry.backup_rel_path.is_none());
            assert!(entry.sha256_before.is_none());
            assert!(matches!(
                f.op.preview_revert_for_selection(selection, super::RevertSafety::Strict),
                RevertPreflight::Ready { .. }
            ));
            let source = f
                .sources
                .path()
                .join("VAICOM/Resources/Files/Append.Core.gameMessages.lua");
            let old = fs::read_to_string(&source).unwrap();
            fs::write(source, format!("{old}\n-- new gameMessages revision\n")).unwrap();
            let result = f.op.apply_for_selection(selection);
            assert!(result.iter().all(|r| r.success), "{result:?}");
            assert!(fs::read_to_string(target)
                .unwrap()
                .contains("-- new gameMessages revision"));
            let result =
                f.op.revert_for_selection(selection, super::RevertSafety::Strict);
            assert!(result.iter().all(|r| r.success), "{result:?}");
            assert!(!target.exists());
        }
    }

    #[test]
    #[serial]
    fn created_root_replace_rejects_inconsistent_metadata_and_forced_drift() {
        let f = UpgradeFixture::with_missing_root_replace(true);
        let original_state = f.state();
        for field in ["backup", "before"] {
            let mut state = original_state.clone();
            let entry = state
                .entries
                .iter_mut()
                .find(|e| e.file_id == "gameMessages")
                .unwrap();
            if field == "backup" {
                entry.backup_rel_path = Some(PathBuf::from("unexpected.bak"));
            } else {
                entry.sha256_before = Some("unexpected original hash".into());
            }
            write_install_state_atomic(f.plan.state_file.as_ref().unwrap(), &state).unwrap();
            let before = f.targets();
            assert!(f.op.revert().iter().any(|r| !r.success));
            assert_eq!(before, f.targets());
        }
        write_install_state_atomic(f.plan.state_file.as_ref().unwrap(), &original_state).unwrap();
        fs::write(
            &f.plan.file("gameMessages").unwrap().target_path,
            "external edits",
        )
        .unwrap();
        let before = f.targets();
        let result = f.op.revert_for_selection(
            super::ScopeSelection::root_only(),
            super::RevertSafety::ForceRootWithBackup,
        );
        assert!(result.iter().any(|r| !r.success));
        assert_eq!(before, f.targets());
    }

    fn dummy_managed_entry(file_id: &str) -> ManagedFileState {
        ManagedFileState {
            file_id: file_id.to_string(),
            target_path: PathBuf::from(format!("/tmp/dummy_{file_id}.lua")),
            operation: ManagedFileOperation::Append,
            existed_before: false,
            backup_rel_path: None,
            sha256_before: None,
            sha256_after: None,
            backup_written: false,
            patch_applied: false,
            marker_format: None,
        }
    }

    #[test]
    fn build_state_entry_index_rejects_duplicate_file_id() {
        let mut state =
            InstallState::new(PathBuf::from("/dcs"), PathBuf::from("/saved"), "openbeta");
        state.entries.push(dummy_managed_entry("Dup"));
        state.entries.push(dummy_managed_entry("Dup"));

        let err = super::build_state_entry_index(&state).unwrap_err();
        assert!(
            matches!(err, PatcherOperationError::DuplicateStateEntry { ref file_id } if file_id == "Dup"),
            "expected DuplicateStateEntry {{file_id: \"Dup\"}}, got {err:?}",
        );
    }

    #[test]
    #[serial]
    fn verify_state_matches_plan_reports_install_id_mismatch() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config, super::resolve_patcher_paths());

        // Build a state whose install_id doesn't match the plan's install_id.
        let mut state = InstallState::new(
            dcs_root.path().to_path_buf(),
            saved_games.path().to_path_buf(),
            "openbeta",
        );
        state.install_id = "mismatched-install-id".to_string();

        let err = super::verify_state_matches_plan(&state, &plan).unwrap_err();
        assert!(
            matches!(
                err,
                PatcherOperationError::StateMismatch {
                    field: StateMismatchField::InstallId,
                    ..
                }
            ),
            "expected StateMismatch(InstallId), got {err:?}",
        );
    }
}
