use super::lua_files::{
    render_append_managed_blocks, render_file_base_content, render_file_replace_content,
    render_file_signature_content, strip_utf8_bom,
};
use super::plan::{PatchPlan, PatchScope, PlannedPatchFile};
use super::state::{ManagedFileOperation, ManagedFileState};
use sha2::{Digest, Sha256};
use std::fs;
use std::fs::File;
use std::io;
use std::io::Read;
use std::io::Write;
use std::path::Component;
use std::path::{Path, PathBuf};
use thiserror::Error;

#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;

#[cfg(windows)]
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

#[derive(Debug, Error)]
pub enum BackupStoreError {
    #[error("patch plan does not have a usable backups directory: {reason}")]
    MissingBackupsDir { reason: String },
    #[error("invalid backup metadata for {path:?}: {reason}")]
    InvalidBackupMetadata { path: PathBuf, reason: String },
    #[error("invalid backup path {path:?}: {reason}")]
    InvalidBackupPath { path: PathBuf, reason: String },
    #[error("{action} at {path:?}")]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

impl BackupStoreError {
    pub(crate) fn io(action: &'static str, path: &Path, source: io::Error) -> Self {
        Self::Io {
            action,
            path: path.to_path_buf(),
            source,
        }
    }

    fn invalid_metadata(path: &Path, reason: impl Into<String>) -> Self {
        Self::InvalidBackupMetadata {
            path: path.to_path_buf(),
            reason: reason.into(),
        }
    }
}

pub fn capture_plan_backups(plan: &PatchPlan) -> Result<Vec<ManagedFileState>, BackupStoreError> {
    let backups_dir =
        plan.backups_dir
            .as_ref()
            .ok_or_else(|| BackupStoreError::MissingBackupsDir {
                reason: plan
                    .state_path_error
                    .clone()
                    .unwrap_or_else(|| "missing backup path in patch plan".to_string()),
            })?;

    ensure_plain_backup_directory(backups_dir)?;

    fs::create_dir_all(backups_dir).map_err(|source| {
        BackupStoreError::io("failed to create backups directory", backups_dir, source)
    })?;

    let mut entries = Vec::with_capacity(plan.files.len());
    for (index, file) in plan.files.iter().enumerate() {
        entries.push(capture_file_backup(backups_dir, index, file)?);
    }

    Ok(entries)
}

pub fn validate_captured_backups(
    plan: &PatchPlan,
    entries: &[ManagedFileState],
) -> Result<(), BackupStoreError> {
    let backups_dir =
        plan.backups_dir
            .as_ref()
            .ok_or_else(|| BackupStoreError::MissingBackupsDir {
                reason: plan
                    .state_path_error
                    .clone()
                    .unwrap_or_else(|| "missing backup path in patch plan".to_string()),
            })?;

    for entry in entries {
        let planned = file_from_entry(plan, entry)?;
        if entry.existed_before {
            validate_existing_entry_backup(backups_dir, planned, entry)?;
        } else {
            validate_new_entry_backup(planned, entry)?;
        }
    }

    Ok(())
}

pub fn validate_root_revert_backups(
    plan: &PatchPlan,
    entries: &[ManagedFileState],
) -> Result<(), BackupStoreError> {
    let backups_dir =
        plan.backups_dir
            .as_ref()
            .ok_or_else(|| BackupStoreError::MissingBackupsDir {
                reason: plan
                    .state_path_error
                    .clone()
                    .unwrap_or_else(|| "missing backup path in patch plan".to_string()),
            })?;

    for entry in entries {
        let planned = file_from_entry(plan, entry)?;
        if planned.scope != PatchScope::Root {
            continue;
        }
        validate_root_revert_backup(backups_dir, entry)?;
    }

    Ok(())
}

fn validate_existing_entry_backup(
    backups_dir: &Path,
    planned: &PlannedPatchFile,
    entry: &ManagedFileState,
) -> Result<(), BackupStoreError> {
    let (rel_path, expected_before_hash, expected_after_hash) = match (
        &entry.backup_rel_path,
        &entry.sha256_before,
        &entry.sha256_after,
    ) {
        (Some(rel_path), Some(expected_before_hash), Some(expected_after_hash)) => {
            (rel_path, expected_before_hash, expected_after_hash)
        }
        _ => {
            return Err(BackupStoreError::invalid_metadata(
                &entry.target_path,
                format!(
                    "entry '{}' was marked as existing before patch but backup metadata was incomplete",
                    entry.file_id
                ),
            ));
        }
    };

    let backup_path = resolve_existing_backup_path(backups_dir, rel_path)?;
    let backup_bytes = read_existing_backup_bytes(&backup_path)?;

    if sha256_hex(&backup_bytes) != *expected_before_hash {
        return Err(BackupStoreError::io(
            "captured backup hash did not match recorded sha256_before",
            &backup_path,
            io::Error::new(io::ErrorKind::InvalidData, "backup hash mismatch"),
        ));
    }

    if is_adopted_saved_games_append(planned, entry) {
        return validate_adopted_saved_games_append(planned, entry, expected_after_hash);
    }

    validate_expected_after_hash(
        planned,
        Some(&backup_bytes),
        expected_after_hash,
        &entry.target_path,
    )
}

fn validate_root_revert_backup(
    backups_dir: &Path,
    entry: &ManagedFileState,
) -> Result<(), BackupStoreError> {
    let (rel_path, expected_before_hash) = match (&entry.backup_rel_path, &entry.sha256_before) {
        (Some(rel_path), Some(expected_before_hash)) if entry.existed_before => {
            (rel_path, expected_before_hash)
        }
        _ => {
            return Err(BackupStoreError::invalid_metadata(
                &entry.target_path,
                format!(
                    "entry '{}' did not contain a restorable Root backup",
                    entry.file_id
                ),
            ));
        }
    };

    let backup_path = resolve_existing_backup_path(backups_dir, rel_path)?;
    let backup_bytes = read_existing_backup_bytes(&backup_path)?;

    if sha256_hex(&backup_bytes) == *expected_before_hash {
        return Ok(());
    }

    Err(BackupStoreError::io(
        "captured backup hash did not match recorded sha256_before",
        &backup_path,
        io::Error::new(io::ErrorKind::InvalidData, "backup hash mismatch"),
    ))
}

fn validate_new_entry_backup(
    planned: &PlannedPatchFile,
    entry: &ManagedFileState,
) -> Result<(), BackupStoreError> {
    match (&entry.backup_rel_path, &entry.sha256_before, &entry.sha256_after) {
        (None, None, Some(expected_after_hash)) => {
            validate_expected_after_hash(planned, None, expected_after_hash, &entry.target_path)
        }
        _ => Err(BackupStoreError::invalid_metadata(
            &entry.target_path,
            format!(
                "entry '{}' was marked as newly created but recorded backup metadata was inconsistent",
                entry.file_id
            ),
        )),
    }
}

fn validate_expected_after_hash(
    planned: &PlannedPatchFile,
    target_before: Option<&[u8]>,
    expected_after_hash: &str,
    target_path: &Path,
) -> Result<(), BackupStoreError> {
    let expected_after_bytes = expected_patched_bytes(planned, target_before)?;
    if sha256_hex(&expected_after_bytes) == expected_after_hash {
        return Ok(());
    }

    Err(BackupStoreError::io(
        "expected patched output hash did not match recorded sha256_after",
        target_path,
        io::Error::new(io::ErrorKind::InvalidData, "after hash mismatch"),
    ))
}

fn validate_adopted_saved_games_append(
    planned: &PlannedPatchFile,
    entry: &ManagedFileState,
    expected_after_hash: &str,
) -> Result<(), BackupStoreError> {
    let current_bytes = fs::read(&entry.target_path).map_err(|source| {
        BackupStoreError::io(
            "failed to read adopted Saved Games append target",
            &entry.target_path,
            source,
        )
    })?;
    if sha256_hex(&current_bytes) != expected_after_hash {
        return Err(BackupStoreError::io(
            "recorded Saved Games append hash did not match the current target",
            &entry.target_path,
            io::Error::new(io::ErrorKind::InvalidData, "after hash mismatch"),
        ));
    }

    if append_blocks_present_once(planned, &current_bytes)? {
        return Ok(());
    }

    Err(BackupStoreError::io(
        "adopted Saved Games append target did not contain the full managed block set exactly once",
        &entry.target_path,
        io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid managed block occurrence count",
        ),
    ))
}

