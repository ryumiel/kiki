/// Configuration registry mapping dot-notation keys to storage locations.
///
/// This module provides a centralized inventory of all configuration keys used by the system,
/// including environment variables and settings file entries. It enables:
/// - Key lookup by dot-notation (e.g., "xai.api-key")
/// - Type validation for values
/// - Secret masking for sensitive data
/// - Complete key enumeration for CLI and UI tools
use std::str::FromStr;

use crate::error::CoreError;

/// Enum representing the storage location of a configuration key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigFile {
    /// Environment variable (e.g., XAI_API_KEY)
    Env,
    /// Settings JSON file (e.g., settings.json)
    Settings,
}

/// Enum representing the data type of a configuration value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigType {
    /// String value (default for most keys)
    String,
    /// Floating-point value (0.0-1.0 for volumes)
    Float,
    /// Boolean value (true/false)
    Bool,
    /// Integer value (port numbers, etc.)
    Int,
}

/// A configuration key with metadata for validation and storage.
#[derive(Debug, Clone)]
pub struct ConfigKey {
    /// Dot-notation key (e.g., "xai.api-key")
    pub key: &'static str,
    /// Storage location (Env or Settings)
    pub file: ConfigFile,
    /// Data type for validation
    pub value_type: ConfigType,
    /// Whether this key contains sensitive data (API keys, secrets)
    pub secret: bool,
    /// Human-readable description
    pub description: &'static str,
    /// Default value for this key (if applicable)
    pub default_value: Option<&'static str>,
}

