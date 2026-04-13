/// Configuration registry mapping dot-notation keys to storage locations.
///
/// This module provides a centralized inventory of all configuration keys used by the system,
/// including environment variables and settings file entries. It enables:
/// - Key lookup by dot-notation (e.g., "xai.api-key")
/// - Type and range validation for values
/// - Secret masking for sensitive data
/// - Complete key enumeration for CLI and UI tools
use std::path::Path;

use crate::error::CoreError;

/// Enum representing the storage location of a configuration key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigFile {
    /// Environment variable (e.g., XAI_API_KEY)
    Env,
    /// Settings JSON file (e.g., settings.json)
    Settings,
}

/// Precise type-and-range specification for a configuration value.
///
/// Ranges on Float and Int variants are *soft UX limits* — they are
/// validated for user-provided values at the CLI/UI boundary as well as
/// during load/save clamping. They originate from the VrSettings /
/// AudioSettings doc-comment contracts and are NOT hard safety constraints.
#[derive(Debug, Clone, PartialEq)]
pub enum FieldSpec {
    /// Free-form UTF-8 string.
    String,
    /// Floating-point value with inclusive \[min, max\] bounds.
    /// Uses f64 so kiki-core doesn't couple to any downstream f32 representation.
    Float { min: f64, max: f64 },
    /// Boolean value (true/false).
    Bool,
    /// Unsigned integer with inclusive \[min, max\] bounds.
    /// Covers u8/u16/u32/u64 downstream storage.
    Int { min: u64, max: u64 },
    /// Enumerated string — value must be one of the listed variants.
    Enum { variants: &'static [&'static str] },
}

impl FieldSpec {
    /// Returns a human-readable type label for UI display.
    pub fn type_label(&self) -> &'static str {
        match self {
            FieldSpec::String => "string",
            FieldSpec::Float { .. } => "float",
            FieldSpec::Bool => "bool",
            FieldSpec::Int { .. } => "int",
            FieldSpec::Enum { .. } => "enum",
        }
    }
}

/// A configuration key with metadata for validation and storage.
#[derive(Debug, Clone)]
pub struct ConfigKey {
    /// Dot-notation key (e.g., "xai.api-key")
    pub key: &'static str,
    /// Storage location (Env or Settings)
    pub file: ConfigFile,
    /// Type and range specification
    pub spec: FieldSpec,
    /// Whether this key contains sensitive data (API keys, secrets)
    pub secret: bool,
    /// Human-readable description
    pub description: &'static str,
    /// Default value for this key (if applicable)
    pub default_value: Option<&'static str>,
    /// Environment variable name (only for ConfigFile::Env keys).
    pub env_var: Option<&'static str>,
}

/// Valid anchor zone positions for VR widget placement (3×3 grid).
const VALID_ANCHORS: &[&str] = &[
    "top-left",
    "top-center",
    "top-right",
    "middle-left",
    "center",
    "middle-right",
    "bottom-left",
    "bottom-center",
    "bottom-right",
];