fn is_adopted_saved_games_append(planned: &PlannedPatchFile, entry: &ManagedFileState) -> bool {
    planned.scope == PatchScope::SavedGames
        && planned.operation == super::lua_files::LuaFileType::Append
        && entry.patch_applied
}

fn capture_file_backup(
    backups_dir: &Path,
    index: usize,
    file: &PlannedPatchFile,
) -> Result<ManagedFileState, BackupStoreError> {
    if file.scope == super::plan::PatchScope::SavedGames {
        return capture_saved_games_file_state(backups_dir, index, file);
    }

    capture_root_file_state(backups_dir, index, file)
}

pub(crate) fn capture_file_backup_at_index(
    plan: &PatchPlan,
    index: usize,
    file: &PlannedPatchFile,
) -> Result<ManagedFileState, BackupStoreError> {
    let backups_dir = plan.backups_dir.as_ref().ok_or_else(|| {
        BackupStoreError::MissingBackupsDir {
            reason: plan
                .state_path_error
                .clone()
                .unwrap_or_else(|| "missing backup path in patch plan".to_string()),
        }
    })?;

    ensure_plain_backup_directory(backups_dir)?;
    fs::create_dir_all(backups_dir).map_err(|source| {
        BackupStoreError::io("failed to create backups directory", backups_dir, source)
    })?;
    capture_file_backup(backups_dir, index, file)
}