/// Complete inventory of all configuration keys (39 total).
/// - 7 environment variable keys (3 secrets, 1 config, 3 advanced)
/// - 31 settings file keys (includes xAI model/voice preferences)
pub const CONFIG_KEYS: &[ConfigKey] = &[
    // ===== ENVIRONMENT SECRETS (3) =====
    ConfigKey {
        key: "xai.api-key",
        file: ConfigFile::Env,
        value_type: ConfigType::String,
        secret: true,
        description: "xAI Grok API key (XAI_API_KEY)",
        default_value: None,
    },
    ConfigKey {
        key: "livekit.api-key",
        file: ConfigFile::Env,
        value_type: ConfigType::String,
        secret: true,
        description: "LiveKit API key (LIVEKIT_API_KEY)",
        default_value: None,
    },
    ConfigKey {
        key: "livekit.api-secret",
        file: ConfigFile::Env,
        value_type: ConfigType::String,
        secret: true,
        description: "LiveKit API secret (LIVEKIT_API_SECRET)",
        default_value: None,
    },
    // ===== SETTINGS xAI PREFERENCES (2) =====
    ConfigKey {
        key: "xai.model",
        file: ConfigFile::Settings,
        value_type: ConfigType::String,
        secret: false,
        description: "xAI model name (e.g., 'grok-2-realtime')",
        default_value: None,
    },
    ConfigKey {
        key: "xai.voice",
        file: ConfigFile::Settings,
        value_type: ConfigType::String,
        secret: false,
        description: "xAI voice ID (e.g., 'Sal', 'Ara')",
        default_value: None,
    },
    // ===== ENVIRONMENT CONFIG (1) =====
    ConfigKey {
        key: "livekit.url",
        file: ConfigFile::Env,
        value_type: ConfigType::String,
        secret: false,
        description: "LiveKit server URL (LIVEKIT_URL)",
        default_value: None,
    },
    // ===== ENVIRONMENT ADVANCED (3) =====
    ConfigKey {
        key: "rio.ws-port",
        file: ConfigFile::Env,
        value_type: ConfigType::Int,
        secret: false,
        description: "Rio WS server port (RIO_WS_PORT, default 7210)",
        default_value: Some("7210"),
    },
    ConfigKey {
        key: "rio.audio-port",
        file: ConfigFile::Env,
        value_type: ConfigType::Int,
        secret: false,
        description: "Audio WS server port (AUDIO_WS_PORT, default 8080)",
        default_value: Some("8080"),
    },
    ConfigKey {
        key: "core.ws-url",
        file: ConfigFile::Env,
        value_type: ConfigType::String,
        secret: false,
        description: "Core WS URL (CORE_WS_URL, default ws://127.0.0.1:7200)",
        default_value: Some("ws://127.0.0.1:7200"),
    },
    ConfigKey {
        key: "core.audio-ws-port",
        file: ConfigFile::Env,
        value_type: ConfigType::Int,
        secret: false,
        description: "Core Audio WS port (CORE_AUDIO_WS_PORT, default 7202)",
        default_value: Some("7202"),
    },
    // ===== SETTINGS AUDIO (4) =====
    ConfigKey {
        key: "audio.input-device",
        file: ConfigFile::Settings,
        value_type: ConfigType::String,
        secret: false,
        description: "Audio input device name (AudioSettings.input_device)",
        default_value: None,
    },
    ConfigKey {
        key: "audio.output-device",
        file: ConfigFile::Settings,
        value_type: ConfigType::String,
        secret: false,
        description: "Audio output device name (AudioSettings.output_device)",
        default_value: None,
    },
    ConfigKey {
        key: "audio.input-volume",
        file: ConfigFile::Settings,
        value_type: ConfigType::Float,
        secret: false,
        description: "Audio input volume (0.0-1.0, AudioSettings.input_volume)",
        default_value: None,
    },
    ConfigKey {
        key: "audio.output-volume",
        file: ConfigFile::Settings,
        value_type: ConfigType::Float,
        secret: false,
        description: "Audio output volume (0.0-1.0, AudioSettings.output_volume)",
        default_value: None,
    },
    ConfigKey {
        key: "audio.rio-volume",
        file: ConfigFile::Settings,
        value_type: ConfigType::Float,
        secret: false,
        description: "Rio voice volume (0.0-1.0, AudioSettings.rio_volume)",
        default_value: None,
    },
    ConfigKey {
        key: "audio.sfx-volume",
        file: ConfigFile::Settings,
        value_type: ConfigType::Float,
        secret: false,
        description: "Sound effects volume (0.0-1.0, AudioSettings.sfx_volume)",
        default_value: None,
    },
    ConfigKey {
        key: "audio.system-volume",
        file: ConfigFile::Settings,
        value_type: ConfigType::Float,
        secret: false,
        description: "System sounds volume (0.0-1.0, AudioSettings.system_volume)",
        default_value: None,
    },
    // ===== SETTINGS DCS (3) =====
    ConfigKey {
        key: "dcs.install-path",
        file: ConfigFile::Settings,
        value_type: ConfigType::String,
        secret: false,
        description: "DCS World installation path (DcsSettings.install_path)",
        default_value: None,
    },
    ConfigKey {
        key: "dcs.saved-games-path",
        file: ConfigFile::Settings,
        value_type: ConfigType::String,
        secret: false,
        description: "DCS saved games path (DcsSettings.saved_games_path)",
        default_value: None,
    },
    ConfigKey {
        key: "dcs.auto-detect",
        file: ConfigFile::Settings,
        value_type: ConfigType::Bool,
        secret: false,
        description: "Auto-detect DCS paths (DcsSettings.auto_detect)",
        default_value: None,
    },
    // ===== SETTINGS SERVICES (2) =====
    ConfigKey {
        key: "services.auto-start",
        file: ConfigFile::Settings,
        value_type: ConfigType::Bool,
        secret: false,
        description: "Auto-start services on app launch (ServiceSettings.auto_start)",
        default_value: None,
    },
    ConfigKey {
        key: "services.start-on-boot",
        file: ConfigFile::Settings,
        value_type: ConfigType::Bool,
        secret: false,
        description: "Start services on system boot (ServiceSettings.start_on_boot)",
        default_value: None,
    },
    // ===== SETTINGS SPEECH (1) =====
    ConfigKey {
        key: "speech.vosk-model-path",
        file: ConfigFile::Settings,
        value_type: ConfigType::String,
        secret: false,
        description: "Path to Vosk speech model directory (SpeechSettings.vosk_model_path)",
        default_value: Some("third_party/vosk-model-small-en-us-0.15"),
    },
    // ===== SETTINGS VR (16) =====
    ConfigKey {
        key: "vr.safe-zone-deg",
        file: ConfigFile::Settings,
        value_type: ConfigType::Float,
        secret: false,
        description: "VR overlay safe-zone span in degrees (VrSettings.safe_zone_deg)",
        default_value: Some("5.0"),
    },
    ConfigKey {
        key: "vr.cylinder-radius",
        file: ConfigFile::Settings,
        value_type: ConfigType::Float,
        secret: false,
        description: "VR cylinder radius in metres (VrSettings.cylinder_radius_m)",
        default_value: Some("1.5"),
    },
    ConfigKey {
        key: "vr.cylinder-vertical-offset",
        file: ConfigFile::Settings,
        value_type: ConfigType::Float,
        secret: false,
        description:
            "VR cylinder vertical offset in metres (VrSettings.cylinder_vertical_offset_m)",
        default_value: Some("0.0"),
    },
    ConfigKey {
        key: "vr.theme-preset",
        file: ConfigFile::Settings,
        value_type: ConfigType::String,
        secret: false,
        description: "VR theme preset name: dark, cockpit, high-contrast (VrSettings.theme_preset)",
        default_value: Some("dark"),
    },
    ConfigKey {
        key: "vr.subtitle.enabled",
        file: ConfigFile::Settings,
        value_type: ConfigType::Bool,
        secret: false,
        description: "Enable subtitle widget zone (VrSettings.subtitle.enabled)",
        default_value: Some("true"),
    },
    ConfigKey {
        key: "vr.subtitle.anchor",
        file: ConfigFile::Settings,
        value_type: ConfigType::String,
        secret: false,
        description: "Subtitle widget anchor zone (VrSettings.subtitle.anchor)",
        default_value: Some("bottom-center"),
    },
    ConfigKey {
        key: "vr.subtitle.max-stack",
        file: ConfigFile::Settings,
        value_type: ConfigType::Int,
        secret: false,
        description: "Max stacked subtitle widgets (VrSettings.subtitle.max_stack)",
        default_value: Some("1"),
    },
    ConfigKey {
        key: "vr.subtitle.dismiss-ms",
        file: ConfigFile::Settings,
        value_type: ConfigType::Int,
        secret: false,
        description: "Subtitle auto-dismiss timer in ms, 0=sticky (VrSettings.subtitle.dismiss_ms)",
        default_value: Some("5000"),
    },
    ConfigKey {
        key: "vr.comms.enabled",
        file: ConfigFile::Settings,
        value_type: ConfigType::Bool,
        secret: false,
        description: "Enable comms-card widget zone (VrSettings.comms_card.enabled)",
        default_value: Some("true"),
    },
    ConfigKey {
        key: "vr.comms.anchor",
        file: ConfigFile::Settings,
        value_type: ConfigType::String,
        secret: false,
        description: "Comms-card widget anchor zone (VrSettings.comms_card.anchor)",
        default_value: Some("bottom-left"),
    },
    ConfigKey {
        key: "vr.comms.max-stack",
        file: ConfigFile::Settings,
        value_type: ConfigType::Int,
        secret: false,
        description: "Max stacked comms-card widgets (VrSettings.comms_card.max_stack)",
        default_value: Some("2"),
    },
    ConfigKey {
        key: "vr.comms.dismiss-ms",
        file: ConfigFile::Settings,
        value_type: ConfigType::Int,
        secret: false,
        description:
            "Comms-card auto-dismiss timer in ms, 0=sticky (VrSettings.comms_card.dismiss_ms)",
        default_value: Some("8000"),
    },
    ConfigKey {
        key: "vr.checklist.enabled",
        file: ConfigFile::Settings,
        value_type: ConfigType::Bool,
        secret: false,
        description: "Enable checklist widget zone (VrSettings.checklist.enabled)",
        default_value: Some("true"),
    },
    ConfigKey {
        key: "vr.checklist.anchor",
        file: ConfigFile::Settings,
        value_type: ConfigType::String,
        secret: false,
        description: "Checklist widget anchor zone (VrSettings.checklist.anchor)",
        default_value: Some("middle-right"),
    },
    ConfigKey {
        key: "vr.checklist.max-stack",
        file: ConfigFile::Settings,
        value_type: ConfigType::Int,
        secret: false,
        description: "Max stacked checklist widgets (VrSettings.checklist.max_stack)",
        default_value: Some("1"),
    },
    ConfigKey {
        key: "vr.checklist.dismiss-ms",
        file: ConfigFile::Settings,
        value_type: ConfigType::Int,
        secret: false,
        description:
            "Checklist auto-dismiss timer in ms, 0=sticky (VrSettings.checklist.dismiss_ms)",
        default_value: Some("0"),
    },
];

