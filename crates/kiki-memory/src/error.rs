use std::{
    io,
    path::{Path, PathBuf},
    str::Utf8Error,
};
use thiserror::Error;

pub type Result<T> = std::result::Result<T, MemoryError>;

#[derive(Debug, Error)]
pub enum MemoryError {
    #[error("{0}")]
    Configuration(&'static str),
    #[error("invalid memory repository URL")]
    RepositoryUrl(#[source] url::ParseError),
    #[error("{0}")]
    Custody(&'static str),
    #[error("{0}")]
    Conflict(&'static str),
    #[error("{0}")]
    InvalidData(&'static str),
    #[error("invalid migrated memory candidate {id}")]
    InvalidRecord { id: String },
    #[error("memory candidate {id} was not found")]
    CandidateNotFound { id: String },
    #[error("invalid external Markdown memory")]
    InvalidSnapshot,
    #[error("memory publisher is disabled")]
    PublisherDisabled,
    #[error("{operation} failed at {path:?}")]
    Io {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{operation} failed for {path:?}")]
    JsonFile {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("{operation}")]
    Json {
        operation: &'static str,
        #[source]
        source: serde_json::Error,
    },
    #[error("memory state is already in use at {path:?}")]
    Busy {
        path: PathBuf,
        #[source]
        source: std::fs::TryLockError,
    },
    #[error("run memory prepare-import on this destination before releasing the Go queue")]
    ReservationRequired(#[source] Box<MemoryError>),
    #[error("open native memory queue (initialize or import it first)")]
    QueueUnavailable(#[source] Box<MemoryError>),
    #[error("memory Git {operation} {phase} failed")]
    GitIo {
        operation: String,
        phase: &'static str,
        #[source]
        source: io::Error,
    },
    #[error("memory Git {operation} failed")]
    GitFailed { operation: String },
    #[error("memory Git {operation} timed out")]
    GitTimeout { operation: String },
    #[error("memory Git {operation} output exceeds its limit")]
    GitOutputLimit { operation: String },
    #[error("invalid UTF-8 in memory Git {operation} output")]
    GitEncoding {
        operation: String,
        #[source]
        source: Utf8Error,
    },
    #[error("invalid memory Git object ID from {operation}")]
    GitObject { operation: String },
    #[error("memory branch did not advance from the last accepted revision")]
    BranchDiscontinuity(#[source] Box<MemoryError>),
    #[error("memory push has no verified remote receipt")]
    MissingReceipt,
    #[error("memory candidate {id} remains unsettled")]
    Unsettled {
        id: String,
        #[source]
        source: Box<MemoryError>,
    },
}

impl MemoryError {
    pub(crate) fn io(operation: &'static str, path: &Path, source: io::Error) -> Self {
        Self::Io {
            operation,
            path: path.to_owned(),
            source,
        }
    }

    pub(crate) fn json_file(
        operation: &'static str,
        path: &Path,
        source: serde_json::Error,
    ) -> Self {
        Self::JsonFile {
            operation,
            path: path.to_owned(),
            source,
        }
    }

    pub(crate) fn git_io(operation: &str, phase: &'static str, source: io::Error) -> Self {
        Self::GitIo {
            operation: operation.to_owned(),
            phase,
            source,
        }
    }
}

macro_rules! require {
    ($condition:expr, $error:expr $(,)?) => {
        if !$condition {
            return Err($error);
        }
    };
}

pub(crate) use require;