fn capture_root_file_state(
    backups_dir: &Path,
    index: usize,
    file: &PlannedPatchFile,
) -> Result<ManagedFileState, BackupStoreError> {
    let target_bytes = read_target_bytes_for_backup(file)?;
    let expected_after_bytes = expected_patched_bytes(file, target_bytes.as_deref())?;

    let (existed_before, backup_rel_path, sha256_before) = match target_bytes {
        Some(ref bytes) => {
            let rel_path = backup_rel_path(index, file.file_id);
            validate_backup_rel_path(&rel_path)?;
            let backup_path = backups_dir.join(&rel_path);
            write_backup_file(backups_dir, &rel_path, &backup_path, bytes)?;
            (true, Some(rel_path), Some(sha256_hex(bytes)))
        }
        None => (false, None, None),
    };

    Ok(ManagedFileState {
        file_id: file.file_id.to_string(),
        target_path: file.target_path.clone(),
        operation: managed_operation(file),
        existed_before,
        backup_rel_path,
        sha256_before,
        sha256_after: Some(sha256_hex(&expected_after_bytes)),
        backup_written: true,
        patch_applied: false,
    })
}

fn capture_saved_games_file_state(
    backups_dir: &Path,
    index: usize,
    file: &PlannedPatchFile,
) -> Result<ManagedFileState, BackupStoreError> {
    let target_bytes = read_target_bytes_for_backup(file)?;

    match file.operation {
        super::lua_files::LuaFileType::Append => {
            capture_saved_games_append_state(backups_dir, index, file, target_bytes.as_deref())
        }
        super::lua_files::LuaFileType::Replace => {
            capture_saved_games_replace_state(backups_dir, index, file, target_bytes.as_deref())
        }
    }
}

fn read_target_bytes_for_backup(
    file: &PlannedPatchFile,
) -> Result<Option<Vec<u8>>, BackupStoreError> {
    match fs::read(&file.target_path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(BackupStoreError::io(
            "failed to read target file for backup",
            &file.target_path,
            source,
        )),
    }
}

fn capture_saved_games_append_state(
    backups_dir: &Path,
    index: usize,
    file: &PlannedPatchFile,
    target_bytes: Option<&[u8]>,
) -> Result<ManagedFileState, BackupStoreError> {
    if let Some(bytes) = target_bytes {
        if has_append_duplicate_blocks(file, bytes)? {
            return Err(saved_games_append_error(
                file,
                "managed Saved Games append block appeared multiple times in the current file",
            ));
        }

        if append_blocks_present_once(file, bytes)? {
            let stripped = strip_append_signature_bytes(file, bytes)?.ok_or_else(|| {
                BackupStoreError::io(
                    "failed to derive saved-games append removal baseline",
                    &file.target_path,
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "append signature could not be removed from current file",
                    ),
                )
            })?;
            let (backup_rel_path, sha256_before) =
                write_saved_games_backup(backups_dir, index, file, &stripped)?;

            return Ok(ManagedFileState {
                file_id: file.file_id.to_string(),
                target_path: file.target_path.clone(),
                operation: managed_operation(file),
                existed_before: true,
                backup_rel_path: Some(backup_rel_path),
                sha256_before: Some(sha256_before),
                sha256_after: Some(sha256_hex(bytes)),
                backup_written: true,
                patch_applied: true,
            });
        }
    }

    let expected_after_bytes = expected_patched_bytes(file, target_bytes)?;
    let (existed_before, backup_rel_path, sha256_before) = match target_bytes {
        Some(bytes) => {
            let (backup_rel_path, sha256_before) =
                write_saved_games_backup(backups_dir, index, file, bytes)?;
            (true, Some(backup_rel_path), Some(sha256_before))
        }
        None => (false, None, None),
    };

    Ok(ManagedFileState {
        file_id: file.file_id.to_string(),
        target_path: file.target_path.clone(),
        operation: managed_operation(file),
        existed_before,
        backup_rel_path,
        sha256_before,
        sha256_after: Some(sha256_hex(&expected_after_bytes)),
        backup_written: true,
        patch_applied: false,
    })
}

fn capture_saved_games_replace_state(
    backups_dir: &Path,
    index: usize,
    file: &PlannedPatchFile,
    target_bytes: Option<&[u8]>,
) -> Result<ManagedFileState, BackupStoreError> {
    let expected_after_bytes = expected_patched_bytes(file, None)?;
    let (existed_before, backup_rel_path, sha256_before, sha256_after, patch_applied) =
        match target_bytes {
            Some(bytes) => {
                let (backup_rel_path, sha256_before) =
                    write_saved_games_backup(backups_dir, index, file, bytes)?;
                let patch_applied = bytes == expected_after_bytes.as_slice();
                let sha256_after = if patch_applied {
                    sha256_hex(bytes)
                } else {
                    sha256_hex(&expected_after_bytes)
                };
                (
                    true,
                    Some(backup_rel_path),
                    Some(sha256_before),
                    Some(sha256_after),
                    patch_applied,
                )
            }
            None => (
                false,
                None,
                None,
                Some(sha256_hex(&expected_after_bytes)),
                false,
            ),
        };

    Ok(ManagedFileState {
        file_id: file.file_id.to_string(),
        target_path: file.target_path.clone(),
        operation: managed_operation(file),
        existed_before,
        backup_rel_path,
        sha256_before,
        sha256_after,
        backup_written: true,
        patch_applied,
    })
}

