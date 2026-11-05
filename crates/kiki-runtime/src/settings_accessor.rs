//! Typed field accessor for CLI settings access.
//!
//! Maps dot-notation config keys (e.g. `"audio.input-volume"`) to typed
//! [`Settings`] struct fields, eliminating the need for manual JSON path
//! navigation in the CLI.

use crate::settings::Settings;
use crate::settings_binding::{find_binding, FieldAccessor};
use crate::SettingsError;

/// Read a single settings field by its config-registry dot-key.
///
/// Returns `Ok(None)` for `Option<String>` fields that are `None`.
/// Returns `Ok(Some(stringified_value))` for all populated fields.
/// Returns `Err(SettingsError::UnknownKey)` for unrecognized keys.
pub fn get_field(settings: &Settings, dot_key: &str) -> Result<Option<String>, SettingsError> {
    let accessor = find_binding(dot_key).ok_or_else(|| SettingsError::UnknownKey {
        key: dot_key.to_string(),
    })?;
    Ok(match accessor {
        FieldAccessor::F32 { get, .. } => Some(get(settings).to_string()),
        FieldAccessor::U8 { get, .. } => Some(get(settings).to_string()),
        FieldAccessor::U32 { get, .. } => Some(get(settings).to_string()),
        FieldAccessor::U64 { get, .. } => Some(get(settings).to_string()),
        FieldAccessor::Bool { get, .. } => Some(get(settings).to_string()),
        FieldAccessor::Str { get, .. } => Some(get(settings).to_string()),
        FieldAccessor::OptionStr { get, .. } => get(settings).map(|s| s.to_string()),
    })
}

/// Write a single settings field by its config-registry dot-key.
///
/// Parses `raw` into the correct type and assigns it to the field.
/// Returns `Err(SettingsError::UnknownKey)` for unrecognized keys.
/// Returns `Err(SettingsError::ValueParse)` for parse failures.
pub fn set_field(settings: &mut Settings, dot_key: &str, raw: &str) -> Result<(), SettingsError> {
    // Validate against FieldSpec before assignment
    if let Some(config_key) = kiki_core::config_registry::find_key(dot_key) {
        if config_key.file == kiki_core::config_registry::ConfigFile::Settings {
            kiki_core::config_registry::validate_value(dot_key, raw).map_err(|e| {
                let message = match e {
                    kiki_core::error::CoreError::ConfigInvalidValue { message, .. } => message,
                    other => other.to_string(),
                };
                SettingsError::ValueParse {
                    key: dot_key.to_string(),
                    message,
                }
            })?;
        }
    }

    let accessor = find_binding(dot_key).ok_or_else(|| SettingsError::UnknownKey {
        key: dot_key.to_string(),
    })?;
    match accessor {
        FieldAccessor::F32 { set, .. } => set(settings, parse_f32(dot_key, raw)?),
        FieldAccessor::U8 { set, .. } => set(settings, parse_u8(dot_key, raw)?),
        FieldAccessor::U32 { set, .. } => set(settings, parse_u32(dot_key, raw)?),
        FieldAccessor::U64 { set, .. } => set(settings, parse_u64(dot_key, raw)?),
        FieldAccessor::Bool { set, .. } => set(settings, parse_bool(dot_key, raw)?),
        FieldAccessor::Str { set, .. } => set(settings, raw.to_string()),
        FieldAccessor::OptionStr { set, .. } => set(settings, some_unless_empty(raw)),
    }
    Ok(())
}

// ── Parse helpers ──────────────────────────────────────────────

fn some_unless_empty(raw: &str) -> Option<String> {
    if raw.is_empty() {
        None
    } else {
        Some(raw.to_string())
    }
}

fn parse_f32(key: &str, raw: &str) -> Result<f32, SettingsError> {
    let value = raw.parse::<f32>().map_err(|e| SettingsError::ValueParse {
        key: key.to_string(),
        message: e.to_string(),
    })?;
    if !value.is_finite() {
        return Err(SettingsError::ValueParse {
            key: key.to_string(),
            message: format!("expected a finite number, got '{raw}'"),
        });
    }
    Ok(value)
}

