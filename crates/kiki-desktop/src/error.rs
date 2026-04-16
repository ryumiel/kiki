use std::io;

use kiki_runtime::{RuntimeError, WiringError};
use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DesktopErrorKind {
    Runtime,
    Validation,
    #[allow(dead_code)]
    Platform,
    Io,
    State,
}

#[derive(Debug, thiserror::Error, Serialize)]
#[error("{message}")]
pub struct DesktopCommandError {
    pub kind: DesktopErrorKind,
    pub code: &'static str,
    pub message: String,
}

impl DesktopCommandError {
    pub fn runtime(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind: DesktopErrorKind::Runtime,
            code,
            message: message.into(),
        }
    }

    pub fn validation(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind: DesktopErrorKind::Validation,
            code,
            message: message.into(),
        }
    }

    #[allow(dead_code)]
    pub fn platform(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind: DesktopErrorKind::Platform,
            code,
            message: message.into(),
        }
    }

    pub fn io(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind: DesktopErrorKind::Io,
            code,
            message: message.into(),
        }
    }

    pub fn state(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind: DesktopErrorKind::State,
            code,
            message: message.into(),
        }
    }
}

impl From<RuntimeError> for DesktopCommandError {
    fn from(error: RuntimeError) -> Self {
        Self::runtime(runtime_error_code(&error), error.to_string())
    }
}