fn write_saved_games_backup(
    backups_dir: &Path,
    index: usize,
    file: &PlannedPatchFile,
    bytes: &[u8],
) -> Result<(PathBuf, String), BackupStoreError> {
    let rel_path = backup_rel_path(index, file.file_id);
    validate_backup_rel_path(&rel_path)?;
    let backup_path = backups_dir.join(&rel_path);
    write_backup_file(backups_dir, &rel_path, &backup_path, bytes)?;
    Ok((rel_path, sha256_hex(bytes)))
}

pub(crate) fn expected_patched_bytes(
    file: &PlannedPatchFile,
    target_before: Option<&[u8]>,
) -> Result<Vec<u8>, BackupStoreError> {
    match file.operation {
        super::lua_files::LuaFileType::Append => {
            let mut out = match target_before {
                Some(target_before) => strip_utf8_bom(target_before).to_vec(),
                None => render_file_base_content(file.definition, &file.source_root).map_err(
                    |source| {
                        BackupStoreError::io(
                            "failed to render append-mode base content",
                            &file.target_path,
                            source,
                        )
                    },
                )?,
            };
            for block in read_append_managed_block_bytes(file)? {
                if block.is_empty() || count_bytes(&out, &block) > 0 {
                    continue;
                }
                if !out.is_empty() {
                    out.push(b'\n');
                }
                out.extend_from_slice(&block);
            }
            Ok(out)
        }
        super::lua_files::LuaFileType::Replace => render_file_replace_content(
            file.definition,
            &file.source_root,
        )
        .map_err(|source| {
            BackupStoreError::io(
                "failed to render replace-mode managed content",
                &file.target_path,
                source,
            )
        }),
    }
}

pub(crate) fn read_signature_bytes(file: &PlannedPatchFile) -> Result<Vec<u8>, BackupStoreError> {
    render_file_signature_content(file.definition, &file.source_root).map_err(|source| {
        BackupStoreError::io(
            "failed to render managed signature content",
            &file.target_path,
            source,
        )
    })
}

pub(crate) fn read_append_managed_block_bytes(
    file: &PlannedPatchFile,
) -> Result<Vec<Vec<u8>>, BackupStoreError> {
    let blocks = render_append_managed_blocks(file.definition, &file.source_root).map_err(|source| {
        BackupStoreError::io(
            "failed to render managed append blocks",
            &file.target_path,
            source,
        )
    })?;
    validate_append_block_definitions(file, &blocks)?;
    Ok(blocks)
}

pub(crate) fn append_block_occurrences(
    file: &PlannedPatchFile,
    target: &[u8],
) -> Result<Vec<usize>, BackupStoreError> {
    read_append_managed_block_bytes(file).map(|blocks| {
        blocks
            .iter()
            .map(|block| {
                if block.is_empty() {
                    0
                } else {
                    count_bytes(target, block)
                }
            })
            .collect()
    })
}

pub(crate) fn append_blocks_present_once(
    file: &PlannedPatchFile,
    target: &[u8],
) -> Result<bool, BackupStoreError> {
    let occurrences = append_block_occurrences(file, target)?;
    Ok(!occurrences.is_empty() && occurrences.iter().all(|count| *count == 1))
}

pub(crate) fn has_any_append_blocks(
    file: &PlannedPatchFile,
    target: &[u8],
) -> Result<bool, BackupStoreError> {
    Ok(append_block_occurrences(file, target)?
        .into_iter()
        .any(|count| count > 0))
}

pub(crate) fn has_append_duplicate_blocks(
    file: &PlannedPatchFile,
    target: &[u8],
) -> Result<bool, BackupStoreError> {
    Ok(append_block_occurrences(file, target)?
        .into_iter()
        .any(|count| count > 1))
}

pub(crate) fn has_append_partial_markers(
    file: &PlannedPatchFile,
    target: &[u8],
) -> Result<bool, BackupStoreError> {
    let target_text = normalize_lua_text(target);
    for block in read_append_managed_block_bytes(file)? {
        let block_text = normalize_lua_text(&block);
        if target_text.contains(&block_text) {
            continue;
        }

        for marker in append_explicit_marker_lines(&block_text) {
            if target_text.contains(&marker) {
                return Ok(true);
            }
        }

        for snippet in append_partial_edge_snippets(&block_text) {
            if target_text.contains(&snippet) {
                return Ok(true);
            }
        }
    }

    Ok(false)
}

fn normalize_lua_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n").replace('\r', "\n")
}

fn append_partial_edge_snippets(block_text: &str) -> Vec<String> {
    const EDGE_LINE_COUNT: usize = 3;

    let non_empty_lines: Vec<&str> = block_text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    if non_empty_lines.len() < EDGE_LINE_COUNT {
        return Vec::new();
    }

    vec![non_empty_lines[..EDGE_LINE_COUNT].join("\n")]
}

fn append_explicit_marker_lines(block_text: &str) -> Vec<String> {
    block_text
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.starts_with("--") && (trimmed.contains(" BEGIN ") || trimmed.contains(" END ")) {
                Some(trimmed.to_string())
            } else {
                None
            }
        })
        .collect()
}