/// Map a dot-notation key to its environment variable name.
///
/// Returns `None` for settings keys (they don't have env var names).
pub fn dot_key_to_env_var(dot_key: &str) -> Option<&'static str> {
    match dot_key {
        "xai.api-key" => Some("XAI_API_KEY"),
        "livekit.api-key" => Some("LIVEKIT_API_KEY"),
        "livekit.api-secret" => Some("LIVEKIT_API_SECRET"),
        "livekit.url" => Some("LIVEKIT_URL"),
        "rio.ws-port" => Some("RIO_WS_PORT"),
        "rio.audio-port" => Some("AUDIO_WS_PORT"),
        "core.ws-url" => Some("CORE_WS_URL"),
        "core.audio-ws-port" => Some("CORE_AUDIO_WS_PORT"),
        _ => None,
    }
}

/// Find a configuration key by dot-notation.
///
/// # Arguments
/// * `key` - Dot-notation key (e.g., "xai.api-key")
///
/// # Returns
/// * `Some(&ConfigKey)` if found
/// * `None` if not found
///
/// # Example
/// ```
/// use kiki_core::config_registry::find_key;
/// let key = find_key("xai.api-key");
/// assert!(key.is_some());
/// assert!(key.unwrap().secret);
/// ```
pub fn find_key(key: &str) -> Option<&'static ConfigKey> {
    CONFIG_KEYS.iter().find(|k| k.key == key)
}