fn parse_bool(key: &str, raw: &str) -> Result<bool, SettingsError> {
    match raw.to_lowercase().as_str() {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(SettingsError::ValueParse {
            key: key.to_string(),
            message: format!("expected 'true' or 'false', got '{raw}'"),
        }),
    }
}

fn parse_u8(key: &str, raw: &str) -> Result<u8, SettingsError> {
    raw.parse::<u8>().map_err(|e| SettingsError::ValueParse {
        key: key.to_string(),
        message: e.to_string(),
    })
}

fn parse_u32(key: &str, raw: &str) -> Result<u32, SettingsError> {
    raw.parse::<u32>().map_err(|e| SettingsError::ValueParse {
        key: key.to_string(),
        message: e.to_string(),
    })
}

fn parse_u64(key: &str, raw: &str) -> Result<u64, SettingsError> {
    raw.parse::<u64>().map_err(|e| SettingsError::ValueParse {
        key: key.to_string(),
        message: e.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use kiki_core::config_registry::{all_keys, ConfigFile};

    #[test]
    fn get_field_returns_audio_defaults() {
        let s = Settings::default();
        assert_eq!(
            get_field(&s, "audio.input-volume").unwrap(),
            Some("1".to_string())
        );
        assert_eq!(get_field(&s, "audio.input-device").unwrap(), None);
    }

    #[test]
    fn get_field_returns_vr_defaults() {
        let s = Settings::default();
        assert_eq!(
            get_field(&s, "vr.safe-zone-deg").unwrap(),
            Some("5".to_string())
        );
        assert_eq!(
            get_field(&s, "vr.theme-preset").unwrap(),
            Some("dark".to_string())
        );
        assert_eq!(
            get_field(&s, "vr.subtitle.enabled").unwrap(),
            Some("true".to_string())
        );
        assert_eq!(
            get_field(&s, "vr.comms.anchor").unwrap(),
            Some("bottom-left".to_string())
        );
        assert_eq!(
            get_field(&s, "vr.checklist.dismiss-ms").unwrap(),
            Some("0".to_string())
        );
    }

    #[test]
    fn get_field_unknown_key_errors() {
        let s = Settings::default();
        let err = get_field(&s, "nonexistent.key").unwrap_err();
        assert!(matches!(err, SettingsError::UnknownKey { .. }));
    }

    #[test]
    fn set_field_round_trip_float() {
        let mut s = Settings::default();
        set_field(&mut s, "audio.input-volume", "0.42").unwrap();
        assert!((s.audio.input_volume - 0.42).abs() < f32::EPSILON);
        assert_eq!(
            get_field(&s, "audio.input-volume").unwrap(),
            Some("0.42".to_string())
        );
    }

    #[test]
    fn set_field_round_trip_bool() {
        let mut s = Settings::default();
        set_field(&mut s, "dcs.auto-detect", "false").unwrap();
        assert!(!s.dcs.auto_detect);
        assert_eq!(
            get_field(&s, "dcs.auto-detect").unwrap(),
            Some("false".to_string())
        );
    }

    #[test]
    fn set_field_round_trip_u8() {
        let mut s = Settings::default();
        set_field(&mut s, "vr.subtitle.max-stack", "4").unwrap();
        assert_eq!(s.vr.subtitle.max_stack, 4);
    }

    #[test]
    fn set_field_round_trip_u32() {
        let mut s = Settings::default();
        set_field(&mut s, "vr.comms.dismiss-ms", "12000").unwrap();
        assert_eq!(s.vr.comms_card.dismiss_ms, 12000);
    }

    #[test]
    fn set_field_round_trip_u64() {
        let mut s = Settings::default();
        set_field(&mut s, "speech.session-timeout", "45").unwrap();
        assert_eq!(s.speech_session_timeout_secs, 45);
    }

    #[test]
    fn set_field_round_trip_string() {
        let mut s = Settings::default();
        set_field(&mut s, "vr.theme-preset", "cockpit").unwrap();
        assert_eq!(s.vr.theme_preset, "cockpit");
    }

    #[test]
    fn set_field_round_trip_option_string() {
        let mut s = Settings::default();
        set_field(&mut s, "xai.voice", "Sal").unwrap();
        assert_eq!(s.xai.voice, Some("Sal".to_string()));
        set_field(&mut s, "xai.voice", "").unwrap();
        assert_eq!(s.xai.voice, None);
    }

    #[test]
    fn xai_reasoning_setting_validates_and_round_trips() {
        let mut settings = Settings::default();
        assert_eq!(settings.xai.reasoning_effort, "high");
        set_field(&mut settings, "xai.reasoning-effort", "none").unwrap();
        assert_eq!(settings.xai.reasoning_effort, "none");
        assert!(set_field(&mut settings, "xai.reasoning-effort", "low").is_err());
        assert_eq!(settings.xai.reasoning_effort, "none");
    }

    #[test]
    fn set_field_unknown_key_errors() {
        let mut s = Settings::default();
        let err = set_field(&mut s, "nonexistent.key", "value").unwrap_err();
        assert!(matches!(err, SettingsError::UnknownKey { .. }));
    }

    #[test]
    fn set_field_invalid_float_errors() {
        let mut s = Settings::default();
        let err = set_field(&mut s, "audio.input-volume", "not-a-number").unwrap_err();
        assert!(matches!(err, SettingsError::ValueParse { .. }));
    }

    #[test]
    fn set_field_rejects_nan_and_inf() {
        let mut s = Settings::default();
        for val in &["NaN", "inf", "-inf", "Infinity"] {
            let err = set_field(&mut s, "audio.input-volume", val).unwrap_err();
            assert!(
                matches!(err, SettingsError::ValueParse { .. }),
                "expected ValueParse for '{val}'"
            );
        }
    }

    #[test]
    fn set_field_invalid_bool_errors() {
        let mut s = Settings::default();
        let err = set_field(&mut s, "dcs.auto-detect", "yes").unwrap_err();
        assert!(matches!(err, SettingsError::ValueParse { .. }));
    }

    #[test]
    fn all_settings_keys_have_get_field_mapping() {
        let s = Settings::default();
        for key in all_keys().iter().filter(|k| k.file == ConfigFile::Settings) {
            let result = get_field(&s, key.key);
            assert!(
                result.is_ok(),
                "get_field should handle settings key '{}', got: {:?}",
                key.key,
                result.err()
            );
        }
    }

    #[test]
    fn all_settings_keys_have_set_field_mapping() {
        let mut s = Settings::default();
        for key in all_keys().iter().filter(|k| k.file == ConfigFile::Settings) {
            let sample = match &key.spec {
                kiki_core::config_registry::FieldSpec::String => "test".to_string(),
                kiki_core::config_registry::FieldSpec::Float { min, .. } => min.to_string(),
                kiki_core::config_registry::FieldSpec::Bool => "true".to_string(),
                kiki_core::config_registry::FieldSpec::Int { min, .. } => min.to_string(),
                kiki_core::config_registry::FieldSpec::Enum { variants } => variants[0].to_string(),
                kiki_core::config_registry::FieldSpec::ValidatedString { kind } => match kind {
                    kiki_core::config_registry::StringKind::Ipv4Addr => "127.0.0.1".to_string(),
                    kiki_core::config_registry::StringKind::WsUrl => {
                        "ws://127.0.0.1:7200".to_string()
                    }
                },
            };
            let result = set_field(&mut s, key.key, &sample);
            assert!(
                result.is_ok(),
                "set_field should handle settings key '{}', got: {:?}",
                key.key,
                result.err()
            );
        }
    }

    #[test]
    fn int_spec_max_fits_storage_type() {
        // Guard: every Settings Int key's FieldSpec max must be assignable
        // via set_field.  Catches mismatches like FieldSpec::Int { max: 300 }
        // backed by a u8 field (max 255).
        let mut s = Settings::default();
        for key in all_keys().iter().filter(|k| k.file == ConfigFile::Settings) {
            if let kiki_core::config_registry::FieldSpec::Int { max, .. } = &key.spec {
                let result = set_field(&mut s, key.key, &max.to_string());
                assert!(
                    result.is_ok(),
                    "FieldSpec max {} for '{}' does not fit downstream storage: {:?}",
                    max,
                    key.key,
                    result.err()
                );
            }
        }
    }
}