pub(crate) fn strip_append_signature_bytes(
    file: &PlannedPatchFile,
    target: &[u8],
) -> Result<Option<Vec<u8>>, BackupStoreError> {
    if has_append_duplicate_blocks(file, target)? {
        return Err(saved_games_append_error(
            file,
            "managed Saved Games append block appeared multiple times in the current file",
        ));
    }

    let mut stripped = strip_utf8_bom(target).to_vec();
    let mut removed_any = false;
    for block in read_append_managed_block_bytes(file)? {
        if block.is_empty() {
            continue;
        }
        if let Some(next) = strip_single_block_bytes(&stripped, &block) {
            stripped = next;
            removed_any = true;
        }
    }

    if removed_any {
        while stripped.last() == Some(&b'\n') {
            stripped.pop();
        }
        return Ok(Some(stripped));
    }

    Ok(None)
}

fn strip_single_block_bytes(target: &[u8], block: &[u8]) -> Option<Vec<u8>> {
    let index = find_bytes(target, block)?;
    let mut stripped = Vec::with_capacity(target.len().saturating_sub(block.len() + 1));
    let remove_start = if index > 0 && target[index - 1] == b'\n' {
        if index > 1 && target[index - 2] == b'\r' {
            index - 2
        } else {
            index - 1
        }
    } else {
        index
    };
    stripped.extend_from_slice(&target[..remove_start]);
    stripped.extend_from_slice(&target[index + block.len()..]);
    Some(stripped)
}

fn validate_append_block_definitions(
    file: &PlannedPatchFile,
    blocks: &[Vec<u8>],
) -> Result<(), BackupStoreError> {
    for (index, block) in blocks.iter().enumerate() {
        if block.is_empty() {
            return Err(saved_games_append_error(
                file,
                "managed Saved Games append block was empty",
            ));
        }
        for other in blocks.iter().skip(index + 1) {
            if find_bytes(block, other).is_some() || find_bytes(other, block).is_some() {
                return Err(saved_games_append_error(
                    file,
                    "managed Saved Games append blocks overlap and cannot be inspected safely",
                ));
            }
        }
    }
    Ok(())
}

fn saved_games_append_error(file: &PlannedPatchFile, message: &'static str) -> BackupStoreError {
    BackupStoreError::io(
        message,
        &file.target_path,
        io::Error::new(io::ErrorKind::InvalidData, message),
    )
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn count_bytes(haystack: &[u8], needle: &[u8]) -> usize {
    if needle.is_empty() || haystack.len() < needle.len() {
        return 0;
    }

    haystack
        .windows(needle.len())
        .filter(|window| *window == needle)
        .count()
}

pub(crate) fn resolve_existing_backup_path(
    backups_dir: &Path,
    rel_path: &Path,
) -> Result<PathBuf, BackupStoreError> {
    validate_backup_rel_path(rel_path)?;

    let backup_root = fs::canonicalize(backups_dir).map_err(|source| {
        BackupStoreError::io(
            "failed to canonicalize backups directory",
            backups_dir,
            source,
        )
    })?;
    let joined = backups_dir.join(rel_path);
    ensure_no_redirect_components(backups_dir, &joined, rel_path)?;
    let canonical = fs::canonicalize(&joined).map_err(|source| {
        BackupStoreError::io("failed to canonicalize backup path", &joined, source)
    })?;

    if !canonical.starts_with(&backup_root) {
        return Err(BackupStoreError::InvalidBackupPath {
            path: rel_path.to_path_buf(),
            reason: "resolved backup path escaped the install-scoped backups directory".to_string(),
        });
    }

    Ok(canonical)
}

fn ensure_plain_backup_directory(backups_dir: &Path) -> Result<(), BackupStoreError> {
    for candidate in [backups_dir.parent(), Some(backups_dir)] {
        let Some(candidate) = candidate else {
            continue;
        };

        match fs::symlink_metadata(candidate) {
            Ok(metadata) => {
                if is_redirect_path_metadata(&metadata) {
                    return Err(BackupStoreError::InvalidBackupPath {
                        path: backups_dir.to_path_buf(),
                        reason: "backup directory may not be a symbolic link or reparse point"
                            .to_string(),
                    });
                }
            }
            Err(source) if source.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(BackupStoreError::io(
                    "failed to inspect backup directory metadata",
                    candidate,
                    source,
                ));
            }
        }
    }

    Ok(())
}

fn ensure_no_redirect_components(
    backups_dir: &Path,
    joined: &Path,
    rel_path: &Path,
) -> Result<(), BackupStoreError> {
    let mut current = joined;
    while current.starts_with(backups_dir) {
        match fs::symlink_metadata(current) {
            Ok(metadata) => {
                if is_redirect_path_metadata(&metadata) {
                    return Err(BackupStoreError::InvalidBackupPath {
                        path: rel_path.to_path_buf(),
                        reason: "backup path may not traverse symbolic links or reparse points"
                            .to_string(),
                    });
                }
            }
            Err(source) if source.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(BackupStoreError::io(
                    "failed to inspect backup path metadata",
                    current,
                    source,
                ));
            }
        }
        if current == backups_dir {
            break;
        }
        let Some(parent) = current.parent() else {
            break;
        };
        current = parent;
    }

    Ok(())
}

