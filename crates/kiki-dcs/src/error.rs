use std::path::PathBuf;

/// Structured error type for `kiki-dcs` operations.
///
/// Covers WebSocket transport, UDP communication, serialization,
/// DCS-BIOS replay parsing, and protocol handshake failures.
/// Downstream crates can match on variants to distinguish error
/// categories without parsing strings.
#[derive(Debug, thiserror::Error)]
pub enum DcsError {
    // -- Transport errors --------------------------------------------------
    #[error("WebSocket error: {0}")]
    WebSocket(#[source] Box<tungstenite::Error>),

    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("VAICOM bind failed on {addr}")]
    VaicomBind {
        addr: String,
        #[source]
        source: std::io::Error,
    },

    #[error("VAICOM connect failed to {addr}")]
    VaicomConnect {
        addr: String,
        #[source]
        source: std::io::Error,
    },

    #[error("VAICOM send failed to {target}")]
    VaicomSend {
        target: String,
        #[source]
        source: std::io::Error,
    },

    #[error("VAICOM recv failed on {bind_addr}")]
    VaicomRecv {
        bind_addr: String,
        #[source]
        source: std::io::Error,
    },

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
