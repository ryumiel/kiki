//! Desired-content rendering and recoverable updates of managed installations.
use super::backup::{
    expected_patched_bytes, read_existing_backup_bytes, resolve_existing_backup_path, sha256_hex,
    write_backup_file,
};
use super::operations::{verify_state_matches_plan, ScopeSelection};
use super::plan::{PatchPlan, PatchScope, PlannedPatchFile};
use super::state::{
    write_file_atomic, write_install_state_atomic, InstallState, ManagedFileState, TransactionState,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateJournal {
    pub previous_entries: Vec<ManagedFileState>,
    pub files: Vec<UpdateFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateFile {
    pub file_id: String,
    pub snapshot: Option<PathBuf>,
    pub before_hash: Option<String>,
    pub after_hash: String,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub(crate) fn read_target(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Root bytes come from a verified rollback baseline, never an edited live file.
/// Saved Games append rendering preserves the surrounding user-owned bytes.
pub(crate) fn desired_bytes(
    plan: &PatchPlan,
    file: &PlannedPatchFile,
    entry: &ManagedFileState,
    current: Option<&[u8]>,
) -> io::Result<Vec<u8>> {
    let baseline;
    let input = if file.scope == PatchScope::Root {
        baseline = if let Some(relative) = &entry.backup_rel_path {
            let dir = plan
                .backups_dir
                .as_ref()
                .ok_or_else(|| invalid("missing backups directory"))?;
            let path = resolve_existing_backup_path(dir, relative).map_err(io::Error::other)?;
            let bytes = read_existing_backup_bytes(&path).map_err(io::Error::other)?;
            if entry.sha256_before.as_deref() != Some(sha256_hex(&bytes).as_str()) {
                return Err(invalid("original rollback backup hash mismatch"));
            }
            Some(bytes)
        } else if entry.existed_before {
            return Err(invalid("missing original rollback backup"));
        } else {
            None
        };
        baseline.as_deref()
    } else {
        current
    };
    expected_patched_bytes(file, input, plan.override_dir.as_deref()).map_err(io::Error::other)
}

fn validate_rollback(plan: &PatchPlan, entries: &[ManagedFileState]) -> io::Result<()> {
    let dir = plan
        .backups_dir
        .as_ref()
        .ok_or_else(|| invalid("missing backups directory"))?;
    for entry in entries {
        match (
            &entry.backup_rel_path,
            &entry.sha256_before,
            entry.existed_before,
        ) {
            (Some(name), Some(hash), true) => {
                let path = resolve_existing_backup_path(dir, name).map_err(io::Error::other)?;
                let bytes = read_existing_backup_bytes(&path).map_err(io::Error::other)?;
                if sha256_hex(&bytes) != *hash {
                    return Err(invalid("original backup hash mismatch"));
                }
            }
            (None, None, false) => {}
            _ => return Err(invalid("inconsistent original backup metadata")),
        }
    }
    Ok(())
}

pub(crate) fn apply(
    plan: &PatchPlan,
    state_file: &Path,
    state: InstallState,
    indices: &[usize],
) -> io::Result<()> {
    apply_with_writer(plan, state_file, state, indices, write_file_atomic)
}

pub(crate) fn apply_with_writer(
    plan: &PatchPlan,
    state_file: &Path,
    mut state: InstallState,
    indices: &[usize],
    mut write_target: impl FnMut(&Path, &[u8]) -> io::Result<()>,
) -> io::Result<()> {
    verify_state_matches_plan(&state, plan).map_err(io::Error::other)?;
    if state.pending_update.is_some() || state.transaction_state != TransactionState::Committed {
        return Err(invalid(
            "recover the interrupted transaction before upgrading",
        ));
    }
    let backups = plan
        .backups_dir
        .as_ref()
        .ok_or_else(|| invalid("missing backup directory"))?;
    let previous_entries = state.entries.clone();
    // Admit the complete new-ownership set before orphan cleanup, backup
    // capture, or journal creation can mutate rollback material.
    let mut admitted = Vec::new();
    for &index in indices {
        let file = &plan.files[index];
        let before = read_target(&file.target_path)?;
        if !state.entries.iter().any(|e| e.file_id == file.file_id) {
            super::operations::validate_new_replacement(
                file,
                before.as_deref(),
                plan.override_dir.as_deref(),
            )
            .map_err(io::Error::other)?;
        }
        admitted.push((index, before));
    }
    let mut writes = Vec::new();
    for (index, before) in admitted {
        let file = &plan.files[index];
        let entry = match state.entries.iter().position(|e| e.file_id == file.file_id) {
            Some(i) => i,
            None => {
                super::backup::remove_orphaned_backups(plan, &[index]).map_err(io::Error::other)?;
                let entry = super::backup::capture_file_backup_at_index(plan, index, file)
                    .map_err(io::Error::other)?;
                state.entries.push(entry);
                state.entries.len() - 1
            }
        };
        let after = desired_bytes(plan, file, &state.entries[entry], before.as_deref())?;
        writes.push((index, entry, before, after));
    }
    // Validate original rollback material before creating the update journal.
    // Validation includes all entries selected for this transaction only.
    let selected = writes
        .iter()
        .map(|(_, entry, _, _)| state.entries[*entry].clone())
        .collect::<Vec<_>>();
    validate_rollback(plan, &selected)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let mut journal = UpdateJournal {
        previous_entries,
        files: Vec::new(),
    };
    for (index, entry_index, before, after) in &writes {
        let snapshot = if let Some(bytes) = before {
            let name = PathBuf::from(format!("update-{stamp}-{index}.bak"));
            write_backup_file(backups, &name, &backups.join(&name), bytes)
                .map_err(io::Error::other)?;
            Some(name)
        } else {
            None
        };
        let after_hash = sha256_hex(after);
        journal.files.push(UpdateFile {
            file_id: plan.files[*index].file_id.into(),
            snapshot,
            before_hash: before.as_deref().map(sha256_hex),
            after_hash: after_hash.clone(),
        });
        state.entries[*entry_index].sha256_after = Some(after_hash);
        state.entries[*entry_index].patch_applied = true;
        if plan.files[*index].operation == super::lua_files::LuaFileType::Append {
            state.entries[*entry_index].marker_format = Some(super::markers::MarkerFormat::KikiV1);
        }
    }
    // Recheck every target before any write; snapshots cannot authorize drift.
    for (index, _, before, _) in &writes {
        if read_target(&plan.files[*index].target_path)? != *before {
            return Err(invalid("target changed while preparing update"));
        }
    }
    let archive = PathBuf::from(format!("update-{stamp}.json"));
    let archive_bytes = serde_json::to_vec_pretty(&journal)?;
    write_backup_file(backups, &archive, &backups.join(&archive), &archive_bytes)
        .map_err(io::Error::other)?;
    state.transaction_state = TransactionState::Preparing;
    state.pending_update = Some(journal);
    write_install_state_atomic(state_file, &state).map_err(io::Error::other)?;
    for (index, _, before, after) in writes {
        let target = &plan.files[index].target_path;
        if read_target(target)? != before {
            return Err(invalid("target changed during update; recovery required"));
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        write_target(target, &after)?;
        if read_target(target)?.as_deref() != Some(after.as_slice()) {
            return Err(invalid("updated target verification failed"));
        }
    }
    state.pending_update = None;
    state.transaction_state = TransactionState::Committed;
    write_install_state_atomic(state_file, &state).map_err(io::Error::other)
}

/// Validate the complete recovery before writing any target. A scope may not
/// silently recover files outside its selection.
pub(crate) fn recovery_indices(
    plan: &PatchPlan,
    state: &InstallState,
    selection: ScopeSelection,
) -> io::Result<Vec<usize>> {
    verify_state_matches_plan(state, plan).map_err(io::Error::other)?;
    let journal = state
        .pending_update
        .as_ref()
        .ok_or_else(|| invalid("no update journal"))?;
    if state.transaction_state != TransactionState::Preparing || journal.files.is_empty() {
        return Err(invalid("invalid pending update state"));
    }
    let mut previous = state.clone();
    previous.entries = journal.previous_entries.clone();
    verify_state_matches_plan(&previous, plan).map_err(io::Error::other)?;
    for entries in [&state.entries, &previous.entries] {
        let ids = entries.iter().map(|e| &e.file_id).collect::<BTreeSet<_>>();
        if ids.len() != entries.len() {
            return Err(invalid("duplicate state entries"));
        }
    }
    // Only transaction members may differ, and original rollback ownership
    // cannot change during an upgrade.
    for old in &previous.entries {
        let current = state
            .entries
            .iter()
            .find(|e| e.file_id == old.file_id)
            .ok_or_else(|| invalid("update dropped previous ownership"))?;
        let mut expected = old.clone();
        if journal.files.iter().any(|f| f.file_id == old.file_id) {
            expected.sha256_after = current.sha256_after.clone();
            expected.patch_applied = current.patch_applied;
            expected.marker_format = current.marker_format;
        }
        if &expected != current {
            return Err(invalid("update changed original ownership metadata"));
        }
    }
    for entry in &state.entries {
        if !previous.entries.iter().any(|e| e.file_id == entry.file_id)
            && !journal.files.iter().any(|f| f.file_id == entry.file_id)
        {
            return Err(invalid("new ownership is absent from update journal"));
        }
    }
    let backups = plan
        .backups_dir
        .as_ref()
        .ok_or_else(|| invalid("missing backup directory"))?;
    let mut seen = BTreeSet::new();
    let mut indices = Vec::new();
    for update in &journal.files {
        let index = plan
            .files
            .iter()
            .position(|p| p.file_id == update.file_id)
            .ok_or_else(|| invalid("unknown journal file"))?;
        let file = &plan.files[index];
        if !seen.insert(&update.file_id) || !selection.includes(file.scope) {
            return Err(invalid(
                "recovery requires all interrupted update scopes without duplicate entries",
            ));
        }
        let entry = state
            .entries
            .iter()
            .find(|e| e.file_id == update.file_id)
            .ok_or_else(|| invalid("missing updated entry"))?;
        if entry.sha256_after.as_deref() != Some(update.after_hash.as_str()) {
            return Err(invalid("journal desired hash disagrees with state"));
        }
        validate_rollback(plan, std::slice::from_ref(entry))?;
        match (&update.snapshot, &update.before_hash) {
            (Some(name), Some(hash)) => {
                let path = resolve_existing_backup_path(backups, name).map_err(io::Error::other)?;
                let bytes = read_existing_backup_bytes(&path).map_err(io::Error::other)?;
                if sha256_hex(&bytes) != *hash {
                    return Err(invalid("update snapshot hash mismatch"));
                }
            }
            (None, None) => {}
            _ => return Err(invalid("invalid update snapshot metadata")),
        }
        let current = read_target(&file.target_path)?.as_deref().map(sha256_hex);
        if current != update.before_hash && current.as_deref() != Some(update.after_hash.as_str()) {
            return Err(invalid(
                "live target differs from both pre-update and desired content",
            ));
        }
        indices.push(index);
    }
    Ok(indices)
}

pub(crate) fn recover(
    plan: &PatchPlan,
    state_file: &Path,
    mut state: InstallState,
    selection: ScopeSelection,
) -> io::Result<()> {
    let indices = recovery_indices(plan, &state, selection)?;
    let journal = state
        .pending_update
        .as_ref()
        .ok_or_else(|| invalid("no update journal"))?;
    let backups = plan
        .backups_dir
        .as_ref()
        .ok_or_else(|| invalid("missing backup directory"))?;
    for (index, update) in indices.iter().zip(&journal.files) {
        let target = &plan.files[*index].target_path;
        let current = read_target(target)?.as_deref().map(sha256_hex);
        if current != update.before_hash && current.as_deref() != Some(update.after_hash.as_str()) {
            return Err(invalid("target changed during recovery"));
        }
        if let Some(name) = &update.snapshot {
            let path = resolve_existing_backup_path(backups, name).map_err(io::Error::other)?;
            let bytes = read_existing_backup_bytes(&path).map_err(io::Error::other)?;
            if update.before_hash.as_deref() != Some(sha256_hex(&bytes).as_str()) {
                return Err(invalid("snapshot changed during recovery"));
            }
            write_file_atomic(target, &bytes)?;
        } else if target.exists() {
            fs::remove_file(target)?;
        }
    }
    state.entries = journal.previous_entries.clone();
    state.pending_update = None;
    state.transaction_state = TransactionState::Committed;
    write_install_state_atomic(state_file, &state).map_err(io::Error::other)
}
