use std::fmt;
use std::io;
use std::path::{Path, PathBuf, StripPrefixError};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ToolsError {
    #[error(transparent)]
    Backup(#[from] BackupError),
    #[error(transparent)]
    Cli(#[from] CliError),
    #[error(transparent)]
    LiveTest(#[from] LiveTestError),
    #[error(transparent)]
    Patcher(#[from] PatcherError),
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
pub enum HttpClientError {
    #[error("HTTP {method} {path} failed")]
    Request {
        method: &'static str,
        path: String,
        #[source]
        source: ureq::Error,
    },
    #[error("failed to read response body from {path}")]
    BodyRead {
        path: String,
        #[source]
        source: io::Error,
    },
    #[error("failed to parse JSON from {path}")]
    Json {
        path: String,
        #[source]
        source: serde_json::Error,
    },
}

impl HttpClientError {
    pub fn request(method: &'static str, path: String, source: ureq::Error) -> Self {
        Self::Request {
            method,
            path,
            source,
        }
    }

    pub fn body_read(path: String, source: io::Error) -> Self {
        Self::BodyRead { path, source }
    }

    pub fn json(path: String, source: serde_json::Error) -> Self {
        Self::Json { path, source }
    }
}

#[derive(Debug, Error)]
pub enum CliError {
    #[error(transparent)]
    Http(#[from] HttpClientError),
    #[error(transparent)]
    Core(#[from] kiki_core::error::CoreError),
    #[error(transparent)]
    Dcs(#[from] kiki_dcs::DcsError),
    #[error(transparent)]
    Comm(#[from] kiki_dcs::vaicom::CommError),
    #[error(transparent)]
    Runtime(#[from] kiki_runtime::RuntimeError),
    #[error("failed to resolve app paths")]
    AppPathsResolve {
        #[source]
        source: io::Error,
    },
    #[error("failed to create app directories")]
    AppDirsEnsure {
        #[source]
        source: io::Error,
    },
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
    #[error("failed to read .env at {path:?}")]
    EnvRead {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("failed to write .env at {path:?}")]
    EnvWrite {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("failed to install signal handler")]
    SignalHandler(#[source] ctrlc::Error),
    #[error("failed to bind UDP socket at {address}")]
    UdpBind {
        address: String,
        #[source]
        source: io::Error,
    },
    #[error("failed to join multicast group at {address}")]
    MulticastJoin {
        address: String,
        #[source]
        source: io::Error,
    },
    #[error("failed to receive UDP payload at {address}")]
    UdpReceive {
        address: String,
        #[source]
        source: io::Error,
    },
    #[error("failed to configure UDP socket at {address}")]
    UdpConfig {
        address: String,
        #[source]
        source: io::Error,
    },
    #[error("failed to serialize trace capture at {path:?}")]
    TraceSerialize {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("failed to write trace capture at {path:?}")]
    TraceWrite {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("Cannot connect to Core at {base_url} - is it running?")]
    CoreUnavailable { base_url: String },
    #[error("Core conflict")]
    CoreConflict,
    #[error("Unknown key: {key}")]
    UnknownConfigKey { key: String },
    #[error("No env var mapping for key: {key}")]
    MissingEnvMapping { key: String },
    #[error("Unknown intent '{intent_id}'. Run 'intents' to see available IDs.")]
    UnknownIntent { intent_id: String },
    #[error("Recipient '{name}' not found. Did you mean: {suggestions}?")]
    RecipientNotFound { name: String, suggestions: String },
    #[error("Intent {intent_id} has no routing_category")]
    IntentMissingRoutingCategory { intent_id: String },
    #[error("Failed to find VAICOM mapping for {intent_id}")]
    VaicomMappingNotFound { intent_id: String },
    #[error("No theatre information available in VAICOM state. Is DCS running?")]
    MissingTheatreInfo,
    #[error("No terrain presets available for theatre '{theatre}'. Supported: Sinai, Kola")]
    UnsupportedTheatre { theatre: String },
    #[error("{message}")]
    InvalidArgument { message: String },
    #[error("trace requires --start")]
    TraceRequiresStart,
    #[error("replay file contained no messages")]
    NoMessages,
    #[error("timed out after {timeout_ms} ms waiting for complete VAICOM state")]
    VaicomStateTimeout { timeout_ms: u64 },
}

impl CliError {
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

    pub fn core_unavailable(base_url: &str) -> Self {
        Self::CoreUnavailable {
            base_url: base_url.to_string(),
        }
    }

    pub fn recipient_not_found(name: &str, suggestions: &[String]) -> Self {
        Self::RecipientNotFound {
            name: name.to_string(),
            suggestions: suggestions.join(", "),
        }
    }

    pub fn invalid_argument(message: impl Into<String>) -> Self {
        Self::InvalidArgument {
            message: message.into(),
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
