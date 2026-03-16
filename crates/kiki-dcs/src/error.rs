use std::path::PathBuf;

/// Structured error type for `kiki-dcs` operations.
///
/// Covers WebSocket transport, UDP communication, serialization,
/// DCS-BIOS replay parsing, and protocol handshake failures.
/// Downstream crates can match on variants to distinguish error
/// categories without parsing strings.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DcsError {
    // -- Transport errors --------------------------------------------------

    #[error("WebSocket error: {0}")]
    WebSocket(#[source] Box<tungstenite::Error>),

    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("connection failed after {attempts} attempts")]
    ConnectionFailed {
        attempts: u8,
        #[source]
        source: Box<tungstenite::Error>,
    },

    // -- Protocol errors ---------------------------------------------------

    #[error("handshake version mismatch")]
    HandshakeVersionMismatch,

    #[error("handshake role mismatch")]
    HandshakeRoleMismatch,

    #[error("unexpected message: expected {expected}")]
    UnexpectedMessage { expected: &'static str },

    #[error("schema validation failed: {}", errors.join(", "))]
    SchemaValidation { errors: Vec<String> },

    // -- DCS-BIOS replay ---------------------------------------------------

    #[error("failed to parse replay file {path}: {source}")]
    ReplayParse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    /// Replay file I/O error with path context.
    ///
    /// Must be constructed via explicit `map_err`, not `?`, to preserve the
    /// path — bare `?` on `std::io::Error` produces `DcsError::Io` instead.
    #[error("failed to read replay file {path}: {source}")]
    ReplayIo {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    // -- DCS Lua client ----------------------------------------------------

    #[error("not connected to DCS Lua server")]
    NotConnected,

    #[error("failed to send command")]
    CommandSendFailed,

    #[error("command timed out")]
    CommandTimeout,

    #[error("no response received")]
    NoResponse,

    // -- DCS-BIOS replay (runtime) -----------------------------------------

    #[error("replay contains no messages")]
    ReplayEmpty,
}

impl From<tungstenite::Error> for DcsError {
    fn from(err: tungstenite::Error) -> Self {
        DcsError::WebSocket(Box::new(err))
    }
}
