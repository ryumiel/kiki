use std::fmt;
use std::io;
use std::path::{Path, PathBuf, StripPrefixError};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ToolsError {
    #[error(transparent)]
    Backup(#[from] BackupError),
    #[error(transparent)]
    LiveTest(#[from] LiveTestError),
    #[error(transparent)]
    Patcher(#[from] PatcherError),
    #[error(transparent)]
    PatcherOperation(#[from] PatcherOperationError),
}

#[derive(Debug, Error)]
pub enum BackupError {
    #[error("another backup operation is already in progress")]
    ConcurrentOperation,
    #[error("DCS is running. Close DCS before restoring scripts.")]
    DcsRunning,
    #[error("backup not found: {path:?}")]
    BackupNotFound { path: PathBuf },
    #[error("invalid backup metadata at {path:?}")]
    InvalidBackupMetadata { path: PathBuf },
    #[error("missing parent directory for {path:?}")]
    MissingParent { path: PathBuf },
    #[error("missing {kind} at {path:?}")]
    MissingPath { kind: &'static str, path: PathBuf },
    #[error("invalid path encoding for {path:?}")]
    InvalidPathEncoding { path: PathBuf },
    #[error("{action} at {path:?}")]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{action} at {path:?}")]
    Json {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("failed to read directory entry under {path:?}")]
    WalkDir {
        path: PathBuf,
        #[source]
        source: walkdir::Error,
    },
    #[error("failed to compute relative path for {path:?} under {base:?}")]
    StripPrefix {
        path: PathBuf,
        base: PathBuf,
        #[source]
        source: StripPrefixError,
    },
}

impl BackupError {
    pub fn backup_not_found(path: &Path) -> Self {
        Self::BackupNotFound {
            path: path.to_path_buf(),
        }
    }

    pub fn invalid_backup_metadata(path: &Path) -> Self {
        Self::InvalidBackupMetadata {
            path: path.to_path_buf(),
        }
    }

    pub fn missing_parent(path: &Path) -> Self {
        Self::MissingParent {
            path: path.to_path_buf(),
        }
    }

    pub fn invalid_path_encoding(path: &Path) -> Self {
        Self::InvalidPathEncoding {
            path: path.to_path_buf(),
        }
    }

    pub fn io(action: &'static str, path: &Path, source: io::Error) -> Self {
        Self::Io {
            action,
            path: path.to_path_buf(),
            source,
        }
    }

    pub fn json(action: &'static str, path: &Path, source: serde_json::Error) -> Self {
        Self::Json {
            action,
            path: path.to_path_buf(),
            source,
        }
    }

    pub fn missing_path(kind: &'static str, path: &Path) -> Self {
        Self::MissingPath {
            kind,
            path: path.to_path_buf(),
        }
    }

    pub fn walk_dir(path: &Path, source: walkdir::Error) -> Self {
        Self::WalkDir {
            path: path.to_path_buf(),
            source,
        }
    }

    pub fn strip_prefix(path: &Path, base: &Path, source: StripPrefixError) -> Self {
        Self::StripPrefix {
            path: path.to_path_buf(),
            base: base.to_path_buf(),
            source,
        }
    }
}

#[derive(Debug, Error)]
pub enum LiveTestError {
    #[error(transparent)]
    Dcs(#[from] kiki_dcs::DcsError),
    #[error("failed to create async runtime")]
    RuntimeInit(#[source] io::Error),
    #[error("failed to bind UDP socket at {addr}")]
    UdpBind {
        addr: String,
        #[source]
        source: io::Error,
    },
    #[error("failed to configure UDP socket at {addr}")]
    UdpConfig {
        addr: String,
        #[source]
        source: io::Error,
    },
    #[error("failed to send UDP payload to {target}")]
    UdpSend {
        target: String,
        #[source]
        source: io::Error,
    },
    #[error("failed to receive UDP payload on {addr}")]
    UdpReceive {
        addr: String,
        #[source]
        source: io::Error,
    },
    #[error("failed to serialize {action}")]
    JsonSerialize {
        action: &'static str,
        #[source]
        source: serde_json::Error,
    },
    #[error("failed to read expectations file at {path:?}")]
    ExpectationsRead {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("failed to parse expectations YAML")]
    ExpectationsParse(#[source] serde_yaml::Error),
    #[error("scenario-yaml feature not enabled")]
    ScenarioYamlDisabled,
}

impl LiveTestError {
    pub fn udp_bind(addr: impl Into<String>, source: io::Error) -> Self {
        Self::UdpBind {
            addr: addr.into(),
            source,
        }
    }

    pub fn udp_config(addr: impl Into<String>, source: io::Error) -> Self {
        Self::UdpConfig {
            addr: addr.into(),
            source,
        }
    }

    pub fn udp_send(target: impl Into<String>, source: io::Error) -> Self {
        Self::UdpSend {
            target: target.into(),
            source,
        }
    }

    pub fn udp_receive(addr: impl Into<String>, source: io::Error) -> Self {
        Self::UdpReceive {
            addr: addr.into(),
            source,
        }
    }

    pub fn expectations_read(path: &Path, source: io::Error) -> Self {
        Self::ExpectationsRead {
            path: path.to_path_buf(),
            source,
        }
    }
}

#[derive(Debug, Error)]
pub enum PatcherError {
    #[error("DCS root not found: {path:?}")]
    MissingDcsRoot { path: PathBuf },
    #[error("Saved Games not found: {path:?}")]
    MissingSavedGames { path: PathBuf },
    #[error("VAICOM override path not found: {path:?}. Check --vaicom-source value.")]
    InvalidVaicomOverride { path: PathBuf },
}

impl PatcherError {
    pub fn missing_dcs_root(path: &Path) -> Self {
        Self::MissingDcsRoot {
            path: path.to_path_buf(),
        }
    }

    pub fn missing_saved_games(path: &Path) -> Self {
        Self::MissingSavedGames {
            path: path.to_path_buf(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateMismatchField {
    InstallId,
    DcsRoot,
    SavedGames,
    Branch,
    EntryTargetPath,
    EntryOperation,
    UnexpectedEntry,
    MissingEntry,
}

impl fmt::Display for StateMismatchField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::InstallId => "install id",
            Self::DcsRoot => "dcs root",
            Self::SavedGames => "saved games",
            Self::Branch => "branch",
            Self::EntryTargetPath => "entry target path",
            Self::EntryOperation => "entry operation",
            Self::UnexpectedEntry => "unexpected entry",
            Self::MissingEntry => "missing entry",
        };
        f.write_str(s)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavedGamesMarkerFault {
    DuplicateMarkerBlocks,
    DuplicateLegacyBlocks,
    MalformedMarkerContent,
    PartialLegacyBlock,
    MarkerInvalidHash,
    ContentDiffersFromExpected,
    MissingAppendBlock,
}

impl fmt::Display for SavedGamesMarkerFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::DuplicateMarkerBlocks => "duplicate marker blocks",
            Self::DuplicateLegacyBlocks => "duplicate legacy blocks",
            Self::MalformedMarkerContent => "malformed marker content",
            Self::PartialLegacyBlock => "partial legacy block",
            Self::MarkerInvalidHash => "marker block with invalid hash",
            Self::ContentDiffersFromExpected => "content differs from expected",
            Self::MissingAppendBlock => "missing append block",
        };
        f.write_str(s)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanResolutionTarget {
    StateFile,
    BackupsDir,
    InstallDir,
}

impl fmt::Display for PlanResolutionTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::StateFile => "state file",
            Self::BackupsDir => "backups directory",
            Self::InstallDir => "install directory",
        };
        f.write_str(s)
    }
}

#[derive(Debug, Error)]
pub enum PatcherOperationError {
    #[error(transparent)]
    BackupStore(#[from] crate::patcher::BackupStoreError),

    #[error(transparent)]
    StateStore(#[from] crate::patcher::StateStoreError),

    #[error("{action} at {path:?}")]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("patch plan did not resolve a usable {target} path")]
    PlanPathUnresolved {
        target: PlanResolutionTarget,
        detail: Option<String>,
    },

    #[error("install state diverged from current patch plan at {field}")]
    StateMismatch {
        field: StateMismatchField,
        file_id: Option<String>,
    },

    #[error("install state contained duplicate managed entry for '{file_id}'")]
    DuplicateStateEntry { file_id: String },

    #[error("patch plan did not contain pending index {plan_index} for '{file_id}'")]
    PendingIndexOutOfBounds { plan_index: usize, file_id: String },

    #[error("patch plan did not contain file index {plan_index} ({context})")]
    PlanIndexOutOfBounds {
        plan_index: usize,
        context: &'static str,
    },

    #[error("pending plan diverged from current patch plan for '{file_id}'")]
    PendingPlanMismatch { file_id: String },

    #[error("current target {path:?} drifted from recorded patched state")]
    TargetDrifted { path: PathBuf },

    #[error("captured backup no longer matches recorded rollback hash for {path:?}")]
    BackupHashMismatch { path: PathBuf },

    #[error("existing file was missing its captured backup at {path:?}")]
    MissingBackupForExisting { path: PathBuf },

    #[error("force revert requires a recorded backup for {path:?}")]
    ForceRevertRequiresBackup { path: PathBuf },

    #[error("{fault} in saved-games target {path:?}")]
    SavedGamesMarker {
        path: PathBuf,
        fault: SavedGamesMarkerFault,
    },
}

impl PatcherOperationError {
    pub fn io(action: &'static str, path: &Path, source: io::Error) -> Self {
        Self::Io {
            action,
            path: path.to_path_buf(),
            source,
        }
    }

    pub fn state_mismatch(field: StateMismatchField, file_id: Option<String>) -> Self {
        Self::StateMismatch { field, file_id }
    }

    pub fn saved_games_marker(path: &Path, fault: SavedGamesMarkerFault) -> Self {
        Self::SavedGamesMarker {
            path: path.to_path_buf(),
            fault,
        }
    }

    pub fn plan_path_unresolved(target: PlanResolutionTarget, detail: Option<String>) -> Self {
        Self::PlanPathUnresolved { target, detail }
    }
}

#[cfg(test)]
mod kind_enum_tests {
    use super::*;

    #[test]
    fn state_mismatch_field_display_is_lowercase_prose() {
        for (variant, expected) in [
            (StateMismatchField::InstallId, "install id"),
            (StateMismatchField::DcsRoot, "dcs root"),
            (StateMismatchField::SavedGames, "saved games"),
            (StateMismatchField::Branch, "branch"),
            (StateMismatchField::EntryTargetPath, "entry target path"),
            (StateMismatchField::EntryOperation, "entry operation"),
            (StateMismatchField::UnexpectedEntry, "unexpected entry"),
            (StateMismatchField::MissingEntry, "missing entry"),
        ] {
            assert_eq!(variant.to_string(), expected);
        }
    }

    #[test]
    fn saved_games_marker_fault_display_is_lowercase_prose() {
        for (variant, expected) in [
            (
                SavedGamesMarkerFault::DuplicateMarkerBlocks,
                "duplicate marker blocks",
            ),
            (
                SavedGamesMarkerFault::DuplicateLegacyBlocks,
                "duplicate legacy blocks",
            ),
            (
                SavedGamesMarkerFault::MalformedMarkerContent,
                "malformed marker content",
            ),
            (
                SavedGamesMarkerFault::PartialLegacyBlock,
                "partial legacy block",
            ),
            (
                SavedGamesMarkerFault::MarkerInvalidHash,
                "marker block with invalid hash",
            ),
            (
                SavedGamesMarkerFault::ContentDiffersFromExpected,
                "content differs from expected",
            ),
            (
                SavedGamesMarkerFault::MissingAppendBlock,
                "missing append block",
            ),
        ] {
            assert_eq!(variant.to_string(), expected);
        }
    }

    #[test]
    fn plan_resolution_target_display_is_lowercase_prose() {
        for (variant, expected) in [
            (PlanResolutionTarget::StateFile, "state file"),
            (PlanResolutionTarget::BackupsDir, "backups directory"),
            (PlanResolutionTarget::InstallDir, "install directory"),
        ] {
            assert_eq!(variant.to_string(), expected);
        }
    }
}

#[cfg(test)]
mod patcher_operation_error_tests {
    use super::*;
    use std::io;
    use std::path::PathBuf;

    fn sample_path() -> PathBuf {
        PathBuf::from("/tmp/sample")
    }

    fn all_structured_variants() -> Vec<PatcherOperationError> {
        let mut variants = vec![
            PatcherOperationError::io(
                "failed to sample",
                &sample_path(),
                io::Error::other("sample"),
            ),
            PatcherOperationError::DuplicateStateEntry {
                file_id: "Sample".into(),
            },
            PatcherOperationError::PendingIndexOutOfBounds {
                plan_index: 0,
                file_id: "Sample".into(),
            },
            PatcherOperationError::PlanIndexOutOfBounds {
                plan_index: 0,
                context: "sample",
            },
            PatcherOperationError::PendingPlanMismatch {
                file_id: "Sample".into(),
            },
            PatcherOperationError::TargetDrifted {
                path: sample_path(),
            },
            PatcherOperationError::BackupHashMismatch {
                path: sample_path(),
            },
            PatcherOperationError::MissingBackupForExisting {
                path: sample_path(),
            },
            PatcherOperationError::ForceRevertRequiresBackup {
                path: sample_path(),
            },
        ];

        for target in [
            PlanResolutionTarget::StateFile,
            PlanResolutionTarget::BackupsDir,
            PlanResolutionTarget::InstallDir,
        ] {
            variants.push(PatcherOperationError::plan_path_unresolved(target, None));
        }

        for field in [
            StateMismatchField::InstallId,
            StateMismatchField::DcsRoot,
            StateMismatchField::SavedGames,
            StateMismatchField::Branch,
            StateMismatchField::EntryTargetPath,
            StateMismatchField::EntryOperation,
            StateMismatchField::UnexpectedEntry,
            StateMismatchField::MissingEntry,
        ] {
            variants.push(PatcherOperationError::state_mismatch(field, None));
        }

        for fault in [
            SavedGamesMarkerFault::DuplicateMarkerBlocks,
            SavedGamesMarkerFault::DuplicateLegacyBlocks,
            SavedGamesMarkerFault::MalformedMarkerContent,
            SavedGamesMarkerFault::PartialLegacyBlock,
            SavedGamesMarkerFault::MarkerInvalidHash,
            SavedGamesMarkerFault::ContentDiffersFromExpected,
            SavedGamesMarkerFault::MissingAppendBlock,
        ] {
            variants.push(PatcherOperationError::saved_games_marker(
                &sample_path(),
                fault,
            ));
        }

        variants
    }

    #[test]
    fn display_is_well_formed_for_every_variant() {
        for err in all_structured_variants() {
            let s = err.to_string();
            assert!(!s.is_empty(), "empty Display for {err:?}");
            let first = s.chars().next().unwrap();
            assert!(
                first.is_ascii_lowercase() || first == '"',
                "Display for {err:?} must start with lowercase ASCII or debug-printed path, got {first:?}"
            );
            let last = s.chars().last().unwrap();
            assert!(
                !matches!(last, '.' | '!' | '?'),
                "Display for {err:?} must not end with '.', '!', or '?', got {last:?}"
            );
            assert!(
                !s.contains("{") && !s.contains("}"),
                "Display for {err:?} contains unresolved format braces: {s:?}"
            );
        }
    }
}
