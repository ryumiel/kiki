use std::io;

use kiki_runtime::{RuntimeError, WiringError};
use serde::Serialize;
use ts_rs::TS;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, TS)]
#[ts(export)]
#[ts(export_to = "../../../desktop/src/contracts/")]
#[serde(rename_all = "snake_case")]
pub enum DesktopErrorKind {
    Runtime,
    Validation,
    #[allow(dead_code)]
    Platform,
    Io,
    State,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, TS)]
#[ts(export)]
#[ts(export_to = "../../../desktop/src/contracts/")]
#[serde(rename_all = "snake_case")]
#[allow(dead_code)]
pub enum DesktopErrorCode {
    AppPaths,
    ProcessJobObject,
    ProcessLockPoisoned,
    RioAlreadyRunning,
    ProcessSpawn,
    ProcessKill,
    ProcessWait,
    ProcessThreadSpawn,
    AudioInputDeviceNotFound,
    AudioOutputDeviceNotFound,
    AudioNoDefaultInputDevice,
    AudioNoDefaultOutputDevice,
    AudioUnsupportedOutputSampleFormat,
    AudioHardware,
    AudioConfig,
    AudioDecode,
    AudioSfxIo,
    AudioSfxLoad,
    SettingsIo,
    SettingsParse,
    SettingsDeserialize,
    SettingsSerialize,
    InvalidAircraftId,
    RioAudio,
    MissingTokioRuntime,
    UnknownSettingsKey,
    SettingsValueParse,
    CoreError,
    SpeechError,
    WiringAppPaths,
    InvalidVoiceId,
    VoiceSampleNotFound,
    VoiceSampleOpen,
    EmptyVoiceId,
    StartAudioCapture,
    SetOutputDevice,
    ReloadSoundEffects,
    InvalidAudioLane,
    CoreEmbedded,
    CoreShutdownSignal,
    UnknownAircraft,
    PttChannelAlreadyActive,
    ResolveAppPaths,
    ReadSessionLogsDir,
    SpawnPreviewDev,
    SpawnPreviewExe,
    PreviewBinaryNotFound,
    PreviewParentDirectoryUnavailable,
    PreviewCurrentExecutableUnavailable,
    KillPreview,
    SendVrSettings,
    VrOverlayNotSupported,
    TestSessionOwned,
    StartTestRecognition,
    NoActiveTestSession,
    VoskRecognitionNotAvailable,
    InvalidFixtureName,
    FixtureNotFound,
    StatWav,
    WavFixtureTooLarge,
    ReadWav,
    WavFileTooSmall,
    InvalidWavHeader,
    UnknownConfigurationKey,
    NotEnvironmentKey,
    MissingEnvMapping,
    ReadEnvFile,
    MaskSecret,
    InvalidEnvValue,
    CreateAppDirectories,
    WriteEnvFile,
    ReadEnv,
}

#[derive(Debug, thiserror::Error, Serialize)]
#[error("{message}")]
pub struct DesktopCommandError {
    pub kind: DesktopErrorKind,
    pub code: DesktopErrorCode,
    pub message: String,
}

impl DesktopCommandError {
    pub fn runtime(code: DesktopErrorCode, message: impl Into<String>) -> Self {
        Self {
            kind: DesktopErrorKind::Runtime,
            code,
            message: message.into(),
        }
    }

    pub fn validation(code: DesktopErrorCode, message: impl Into<String>) -> Self {
        Self {
            kind: DesktopErrorKind::Validation,
            code,
            message: message.into(),
        }
    }

    #[allow(dead_code)]
    pub fn platform(code: DesktopErrorCode, message: impl Into<String>) -> Self {
        Self {
            kind: DesktopErrorKind::Platform,
            code,
            message: message.into(),
        }
    }

    pub fn io(code: DesktopErrorCode, message: impl Into<String>) -> Self {
        Self {
            kind: DesktopErrorKind::Io,
            code,
            message: message.into(),
        }
    }