#[cfg(windows)]
fn is_redirect_path_metadata(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    metadata.file_type().is_symlink()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_redirect_path_metadata(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

pub(crate) fn read_existing_backup_bytes(path: &Path) -> Result<Vec<u8>, BackupStoreError> {
    let mut file = open_existing_backup_file(path)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|source| BackupStoreError::io("failed to read captured backup", path, source))?;
    Ok(bytes)
}

#[cfg(windows)]
fn open_existing_backup_file(path: &Path) -> Result<File, BackupStoreError> {
    use std::os::windows::fs::OpenOptionsExt;

    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|source| BackupStoreError::io("failed to open captured backup", path, source))
}

#[cfg(not(windows))]
fn open_existing_backup_file(path: &Path) -> Result<File, BackupStoreError> {
    std::fs::OpenOptions::new()
        .read(true)
        .open(path)
        .map_err(|source| BackupStoreError::io("failed to open captured backup", path, source))
}

fn write_backup_file(
    backups_dir: &Path,
    rel_path: &Path,
    path: &Path,
    bytes: &[u8],
) -> Result<(), BackupStoreError> {
    let parent = path.parent().ok_or_else(|| {
        BackupStoreError::io(
            "backup file has no parent directory",
            path,
            io::Error::new(io::ErrorKind::InvalidInput, "missing parent directory"),
        )
    })?;
    ensure_no_redirect_components(backups_dir, path, rel_path)?;
    fs::create_dir_all(parent).map_err(|source| {
        BackupStoreError::io("failed to create backup directory", parent, source)
    })?;
    ensure_no_redirect_components(backups_dir, path, rel_path)?;

    let mut file = create_new_backup_file(path)
        .map_err(|source| BackupStoreError::io("failed to create captured backup", path, source))?;
    file.write_all(bytes)
        .map_err(|source| BackupStoreError::io("failed to write captured backup", path, source))?;
    file.sync_all()
        .map_err(|source| BackupStoreError::io("failed to flush captured backup", path, source))?;
    persist_parent_directory(parent).map_err(|source| {
        BackupStoreError::io("failed to flush backup directory", parent, source)
    })?;
    Ok(())
}

#[cfg(windows)]
fn create_new_backup_file(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;

    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

#[cfg(not(windows))]
fn create_new_backup_file(path: &Path) -> io::Result<File> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

fn validate_backup_rel_path(rel_path: &Path) -> Result<(), BackupStoreError> {
    if !rel_path.is_relative() {
        return Err(BackupStoreError::InvalidBackupPath {
            path: rel_path.to_path_buf(),
            reason: "backup path must be relative to the install-scoped backups directory"
                .to_string(),
        });
    }

    let mut has_normal_component = false;
    for component in rel_path.components() {
        match component {
            Component::Normal(_) => {
                has_normal_component = true;
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(BackupStoreError::InvalidBackupPath {
                    path: rel_path.to_path_buf(),
                    reason: "backup path may not contain traversal or absolute path components"
                        .to_string(),
                });
            }
        }
    }

    if !has_normal_component {
        return Err(BackupStoreError::InvalidBackupPath {
            path: rel_path.to_path_buf(),
            reason: "backup path must contain at least one normal path component".to_string(),
        });
    }

    Ok(())
}

#[cfg(unix)]
fn persist_parent_directory(parent: &Path) -> io::Result<()> {
    File::open(parent)?.sync_all()
}

#[cfg(windows)]
fn persist_parent_directory(_parent: &Path) -> io::Result<()> {
    // Windows does not offer a straightforward std-only directory sync path.
    // We still materially improve durability by syncing the backup file itself.
    Ok(())
}

fn file_from_entry<'a>(
    plan: &'a PatchPlan,
    entry: &ManagedFileState,
) -> Result<&'a PlannedPatchFile, BackupStoreError> {
    plan.files
        .iter()
        .find(|file| file.file_id == entry.file_id)
        .ok_or_else(|| BackupStoreError::InvalidBackupPath {
            path: entry.target_path.clone(),
            reason: format!(
                "managed state entry '{}' did not map to a planned patch file",
                entry.file_id
            ),
        })
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

fn backup_rel_path(index: usize, file_id: &str) -> PathBuf {
    PathBuf::from(format!("{index:02}-{}.bak", sanitize_file_id(file_id)))
}

fn sanitize_file_id(file_id: &str) -> String {
    let mut out = String::with_capacity(file_id.len());
    for ch in file_id.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push('-');
        }
    }
    out
}