impl From<WiringError> for DesktopCommandError {
    fn from(error: WiringError) -> Self {
        let code = wiring_error_code(&error);
        let kind = match &error {
            WiringError::Runtime(_) => DesktopErrorKind::Runtime,
            WiringError::Core(_) | WiringError::Speech(_) | WiringError::AppPaths { .. } => {
                DesktopErrorKind::Io
            }
            _ => DesktopErrorKind::Runtime,
        };

        Self {
            kind,
            code,
            message: error.to_string(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DesktopBootstrapError {
    #[error("{host}:{port} already in use. Is another instance running?")]
    PortInUse { host: String, port: u16 },

    #[error("{host}:{port} unavailable: {source}")]
    PortUnavailable {
        host: String,
        port: u16,
        source: io::Error,
    },

    #[error("{0}")]
    Wiring(#[from] WiringError),
}

impl From<DesktopBootstrapError> for io::Error {
    fn from(error: DesktopBootstrapError) -> Self {
        match error {
            error @ DesktopBootstrapError::PortInUse { .. } => {
                io::Error::new(io::ErrorKind::AddrInUse, error)
            }
            DesktopBootstrapError::PortUnavailable { host, port, source } => {
                let kind = source.kind();
                io::Error::new(
                    kind,
                    DesktopBootstrapError::PortUnavailable { host, port, source },
                )
            }
            error @ DesktopBootstrapError::Wiring(_) => io::Error::other(error),
        }
    }
}

pub fn runtime_error_code(error: &RuntimeError) -> &'static str {
    match error {
        RuntimeError::AppPaths { .. } => "app_paths",
        RuntimeError::ProcessJobObject(_) => "process_job_object",
        RuntimeError::ProcessLockPoisoned(_) => "process_lock_poisoned",
        RuntimeError::RioAlreadyRunning => "rio_already_running",
        RuntimeError::ProcessSpawn { .. } => "process_spawn",
        RuntimeError::ProcessKill { .. } => "process_kill",
        RuntimeError::ProcessWait { .. } => "process_wait",
        RuntimeError::ProcessThreadSpawn { .. } => "process_thread_spawn",
        RuntimeError::AudioInputDeviceNotFound(_) => "audio_input_device_not_found",
        RuntimeError::AudioOutputDeviceNotFound(_) => "audio_output_device_not_found",
        RuntimeError::AudioNoDefaultInputDevice => "audio_no_default_input_device",
        RuntimeError::AudioNoDefaultOutputDevice => "audio_no_default_output_device",
        RuntimeError::AudioUnsupportedOutputSampleFormat(_) => {
            "audio_unsupported_output_sample_format"
        }
        RuntimeError::AudioHardware(_) => "audio_hardware",
        RuntimeError::AudioConfig(_) => "audio_config",
        RuntimeError::AudioDecode(_) => "audio_decode",
        RuntimeError::AudioSfxIo { .. } => "audio_sfx_io",
        RuntimeError::AudioSfxLoad { .. } => "audio_sfx_load",
        RuntimeError::SettingsIo { .. } => "settings_io",
        RuntimeError::SettingsParse { .. } => "settings_parse",
        RuntimeError::SettingsDeserialize { .. } => "settings_deserialize",
        RuntimeError::SettingsSerialize { .. } => "settings_serialize",
        RuntimeError::InvalidAircraftId(_) => "invalid_aircraft_id",
        RuntimeError::RioAudio(_) => "rio_audio",
        RuntimeError::MissingTokioRuntime => "missing_tokio_runtime",
        RuntimeError::UnknownSettingsKey { .. } => "unknown_settings_key",
        RuntimeError::SettingsValueParse { .. } => "settings_value_parse",
        _ => "runtime_error",
    }
}

pub fn wiring_error_code(error: &WiringError) -> &'static str {
    match error {
        WiringError::Runtime(error) => runtime_error_code(error),
        WiringError::Core(_) => "core_error",
        WiringError::Speech(_) => "speech_error",
        WiringError::AppPaths { .. } => "wiring_app_paths",
        _ => "wiring_error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_error_maps_to_structured_payload() {
        let error = DesktopCommandError::from(RuntimeError::RioAlreadyRunning);
        let json = serde_json::to_value(&error).expect("serialize command error");

        assert_eq!(json["kind"], "runtime");
        assert_eq!(json["code"], "rio_already_running");
        assert_eq!(json["message"], "rio already running");
    }

    #[test]
    fn validation_error_preserves_message() {
        let error = DesktopCommandError::validation("invalid_voice_id", "Invalid voice ID: 'bad'");
        let json = serde_json::to_value(&error).expect("serialize command error");

        assert_eq!(json["kind"], "validation");
        assert_eq!(json["code"], "invalid_voice_id");
        assert_eq!(json["message"], "Invalid voice ID: 'bad'");
    }

    #[test]
    fn platform_error_serializes_kind_and_code() {
        let error = DesktopCommandError::platform(
            "preview_binary_not_found",
            "Preview binary not found (preview.exe)",
        );
        let json = serde_json::to_value(&error).expect("serialize command error");

        assert_eq!(json["kind"], "platform");
        assert_eq!(json["code"], "preview_binary_not_found");
        assert_eq!(json["message"], "Preview binary not found (preview.exe)");
    }

    #[test]
    fn unknown_settings_key_error_maps_to_specific_code() {
        let error = RuntimeError::UnknownSettingsKey {
            key: "audio.input".to_string(),
        };
        assert_eq!(runtime_error_code(&error), "unknown_settings_key");
    }

    #[test]
    fn settings_value_parse_error_maps_to_specific_code() {
        let error = RuntimeError::SettingsValueParse {
            key: "audio.volume".to_string(),
            message: "not a number".to_string(),
        };
        assert_eq!(runtime_error_code(&error), "settings_value_parse");
    }

    /// Contract test: pins the exact 3-key JSON shape the frontend expects.
    /// See desktop/src/__tests__/invoke.test.ts — "error payload contract".
    #[test]
    fn serialization_produces_exact_contract_shape() {
        let error = DesktopCommandError::runtime("rio_already_running", "rio already running");
        let json = serde_json::to_value(&error).expect("serialize");
        let obj = json.as_object().expect("should be object");

        // Exactly 3 keys — no extra fields that could confuse the frontend normalizer
        assert_eq!(obj.len(), 3);
        assert_eq!(obj["kind"], "runtime");
        assert_eq!(obj["code"], "rio_already_running");
        assert_eq!(obj["message"], "rio already running");
    }

    #[test]
    fn bootstrap_error_to_io_error_preserves_kind_and_message() {
        let addr_in_use = io::Error::from(DesktopBootstrapError::PortInUse {
            host: "0.0.0.0".to_string(),
            port: 7200,
        });
        assert_eq!(addr_in_use.kind(), io::ErrorKind::AddrInUse);
        let msg = addr_in_use.to_string();
        assert!(msg.contains("Is another instance running?"));
        // The host is part of the message — otherwise an operator who set
        // a non-loopback `CORE_BIND_ADDR` could not tell which address
        // failed preflight.
        assert!(msg.contains("0.0.0.0:7200"));

        let unavailable = io::Error::from(DesktopBootstrapError::PortUnavailable {
            host: "192.168.1.50".to_string(),
            port: 7201,
            source: io::Error::new(io::ErrorKind::PermissionDenied, "permission denied"),
        });
        assert_eq!(unavailable.kind(), io::ErrorKind::PermissionDenied);
        let msg = unavailable.to_string();
        assert!(msg.contains("192.168.1.50:7201"));
        assert!(msg.contains("unavailable"));
    }
}
