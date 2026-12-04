use super::backup::{read_signature_bytes, sha256_hex};
use super::config::PatcherConfig;
use super::lua_files::{render_file_replace_content, LuaFileType};
use super::markers::{classify_append_content, AppendBlockStatus};
use super::plan::{resolve_patcher_paths, PatchPlan, PatchScope, PlannedPatchFile};
use super::state::{load_install_state, InstallState, ManagedFileState, TransactionState};
use std::fs;
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchStatus {
    Vanilla,
    Patched,
    UpdateAvailable,
    Drifted,
    Partial,
    UnmanagedPatched,
    Preparing,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchFileState {
    Vanilla,
    Patched,
    UpdateAvailable,
    Drifted,
    Missing,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchFileDiagnostic {
    pub file_id: String,
    pub scope: PatchScope,
    pub is_internal: bool,
    pub target_path: std::path::PathBuf,
    pub state: PatchFileState,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchScopeReport {
    pub scope: PatchScope,
    pub status: PatchStatus,
    pub detail: String,
    pub files: Vec<PatchFileDiagnostic>,
    pub requires_elevation: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchStatusReport {
    pub status: PatchStatus,
    pub transaction_state: Option<TransactionState>,
    pub root_scope: PatchScopeReport,
    pub saved_games_scope: PatchScopeReport,
    pub files: Vec<PatchFileDiagnostic>,
}

pub fn build_status_report(config: &PatcherConfig) -> PatchStatusReport {
    let plan = PatchPlan::from_config(config, resolve_patcher_paths());
    build_status_report_from_plan(plan)
}

pub(crate) fn build_status_report_from_plan(plan: PatchPlan) -> PatchStatusReport {
    build_report(plan, true)
}

/// Rollback checks installed integrity without requiring the desired bundle.
pub(crate) fn build_revert_report_from_plan(plan: PatchPlan) -> PatchStatusReport {
    build_report(plan, false)
}

fn build_report(plan: PatchPlan, compare_desired: bool) -> PatchStatusReport {
    let (install_state, state_load_error) = load_optional_install_state(&plan);
    let override_dir = plan.override_dir.as_deref();
    let mut files: Vec<PatchFileDiagnostic> = match install_state.as_ref() {
        Some(state) => plan
            .files
            .iter()
            .map(|planned| {
                let mut result = inspect_managed_file(&plan, planned, state, override_dir);
                if (compare_desired || planned.scope != PatchScope::Root)
                    && result.state == PatchFileState::Patched
                {
                    if let Some(entry) = state.entries.iter().find(|e| e.file_id == planned.file_id)
                    {
                        let current = super::upgrade::read_target(&planned.target_path);
                        match current.and_then(|bytes| {
                            super::upgrade::desired_bytes(&plan, planned, entry, bytes.as_deref())
                                .map(|desired| (bytes, desired))
                        }) {
                            Ok((Some(bytes), desired)) if bytes != desired => {
                                result.state = PatchFileState::UpdateAvailable;
                                result.detail =
                                    "installed content is intact; a bundled update is available"
                                        .into();
                            }
                            Err(error) => {
                                result.state = PatchFileState::Error;
                                result.detail = error.to_string();
                            }
                            _ => {}
                        }
                    }
                }
                result
            })
            .collect(),
        None => plan
            .files
            .iter()
            .map(|planned| inspect_file(planned, override_dir))
            .collect(),
    };
    if let Some(error) = &plan.state_path_error {
        files.push(PatchFileDiagnostic {
            file_id: "_install_state".to_string(),
            scope: PatchScope::Root,
            is_internal: true,
            target_path: std::path::PathBuf::from("<app-data>"),
            state: PatchFileState::Error,
            detail: format!("failed to resolve patcher app-data paths: {error}"),
        });
    }
    if let Some(error) = state_load_error {
        files.push(PatchFileDiagnostic {
            file_id: "_install_state".to_string(),
            scope: PatchScope::Root,
            is_internal: true,
            target_path: plan
                .state_file
                .clone()
                .unwrap_or_else(|| std::path::PathBuf::from("<state-file>")),
            state: PatchFileState::Error,
            detail: format!("failed to load patcher install state: {error}"),
        });
    }
    let transaction_state = install_state.as_ref().map(|state| state.transaction_state);
    let root_scope = build_scope_report(&plan, &files, PatchScope::Root, transaction_state);
    let saved_games_scope =
        build_scope_report(&plan, &files, PatchScope::SavedGames, transaction_state);
    let status = summarize_install_status(
        root_scope.status,
        saved_games_scope.status,
        transaction_state,
    );
    PatchStatusReport {
        status,
        transaction_state,
        root_scope,
        saved_games_scope,
        files,
    }
}

fn load_optional_install_state(plan: &PatchPlan) -> (Option<InstallState>, Option<String>) {
    let state_file = match plan.state_file.as_ref() {
        Some(path) => path,
        None => return (None, None),
    };
    if !state_file.exists() {
        return (None, None);
    }
    match load_install_state(state_file) {
        Ok(state) => (Some(state), None),
        Err(error) => (None, Some(error.to_string())),
    }
}

fn inspect_file(
    planned: &PlannedPatchFile,
    override_dir: Option<&std::path::Path>,
) -> PatchFileDiagnostic {
    if !planned.target_path.exists() {
        return PatchFileDiagnostic {
            file_id: planned.file_id.to_string(),
            scope: planned.scope,
            is_internal: false,
            target_path: planned.target_path.clone(),
            state: PatchFileState::Missing,
            detail: "target file does not exist".to_string(),
        };
    }

    let target_bytes = match fs::read(&planned.target_path) {
        Ok(content) => content,
        Err(error) => {
            return PatchFileDiagnostic {
                file_id: planned.file_id.to_string(),
                scope: planned.scope,
                is_internal: false,
                target_path: planned.target_path.clone(),
                state: PatchFileState::Error,
                detail: format!("failed to read target: {error}"),
            };
        }
    };
    if super::compatibility::recognized(planned, &target_bytes) {
        return diagnostic(
            planned,
            PatchFileState::UpdateAvailable,
            "recognized external VAICOM baseline; apply will back up and adopt it",
        );
    }
    let target_content = String::from_utf8_lossy(&target_bytes);

    let signature_content = match read_signature_bytes(planned, override_dir) {
        Ok(content) => String::from_utf8(content).ok(),
        Err(error) => {
            return PatchFileDiagnostic {
                file_id: planned.file_id.to_string(),
                scope: planned.scope,
                is_internal: false,
                target_path: planned.target_path.clone(),
                state: PatchFileState::Error,
                detail: format!("failed to render managed signature content: {error}"),
            };
        }
    };

    let append_signature = signature_content.as_deref().unwrap_or("").trim();
    if append_signature.is_empty() && planned.operation == LuaFileType::Append {
        return PatchFileDiagnostic {
            file_id: planned.file_id.to_string(),
            scope: planned.scope,
            is_internal: false,
            target_path: planned.target_path.clone(),
            state: PatchFileState::Error,
            detail: "managed append signature content was empty".to_string(),
        };
    }

    let has_append_signature =
        !append_signature.is_empty() && target_content.contains(append_signature);
    let expected_patched = expected_patched_content(planned, override_dir, &target_bytes);

    match planned.operation {
        LuaFileType::Append => inspect_unmanaged_append_file(
            planned,
            &target_bytes,
            expected_patched.is_some(),
            override_dir,
        ),
        LuaFileType::Replace => inspect_unmanaged_replace_file(
            planned,
            &target_content,
            expected_patched,
            has_append_signature,
        ),
    }
}

fn inspect_unmanaged_append_file(
    planned: &PlannedPatchFile,
    target_bytes: &[u8],
    has_expected_output: bool,
    override_dir: Option<&std::path::Path>,
) -> PatchFileDiagnostic {
    match classify_append_content(planned, target_bytes, override_dir) {
        Ok(AppendBlockStatus::MarkerDetected {
            blocks,
            all_valid,
            has_duplicates,
            missing_ids,
            ..
        }) => {
            if has_duplicates {
                return diagnostic(
                    planned,
                    PatchFileState::Drifted,
                    "marker-wrapped block appears more than once and cannot be managed safely",
                );
            }
            if !all_valid {
                let message = if blocks.is_empty() {
                    "malformed marker content: BEGIN without matching END marker"
                } else {
                    "marker-wrapped block has invalid hash (content may have been modified)"
                };
                return diagnostic(planned, PatchFileState::Drifted, message);
            }
            if missing_ids.is_empty() {
                return diagnostic(
                    planned,
                    PatchFileState::Patched,
                    "marker-verified: all managed append blocks present",
                );
            }
            diagnostic(
                planned,
                PatchFileState::Drifted,
                "target contains only a subset of the managed append block set",
            )
        }
        Ok(AppendBlockStatus::LegacyDetected {
            present_once,
            has_duplicates,
            has_any,
            has_partial,
        }) => {
            if has_duplicates {
                return diagnostic(
                    planned,
                    PatchFileState::Drifted,
                    "target contains duplicate managed append blocks",
                );
            }
            if present_once {
                return diagnostic(
                    planned,
                    PatchFileState::Patched,
                    if has_expected_output {
                        "target contains the full managed append block set; unmanaged append-mode status uses block-based classification"
                    } else {
                        "target contains the full managed append block set"
                    },
                );
            }
            if has_any {
                return diagnostic(
                    planned,
                    PatchFileState::Drifted,
                    "target contains only a subset of the managed append block set",
                );
            }
            if has_partial {
                return diagnostic(
                    planned,
                    PatchFileState::Drifted,
                    "target contains a partial or malformed managed append block",
                );
            }
            diagnostic(
                planned,
                PatchFileState::Vanilla,
                "target does not contain the expected append signature",
            )
        }
        Ok(AppendBlockStatus::Absent) => diagnostic(
            planned,
            PatchFileState::Vanilla,
            "target does not contain the expected append signature",
        ),
        Err(error) => diagnostic(
            planned,
            PatchFileState::Error,
            &format!("failed to inspect managed append blocks: {error}"),
        ),
    }
}

fn inspect_unmanaged_replace_file(
    planned: &PlannedPatchFile,
    target_content: &str,
    expected_patched: Option<String>,
    has_append_signature: bool,
) -> PatchFileDiagnostic {
    match expected_patched {
        Some(expected) if target_content == expected => diagnostic(
            planned,
            PatchFileState::Patched,
            "target matches expected replace output",
        ),
        Some(_) if has_append_signature => diagnostic(
            planned,
            PatchFileState::Drifted,
            "target contains patch signature but differs from expected replace output",
        ),
        Some(_) => diagnostic(
            planned,
            PatchFileState::Vanilla,
            "target does not match expected replace output",
        ),
        None if has_append_signature => diagnostic(
            planned,
            PatchFileState::Drifted,
            "could not build expected replace output from patch sources",
        ),
        None => diagnostic(
            planned,
            PatchFileState::Error,
            "could not build expected replace output from patch sources",
        ),
    }
}

fn inspect_managed_file(
    plan: &PatchPlan,
    planned: &PlannedPatchFile,
    state: &InstallState,
    override_dir: Option<&std::path::Path>,
) -> PatchFileDiagnostic {
    let entry = match state
        .entries
        .iter()
        .find(|entry| entry.file_id == planned.file_id)
    {
        Some(entry) => entry,
        None => return inspect_file(planned, override_dir),
    };

    if planned.scope == PatchScope::SavedGames {
        return inspect_managed_saved_games_file(planned, entry, override_dir);
    }

    inspect_managed_root_file(plan, planned, state, entry)
}

fn inspect_managed_root_file(
    plan: &PatchPlan,
    planned: &PlannedPatchFile,
    state: &InstallState,
    entry: &ManagedFileState,
) -> PatchFileDiagnostic {
    let current_bytes = match read_managed_target_bytes(planned) {
        Ok(bytes) => bytes,
        Err(error) => {
            return diagnostic(
                planned,
                PatchFileState::Error,
                &format!("failed to read managed target file: {error}"),
            );
        }
    };
    let current_hash = current_bytes.as_deref().map(sha256_hex);
    let before_hash = entry.sha256_before.clone();
    let after_hash = entry.sha256_after.clone();

    if matches!((&current_hash, &after_hash), (Some(current_hash), Some(after_hash)) if current_hash == after_hash)
    {
        return PatchFileDiagnostic {
            file_id: planned.file_id.to_string(),
            scope: planned.scope,
            is_internal: false,
            target_path: planned.target_path.clone(),
            state: PatchFileState::Patched,
            detail: "target matches recorded patched hash".to_string(),
        };
    }

    if entry.existed_before && before_hash.is_none() {
        return diagnostic(
            planned,
            PatchFileState::Error,
            "managed root file had no recorded pre-patch hash",
        );
    }

    let looks_original = if entry.existed_before {
        matches!((&current_hash, &before_hash), (Some(current_hash), Some(before_hash)) if current_hash == before_hash)
    } else {
        current_bytes.is_none()
    };

    if looks_original {
        return PatchFileDiagnostic {
            file_id: planned.file_id.to_string(),
            scope: planned.scope,
            is_internal: false,
            target_path: planned.target_path.clone(),
            state: if entry.existed_before {
                PatchFileState::Vanilla
            } else {
                PatchFileState::Missing
            },
            detail: "target matches recorded pre-patch state".to_string(),
        };
    }

    if state.transaction_state == TransactionState::Preparing && current_bytes.is_none() {
        return PatchFileDiagnostic {
            file_id: planned.file_id.to_string(),
            scope: planned.scope,
            is_internal: false,
            target_path: planned.target_path.clone(),
            state: PatchFileState::Missing,
            detail: "target is absent while transaction is still preparing".to_string(),
        };
    }

    PatchFileDiagnostic {
        file_id: planned.file_id.to_string(),
        scope: planned.scope,
        is_internal: false,
        target_path: planned.target_path.clone(),
        state: PatchFileState::Drifted,
        detail: managed_drift_detail(plan, planned, entry),
    }
}

fn inspect_managed_saved_games_file(
    planned: &PlannedPatchFile,
    entry: &ManagedFileState,
    override_dir: Option<&std::path::Path>,
) -> PatchFileDiagnostic {
    let current_bytes = match read_managed_target_bytes(planned) {
        Ok(bytes) => bytes,
        Err(error) => {
            return diagnostic(
                planned,
                PatchFileState::Error,
                &format!("failed to read managed target file: {error}"),
            );
        }
    };

    match planned.operation {
        LuaFileType::Append => {
            inspect_managed_saved_games_append_file(planned, current_bytes, override_dir)
        }
        LuaFileType::Replace => {
            inspect_managed_saved_games_replace_file(planned, entry, current_bytes, override_dir)
        }
    }
}

fn inspect_managed_saved_games_append_file(
    planned: &PlannedPatchFile,
    current_bytes: Option<Vec<u8>>,
    override_dir: Option<&std::path::Path>,
) -> PatchFileDiagnostic {
    let Some(bytes) = current_bytes.as_deref() else {
        return diagnostic(
            planned,
            PatchFileState::Missing,
            "managed Saved Games append block is absent",
        );
    };

    match classify_append_content(planned, bytes, override_dir) {
        Ok(AppendBlockStatus::MarkerDetected {
            blocks,
            all_valid,
            has_duplicates,
            missing_ids,
            present_ids,
            ..
        }) => {
            if has_duplicates {
                return diagnostic(
                    planned,
                    PatchFileState::Drifted,
                    "marker-wrapped block appears more than once and cannot be managed safely",
                );
            }
            if !all_valid {
                let message = if blocks.is_empty() {
                    "malformed marker content: BEGIN without matching END marker"
                } else {
                    "marker-wrapped block has invalid hash (content may have been modified)"
                };
                return diagnostic(planned, PatchFileState::Drifted, message);
            }
            if missing_ids.is_empty() {
                return diagnostic(
                    planned,
                    PatchFileState::Patched,
                    "marker-verified: Saved Games append block set is present",
                );
            }
            if !present_ids.is_empty() {
                return diagnostic(
                    planned,
                    PatchFileState::Vanilla,
                    "one or more managed Saved Games append blocks are missing and can be repaired",
                );
            }
            diagnostic(
                planned,
                PatchFileState::Vanilla,
                "managed Saved Games append block is absent",
            )
        }
        Ok(AppendBlockStatus::LegacyDetected {
            present_once,
            has_duplicates,
            has_any,
            has_partial,
        }) => {
            if has_duplicates {
                return diagnostic(
                    planned,
                    PatchFileState::Drifted,
                    "Saved Games append block appears more than once and cannot be managed safely",
                );
            }
            if present_once {
                return diagnostic(
                    planned,
                    PatchFileState::Patched,
                    "Saved Games append block set is present",
                );
            }
            if has_any {
                return diagnostic(
                    planned,
                    PatchFileState::Vanilla,
                    "one or more managed Saved Games append blocks are missing and can be repaired",
                );
            }
            if has_partial {
                return diagnostic(
                    planned,
                    PatchFileState::Drifted,
                    "Saved Games append block is partially present or malformed; one or more marker lines were found without the full managed block",
                );
            }
            diagnostic(
                planned,
                PatchFileState::Vanilla,
                "managed Saved Games append block is absent",
            )
        }
        Ok(AppendBlockStatus::Absent) => diagnostic(
            planned,
            PatchFileState::Vanilla,
            "managed Saved Games append block is absent",
        ),
        Err(error) => diagnostic(
            planned,
            PatchFileState::Error,
            &format!("failed to inspect Saved Games append block: {error}"),
        ),
    }
}

fn inspect_managed_saved_games_replace_file(
    planned: &PlannedPatchFile,
    entry: &ManagedFileState,
    current_bytes: Option<Vec<u8>>,
    _override_dir: Option<&std::path::Path>,
) -> PatchFileDiagnostic {
    let Some(bytes) = current_bytes.as_deref() else {
        return diagnostic(
            planned,
            PatchFileState::Missing,
            "managed Saved Games replace file is absent",
        );
    };

    let current_hash = sha256_hex(bytes);
    match entry.sha256_after.as_deref() {
        Some(after_hash) if current_hash == after_hash => diagnostic(
            planned,
            PatchFileState::Patched,
            "Saved Games managed file matches expected content",
        ),
        Some(_)
            if entry.existed_before
                && entry.sha256_before.as_deref() == Some(current_hash.as_str()) =>
        {
            diagnostic(
                planned,
                PatchFileState::Vanilla,
                "Saved Games managed file matches its original rollback baseline",
            )
        }
        Some(_) => diagnostic(
            planned,
            PatchFileState::Drifted,
            "Saved Games managed file exists but differs from expected content",
        ),
        None => diagnostic(
            planned,
            PatchFileState::Error,
            "managed Saved Games replace file had no recorded expected content",
        ),
    }
}

fn diagnostic(
    planned: &PlannedPatchFile,
    state: PatchFileState,
    detail: &str,
) -> PatchFileDiagnostic {
    PatchFileDiagnostic {
        file_id: planned.file_id.to_string(),
        scope: planned.scope,
        is_internal: false,
        target_path: planned.target_path.clone(),
        state,
        detail: detail.to_string(),
    }
}

fn read_managed_target_bytes(planned: &PlannedPatchFile) -> io::Result<Option<Vec<u8>>> {
    match fs::read(&planned.target_path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn expected_patched_content(
    planned: &PlannedPatchFile,
    override_dir: Option<&std::path::Path>,
    target_bytes: &[u8],
) -> Option<String> {
    String::from_utf8(
        render_file_replace_content(planned.definition, override_dir, Some(target_bytes)).ok()?,
    )
    .ok()
}

fn managed_drift_detail(
    plan: &PatchPlan,
    planned: &PlannedPatchFile,
    entry: &ManagedFileState,
) -> String {
    let _ = plan;
    match planned.operation {
        LuaFileType::Append => {
            if entry.existed_before {
                "target does not match recorded before/after hashes for append-mode file"
                    .to_string()
            } else {
                "created append-mode target does not match recorded patched hash".to_string()
            }
        }
        LuaFileType::Replace => {
            "target does not match recorded before/after hashes for replace-mode file".to_string()
        }
    }
}

fn build_scope_report(
    plan: &PatchPlan,
    files: &[PatchFileDiagnostic],
    scope: PatchScope,
    transaction_state: Option<TransactionState>,
) -> PatchScopeReport {
    let scope_files = files
        .iter()
        .filter(|file| file.scope == scope || file.is_internal)
        .filter(|file| !file.is_internal || scope == PatchScope::Root)
        .cloned()
        .collect::<Vec<_>>();
    let user_scope_files = scope_files
        .iter()
        .filter(|file| !file.is_internal)
        .cloned()
        .collect::<Vec<_>>();
    let status = summarize_scope_status(&scope_files, transaction_state);

    PatchScopeReport {
        scope,
        status,
        detail: summarize_scope_detail(status, &user_scope_files),
        requires_elevation: plan
            .files
            .iter()
            .filter(|file| file.scope == scope)
            .any(|file| file.writes_protected_path),
        files: if scope == PatchScope::Root {
            scope_files
        } else {
            scope_files
                .into_iter()
                .filter(|file| !file.is_internal)
                .collect()
        },
    }
}

fn summarize_scope_detail(status: PatchStatus, files: &[PatchFileDiagnostic]) -> String {
    if files.is_empty() {
        return String::new();
    }

    match status {
        PatchStatus::Partial => summarize_scope_presence_detail(files),
        PatchStatus::Drifted => summarize_scope_problem_detail(files),
        PatchStatus::Unknown | PatchStatus::Preparing => summarize_scope_problem_detail(files),
        _ => String::new(),
    }
}

fn summarize_scope_presence_detail(files: &[PatchFileDiagnostic]) -> String {
    let present = collect_file_ids(files, |file| file.state == PatchFileState::Patched);
    let absent = collect_file_ids(files, |file| {
        matches!(
            file.state,
            PatchFileState::Vanilla | PatchFileState::Missing
        )
    });
    let drifted = collect_file_ids(files, |file| file.state == PatchFileState::Drifted);
    let errors = collect_file_ids(files, |file| file.state == PatchFileState::Error);

    let mut parts = Vec::new();
    push_scope_detail_part(&mut parts, "present", &present);
    push_scope_detail_part(&mut parts, "absent", &absent);
    push_scope_detail_part(&mut parts, "drifted", &drifted);
    push_scope_detail_part(&mut parts, "error", &errors);
    parts.join("; ")
}

fn summarize_scope_problem_detail(files: &[PatchFileDiagnostic]) -> String {
    let drifted = collect_file_ids(files, |file| file.state == PatchFileState::Drifted);
    let errors = collect_file_ids(files, |file| file.state == PatchFileState::Error);
    let patched = collect_file_ids(files, |file| file.state == PatchFileState::Patched);
    let absent = collect_file_ids(files, |file| {
        matches!(
            file.state,
            PatchFileState::Vanilla | PatchFileState::Missing
        )
    });

    let mut parts = Vec::new();
    push_scope_detail_part(&mut parts, "drifted", &drifted);
    push_scope_detail_part(&mut parts, "error", &errors);
    push_scope_detail_part(&mut parts, "present", &patched);
    push_scope_detail_part(&mut parts, "absent", &absent);
    parts.join("; ")
}

fn collect_file_ids(
    files: &[PatchFileDiagnostic],
    predicate: impl Fn(&PatchFileDiagnostic) -> bool,
) -> Vec<String> {
    files
        .iter()
        .filter(|file| predicate(file))
        .map(|file| file.file_id.clone())
        .collect()
}

fn push_scope_detail_part(parts: &mut Vec<String>, label: &str, files: &[String]) {
    if files.is_empty() {
        return;
    }

    parts.push(format!("{}: {}", label, files.join(", ")));
}

fn summarize_scope_status(
    files: &[PatchFileDiagnostic],
    transaction_state: Option<TransactionState>,
) -> PatchStatus {
    if files.iter().any(|file| file.state == PatchFileState::Error) {
        return PatchStatus::Unknown;
    }

    if transaction_state == Some(TransactionState::Preparing) {
        return PatchStatus::Preparing;
    }

    let patched_count = files
        .iter()
        .filter(|file| file.state == PatchFileState::Patched)
        .count();
    let drifted_count = files
        .iter()
        .filter(|file| file.state == PatchFileState::Drifted)
        .count();
    let vanilla_like_count = files
        .iter()
        .filter(|file| {
            matches!(
                file.state,
                PatchFileState::Vanilla | PatchFileState::Missing
            )
        })
        .count();

    if transaction_state != Some(TransactionState::Preparing)
        && drifted_count == 0
        && files
            .iter()
            .any(|f| f.state == PatchFileState::UpdateAvailable)
    {
        return PatchStatus::UpdateAvailable;
    }
    match transaction_state {
        Some(TransactionState::Committed) => {
            if patched_count == files.len() {
                PatchStatus::Patched
            } else if vanilla_like_count == files.len() {
                PatchStatus::Vanilla
            } else if drifted_count > 0 {
                PatchStatus::Drifted
            } else {
                PatchStatus::Partial
            }
        }
        None => {
            if patched_count == 0 && drifted_count == 0 {
                PatchStatus::Vanilla
            } else if vanilla_like_count == 0 && drifted_count == 0 {
                PatchStatus::UnmanagedPatched
            } else {
                PatchStatus::Partial
            }
        }
        Some(TransactionState::Preparing) => PatchStatus::Preparing,
    }
}

fn summarize_install_status(
    root_status: PatchStatus,
    saved_games_status: PatchStatus,
    transaction_state: Option<TransactionState>,
) -> PatchStatus {
    if transaction_state == Some(TransactionState::Preparing) {
        return PatchStatus::Preparing;
    }

    if matches!(root_status, PatchStatus::Unknown)
        || matches!(saved_games_status, PatchStatus::Unknown)
    {
        return PatchStatus::Unknown;
    }

    if matches!(root_status, PatchStatus::Drifted)
        || matches!(saved_games_status, PatchStatus::Drifted)
    {
        return PatchStatus::Drifted;
    }

    if root_status == PatchStatus::UpdateAvailable
        || saved_games_status == PatchStatus::UpdateAvailable
    {
        return PatchStatus::UpdateAvailable;
    }
    if root_status == PatchStatus::Patched && saved_games_status == PatchStatus::Patched {
        return PatchStatus::Patched;
    }

    if transaction_state == Some(TransactionState::Committed) {
        if root_status == PatchStatus::Vanilla && saved_games_status == PatchStatus::Vanilla {
            return PatchStatus::Vanilla;
        }
        return PatchStatus::Partial;
    }

    if root_status == PatchStatus::Vanilla && saved_games_status == PatchStatus::Vanilla {
        return PatchStatus::Vanilla;
    }

    if root_status == PatchStatus::UnmanagedPatched
        && saved_games_status == PatchStatus::UnmanagedPatched
    {
        return PatchStatus::UnmanagedPatched;
    }

    PatchStatus::Partial
}

#[cfg(test)]
mod tests {
    use super::{build_status_report, build_status_report_from_plan, PatchFileState, PatchStatus};
    use crate::patcher::{
        write_install_state_atomic, DcsInstallation, DcsVersion, InstallState, PatchPlan,
        PatcherConfig,
    };
    use serial_test::serial;
    use std::env;
    use std::fs;
    use std::path::{Path, PathBuf};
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
                None,
            )
            .unwrap(),
        )
        .unwrap()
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
    fn status_is_vanilla_without_state_or_signatures() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        for file in crate::patcher::CORE_LUA_FILES {
            write_target(
                &file.target_path(&config.dcs.root, &config.dcs.saved_games),
                "vanilla",
            );
        }

        let report = build_status_report(&config);
        assert_eq!(report.status, PatchStatus::Vanilla);
    }

    #[test]
    #[serial]
    fn status_is_unmanaged_patched_when_files_are_patched_without_state() {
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

        let report = build_status_report(&config);
        assert_eq!(report.status, PatchStatus::UnmanagedPatched);
        assert!(report
            .files
            .iter()
            .all(|file| file.state == PatchFileState::Patched));
    }

    #[test]
    #[serial]
    fn status_reports_scope_split_for_unmanaged_partial_install() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        for file in crate::patcher::CORE_LUA_FILES {
            let target = file.target_path(&config.dcs.root, &config.dcs.saved_games);
            if file.is_root {
                write_target(&target, "vanilla");
            } else {
                write_target(&target, &render_patched_text(file, &config));
            }
        }

        let report = build_status_report(&config);
        assert_eq!(report.status, PatchStatus::Partial);
        assert_eq!(report.root_scope.status, PatchStatus::Vanilla);
        assert_eq!(
            report.saved_games_scope.status,
            PatchStatus::UnmanagedPatched
        );
    }

    #[test]
    #[serial]
    fn status_reports_scope_split_for_managed_root_only_repair() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        write_live_install_from_orig(&config);
        let op = crate::patcher::PatchOperation::new(config.clone());
        assert!(op.apply().iter().all(|result| result.success));

        for file in crate::patcher::CORE_LUA_FILES
            .iter()
            .filter(|file| file.is_root)
        {
            let target = file.target_path(&config.dcs.root, &config.dcs.saved_games);
            let orig = render_base_text(file, &config);
            write_target(&target, &orig);
        }

        let report = build_status_report(&config);
        assert_eq!(report.status, PatchStatus::Partial);
        assert_eq!(report.root_scope.status, PatchStatus::Vanilla);
        assert!(report.root_scope.detail.is_empty());
        assert_eq!(report.saved_games_scope.status, PatchStatus::Patched);
        assert!(report.saved_games_scope.detail.is_empty());
        assert_eq!(
            report.transaction_state,
            Some(crate::patcher::TransactionState::Committed)
        );
    }

    #[test]
    #[serial]
    fn status_reports_saved_games_partial_detail_for_vaicom_only_install() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        write_live_install_from_orig(&config);
        let op = crate::patcher::PatchOperation::new(config.clone());
        assert!(op
            .apply_for_selection(crate::patcher::ScopeSelection::saved_games_only())
            .iter()
            .all(|result| result.success));

        let plan = PatchPlan::from_config(&config, crate::patcher::plan::resolve_patcher_paths());
        let export = plan
            .files
            .iter()
            .find(|file| file.file_id == "Export")
            .unwrap();
        let vaicom_only_export = ["orig-export", "-- patch export"].join("\n");
        write_target(&export.target_path, &vaicom_only_export);

        let kiki_export = plan
            .files
            .iter()
            .find(|file| file.file_id == "KikiExport")
            .unwrap();
        fs::remove_file(&kiki_export.target_path).unwrap();

        let report = build_status_report(&config);
        assert_eq!(report.root_scope.status, PatchStatus::Vanilla);
        assert_eq!(report.saved_games_scope.status, PatchStatus::Partial);
        assert_eq!(
            report.saved_games_scope.detail,
            "present: VAICOMPRO.export; absent: Export, KikiExport"
        );
    }

    #[test]
    #[serial]
    fn status_reports_scope_elevation_from_probe_results() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        let dcs_root_path = dcs_root.path().to_path_buf();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        write_live_install_from_orig(&config);

        let plan = PatchPlan::from_config_with_probe(
            &config,
            crate::patcher::plan::resolve_patcher_paths(),
            |path| !path.starts_with(&dcs_root_path),
        );
        let report = build_status_report_from_plan(plan);

        assert!(report.root_scope.requires_elevation);
        assert!(!report.saved_games_scope.requires_elevation);
    }

    #[test]
    #[serial]
    fn status_reports_error_when_managed_target_cannot_be_read() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        write_live_install_from_orig(&config);
        let op = crate::patcher::PatchOperation::new(config.clone());
        assert!(op.apply().iter().all(|result| result.success));

        let panel = crate::patcher::CORE_LUA_FILES
            .iter()
            .find(|file| file.name == "RadioCommandDialogsPanel")
            .unwrap();
        let panel_target = panel.target_path(&config.dcs.root, &config.dcs.saved_games);
        fs::remove_file(&panel_target).unwrap();
        fs::create_dir_all(&panel_target).unwrap();

        let report = build_status_report(&config);
        let panel_diag = report
            .files
            .iter()
            .find(|file| file.file_id == "RadioCommandDialogsPanel")
            .unwrap();

        assert_eq!(panel_diag.state, PatchFileState::Error);
        assert!(panel_diag
            .detail
            .contains("failed to read managed target file"));
    }

    #[test]
    #[serial]
    fn status_reports_error_when_managed_root_hash_metadata_is_missing() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        write_live_install_from_orig(&config);
        let op = crate::patcher::PatchOperation::new(config.clone());
        assert!(op.apply().iter().all(|result| result.success));

        let panel = crate::patcher::CORE_LUA_FILES
            .iter()
            .find(|file| file.name == "RadioCommandDialogsPanel")
            .unwrap();
        let panel_target = panel.target_path(&config.dcs.root, &config.dcs.saved_games);
        let panel_orig = render_base_text(panel, &config);
        write_target(&panel_target, &panel_orig);

        let plan = PatchPlan::from_config(&config, crate::patcher::plan::resolve_patcher_paths());
        let state_file = plan.state_file.as_ref().unwrap();
        let mut state = crate::patcher::load_install_state(state_file).unwrap();
        let panel_entry = state
            .entries
            .iter_mut()
            .find(|entry| entry.file_id == "RadioCommandDialogsPanel")
            .unwrap();
        panel_entry.sha256_before = None;
        crate::patcher::write_install_state_atomic(state_file, &state).unwrap();

        let report = build_status_report(&config);
        let panel_diag = report
            .files
            .iter()
            .find(|file| file.file_id == "RadioCommandDialogsPanel")
            .unwrap();

        assert_eq!(panel_diag.state, PatchFileState::Error);
        assert!(panel_diag.detail.contains("had no recorded pre-patch hash"));
    }

    #[test]
    #[serial]
    fn status_is_preparing_when_install_state_is_preparing() {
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

        let plan = crate::patcher::PatchPlan::from_config(
            &config,
            crate::patcher::plan::resolve_patcher_paths(),
        );
        let mut state = InstallState::new(
            config.dcs.root.clone(),
            config.dcs.saved_games.clone(),
            "openbeta",
        );
        state.entries = report_like_entries(&config);
        write_install_state_atomic(plan.state_file.as_ref().unwrap(), &state).unwrap();

        let report = build_status_report(&config);
        assert_eq!(report.status, PatchStatus::Preparing);
    }

    #[test]
    #[serial]
    fn status_is_drifted_when_committed_state_exists_but_files_do_not_match() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        for file in crate::patcher::CORE_LUA_FILES {
            write_target(
                &file.target_path(&config.dcs.root, &config.dcs.saved_games),
                "vanilla",
            );
        }

        let plan = crate::patcher::PatchPlan::from_config(
            &config,
            crate::patcher::plan::resolve_patcher_paths(),
        );
        let mut state = InstallState::new(
            config.dcs.root.clone(),
            config.dcs.saved_games.clone(),
            "openbeta",
        );
        state.transaction_state = crate::patcher::TransactionState::Committed;
        state.entries = report_like_entries(&config);
        write_install_state_atomic(plan.state_file.as_ref().unwrap(), &state).unwrap();

        let report = build_status_report(&config);
        assert_eq!(report.status, PatchStatus::Drifted);
    }

    #[test]
    #[serial_test::serial]
    fn status_is_signature_based_for_unmanaged_append_mode_files() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let panel = crate::patcher::CORE_LUA_FILES
            .iter()
            .find(|file| file.name == "RadioCommandDialogsPanel")
            .unwrap();
        let target = panel.target_path(&config.dcs.root, &config.dcs.saved_games);
        write_target(&target, "-- patch panel\nbase.vaicom = {}\ncustom drift");

        let report = build_status_report(&config);
        let panel_diag = report
            .files
            .iter()
            .find(|file| file.file_id == "RadioCommandDialogsPanel")
            .unwrap();
        assert_eq!(panel_diag.state, PatchFileState::Patched);
        assert!(panel_diag.detail.contains("block-based classification"));
    }

    #[test]
    #[serial_test::serial]
    fn status_is_unknown_when_app_paths_cannot_be_resolved() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        for file in crate::patcher::CORE_LUA_FILES {
            write_target(
                &file.target_path(&config.dcs.root, &config.dcs.saved_games),
                "vanilla",
            );
        }

        let mut plan = crate::patcher::PatchPlan::from_config(
            &config,
            crate::patcher::plan::resolve_patcher_paths(),
        );
        plan.state_file = None;
        plan.backups_dir = None;
        plan.state_path_error = Some("simulated app-data resolution failure".to_string());

        let report = build_status_report_from_plan(plan);
        assert_eq!(report.status, PatchStatus::Unknown);
        assert!(report.files.iter().any(|file| {
            file.file_id == "_install_state" && file.state == PatchFileState::Error
        }));
    }

    #[test]
    #[serial]
    fn status_is_unknown_when_install_state_exists_but_is_invalid() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        for file in crate::patcher::CORE_LUA_FILES {
            write_target(
                &file.target_path(&config.dcs.root, &config.dcs.saved_games),
                "vanilla",
            );
        }

        let plan = crate::patcher::PatchPlan::from_config(
            &config,
            crate::patcher::plan::resolve_patcher_paths(),
        );
        let state_file = plan.state_file.as_ref().unwrap();
        if let Some(parent) = state_file.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(state_file, "{invalid").unwrap();

        let report = build_status_report(&config);
        assert_eq!(report.status, PatchStatus::Unknown);
        assert!(report.files.iter().any(|file| {
            file.file_id == "_install_state" && file.state == PatchFileState::Error
        }));
    }

    fn report_like_entries(config: &PatcherConfig) -> Vec<crate::patcher::ManagedFileState> {
        crate::patcher::CORE_LUA_FILES
            .iter()
            .enumerate()
            .map(|(idx, file)| crate::patcher::ManagedFileState {
                file_id: file.name.to_string(),
                target_path: file.target_path(&config.dcs.root, &config.dcs.saved_games),
                operation: match file.file_type {
                    crate::patcher::LuaFileType::Append => {
                        crate::patcher::ManagedFileOperation::Append
                    }
                    crate::patcher::LuaFileType::Replace => {
                        crate::patcher::ManagedFileOperation::Replace
                    }
                },
                existed_before: true,
                backup_rel_path: Some(PathBuf::from(format!("backups/{idx}.lua"))),
                sha256_before: Some(format!("before-{idx}")),
                sha256_after: Some(format!("after-{idx}")),
                backup_written: true,
                patch_applied: true,
                marker_format: None,
            })
            .collect()
    }
}