fn managed_operation(file: &PlannedPatchFile) -> ManagedFileOperation {
    match file.operation {
        super::lua_files::LuaFileType::Append => ManagedFileOperation::Append,
        super::lua_files::LuaFileType::Replace => ManagedFileOperation::Replace,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        capture_plan_backups, has_append_partial_markers, resolve_existing_backup_path,
        validate_captured_backups,
    };
    use crate::patcher::{DcsInstallation, DcsVersion, PatchPlan, PatcherConfig};
    use serial_test::serial;
    use std::env;
    use std::fs;
    use std::io;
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
            ("Append.Core.RadioCommandDialogsPanel.lua", "-- patch panel"),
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

    fn render_patched_text(file: &crate::patcher::LuaFile, config: &PatcherConfig) -> String {
        String::from_utf8(
            crate::patcher::lua_files::render_file_replace_content(
                file,
                &config.vaicom_files_path(),
            )
            .unwrap(),
        )
        .unwrap()
    }

    #[test]
    #[serial]
    fn capture_existing_files_writes_backups_and_hashes() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config, crate::patcher::plan::resolve_patcher_paths());
        let panel = &plan.files[0];
        write_target(&panel.target_path, "live panel bytes");

        let entries = capture_plan_backups(&plan).unwrap();
        let panel_entry = entries
            .iter()
            .find(|entry| entry.file_id == panel.file_id)
            .unwrap();

        assert!(panel_entry.existed_before);
        assert!(panel_entry.backup_rel_path.is_some());
        assert!(panel_entry.sha256_before.is_some());
        assert!(panel_entry.sha256_after.is_some());
        assert!(panel_entry.backup_written);
        assert!(!panel_entry.patch_applied);
        assert_eq!(
            panel_entry.sha256_after.as_deref(),
            Some(super::sha256_hex(b"live panel bytes\n-- patch panel").as_str())
        );

        validate_captured_backups(&plan, &entries).unwrap();
    }

    #[test]
    #[serial]
    fn capture_missing_files_records_no_before_hash_or_backup_path() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config, crate::patcher::plan::resolve_patcher_paths());

        let entries = capture_plan_backups(&plan).unwrap();
        let missing_entry = entries
            .iter()
            .find(|entry| !entry.existed_before)
            .expect("at least one target should be absent in the tempdir setup");

        assert!(missing_entry.backup_rel_path.is_none());
        assert!(missing_entry.sha256_before.is_none());
        assert!(missing_entry.sha256_after.is_some());

        validate_captured_backups(&plan, &entries).unwrap();
    }

    #[test]
    #[serial]
    fn capture_plan_backups_fails_when_root_target_cannot_be_read() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config, crate::patcher::plan::resolve_patcher_paths());
        let panel = plan
            .files
            .iter()
            .find(|file| file.file_id == "RadioCommandDialogsPanel")
            .unwrap();

        fs::create_dir_all(&panel.target_path).unwrap();

        let error = capture_plan_backups(&plan).unwrap_err();
        assert!(error
            .to_string()
            .contains("failed to read target file for backup"));
    }

    #[test]
    #[serial]
    fn capture_plan_backups_fails_when_saved_games_target_cannot_be_read() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config, crate::patcher::plan::resolve_patcher_paths());
        let export = plan
            .files
            .iter()
            .find(|file| file.file_id == "Export")
            .unwrap();

        fs::create_dir_all(&export.target_path).unwrap();

        let error = capture_plan_backups(&plan).unwrap_err();
        assert!(error
            .to_string()
            .contains("failed to read target file for backup"));
    }

    #[test]
    #[serial]
    fn backup_validation_detects_corrupted_backup_bytes() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config, crate::patcher::plan::resolve_patcher_paths());
        let panel = &plan.files[0];
        write_target(&panel.target_path, "live panel bytes");

        let entries = capture_plan_backups(&plan).unwrap();
        let panel_entry = entries
            .iter()
            .find(|entry| entry.file_id == panel.file_id)
            .unwrap();
        let backup_path = plan
            .backups_dir
            .as_ref()
            .unwrap()
            .join(panel_entry.backup_rel_path.as_ref().unwrap());
        fs::write(&backup_path, "corrupted").unwrap();

        let error = validate_captured_backups(&plan, &entries).unwrap_err();
        assert!(error
            .to_string()
            .contains("captured backup hash did not match recorded sha256_before"));
    }

    #[test]
    #[serial]
    fn backup_validation_detects_sha256_after_mismatch() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config, crate::patcher::plan::resolve_patcher_paths());
        let panel = &plan.files[0];
        write_target(&panel.target_path, "live panel bytes");

        let mut entries = capture_plan_backups(&plan).unwrap();
        let panel_entry = entries
            .iter_mut()
            .find(|entry| entry.file_id == panel.file_id)
            .unwrap();
        panel_entry.sha256_after = Some("bad-after-hash".to_string());

        let error = validate_captured_backups(&plan, &entries).unwrap_err();
        assert!(error
            .to_string()
            .contains("expected patched output hash did not match recorded sha256_after"));
    }

    #[test]
    #[serial]
    fn backup_validation_accepts_adopted_saved_games_append_with_surrounding_user_content() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config, crate::patcher::plan::resolve_patcher_paths());
        let export = plan
            .files
            .iter()
            .find(|file| file.file_id == "Export")
            .unwrap();

        write_target(
            &export.target_path,
            &format!(
                "user-before\n{}\nuser-after",
                render_patched_text(export.definition, &config)
            ),
        );

        let entries = capture_plan_backups(&plan).unwrap();
        let export_entry = entries
            .iter()
            .find(|entry| entry.file_id == "Export")
            .unwrap();

        assert!(export_entry.patch_applied);
        validate_captured_backups(&plan, &entries).unwrap();
    }

    #[test]
    #[serial]
    fn partial_marker_detection_ignores_generic_root_tail_matches() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let common_patch = vaicom
            .path()
            .join("VAICOM")
            .join("Resources")
            .join("Files")
            .join("Append.Core.common.lua");
        fs::write(
            &common_patch,
            "-- patch common\nlocal patched = true\n        }\n}\n",
        )
        .unwrap();

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config, crate::patcher::plan::resolve_patcher_paths());
        let common = plan
            .files
            .iter()
            .find(|file| file.file_id == "common")
            .unwrap();

        assert!(!has_append_partial_markers(common, b"orig-common\n        }\n}").unwrap());
    }

    #[test]
    #[serial]
    fn partial_marker_detection_flags_saved_games_block_prefixes() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config, crate::patcher::plan::resolve_patcher_paths());
        let export = plan
            .files
            .iter()
            .find(|file| file.file_id == "Export")
            .unwrap();

        let partial_prefix = b"--[[ KIKI BEGIN EXPORT BLOCK ]]\nlocal lfs_status, lfs = pcall(require, 'lfs')";
        assert!(has_append_partial_markers(export, partial_prefix).unwrap());
    }

    #[test]
    #[serial]
    fn capture_saved_games_replace_state_preserves_existing_file_backup() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config, crate::patcher::plan::resolve_patcher_paths());
        let export = plan
            .files
            .iter()
            .find(|file| file.file_id == "VAICOMPRO.export")
            .unwrap();
        write_target(&export.target_path, "existing export hook");

        let entries = capture_plan_backups(&plan).unwrap();
        let export_entry = entries
            .iter()
            .find(|entry| entry.file_id == "VAICOMPRO.export")
            .unwrap();

        assert!(export_entry.existed_before);
        assert!(export_entry.backup_rel_path.is_some());
        assert_eq!(
            export_entry.sha256_before.as_deref(),
            Some(super::sha256_hex(b"existing export hook").as_str())
        );
        assert!(!export_entry.patch_applied);
    }

    #[test]
    #[serial]
    fn backup_validation_rejects_escape_paths_from_state() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config, crate::patcher::plan::resolve_patcher_paths());

        let error = resolve_existing_backup_path(
            plan.backups_dir.as_ref().unwrap(),
            Path::new("..\\outside.bak"),
        )
        .unwrap_err();

        assert!(error.to_string().contains("invalid backup path"));
    }

    #[test]
    #[serial]
    fn backup_validation_rejects_symlink_paths_from_state() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config, crate::patcher::plan::resolve_patcher_paths());
        let backups_dir = plan.backups_dir.as_ref().unwrap();
        std::fs::create_dir_all(backups_dir).unwrap();
        let real_backup = backups_dir.join("real.bak");
        std::fs::write(&real_backup, b"backup bytes").unwrap();
        let symlink_rel = PathBuf::from("link.bak");
        let symlink_path = backups_dir.join(&symlink_rel);
        if create_test_file_symlink(&real_backup, &symlink_path).is_err() {
            let _ = std::fs::remove_file(&real_backup);
            return;
        }

        let error = resolve_existing_backup_path(backups_dir, &symlink_rel).unwrap_err();
        assert!(error
            .to_string()
            .contains("backup path may not traverse symbolic links or reparse points"));

        let _ = std::fs::remove_file(&symlink_path);
        let _ = std::fs::remove_file(&real_backup);
    }

    #[test]
    #[serial]
    fn backup_capture_rejects_preexisting_symlink_destination() {
        let data_dir = TempDir::new().unwrap();
        let _data_dir = EnvGuard::set("KIKI_DATA_DIR", data_dir.path().to_string_lossy().as_ref());
        let dcs_root = TempDir::new().unwrap();
        let saved_games = TempDir::new().unwrap();
        let vaicom = TempDir::new().unwrap();
        write_patch_sources(vaicom.path());

        let config = sample_config(dcs_root.path(), saved_games.path(), vaicom.path());
        let plan = PatchPlan::from_config(&config, crate::patcher::plan::resolve_patcher_paths());
        let backups_dir = plan.backups_dir.as_ref().unwrap();
        std::fs::create_dir_all(backups_dir).unwrap();

        let rel_path = PathBuf::from("link.bak");
        let backup_path = backups_dir.join(&rel_path);
        let target_path = backups_dir.join("real-target.bak");
        std::fs::write(&target_path, b"existing backup bytes").unwrap();

        if create_test_file_symlink(&target_path, &backup_path).is_err() {
            let _ = std::fs::remove_file(&target_path);
            return;
        }

        let error = super::write_backup_file(backups_dir, &rel_path, &backup_path, b"new bytes")
            .unwrap_err();
        assert!(error
            .to_string()
            .contains("backup path may not traverse symbolic links or reparse points"));
        assert_eq!(
            std::fs::read(&target_path).unwrap(),
            b"existing backup bytes"
        );

        let _ = std::fs::remove_file(&backup_path);
        let _ = std::fs::remove_file(&target_path);
    }

    #[cfg(unix)]
    fn create_test_file_symlink(target: &Path, link: &Path) -> io::Result<()> {
        std::os::unix::fs::symlink(target, link)
    }

    #[cfg(windows)]
    fn create_test_file_symlink(target: &Path, link: &Path) -> io::Result<()> {
        std::os::windows::fs::symlink_file(target, link)
    }
}