    pub fn state(code: DesktopErrorCode, message: impl Into<String>) -> Self {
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

    #[error("{host}:{port} unavailable")]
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

pub fn process_error_code(error: &kiki_runtime::ProcessError) -> DesktopErrorCode {
    use kiki_runtime::ProcessError;
    match error {
        ProcessError::AppPaths { .. } => DesktopErrorCode::AppPaths,
        ProcessError::ProcessJobObject(_) => DesktopErrorCode::ProcessJobObject,
        ProcessError::ProcessLockPoisoned(_) => DesktopErrorCode::ProcessLockPoisoned,
        ProcessError::RioAlreadyRunning => DesktopErrorCode::RioAlreadyRunning,
        ProcessError::ProcessSpawn { .. } => DesktopErrorCode::ProcessSpawn,
        ProcessError::ProcessKill { .. } => DesktopErrorCode::ProcessKill,
        ProcessError::ProcessWait { .. } => DesktopErrorCode::ProcessWait,
        ProcessError::ProcessThreadSpawn { .. } => DesktopErrorCode::ProcessThreadSpawn,
    }
}

pub fn audio_error_code(error: &kiki_runtime::AudioError) -> DesktopErrorCode {
    use kiki_runtime::AudioError;
    match error {
        AudioError::InputDeviceNotFound(_) => DesktopErrorCode::AudioInputDeviceNotFound,
        AudioError::OutputDeviceNotFound(_) => DesktopErrorCode::AudioOutputDeviceNotFound,
        AudioError::NoDefaultInputDevice => DesktopErrorCode::AudioNoDefaultInputDevice,
        AudioError::NoDefaultOutputDevice => DesktopErrorCode::AudioNoDefaultOutputDevice,
        AudioError::UnsupportedOutputSampleFormat(_) => {
            DesktopErrorCode::AudioUnsupportedOutputSampleFormat
        }
        AudioError::Hardware(_) => DesktopErrorCode::AudioHardware,
        AudioError::Config(_) => DesktopErrorCode::AudioConfig,
        AudioError::Decode(_) => DesktopErrorCode::AudioDecode,
        AudioError::SfxIo { .. } => DesktopErrorCode::AudioSfxIo,
        AudioError::SfxLoad { .. } => DesktopErrorCode::AudioSfxLoad,
    }
}

pub fn settings_error_code(error: &kiki_runtime::SettingsError) -> DesktopErrorCode {
    use kiki_runtime::SettingsError;
    match error {
        SettingsError::Io { .. } => DesktopErrorCode::SettingsIo,
        SettingsError::Parse { .. } => DesktopErrorCode::SettingsParse,
        SettingsError::Deserialize { .. } => DesktopErrorCode::SettingsDeserialize,
        SettingsError::Serialize { .. } => DesktopErrorCode::SettingsSerialize,
        SettingsError::UnknownKey { .. } => DesktopErrorCode::UnknownSettingsKey,
        SettingsError::ValueParse { .. } => DesktopErrorCode::SettingsValueParse,
    }
}

pub fn runtime_error_code(error: &RuntimeError) -> DesktopErrorCode {
    match error {
        RuntimeError::Process(e) => process_error_code(e),
        RuntimeError::Audio(e) => audio_error_code(e),
        RuntimeError::Settings(e) => settings_error_code(e),
        RuntimeError::AppPaths { .. } => DesktopErrorCode::AppPaths,
        RuntimeError::ProcessJobObject(_) => DesktopErrorCode::ProcessJobObject,
        RuntimeError::ProcessLockPoisoned(_) => DesktopErrorCode::ProcessLockPoisoned,
        RuntimeError::RioAlreadyRunning => DesktopErrorCode::RioAlreadyRunning,
        RuntimeError::ProcessSpawn { .. } => DesktopErrorCode::ProcessSpawn,
        RuntimeError::ProcessKill { .. } => DesktopErrorCode::ProcessKill,
        RuntimeError::ProcessWait { .. } => DesktopErrorCode::ProcessWait,
        RuntimeError::ProcessThreadSpawn { .. } => DesktopErrorCode::ProcessThreadSpawn,
        RuntimeError::AudioInputDeviceNotFound(_) => DesktopErrorCode::AudioInputDeviceNotFound,
        RuntimeError::AudioOutputDeviceNotFound(_) => DesktopErrorCode::AudioOutputDeviceNotFound,
        RuntimeError::AudioNoDefaultInputDevice => DesktopErrorCode::AudioNoDefaultInputDevice,
        RuntimeError::AudioNoDefaultOutputDevice => DesktopErrorCode::AudioNoDefaultOutputDevice,
        RuntimeError::AudioUnsupportedOutputSampleFormat(_) => {
            DesktopErrorCode::AudioUnsupportedOutputSampleFormat
        }
        RuntimeError::AudioHardware(_) => DesktopErrorCode::AudioHardware,
        RuntimeError::AudioConfig(_) => DesktopErrorCode::AudioConfig,
        RuntimeError::AudioDecode(_) => DesktopErrorCode::AudioDecode,
        RuntimeError::AudioSfxIo { .. } => DesktopErrorCode::AudioSfxIo,
        RuntimeError::AudioSfxLoad { .. } => DesktopErrorCode::AudioSfxLoad,
        RuntimeError::SettingsIo { .. } => DesktopErrorCode::SettingsIo,
        RuntimeError::SettingsParse { .. } => DesktopErrorCode::SettingsParse,
        RuntimeError::SettingsDeserialize { .. } => DesktopErrorCode::SettingsDeserialize,
        RuntimeError::SettingsSerialize { .. } => DesktopErrorCode::SettingsSerialize,
        RuntimeError::InvalidAircraftId(_) => DesktopErrorCode::InvalidAircraftId,
        RuntimeError::RioAudio(_) => DesktopErrorCode::RioAudio,
        RuntimeError::MissingTokioRuntime => DesktopErrorCode::MissingTokioRuntime,
        RuntimeError::UnknownSettingsKey { .. } => DesktopErrorCode::UnknownSettingsKey,
        RuntimeError::SettingsValueParse { .. } => DesktopErrorCode::SettingsValueParse,
    }
}

pub fn wiring_error_code(error: &WiringError) -> DesktopErrorCode {
    match error {
        WiringError::Runtime(error) => runtime_error_code(error),
        WiringError::Core(_) => DesktopErrorCode::CoreError,
        WiringError::Speech(_) => DesktopErrorCode::SpeechError,
        WiringError::AppPaths { .. } => DesktopErrorCode::WiringAppPaths,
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
        let error = DesktopCommandError::validation(
            DesktopErrorCode::InvalidVoiceId,
            "Invalid voice ID: 'bad'",
        );
        let json = serde_json::to_value(&error).expect("serialize command error");

        assert_eq!(json["kind"], "validation");
        assert_eq!(json["code"], "invalid_voice_id");
        assert_eq!(json["message"], "Invalid voice ID: 'bad'");
    }

    #[test]
    fn platform_error_serializes_kind_and_code() {
        let error = DesktopCommandError::platform(
            DesktopErrorCode::PreviewBinaryNotFound,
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
        assert_eq!(
            runtime_error_code(&error),
            DesktopErrorCode::UnknownSettingsKey
        );
    }

    #[test]
    fn settings_value_parse_error_maps_to_specific_code() {
        let error = RuntimeError::SettingsValueParse {
            key: "audio.volume".to_string(),
            message: "not a number".to_string(),
        };
        assert_eq!(
            runtime_error_code(&error),
            DesktopErrorCode::SettingsValueParse
        );
    }

    /// Contract test: pins the exact 3-key JSON shape the frontend expects.
    /// See desktop/src/__tests__/invoke.test.ts — "error payload contract".
    #[test]
    fn serialization_produces_exact_contract_shape() {
        let error = DesktopCommandError::runtime(
            DesktopErrorCode::RioAlreadyRunning,
            "rio already running",
        );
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

    #[test]
    fn every_error_code_serializes_to_expected_wire_string() {
        let expected: Vec<(DesktopErrorCode, &str)> = vec![
            (DesktopErrorCode::AppPaths, "app_paths"),
            (DesktopErrorCode::ProcessJobObject, "process_job_object"),
            (
                DesktopErrorCode::ProcessLockPoisoned,
                "process_lock_poisoned",
            ),
            (DesktopErrorCode::RioAlreadyRunning, "rio_already_running"),
            (DesktopErrorCode::ProcessSpawn, "process_spawn"),
            (DesktopErrorCode::ProcessKill, "process_kill"),
            (DesktopErrorCode::ProcessWait, "process_wait"),
            (DesktopErrorCode::ProcessThreadSpawn, "process_thread_spawn"),
            (
                DesktopErrorCode::AudioInputDeviceNotFound,
                "audio_input_device_not_found",
            ),
            (
                DesktopErrorCode::AudioOutputDeviceNotFound,
                "audio_output_device_not_found",
            ),
            (
                DesktopErrorCode::AudioNoDefaultInputDevice,
                "audio_no_default_input_device",
            ),
            (
                DesktopErrorCode::AudioNoDefaultOutputDevice,
                "audio_no_default_output_device",
            ),
            (
                DesktopErrorCode::AudioUnsupportedOutputSampleFormat,
                "audio_unsupported_output_sample_format",
            ),
            (DesktopErrorCode::AudioHardware, "audio_hardware"),
            (DesktopErrorCode::AudioConfig, "audio_config"),
            (DesktopErrorCode::AudioDecode, "audio_decode"),
            (DesktopErrorCode::AudioSfxIo, "audio_sfx_io"),
            (DesktopErrorCode::AudioSfxLoad, "audio_sfx_load"),
            (DesktopErrorCode::SettingsIo, "settings_io"),
            (DesktopErrorCode::SettingsParse, "settings_parse"),
            (
                DesktopErrorCode::SettingsDeserialize,
                "settings_deserialize",
            ),
            (DesktopErrorCode::SettingsSerialize, "settings_serialize"),
            (DesktopErrorCode::InvalidAircraftId, "invalid_aircraft_id"),
            (DesktopErrorCode::RioAudio, "rio_audio"),
            (
                DesktopErrorCode::MissingTokioRuntime,
                "missing_tokio_runtime",
            ),
            (DesktopErrorCode::UnknownSettingsKey, "unknown_settings_key"),
            (DesktopErrorCode::SettingsValueParse, "settings_value_parse"),
            (DesktopErrorCode::CoreError, "core_error"),
            (DesktopErrorCode::SpeechError, "speech_error"),
            (DesktopErrorCode::WiringAppPaths, "wiring_app_paths"),
            (DesktopErrorCode::InvalidVoiceId, "invalid_voice_id"),
            (
                DesktopErrorCode::VoiceSampleNotFound,
                "voice_sample_not_found",
            ),
            (DesktopErrorCode::VoiceSampleOpen, "voice_sample_open"),
            (DesktopErrorCode::EmptyVoiceId, "empty_voice_id"),
            (DesktopErrorCode::StartAudioCapture, "start_audio_capture"),
            (DesktopErrorCode::SetOutputDevice, "set_output_device"),
            (DesktopErrorCode::ReloadSoundEffects, "reload_sound_effects"),
            (DesktopErrorCode::InvalidAudioLane, "invalid_audio_lane"),
            (DesktopErrorCode::CoreEmbedded, "core_embedded"),
            (DesktopErrorCode::CoreShutdownSignal, "core_shutdown_signal"),
            (DesktopErrorCode::UnknownAircraft, "unknown_aircraft"),
            (
                DesktopErrorCode::PttChannelAlreadyActive,
                "ptt_channel_already_active",
            ),
            (DesktopErrorCode::ResolveAppPaths, "resolve_app_paths"),
            (
                DesktopErrorCode::ReadSessionLogsDir,
                "read_session_logs_dir",
            ),
            (DesktopErrorCode::SpawnPreviewDev, "spawn_preview_dev"),
            (DesktopErrorCode::SpawnPreviewExe, "spawn_preview_exe"),
            (
                DesktopErrorCode::PreviewBinaryNotFound,
                "preview_binary_not_found",
            ),
            (
                DesktopErrorCode::PreviewParentDirectoryUnavailable,
                "preview_parent_directory_unavailable",
            ),
            (
                DesktopErrorCode::PreviewCurrentExecutableUnavailable,
                "preview_current_executable_unavailable",
            ),
            (DesktopErrorCode::KillPreview, "kill_preview"),
            (DesktopErrorCode::SendVrSettings, "send_vr_settings"),
            (
                DesktopErrorCode::VrOverlayNotSupported,
                "vr_overlay_not_supported",
            ),
            (DesktopErrorCode::TestSessionOwned, "test_session_owned"),
            (
                DesktopErrorCode::StartTestRecognition,
                "start_test_recognition",
            ),
            (
                DesktopErrorCode::NoActiveTestSession,
                "no_active_test_session",
            ),
            (
                DesktopErrorCode::VoskRecognitionNotAvailable,
                "vosk_recognition_not_available",
            ),
            (DesktopErrorCode::InvalidFixtureName, "invalid_fixture_name"),
            (DesktopErrorCode::FixtureNotFound, "fixture_not_found"),
            (DesktopErrorCode::StatWav, "stat_wav"),
            (
                DesktopErrorCode::WavFixtureTooLarge,
                "wav_fixture_too_large",
            ),
            (DesktopErrorCode::ReadWav, "read_wav"),
            (DesktopErrorCode::WavFileTooSmall, "wav_file_too_small"),
            (DesktopErrorCode::InvalidWavHeader, "invalid_wav_header"),
            (
                DesktopErrorCode::UnknownConfigurationKey,
                "unknown_configuration_key",
            ),
            (DesktopErrorCode::NotEnvironmentKey, "not_environment_key"),
            (DesktopErrorCode::MissingEnvMapping, "missing_env_mapping"),
            (DesktopErrorCode::ReadEnvFile, "read_env_file"),
            (DesktopErrorCode::MaskSecret, "mask_secret"),
            (DesktopErrorCode::InvalidEnvValue, "invalid_env_value"),
            (
                DesktopErrorCode::CreateAppDirectories,
                "create_app_directories",
            ),
            (DesktopErrorCode::WriteEnvFile, "write_env_file"),
            (DesktopErrorCode::ReadEnv, "read_env"),
        ];

        assert_eq!(
            expected.len(),
            72,
            "must cover all DesktopErrorCode variants"
        );

        for (variant, wire_string) in &expected {
            let json = serde_json::to_value(variant).expect("serialize");
            assert_eq!(json, *wire_string, "wire format mismatch for {variant:?}");
        }
    }

    #[test]
    fn process_error_codes_serialize_to_expected_wire_strings() {
        let expected: Vec<(DesktopErrorCode, &str)> = vec![
            (DesktopErrorCode::AppPaths, "app_paths"),
            (DesktopErrorCode::ProcessJobObject, "process_job_object"),
            (
                DesktopErrorCode::ProcessLockPoisoned,
                "process_lock_poisoned",
            ),
            (DesktopErrorCode::RioAlreadyRunning, "rio_already_running"),
            (DesktopErrorCode::ProcessSpawn, "process_spawn"),
            (DesktopErrorCode::ProcessKill, "process_kill"),
            (DesktopErrorCode::ProcessWait, "process_wait"),
            (DesktopErrorCode::ProcessThreadSpawn, "process_thread_spawn"),
        ];

        for (variant, wire_string) in &expected {
            let json = serde_json::to_value(variant).expect("serialize");
            assert_eq!(json, *wire_string, "wire format mismatch for {variant:?}");
        }
    }

    #[test]
    fn audio_error_codes_serialize_to_expected_wire_strings() {
        let expected: Vec<(DesktopErrorCode, &str)> = vec![
            (
                DesktopErrorCode::AudioInputDeviceNotFound,
                "audio_input_device_not_found",
            ),
            (
                DesktopErrorCode::AudioOutputDeviceNotFound,
                "audio_output_device_not_found",
            ),
            (
                DesktopErrorCode::AudioNoDefaultInputDevice,
                "audio_no_default_input_device",
            ),
            (
                DesktopErrorCode::AudioNoDefaultOutputDevice,
                "audio_no_default_output_device",
            ),
            (
                DesktopErrorCode::AudioUnsupportedOutputSampleFormat,
                "audio_unsupported_output_sample_format",
            ),
            (DesktopErrorCode::AudioHardware, "audio_hardware"),
            (DesktopErrorCode::AudioConfig, "audio_config"),
            (DesktopErrorCode::AudioDecode, "audio_decode"),
            (DesktopErrorCode::AudioSfxIo, "audio_sfx_io"),
            (DesktopErrorCode::AudioSfxLoad, "audio_sfx_load"),
        ];

        for (variant, wire_string) in &expected {
            let json = serde_json::to_value(variant).expect("serialize");
            assert_eq!(json, *wire_string, "wire format mismatch for {variant:?}");
        }
    }

    #[test]
    fn settings_error_codes_serialize_to_expected_wire_strings() {
        let expected: Vec<(DesktopErrorCode, &str)> = vec![
            (DesktopErrorCode::SettingsIo, "settings_io"),
            (DesktopErrorCode::SettingsParse, "settings_parse"),
            (
                DesktopErrorCode::SettingsDeserialize,
                "settings_deserialize",
            ),
            (DesktopErrorCode::SettingsSerialize, "settings_serialize"),
            (DesktopErrorCode::UnknownSettingsKey, "unknown_settings_key"),
            (DesktopErrorCode::SettingsValueParse, "settings_value_parse"),
        ];

        for (variant, wire_string) in &expected {
            let json = serde_json::to_value(variant).expect("serialize");
            assert_eq!(json, *wire_string, "wire format mismatch for {variant:?}");
        }
    }
}
