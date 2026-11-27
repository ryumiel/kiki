use std::io;
use std::path::PathBuf;

use thiserror::Error;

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
    #[error(transparent)]
    Settings(#[from] kiki_runtime::SettingsError),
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
    #[error("failed to load DCS-BIOS controls for '{aircraft}'")]
    DcsBiosLoad {
        aircraft: String,
        #[source]
        source: kiki_dcs::dcs_bios::JsonLoaderError,
    },
    #[error("unknown aircraft '{aircraft}'; supported: f-14")]
    UnknownAircraft { aircraft: String },
    #[error("DCS-BIOS directory not found; set saved-games path or install DCS-BIOS")]
    DcsBiosDirNotFound,
    #[error("no gauge readings received within {timeout_ms}ms")]
    GaugeTimeout { timeout_ms: u64 },
    #[error("control '{control_id}' not found in aircraft '{aircraft}' definition")]
    ControlNotFound {
        control_id: String,
        aircraft: String,
    },
    #[error(transparent)]
    GaugeLut(#[from] kiki_dcs::dcs_bios::GaugeLutError),
}

impl CliError {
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
