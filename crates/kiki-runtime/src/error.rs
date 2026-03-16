use std::path::PathBuf;

use kiki_core::error::CoreError;
use kiki_speech::SpeechError;

/// Structured error type for `kiki-runtime` operations.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RuntimeError {
    #[error("failed to resolve app paths: {source}")]
    AppPaths {
        #[source]
        source: std::io::Error,
    },

    #[error("failed to configure process job object: {0}")]
    ProcessJobObject(String),

    #[error("{0} lock poisoned")]
    ProcessLockPoisoned(&'static str),

    #[error("agent already running")]
    AgentAlreadyRunning,

    #[error("failed to spawn agent process: {source}")]
    ProcessSpawn {
        #[source]
        source: std::io::Error,
    },

    #[error("failed to kill agent process: {source}")]
    ProcessKill {
        #[source]
        source: std::io::Error,
    },

    #[error("failed to wait for agent process: {source}")]
    ProcessWait {
        #[source]
        source: std::io::Error,
    },

    #[error("failed to spawn {stream} forwarder thread: {source}")]
    ProcessThreadSpawn {
        stream: &'static str,
        #[source]
        source: std::io::Error,
    },

    #[error("audio input device not found: {0}")]
    AudioInputDeviceNotFound(String),

    #[error("audio output device not found: {0}")]
    AudioOutputDeviceNotFound(String),

    #[error("no default input device found")]
    AudioNoDefaultInputDevice,

    #[error("no default output device found")]
    AudioNoDefaultOutputDevice,

    #[error("unsupported output sample format: {0}")]
    AudioUnsupportedOutputSampleFormat(String),

    #[error("audio hardware error: {0}")]
    AudioHardware(String),

    #[error("audio configuration error: {0}")]
    AudioConfig(String),

    #[error("audio decode error: {0}")]
    AudioDecode(String),

    #[error("failed to read sound effect file {path}: {source}")]
    AudioSfxIo {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to load sound effect {path}: {message}")]
    AudioSfxLoad { path: PathBuf, message: String },

    #[error("settings I/O failed at {path}: {source}")]
    SettingsIo {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to parse settings at {path}: {source}")]
    SettingsParse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    #[error("failed to deserialize v{version} settings at {path}: {source}")]
    SettingsDeserialize {
        path: PathBuf,
        version: u32,
        #[source]
        source: serde_json::Error,
    },

    #[error("failed to serialize settings: {source}")]
    SettingsSerialize {
        #[source]
        source: serde_json::Error,
    },

    #[error("invalid aircraft id: {0}")]
    InvalidAircraftId(String),

    #[error("agent audio send failed: {0}")]
    AgentAudio(String),

    #[error("agent audio sender requires an active Tokio runtime")]
    MissingTokioRuntime,
}

/// Narrow control-flow error for bridge streaming state.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum BridgeError {
    #[error("bridge websocket not connected")]
    NotConnected,
}

/// Bootstrap/wiring error boundary for `RuntimeWiring`.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WiringError {
    #[error("{0}")]
    Runtime(#[from] RuntimeError),

    #[error("{0}")]
    Core(#[from] CoreError),

    #[error("{0}")]
    Speech(#[from] SpeechError),

    #[error("failed to resolve app paths for {context}: {source}")]
    AppPaths {
        context: &'static str,
        #[source]
        source: std::io::Error,
    },
}
