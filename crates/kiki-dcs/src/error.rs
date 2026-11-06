use std::path::PathBuf;

/// Structured error type for `kiki-dcs` operations.
///
/// Covers WebSocket transport, UDP communication, serialization,
/// DCS-BIOS replay parsing, and protocol handshake failures.
/// Downstream crates can match on variants to distinguish error
/// categories without parsing strings.
#[derive(Debug, thiserror::Error)]
pub enum DcsError {
    #[error("context_changed")]
    ContextChanged,
    // -- Transport errors --------------------------------------------------
    #[error("WebSocket error")]
    WebSocket(#[source] Box<tungstenite::Error>),

    #[error("serialization error")]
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

    #[error("invalid DCS producer field {field}")]
    ProducerField { field: &'static str },

    #[error("DCS producer frame exceeds {limit} bytes")]
    ProducerFrameTooLarge { limit: usize },

    #[error("DCS producer queue exceeds {limit} bytes")]
    ProducerQueueFull { limit: usize },

    #[error("DCS producer peer is invalidated")]
    ProducerPeerInvalid,

    #[error("DCS producer connection ended within a frame")]
    ProducerIncompleteFrame,

    #[error("DCS producer control sequence gap: expected {expected}, received {received}")]
    ProducerControlGap { expected: u64, received: u64 },

    #[error("unexpected message: expected {expected}")]
    UnexpectedMessage { expected: &'static str },

    #[error("schema validation failed: {}", errors.join(", "))]
    SchemaValidation { errors: Vec<String> },

    // -- DCS-BIOS replay ---------------------------------------------------
    #[error("failed to parse replay file {path}")]
    ReplayParse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    /// Replay file I/O error with path context.
    #[error("failed to read replay file {path}")]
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