/// Complete inventory of all configuration keys (38 total).
/// - 6 environment variable keys (1 secret, 4 advanced, 1 speech path)
/// - 32 settings file keys (includes xAI model/voice preferences)
pub const CONFIG_KEYS: &[ConfigKey] = &[
    // ===== ENVIRONMENT SECRETS (1) =====
    ConfigKey {
        key: "xai.api-key",
        file: ConfigFile::Env,
        spec: FieldSpec::String,
        secret: true,
        description: "xAI Grok API key (XAI_API_KEY)",
        default_value: None,
        env_var: Some("XAI_API_KEY"),
    },
    // ===== SETTINGS xAI PREFERENCES (2) =====
    ConfigKey {
        key: "xai.model",
        file: ConfigFile::Settings,
        spec: FieldSpec::String,
        secret: false,
        description: "xAI model name (e.g., 'grok-2-realtime')",
        default_value: None,
        env_var: None,
    },
    ConfigKey {
        key: "xai.voice",
        file: ConfigFile::Settings,
        spec: FieldSpec::String,
        secret: false,
        description: "xAI voice ID (e.g., 'Sal', 'Ara')",
        default_value: None,
        env_var: None,
    },
    // ===== ENVIRONMENT ADVANCED (4) =====
    ConfigKey {
        key: "rio.ws-port",
        file: ConfigFile::Env,
        spec: FieldSpec::Int { min: 1, max: 65535 },
        secret: false,
        description: "Rio WS server port (RIO_WS_PORT, default 7210)",
        default_value: Some("7210"),
        env_var: Some("RIO_WS_PORT"),
    },
    ConfigKey {
        key: "rio.audio-port",
        file: ConfigFile::Env,
        spec: FieldSpec::Int { min: 1, max: 65535 },
        secret: false,
        description: "Audio WS server port (AUDIO_WS_PORT, default 8080)",
        default_value: Some("8080"),
        env_var: Some("AUDIO_WS_PORT"),
    },
    ConfigKey {
        key: "core.ws-url",
        file: ConfigFile::Env,
        spec: FieldSpec::String,
        secret: false,
        description: "Core WS URL (CORE_WS_URL, default ws://127.0.0.1:7200)",
        default_value: Some("ws://127.0.0.1:7200"),
        env_var: Some("CORE_WS_URL"),
    },
    ConfigKey {
        key: "core.audio-ws-port",
        file: ConfigFile::Env,
        spec: FieldSpec::Int { min: 1, max: 65535 },
        secret: false,
        description: "Core Audio WS port (CORE_AUDIO_WS_PORT, default 7202)",
        default_value: Some("7202"),
        env_var: Some("CORE_AUDIO_WS_PORT"),
    },
    // ===== SETTINGS AUDIO (7) =====
    ConfigKey {
        key: "audio.input-device",
        file: ConfigFile::Settings,
        spec: FieldSpec::String,
        secret: false,
        description: "Audio input device name (AudioSettings.input_device)",
        default_value: None,
        env_var: None,
    },
    ConfigKey {
        key: "audio.output-device",
        file: ConfigFile::Settings,
        spec: FieldSpec::String,
        secret: false,
        description: "Audio output device name (AudioSettings.output_device)",
        default_value: None,
        env_var: None,
    },
    ConfigKey {
        key: "audio.input-volume",
        file: ConfigFile::Settings,
        spec: FieldSpec::Float { min: 0.0, max: 1.0 },
        secret: false,
        description: "Audio input volume (0.0-1.0, AudioSettings.input_volume)",
        default_value: None,
        env_var: None,
    },
    ConfigKey {
        key: "audio.output-volume",
        file: ConfigFile::Settings,
        spec: FieldSpec::Float { min: 0.0, max: 1.0 },
        secret: false,
        description: "Audio output volume (0.0-1.0, AudioSettings.output_volume)",
        default_value: None,
        env_var: None,
    },
    ConfigKey {
        key: "audio.rio-volume",
        file: ConfigFile::Settings,
        spec: FieldSpec::Float { min: 0.0, max: 1.0 },
        secret: false,
        description: "Rio voice volume (0.0-1.0, AudioSettings.rio_volume)",
        default_value: None,
        env_var: None,
    },
    ConfigKey {
        key: "audio.sfx-volume",
        file: ConfigFile::Settings,
        spec: FieldSpec::Float { min: 0.0, max: 1.0 },
        secret: false,
        description: "Sound effects volume (0.0-1.0, AudioSettings.sfx_volume)",
        default_value: None,
        env_var: None,
    },
    ConfigKey {
        key: "audio.system-volume",
        file: ConfigFile::Settings,
        spec: FieldSpec::Float { min: 0.0, max: 1.0 },
        secret: false,
        description: "System sounds volume (0.0-1.0, AudioSettings.system_volume)",
        default_value: None,
        env_var: None,
    },
    // ===== SETTINGS DCS (3) =====
    ConfigKey {
        key: "dcs.install-path",
        file: ConfigFile::Settings,
        spec: FieldSpec::String,
        secret: false,
        description: "DCS World installation path (DcsSettings.install_path)",
        default_value: None,
        env_var: None,
    },
    ConfigKey {
        key: "dcs.saved-games-path",
        file: ConfigFile::Settings,
        spec: FieldSpec::String,
        secret: false,
        description: "DCS saved games path (DcsSettings.saved_games_path)",
        default_value: None,
        env_var: None,
    },
    ConfigKey {
        key: "dcs.auto-detect",
        file: ConfigFile::Settings,
        spec: FieldSpec::Bool,
        secret: false,
        description: "Auto-detect DCS paths (DcsSettings.auto_detect)",
        default_value: None,
        env_var: None,
    },
    // ===== SETTINGS SERVICES (2) =====
    ConfigKey {
        key: "services.auto-start",
        file: ConfigFile::Settings,
        spec: FieldSpec::Bool,
        secret: false,
        description: "Auto-start services on app launch (ServiceSettings.auto_start)",
        default_value: None,
        env_var: None,
    },
    ConfigKey {
        key: "services.start-on-boot",
        file: ConfigFile::Settings,
        spec: FieldSpec::Bool,
        secret: false,
        description: "Start services on system boot (ServiceSettings.start_on_boot)",
        default_value: None,
        env_var: None,
    },
    // ===== ENVIRONMENT SPEECH PATH (1) =====
    ConfigKey {
        key: "speech.vosk-model-path",
        file: ConfigFile::Env,
        spec: FieldSpec::String,
        secret: false,
        description: "Path to Vosk speech model directory (VOSK_MODEL_PATH)",
        default_value: Some("third_party/vosk-model-small-en-us-0.15"),
        env_var: Some("VOSK_MODEL_PATH"),
    },
    // ===== SETTINGS SPEECH (2) =====
    ConfigKey {
        key: "speech.recognition-confidence-threshold",
        file: ConfigFile::Settings,
        spec: FieldSpec::Float { min: 0.0, max: 1.0 },
        secret: false,
        description: "Minimum Vosk confidence for local recognition dispatch (0.0-1.0)",
        default_value: Some("0.3"),
        env_var: None,
    },
    ConfigKey {
        key: "speech.session-timeout",
        file: ConfigFile::Settings,
        spec: FieldSpec::Int { min: 5, max: 120 },
        secret: false,
        description: "Speech session inactivity timeout in seconds (5-120)",
        default_value: Some("20"),
        env_var: None,
    },
    // ===== SETTINGS VR (16) =====
    // Ranges sourced from kiki-vr/src/vr_settings.rs doc comments.
    // These are soft UX limits, not hard safety constraints.
    ConfigKey {
        key: "vr.safe-zone-deg",
        file: ConfigFile::Settings,
        spec: FieldSpec::Float {
            min: 0.0,
            max: 20.0,
        },
        secret: false,
        description: "VR overlay safe-zone span in degrees (VrSettings.safe_zone_deg)",
        default_value: Some("5.0"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.cylinder-radius",
        file: ConfigFile::Settings,
        spec: FieldSpec::Float { min: 0.5, max: 3.5 },
        secret: false,
        description: "VR cylinder radius in metres (VrSettings.cylinder_radius_m)",
        default_value: Some("1.5"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.cylinder-vertical-offset",
        file: ConfigFile::Settings,
        spec: FieldSpec::Float {
            min: -1.2,
            max: 1.2,
        },
        secret: false,
        description:
            "VR cylinder vertical offset in metres (VrSettings.cylinder_vertical_offset_m)",
        default_value: Some("0.0"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.theme-preset",
        file: ConfigFile::Settings,
        // Both "high-contrast" (canonical) and "high_contrast" (kiki-vr compositor
        // also accepts the underscore form) are valid.
        spec: FieldSpec::Enum {
            variants: &["dark", "cockpit", "high-contrast", "high_contrast"],
        },
        secret: false,
        description: "VR theme preset: dark, cockpit, high-contrast (VrSettings.theme_preset)",
        default_value: Some("dark"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.subtitle.enabled",
        file: ConfigFile::Settings,
        spec: FieldSpec::Bool,
        secret: false,
        description: "Enable subtitle widget zone (VrSettings.subtitle.enabled)",
        default_value: Some("true"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.subtitle.anchor",
        file: ConfigFile::Settings,
        spec: FieldSpec::Enum {
            variants: VALID_ANCHORS,
        },
        secret: false,
        description: "Subtitle widget anchor zone (VrSettings.subtitle.anchor)",
        default_value: Some("bottom-center"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.subtitle.max-stack",
        file: ConfigFile::Settings,
        spec: FieldSpec::Int { min: 1, max: 8 },
        secret: false,
        description: "Max stacked subtitle widgets (VrSettings.subtitle.max_stack)",
        default_value: Some("1"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.subtitle.dismiss-ms",
        file: ConfigFile::Settings,
        spec: FieldSpec::Int { min: 0, max: 60000 },
        secret: false,
        description: "Subtitle auto-dismiss timer in ms, 0=sticky (VrSettings.subtitle.dismiss_ms)",
        default_value: Some("5000"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.comms.enabled",
        file: ConfigFile::Settings,
        spec: FieldSpec::Bool,
        secret: false,
        description: "Enable comms-card widget zone (VrSettings.comms_card.enabled)",
        default_value: Some("true"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.comms.anchor",
        file: ConfigFile::Settings,
        spec: FieldSpec::Enum {
            variants: VALID_ANCHORS,
        },
        secret: false,
        description: "Comms-card widget anchor zone (VrSettings.comms_card.anchor)",
        default_value: Some("bottom-left"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.comms.max-stack",
        file: ConfigFile::Settings,
        spec: FieldSpec::Int { min: 1, max: 8 },
        secret: false,
        description: "Max stacked comms-card widgets (VrSettings.comms_card.max_stack)",
        default_value: Some("2"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.comms.dismiss-ms",
        file: ConfigFile::Settings,
        spec: FieldSpec::Int { min: 0, max: 60000 },
        secret: false,
        description:
            "Comms-card auto-dismiss timer in ms, 0=sticky (VrSettings.comms_card.dismiss_ms)",
        default_value: Some("8000"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.checklist.enabled",
        file: ConfigFile::Settings,
        spec: FieldSpec::Bool,
        secret: false,
        description: "Enable checklist widget zone (VrSettings.checklist.enabled)",
        default_value: Some("true"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.checklist.anchor",
        file: ConfigFile::Settings,
        spec: FieldSpec::Enum {
            variants: VALID_ANCHORS,
        },
        secret: false,
        description: "Checklist widget anchor zone (VrSettings.checklist.anchor)",
        default_value: Some("middle-right"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.checklist.max-stack",
        file: ConfigFile::Settings,
        spec: FieldSpec::Int { min: 1, max: 8 },
        secret: false,
        description: "Max stacked checklist widgets (VrSettings.checklist.max_stack)",
        default_value: Some("1"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.checklist.dismiss-ms",
        file: ConfigFile::Settings,
        spec: FieldSpec::Int { min: 0, max: 60000 },
        secret: false,
        description:
            "Checklist auto-dismiss timer in ms, 0=sticky (VrSettings.checklist.dismiss_ms)",
        default_value: Some("0"),
        env_var: None,
    },
];

/// Map a dot-notation key to its environment variable name.
///
/// Returns `None` for settings keys (they don't have env var names).
/// Delegates to the `env_var` field on the descriptor — single source of truth.
pub fn dot_key_to_env_var(dot_key: &str) -> Option<&'static str> {
    find_key(dot_key).and_then(|k| k.env_var)
}

/// Find a configuration key by dot-notation.
pub fn find_key(key: &str) -> Option<&'static ConfigKey> {
    CONFIG_KEYS.iter().find(|k| k.key == key)
}

/// Get all configuration keys.
pub fn all_keys() -> &'static [ConfigKey] {
    CONFIG_KEYS
}

/// Validate a configuration value against its FieldSpec.
///
/// Returns `Ok(())` if the value parses and falls within the spec's range.
/// Returns `Err(CoreError)` if the key is unknown or the value fails validation.
pub fn validate_value(key: &str, value: &str) -> Result<(), CoreError> {
    let config_key = find_key(key).ok_or_else(|| CoreError::ConfigUnknownKey(key.to_string()))?;
    validate_against_spec(key, value, &config_key.spec)
}

/// Validate a raw string against a FieldSpec (standalone, key-independent).
pub fn validate_against_spec(key: &str, value: &str, spec: &FieldSpec) -> Result<(), CoreError> {
    match spec {
        FieldSpec::String => Ok(()),
        FieldSpec::Float { min, max } => {
            let parsed = value
                .parse::<f64>()
                .map_err(|_| CoreError::ConfigInvalidValue {
                    key: key.to_string(),
                    message: format!("invalid float: {value}"),
                })?;
            if !parsed.is_finite() {
                return Err(CoreError::ConfigInvalidValue {
                    key: key.to_string(),
                    message: format!("expected finite float, got: {value}"),
                });
            }
            if parsed < *min || parsed > *max {
                return Err(CoreError::ConfigInvalidValue {
                    key: key.to_string(),
                    message: format!("{value} out of range [{min}, {max}]"),
                });
            }
            Ok(())
        }
        FieldSpec::Bool => match value.to_lowercase().as_str() {
            "true" | "false" => Ok(()),
            _ => Err(CoreError::ConfigInvalidValue {
                key: key.to_string(),
                message: format!("invalid bool: {value} (expected 'true' or 'false')"),
            }),
        },
        FieldSpec::Int { min, max } => {
            let parsed = value
                .parse::<u64>()
                .map_err(|_| CoreError::ConfigInvalidValue {
                    key: key.to_string(),
                    message: format!("invalid unsigned integer: {value}"),
                })?;
            if parsed < *min || parsed > *max {
                return Err(CoreError::ConfigInvalidValue {
                    key: key.to_string(),
                    message: format!("{value} out of range [{min}, {max}]"),
                });
            }
            Ok(())
        }
        FieldSpec::Enum { variants } => {
            if variants.contains(&value) {
                Ok(())
            } else {
                Err(CoreError::ConfigInvalidValue {
                    key: key.to_string(),
                    message: format!(
                        "invalid value '{value}'; expected one of: {}",
                        variants.join(", ")
                    ),
                })
            }
        }
    }
}

const DEFAULT_VOSK_MODEL_PATH: &str = "third_party/vosk-model-small-en-us-0.15";

/// Resolve the Vosk model path, reading process env, then .env file, then default.
///
/// Precedence: process environment → .env file → descriptor default_value.
/// The env var name is derived from the `ConfigKey.env_var` field for
/// `speech.vosk-model-path` so the registry remains the single source of truth.
pub fn resolve_vosk_model_path(env_file: &Path) -> String {
    let desc = find_key("speech.vosk-model-path");
    let env_var = desc.and_then(|k| k.env_var).unwrap_or("VOSK_MODEL_PATH");

    // 1. Process environment takes precedence
    if let Ok(path) = std::env::var(env_var) {
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    // 2. .env file value (fixes #126)
    if let Ok(Some(path)) = crate::dotenv::get_env_value(env_file, env_var) {
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    // 3. Default value from descriptor
    desc.and_then(|k| k.default_value)
        .unwrap_or(DEFAULT_VOSK_MODEL_PATH)
        .to_string()
}

/// Mask a secret value for safe logging/display.
///
/// Shows first 3 and last 3 characters, masks middle with `***`.
/// Non-secret values are returned unchanged.
pub fn mask_secret(key: &str, value: &str) -> Result<String, CoreError> {
    let config_key = find_key(key).ok_or_else(|| CoreError::ConfigUnknownKey(key.to_string()))?;

    if !config_key.secret {
        return Ok(value.to_string());
    }

    if value.len() <= 6 {
        return Ok("***".to_string());
    }

    let first_3 = &value[..3];
    let last_3 = &value[value.len() - 3..];
    Ok(format!("{first_3}***{last_3}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RAII guard that saves, clears, and restores a process env var.
    struct EnvVarGuard {
        key: &'static str,
        previous: Option<std::ffi::OsString>,
    }

    impl EnvVarGuard {
        fn unset(key: &'static str) -> Self {
            let previous = std::env::var_os(key);
            // SAFETY: The only test that uses this guard is marked
            // #[serial_test::serial], so no other test in this crate
            // can run concurrently.  The kiki-core test binary is the
            // only binary that exercises resolve_vosk_model_path, and
            // serial_test serialises all tests sharing the same key.
            unsafe { std::env::remove_var(key) };
            Self { key, previous }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            if let Some(value) = &self.previous {
                // SAFETY: Same invariant as EnvVarGuard::unset — the
                // calling test is #[serial_test::serial], preventing
                // concurrent env access within this test binary.
                unsafe { std::env::set_var(self.key, value) };
            }
        }
    }

    #[test]
    fn test_config_keys_count() {
        assert_eq!(CONFIG_KEYS.len(), 38, "Should have exactly 38 keys");
    }

    #[test]
    fn test_find_key_exists() {
        let key = find_key("xai.api-key");
        assert!(key.is_some());
        assert_eq!(key.unwrap().key, "xai.api-key");
        assert!(key.unwrap().secret);
    }

    #[test]
    fn test_find_key_not_found() {
        let key = find_key("nonexistent.key");
        assert!(key.is_none());
    }

    #[test]
    fn test_all_keys_returns_all() {
        let keys = all_keys();
        assert_eq!(keys.len(), 38);
        assert!(keys.iter().any(|k| k.key == "xai.api-key"));
        assert!(keys.iter().any(|k| k.key == "audio.input-volume"));
        assert!(keys.iter().any(|k| k.key == "audio.rio-volume"));
        assert!(keys.iter().any(|k| k.key == "audio.sfx-volume"));
        assert!(keys.iter().any(|k| k.key == "audio.system-volume"));
        assert!(keys.iter().any(|k| k.key == "services.start-on-boot"));
    }

    #[test]
    fn test_validate_value_string() {
        assert!(validate_value("xai.model", "grok-2").is_ok());
        assert!(validate_value("xai.model", "").is_ok());
    }

    #[test]
    fn test_validate_value_float_in_range() {
        assert!(validate_value("audio.input-volume", "0.5").is_ok());
        assert!(validate_value("audio.input-volume", "1.0").is_ok());
        assert!(validate_value("audio.input-volume", "0.0").is_ok());
    }

    #[test]
    fn test_validate_value_float_out_of_range() {
        assert!(validate_value("audio.input-volume", "1.5").is_err());
        assert!(validate_value("audio.input-volume", "-0.1").is_err());
    }

    #[test]
    fn test_validate_value_float_invalid() {
        assert!(validate_value("audio.input-volume", "invalid").is_err());
    }

    #[test]
    fn test_validate_value_float_non_finite() {
        assert!(validate_value("audio.input-volume", "NaN").is_err());
        assert!(validate_value("audio.input-volume", "inf").is_err());
        assert!(validate_value("audio.input-volume", "-inf").is_err());
    }

    #[test]
    fn test_validate_value_bool() {
        assert!(validate_value("dcs.auto-detect", "true").is_ok());
        assert!(validate_value("dcs.auto-detect", "false").is_ok());
        assert!(validate_value("dcs.auto-detect", "True").is_ok());
        assert!(validate_value("dcs.auto-detect", "FALSE").is_ok());
        assert!(validate_value("dcs.auto-detect", "yes").is_err());
        assert!(validate_value("dcs.auto-detect", "1").is_err());
    }

    #[test]
    fn test_validate_value_int() {
        assert!(validate_value("rio.ws-port", "7210").is_ok());
        assert!(validate_value("rio.ws-port", "8080").is_ok());
        assert!(validate_value("rio.ws-port", "1").is_ok());
        assert!(validate_value("rio.ws-port", "65535").is_ok());
    }

    #[test]
    fn test_validate_value_int_out_of_range() {
        assert!(validate_value("rio.ws-port", "0").is_err());
        assert!(validate_value("rio.ws-port", "65536").is_err());
        assert!(validate_value("rio.ws-port", "-1").is_err());
    }

    #[test]
    fn test_validate_value_int_invalid() {
        assert!(validate_value("rio.ws-port", "invalid").is_err());
        assert!(validate_value("rio.ws-port", "7.5").is_err());
    }

    #[test]
    fn test_validate_value_enum() {
        assert!(validate_value("vr.theme-preset", "dark").is_ok());
        assert!(validate_value("vr.theme-preset", "cockpit").is_ok());
        assert!(validate_value("vr.theme-preset", "high-contrast").is_ok());
        // Compositor also accepts underscore form (theme.rs:147)
        assert!(validate_value("vr.theme-preset", "high_contrast").is_ok());
        assert!(validate_value("vr.theme-preset", "neon").is_err());
    }

    #[test]
    fn test_validate_value_enum_anchors() {
        assert!(validate_value("vr.subtitle.anchor", "bottom-center").is_ok());
        assert!(validate_value("vr.subtitle.anchor", "top-left").is_ok());
        assert!(validate_value("vr.subtitle.anchor", "nowhere").is_err());
    }

    #[test]
    fn test_validate_value_unknown_key() {
        let result = validate_value("unknown.key", "value");
        assert!(matches!(result, Err(CoreError::ConfigUnknownKey(_))));
    }

    #[test]
    fn test_validate_value_vr_float_ranges() {
        assert!(validate_value("vr.safe-zone-deg", "10.0").is_ok());
        assert!(validate_value("vr.safe-zone-deg", "0.0").is_ok());
        assert!(validate_value("vr.safe-zone-deg", "20.0").is_ok());
        assert!(validate_value("vr.safe-zone-deg", "21.0").is_err());
        assert!(validate_value("vr.safe-zone-deg", "-1.0").is_err());

        assert!(validate_value("vr.cylinder-radius", "0.5").is_ok());
        assert!(validate_value("vr.cylinder-radius", "3.5").is_ok());
        assert!(validate_value("vr.cylinder-radius", "0.4").is_err());
        assert!(validate_value("vr.cylinder-radius", "3.6").is_err());
    }

    #[test]
    fn test_validate_value_vr_int_ranges() {
        assert!(validate_value("vr.subtitle.max-stack", "1").is_ok());
        assert!(validate_value("vr.subtitle.max-stack", "8").is_ok());
        assert!(validate_value("vr.subtitle.max-stack", "0").is_err());
        assert!(validate_value("vr.subtitle.max-stack", "9").is_err());

        assert!(validate_value("vr.subtitle.dismiss-ms", "0").is_ok());
        assert!(validate_value("vr.subtitle.dismiss-ms", "60000").is_ok());
        assert!(validate_value("vr.subtitle.dismiss-ms", "60001").is_err());
    }

    #[test]
    fn test_validate_value_speech_ranges() {
        assert!(validate_value("speech.session-timeout", "5").is_ok());
        assert!(validate_value("speech.session-timeout", "120").is_ok());
        assert!(validate_value("speech.session-timeout", "4").is_err());
        assert!(validate_value("speech.session-timeout", "121").is_err());

        assert!(validate_value("speech.recognition-confidence-threshold", "0.3").is_ok());
        assert!(validate_value("speech.recognition-confidence-threshold", "1.1").is_err());
    }

    #[test]
    fn test_mask_secret_api_key() {
        let masked = mask_secret("xai.api-key", "sk-1234567890abcdef").unwrap();
        assert_eq!(masked, "sk-***def");
    }

    #[test]
    fn test_mask_secret_short_value() {
        let masked = mask_secret("xai.api-key", "short").unwrap();
        assert_eq!(masked, "***");
    }

    #[test]
    fn test_mask_secret_non_secret_key() {
        let unmasked = mask_secret("xai.model", "grok-2").unwrap();
        assert_eq!(unmasked, "grok-2");
    }

    #[test]
    fn test_mask_secret_unknown_key() {
        let result = mask_secret("unknown.key", "value");
        assert!(matches!(result, Err(CoreError::ConfigUnknownKey(_))));
    }

    #[test]
    fn test_vr_keys_exist_and_have_correct_specs() {
        let float_keys = [
            "vr.safe-zone-deg",
            "vr.cylinder-radius",
            "vr.cylinder-vertical-offset",
        ];
        for key_name in &float_keys {
            let key = find_key(key_name).expect(key_name);
            assert!(
                matches!(key.spec, FieldSpec::Float { .. }),
                "{key_name} should be Float"
            );
            assert_eq!(key.file, ConfigFile::Settings, "{key_name}");
        }

        let enum_keys = [
            "vr.theme-preset",
            "vr.subtitle.anchor",
            "vr.comms.anchor",
            "vr.checklist.anchor",
        ];
        for key_name in &enum_keys {
            let key = find_key(key_name).expect(key_name);
            assert!(
                matches!(key.spec, FieldSpec::Enum { .. }),
                "{key_name} should be Enum"
            );
        }

        let bool_keys = [
            "vr.subtitle.enabled",
            "vr.comms.enabled",
            "vr.checklist.enabled",
        ];
        for key_name in &bool_keys {
            let key = find_key(key_name).expect(key_name);
            assert!(
                matches!(key.spec, FieldSpec::Bool),
                "{key_name} should be Bool"
            );
        }

        let int_keys = [
            "vr.subtitle.max-stack",
            "vr.subtitle.dismiss-ms",
            "vr.comms.max-stack",
            "vr.comms.dismiss-ms",
            "vr.checklist.max-stack",
            "vr.checklist.dismiss-ms",
        ];
        for key_name in &int_keys {
            let key = find_key(key_name).expect(key_name);
            assert!(
                matches!(key.spec, FieldSpec::Int { .. }),
                "{key_name} should be Int"
            );
        }
    }

    #[test]
    fn test_vr_keys_have_default_values() {
        assert_eq!(
            find_key("vr.safe-zone-deg").unwrap().default_value,
            Some("5.0")
        );
        assert_eq!(
            find_key("vr.cylinder-radius").unwrap().default_value,
            Some("1.5")
        );
        assert_eq!(
            find_key("vr.theme-preset").unwrap().default_value,
            Some("dark")
        );
        assert_eq!(
            find_key("vr.subtitle.anchor").unwrap().default_value,
            Some("bottom-center")
        );
        assert_eq!(
            find_key("vr.comms.dismiss-ms").unwrap().default_value,
            Some("8000")
        );
        assert_eq!(
            find_key("vr.checklist.dismiss-ms").unwrap().default_value,
            Some("0")
        );
    }

    #[test]
    fn test_env_keys_have_correct_file_and_env_var() {
        let xai_key = find_key("xai.api-key").unwrap();
        assert_eq!(xai_key.file, ConfigFile::Env);
        assert_eq!(xai_key.env_var, Some("XAI_API_KEY"));

        let vosk = find_key("speech.vosk-model-path").unwrap();
        assert_eq!(vosk.file, ConfigFile::Env);
        assert_eq!(vosk.env_var, Some("VOSK_MODEL_PATH"));

        for key in CONFIG_KEYS.iter().filter(|k| k.key.starts_with("rio.")) {
            assert_eq!(key.file, ConfigFile::Env);
            assert!(key.env_var.is_some(), "{} should have env_var", key.key);
        }
        for key in CONFIG_KEYS.iter().filter(|k| k.key.starts_with("core.")) {
            assert_eq!(key.file, ConfigFile::Env);
            assert!(key.env_var.is_some(), "{} should have env_var", key.key);
        }
    }

    #[test]
    fn test_settings_keys_have_no_env_var() {
        for key in CONFIG_KEYS
            .iter()
            .filter(|k| k.file == ConfigFile::Settings)
        {
            assert!(
                key.env_var.is_none(),
                "{} is a Settings key but has env_var",
                key.key
            );
        }
    }

    #[test]
    fn test_dot_key_to_env_var_delegates() {
        assert_eq!(dot_key_to_env_var("xai.api-key"), Some("XAI_API_KEY"));
        assert_eq!(dot_key_to_env_var("rio.ws-port"), Some("RIO_WS_PORT"));
        assert_eq!(dot_key_to_env_var("rio.audio-port"), Some("AUDIO_WS_PORT"));
        assert_eq!(dot_key_to_env_var("core.ws-url"), Some("CORE_WS_URL"));
        assert_eq!(
            dot_key_to_env_var("core.audio-ws-port"),
            Some("CORE_AUDIO_WS_PORT")
        );
        assert_eq!(
            dot_key_to_env_var("speech.vosk-model-path"),
            Some("VOSK_MODEL_PATH")
        );
        assert_eq!(dot_key_to_env_var("audio.input-volume"), None);
        assert_eq!(dot_key_to_env_var("nonexistent"), None);
    }

    #[test]
    fn test_settings_keys_have_correct_file() {
        for key in CONFIG_KEYS.iter().filter(|k| k.key.starts_with("audio.")) {
            assert_eq!(key.file, ConfigFile::Settings);
        }
        for key in CONFIG_KEYS.iter().filter(|k| k.key.starts_with("dcs.")) {
            assert_eq!(key.file, ConfigFile::Settings);
        }
        for key in CONFIG_KEYS
            .iter()
            .filter(|k| k.key.starts_with("services."))
        {
            assert_eq!(key.file, ConfigFile::Settings);
        }
        for key in CONFIG_KEYS.iter().filter(|k| k.key.starts_with("vr.")) {
            assert_eq!(key.file, ConfigFile::Settings);
        }
    }

    #[test]
    fn test_secret_keys_marked_correctly() {
        let secret_keys = vec!["xai.api-key"];
        for key_name in secret_keys {
            let key = find_key(key_name).unwrap();
            assert!(key.secret, "{key_name} should be marked as secret");
        }
    }

    #[test]
    fn test_type_mapping_audio_volumes() {
        let input_vol = find_key("audio.input-volume").unwrap();
        assert!(matches!(input_vol.spec, FieldSpec::Float { .. }));

        let output_vol = find_key("audio.output-volume").unwrap();
        assert!(matches!(output_vol.spec, FieldSpec::Float { .. }));
    }

    #[test]
    fn test_type_mapping_bool_flags() {
        let auto_detect = find_key("dcs.auto-detect").unwrap();
        assert!(matches!(auto_detect.spec, FieldSpec::Bool));

        let auto_start = find_key("services.auto-start").unwrap();
        assert!(matches!(auto_start.spec, FieldSpec::Bool));

        let start_on_boot = find_key("services.start-on-boot").unwrap();
        assert!(matches!(start_on_boot.spec, FieldSpec::Bool));
    }

    #[test]
    fn test_type_mapping_ports() {
        let rio_port = find_key("rio.ws-port").unwrap();
        assert!(matches!(rio_port.spec, FieldSpec::Int { .. }));

        let audio_port = find_key("rio.audio-port").unwrap();
        assert!(matches!(audio_port.spec, FieldSpec::Int { .. }));
    }

    #[test]
    fn test_default_value_population() {
        let some_count = CONFIG_KEYS
            .iter()
            .filter(|k| k.default_value.is_some())
            .count();
        let none_count = CONFIG_KEYS
            .iter()
            .filter(|k| k.default_value.is_none())
            .count();

        assert_eq!(
            some_count, 23,
            "Should have exactly 23 keys with Some default_value"
        );
        assert_eq!(
            none_count, 15,
            "Should have exactly 15 keys with None default_value"
        );

        let rio_ws_port = find_key("rio.ws-port").unwrap();
        assert_eq!(rio_ws_port.default_value, Some("7210"));

        let rio_audio_port = find_key("rio.audio-port").unwrap();
        assert_eq!(rio_audio_port.default_value, Some("8080"));

        let core_ws_url = find_key("core.ws-url").unwrap();
        assert_eq!(core_ws_url.default_value, Some("ws://127.0.0.1:7200"));
    }

    #[test]
    fn test_field_spec_type_label() {
        assert_eq!(FieldSpec::String.type_label(), "string");
        assert_eq!(
            FieldSpec::Float { min: 0.0, max: 1.0 }.type_label(),
            "float"
        );
        assert_eq!(FieldSpec::Bool.type_label(), "bool");
        assert_eq!(FieldSpec::Int { min: 0, max: 100 }.type_label(), "int");
        assert_eq!(
            FieldSpec::Enum {
                variants: &["a", "b"]
            }
            .type_label(),
            "enum"
        );
    }

    #[test]
    #[serial_test::serial]
    fn test_resolve_vosk_model_path_default() {
        // Save and clear VOSK_MODEL_PATH so the test always exercises the
        // default path.  The guard restores the previous value on drop (even
        // on panic) and #[serial] prevents races with other env-mutating tests.
        let _guard = EnvVarGuard::unset("VOSK_MODEL_PATH");

        // Use a temp-dir-based path guaranteed not to exist
        let mut missing = std::env::temp_dir();
        missing.push(format!(
            "kiki-missing-{}.env",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("time moves forward")
                .as_nanos()
        ));
        assert!(!missing.exists());
        let path = resolve_vosk_model_path(&missing);
        assert_eq!(path, DEFAULT_VOSK_MODEL_PATH);
    }
}
