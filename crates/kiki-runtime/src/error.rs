use std::path::PathBuf;

use kiki_core::error::CoreError;
use kiki_speech::SpeechError;

/// Process lifecycle errors for the RIO supervisor.
#[derive(Debug, thiserror::Error)]
pub enum ProcessError {
    #[error("failed to resolve app paths")]
    AppPaths {
        context: Option<&'static str>,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to configure process job object: {0}")]
    ProcessJobObject(String),

    #[error("{0} lock poisoned")]
    ProcessLockPoisoned(&'static str),

    #[error("rio already running")]
    RioAlreadyRunning,

    #[error("failed to spawn rio process")]
    ProcessSpawn {
        #[source]
        source: std::io::Error,
    },

    #[error("failed to kill rio process")]
    ProcessKill {
        #[source]
        source: std::io::Error,
    },

    #[error("failed to wait for rio process")]
    ProcessWait {
        #[source]
        source: std::io::Error,
    },

    #[error("failed to spawn {stream} forwarder thread")]
    ProcessThreadSpawn {
        stream: &'static str,
        #[source]
        source: std::io::Error,
    },
}

/// Audio subsystem errors (capture, playback, codec, sound effects).
#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    #[error("audio input device not found: {0}")]
    InputDeviceNotFound(String),

    #[error("audio output device not found: {0}")]
    OutputDeviceNotFound(String),

    #[error("no default input device found")]
    NoDefaultInputDevice,

    #[error("no default output device found")]
    NoDefaultOutputDevice,

    #[error("unsupported output sample format: {0}")]
    UnsupportedOutputSampleFormat(String),

    #[error("audio hardware error: {0}")]
    Hardware(String),

    #[error("audio configuration error: {0}")]
    Config(String),

    #[error("audio decode error: {0}")]
    Decode(String),

    #[error("failed to read sound effect file {path}")]
    SfxIo {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to load sound effect {path}: {message}")]
    SfxLoad { path: PathBuf, message: String },
}

/// Settings persistence and accessor errors.
#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("settings I/O failed at {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to parse settings at {path}")]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    #[error("failed to deserialize v{version} settings at {path}")]
    Deserialize {
        path: PathBuf,
        version: u32,
        #[source]
        source: serde_json::Error,
    },

    #[error("failed to serialize settings")]
    Serialize {
        #[source]
        source: serde_json::Error,
    },

    #[error("unknown settings key: {key}")]
    UnknownKey { key: String },

    #[error("invalid value for settings key {key}: {message}")]
    ValueParse { key: String, message: String },
}

/// Structured error type for `kiki-runtime` operations.
#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error(transparent)]
    Process(#[from] ProcessError),

    #[error(transparent)]
    Audio(#[from] AudioError),

    #[error(transparent)]
    Settings(#[from] SettingsError),

    #[error("failed to resolve app paths")]
    AppPaths {
        #[source]
        source: std::io::Error,
    },

    #[error("failed to configure process job object: {0}")]
    ProcessJobObject(String),

    #[error("{0} lock poisoned")]
    ProcessLockPoisoned(&'static str),

    #[error("rio already running")]
    RioAlreadyRunning,

    #[error("failed to spawn rio process")]
    ProcessSpawn {
        #[source]
        source: std::io::Error,
    },

    #[error("failed to kill rio process")]
    ProcessKill {
        #[source]
        source: std::io::Error,
    },

    #[error("failed to wait for rio process")]
    ProcessWait {
        #[source]
        source: std::io::Error,
    },

    #[error("failed to spawn {stream} forwarder thread")]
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

    #[error("failed to read sound effect file {path}")]
    AudioSfxIo {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to load sound effect {path}: {message}")]
    AudioSfxLoad { path: PathBuf, message: String },

    #[error("settings I/O failed at {path}")]
    SettingsIo {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to parse settings at {path}")]
    SettingsParse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    #[error("failed to deserialize v{version} settings at {path}")]
    SettingsDeserialize {
        path: PathBuf,
        version: u32,
        #[source]
        source: serde_json::Error,
    },

    #[error("failed to serialize settings")]
    SettingsSerialize {
        #[source]
        source: serde_json::Error,
    },

    #[error("unknown settings key: {key}")]
    UnknownSettingsKey { key: String },

    #[error("invalid value for settings key {key}: {message}")]
    SettingsValueParse { key: String, message: String },

    #[error("invalid aircraft id: {0}")]
    InvalidAircraftId(String),

    #[error("rio audio send failed: {0}")]
    RioAudio(String),

    #[error("rio audio sender requires an active Tokio runtime")]
    MissingTokioRuntime,
}

/// Narrow control-flow error for bridge streaming state.
#[derive(Debug, thiserror::Error)]
pub enum BridgeError {
    #[error("bridge websocket not connected")]
    NotConnected,
}

/// Bootstrap/wiring error boundary for `RuntimeWiring`.
#[derive(Debug, thiserror::Error)]
pub enum WiringError {
    #[error("{0}")]
    Runtime(#[from] RuntimeError),

    #[error("{0}")]
    Core(#[from] CoreError),

    #[error("{0}")]
    Speech(#[from] SpeechError),

    #[error("failed to resolve app paths for {context}")]
    AppPaths {
        context: &'static str,
        #[source]
        source: std::io::Error,
    },
}