/// Get all configuration keys.
///
/// # Returns
/// Slice of all configuration keys.
///
/// # Example
/// ```
/// use kiki_core::config_registry::all_keys;
/// let all = all_keys();
/// assert_eq!(all.len(), 39);
/// ```
pub fn all_keys() -> &'static [ConfigKey] {
    CONFIG_KEYS
}

/// Validate a configuration value against its expected type.
///
/// # Arguments
/// * `key` - Configuration key to validate against
/// * `value` - String value to validate
///
/// # Returns
/// * `Ok(())` if value is valid for the key's type
/// * `Err(CoreError)` if the key is unknown or the value fails type validation
///
/// # Example
/// ```
/// use kiki_core::config_registry::validate_value;
/// assert!(validate_value("audio.input-volume", "0.5").is_ok());
/// assert!(validate_value("audio.input-volume", "invalid").is_err());
/// assert!(validate_value("dcs.auto-detect", "true").is_ok());
/// assert!(validate_value("rio.ws-port", "7210").is_ok());
/// ```
pub fn validate_value(key: &str, value: &str) -> Result<(), CoreError> {
    let config_key = find_key(key).ok_or_else(|| CoreError::ConfigUnknownKey(key.to_string()))?;

    match config_key.value_type {
        ConfigType::String => Ok(()),
        ConfigType::Float => {
            f32::from_str(value)
                .map(|_| ())
                .map_err(|_| CoreError::ConfigInvalidValue {
                    key: key.to_string(),
                    message: format!("invalid float: {}", value),
                })
        }
        ConfigType::Bool => match value.to_lowercase().as_str() {
            "true" | "false" => Ok(()),
            _ => Err(CoreError::ConfigInvalidValue {
                key: key.to_string(),
                message: format!("invalid bool: {} (expected 'true' or 'false')", value),
            }),
        },
        ConfigType::Int => {
            i32::from_str(value)
                .map(|_| ())
                .map_err(|_| CoreError::ConfigInvalidValue {
                    key: key.to_string(),
                    message: format!("invalid int: {}", value),
                })
        }
    }
}

/// Mask a secret value for safe logging/display.
///
/// Shows first 3 and last 3 characters, masks middle with `***`.
/// Non-secret values are returned unchanged.
///
/// # Arguments
/// * `key` - Configuration key
/// * `value` - Value to mask
///
/// # Returns
/// * Masked value if key is secret
/// * Original value if key is not secret
/// * `Err(CoreError::ConfigUnknownKey)` if key not found
///
/// # Example
/// ```
/// use kiki_core::config_registry::mask_secret;
/// let masked = mask_secret("xai.api-key", "sk-1234567890abcdef");
/// assert_eq!(masked.unwrap(), "sk-***def");
///
/// let unmasked = mask_secret("xai.model", "grok-2");
/// assert_eq!(unmasked.unwrap(), "grok-2");
/// ```
const DEFAULT_VOSK_MODEL_PATH: &str = "third_party/vosk-model-small-en-us-0.15";

pub fn resolve_vosk_model_path() -> String {
    if let Ok(path) = std::env::var("VOSK_MODEL_PATH") {
        if !path.trim().is_empty() {
            return path;
        }
    }

    find_key("speech.vosk-model-path")
        .and_then(|k| k.default_value)
        .unwrap_or(DEFAULT_VOSK_MODEL_PATH)
        .to_string()
}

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
    Ok(format!("{}***{}", first_3, last_3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_keys_count() {
        assert_eq!(CONFIG_KEYS.len(), 39, "Should have exactly 39 keys");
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
        assert_eq!(keys.len(), 39);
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
    fn test_validate_value_float() {
        assert!(validate_value("audio.input-volume", "0.5").is_ok());
        assert!(validate_value("audio.input-volume", "1.0").is_ok());
        assert!(validate_value("audio.input-volume", "0.0").is_ok());
        assert!(validate_value("audio.input-volume", "invalid").is_err());
        assert!(validate_value("audio.input-volume", "1.5").is_ok()); // Validation accepts any f32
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
        assert!(validate_value("rio.ws-port", "0").is_ok());
        assert!(validate_value("rio.ws-port", "invalid").is_err());
        assert!(validate_value("rio.ws-port", "7.5").is_err());
    }

    #[test]
    fn test_validate_value_unknown_key() {
        let result = validate_value("unknown.key", "value");
        assert!(matches!(result, Err(CoreError::ConfigUnknownKey(_))));
    }

    #[test]
    fn test_mask_secret_api_key() {
        let masked = mask_secret("xai.api-key", "sk-1234567890abcdef").unwrap();
        assert_eq!(masked, "sk-***def");
    }

    #[test]
    fn test_mask_secret_short_value() {
        let masked = mask_secret("livekit.api-secret", "short").unwrap();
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
    fn test_vr_keys_exist_and_have_correct_types() {
        let float_keys = [
            "vr.safe-zone-deg",
            "vr.cylinder-radius",
            "vr.cylinder-vertical-offset",
        ];
        for key_name in &float_keys {
            let key = find_key(key_name).expect(key_name);
            assert_eq!(key.value_type, ConfigType::Float, "{}", key_name);
            assert_eq!(key.file, ConfigFile::Settings, "{}", key_name);
        }

        let string_keys = [
            "vr.theme-preset",
            "vr.subtitle.anchor",
            "vr.comms.anchor",
            "vr.checklist.anchor",
        ];
        for key_name in &string_keys {
            let key = find_key(key_name).expect(key_name);
            assert_eq!(key.value_type, ConfigType::String, "{}", key_name);
        }

        let bool_keys = [
            "vr.subtitle.enabled",
            "vr.comms.enabled",
            "vr.checklist.enabled",
        ];
        for key_name in &bool_keys {
            let key = find_key(key_name).expect(key_name);
            assert_eq!(key.value_type, ConfigType::Bool, "{}", key_name);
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
            assert_eq!(key.value_type, ConfigType::Int, "{}", key_name);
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
    fn test_vr_keys_validate_values() {
        assert!(validate_value("vr.safe-zone-deg", "10.0").is_ok());
        assert!(validate_value("vr.safe-zone-deg", "bad").is_err());
        assert!(validate_value("vr.subtitle.enabled", "true").is_ok());
        assert!(validate_value("vr.subtitle.enabled", "nope").is_err());
        assert!(validate_value("vr.subtitle.max-stack", "3").is_ok());
        assert!(validate_value("vr.subtitle.max-stack", "1.5").is_err());
        assert!(validate_value("vr.theme-preset", "cockpit").is_ok());
    }

    #[test]
    fn test_env_keys_have_correct_file() {
        let xai_key = find_key("xai.api-key").unwrap();
        assert_eq!(xai_key.file, ConfigFile::Env);

        for key in CONFIG_KEYS.iter().filter(|k| k.key.starts_with("livekit.")) {
            assert_eq!(key.file, ConfigFile::Env);
        }
        for key in CONFIG_KEYS.iter().filter(|k| k.key.starts_with("rio.")) {
            assert_eq!(key.file, ConfigFile::Env);
        }
        for key in CONFIG_KEYS.iter().filter(|k| k.key.starts_with("core.")) {
            assert_eq!(key.file, ConfigFile::Env);
        }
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
        let secret_keys = vec!["xai.api-key", "livekit.api-key", "livekit.api-secret"];
        for key_name in secret_keys {
            let key = find_key(key_name).unwrap();
            assert!(key.secret, "{} should be marked as secret", key_name);
        }
    }

    #[test]
    fn test_type_mapping_audio_volumes() {
        let input_vol = find_key("audio.input-volume").unwrap();
        assert_eq!(input_vol.value_type, ConfigType::Float);

        let output_vol = find_key("audio.output-volume").unwrap();
        assert_eq!(output_vol.value_type, ConfigType::Float);
    }

    #[test]
    fn test_type_mapping_bool_flags() {
        let auto_detect = find_key("dcs.auto-detect").unwrap();
        assert_eq!(auto_detect.value_type, ConfigType::Bool);

        let auto_start = find_key("services.auto-start").unwrap();
        assert_eq!(auto_start.value_type, ConfigType::Bool);

        let start_on_boot = find_key("services.start-on-boot").unwrap();
        assert_eq!(start_on_boot.value_type, ConfigType::Bool);
    }

    #[test]
    fn test_type_mapping_ports() {
        let rio_port = find_key("rio.ws-port").unwrap();
        assert_eq!(rio_port.value_type, ConfigType::Int);

        let audio_port = find_key("rio.audio-port").unwrap();
        assert_eq!(audio_port.value_type, ConfigType::Int);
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
            some_count, 21,
            "Should have exactly 21 keys with Some default_value"
        );
        assert_eq!(
            none_count, 18,
            "Should have exactly 18 keys with None default_value"
        );

        let rio_ws_port = find_key("rio.ws-port").unwrap();
        assert_eq!(rio_ws_port.default_value, Some("7210"));

        let rio_audio_port = find_key("rio.audio-port").unwrap();
        assert_eq!(rio_audio_port.default_value, Some("8080"));

        let core_ws_url = find_key("core.ws-url").unwrap();
        assert_eq!(core_ws_url.default_value, Some("ws://127.0.0.1:7200"));
    }
}
