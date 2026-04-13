//! Typed field accessor for CLI settings access.
//!
//! Maps dot-notation config keys (e.g. `"audio.input-volume"`) to typed
//! [`Settings`] struct fields, eliminating the need for manual JSON path
//! navigation in the CLI.

use crate::settings::Settings;
use crate::RuntimeError;

/// Read a single settings field by its config-registry dot-key.
///
/// Returns `Ok(None)` for `Option<String>` fields that are `None`.
/// Returns `Ok(Some(stringified_value))` for all populated fields.
/// Returns `Err(RuntimeError::UnknownSettingsKey)` for unrecognized keys.
pub fn get_field(settings: &Settings, dot_key: &str) -> Result<Option<String>, RuntimeError> {
    match dot_key {
        // ── Audio (7 keys) ──
        "audio.input-device" => Ok(settings.audio.input_device.clone()),
        "audio.output-device" => Ok(settings.audio.output_device.clone()),
        "audio.input-volume" => Ok(Some(settings.audio.input_volume.to_string())),
        "audio.output-volume" => Ok(Some(settings.audio.output_volume.to_string())),
        "audio.rio-volume" => Ok(Some(settings.audio.rio_volume.to_string())),
        "audio.sfx-volume" => Ok(Some(settings.audio.sfx_volume.to_string())),
        "audio.system-volume" => Ok(Some(settings.audio.system_volume.to_string())),

        // ── DCS (3 keys) ──
        "dcs.install-path" => Ok(settings.dcs.install_path.clone()),
        "dcs.saved-games-path" => Ok(settings.dcs.saved_games_path.clone()),
        "dcs.auto-detect" => Ok(Some(settings.dcs.auto_detect.to_string())),

        // ── Services (2 keys) ──
        "services.auto-start" => Ok(Some(settings.services.auto_start.to_string())),
        "services.start-on-boot" => Ok(Some(settings.services.start_on_boot.to_string())),

        // ── xAI (2 keys) ──
        "xai.voice" => Ok(settings.xai.voice.clone()),
        "xai.model" => Ok(settings.xai.model.clone()),

        // ── Speech (2 keys) ──
        "speech.recognition-confidence-threshold" => Ok(Some(
            settings.speech_recognition_confidence_threshold.to_string(),
        )),
        "speech.session-timeout" => Ok(Some(settings.speech_session_timeout_secs.to_string())),

        // ── VR top-level (4 keys) ──
        "vr.safe-zone-deg" => Ok(Some(settings.vr.safe_zone_deg.to_string())),
        "vr.cylinder-radius" => Ok(Some(settings.vr.cylinder_radius_m.to_string())),
        "vr.cylinder-vertical-offset" => {
            Ok(Some(settings.vr.cylinder_vertical_offset_m.to_string()))
        }
        "vr.theme-preset" => Ok(Some(settings.vr.theme_preset.clone())),

        // ── VR subtitle zone (4 keys) ──
        "vr.subtitle.enabled" => Ok(Some(settings.vr.subtitle.enabled.to_string())),
        "vr.subtitle.anchor" => Ok(Some(settings.vr.subtitle.anchor.clone())),
        "vr.subtitle.max-stack" => Ok(Some(settings.vr.subtitle.max_stack.to_string())),
        "vr.subtitle.dismiss-ms" => Ok(Some(settings.vr.subtitle.dismiss_ms.to_string())),

        // ── VR comms zone (4 keys) — "comms" maps to comms_card ──
        "vr.comms.enabled" => Ok(Some(settings.vr.comms_card.enabled.to_string())),
        "vr.comms.anchor" => Ok(Some(settings.vr.comms_card.anchor.clone())),
        "vr.comms.max-stack" => Ok(Some(settings.vr.comms_card.max_stack.to_string())),
        "vr.comms.dismiss-ms" => Ok(Some(settings.vr.comms_card.dismiss_ms.to_string())),

        // ── VR checklist zone (4 keys) ──
        "vr.checklist.enabled" => Ok(Some(settings.vr.checklist.enabled.to_string())),
        "vr.checklist.anchor" => Ok(Some(settings.vr.checklist.anchor.clone())),
        "vr.checklist.max-stack" => Ok(Some(settings.vr.checklist.max_stack.to_string())),
        "vr.checklist.dismiss-ms" => Ok(Some(settings.vr.checklist.dismiss_ms.to_string())),

        _ => Err(RuntimeError::UnknownSettingsKey {
            key: dot_key.to_string(),
        }),
    }
}

/// Write a single settings field by its config-registry dot-key.
///
/// Parses `raw` into the correct type and assigns it to the field.
/// Returns `Err(RuntimeError::UnknownSettingsKey)` for unrecognized keys.
/// Returns `Err(RuntimeError::SettingsValueParse)` for parse failures.
pub fn set_field(settings: &mut Settings, dot_key: &str, raw: &str) -> Result<(), RuntimeError> {
    // Validate against FieldSpec before assignment
    if let Some(config_key) = kiki_core::config_registry::find_key(dot_key) {
        if config_key.file == kiki_core::config_registry::ConfigFile::Settings {
            kiki_core::config_registry::validate_value(dot_key, raw).map_err(|e| {
                let message = match e {
                    kiki_core::error::CoreError::ConfigInvalidValue { message, .. } => message,
                    other => other.to_string(),
                };
                RuntimeError::SettingsValueParse {
                    key: dot_key.to_string(),
                    message,
                }
            })?;
        }
    }

    match dot_key {
        // ── Audio ──
        "audio.input-device" => {
            settings.audio.input_device = some_unless_empty(raw);
            Ok(())
        }
        "audio.output-device" => {
            settings.audio.output_device = some_unless_empty(raw);
            Ok(())
        }
        "audio.input-volume" => {
            settings.audio.input_volume = parse_f32(dot_key, raw)?;
            Ok(())
        }
        "audio.output-volume" => {
            settings.audio.output_volume = parse_f32(dot_key, raw)?;
            Ok(())
        }
        "audio.rio-volume" => {
            settings.audio.rio_volume = parse_f32(dot_key, raw)?;
            Ok(())
        }
        "audio.sfx-volume" => {
            settings.audio.sfx_volume = parse_f32(dot_key, raw)?;
            Ok(())
        }
        "audio.system-volume" => {
            settings.audio.system_volume = parse_f32(dot_key, raw)?;
            Ok(())
        }

        // ── DCS ──
        "dcs.install-path" => {
            settings.dcs.install_path = some_unless_empty(raw);
            Ok(())
        }
        "dcs.saved-games-path" => {
            settings.dcs.saved_games_path = some_unless_empty(raw);
            Ok(())
        }
        "dcs.auto-detect" => {
            settings.dcs.auto_detect = parse_bool(dot_key, raw)?;
            Ok(())
        }

        // ── Services ──
        "services.auto-start" => {
            settings.services.auto_start = parse_bool(dot_key, raw)?;
            Ok(())
        }
        "services.start-on-boot" => {
            settings.services.start_on_boot = parse_bool(dot_key, raw)?;
            Ok(())
        }

        // ── xAI ──
        "xai.voice" => {
            settings.xai.voice = some_unless_empty(raw);
            Ok(())
        }
        "xai.model" => {
            settings.xai.model = some_unless_empty(raw);
            Ok(())
        }

        // ── Speech ──
        "speech.recognition-confidence-threshold" => {
            settings.speech_recognition_confidence_threshold = parse_f32(dot_key, raw)?;
            Ok(())
        }
        "speech.session-timeout" => {
            settings.speech_session_timeout_secs = parse_u64(dot_key, raw)?;
            Ok(())
        }

        // ── VR top-level ──
        "vr.safe-zone-deg" => {
            settings.vr.safe_zone_deg = parse_f32(dot_key, raw)?;
            Ok(())
        }
        "vr.cylinder-radius" => {
            settings.vr.cylinder_radius_m = parse_f32(dot_key, raw)?;
            Ok(())
        }
        "vr.cylinder-vertical-offset" => {
            settings.vr.cylinder_vertical_offset_m = parse_f32(dot_key, raw)?;
            Ok(())
        }
        "vr.theme-preset" => {
            settings.vr.theme_preset = raw.to_string();
            Ok(())
        }

        // ── VR subtitle zone ──
        "vr.subtitle.enabled" => {
            settings.vr.subtitle.enabled = parse_bool(dot_key, raw)?;
            Ok(())
        }
        "vr.subtitle.anchor" => {
            settings.vr.subtitle.anchor = raw.to_string();
            Ok(())
        }
        "vr.subtitle.max-stack" => {
            settings.vr.subtitle.max_stack = parse_u8(dot_key, raw)?;
            Ok(())
        }
        "vr.subtitle.dismiss-ms" => {
            settings.vr.subtitle.dismiss_ms = parse_u32(dot_key, raw)?;
            Ok(())
        }

        // ── VR comms zone (comms → comms_card) ──
        "vr.comms.enabled" => {
            settings.vr.comms_card.enabled = parse_bool(dot_key, raw)?;
            Ok(())
        }
        "vr.comms.anchor" => {
            settings.vr.comms_card.anchor = raw.to_string();
            Ok(())
        }
        "vr.comms.max-stack" => {
            settings.vr.comms_card.max_stack = parse_u8(dot_key, raw)?;
            Ok(())
        }
        "vr.comms.dismiss-ms" => {
            settings.vr.comms_card.dismiss_ms = parse_u32(dot_key, raw)?;
            Ok(())
        }

        // ── VR checklist zone ──
        "vr.checklist.enabled" => {
            settings.vr.checklist.enabled = parse_bool(dot_key, raw)?;
            Ok(())
        }
        "vr.checklist.anchor" => {
            settings.vr.checklist.anchor = raw.to_string();
            Ok(())
        }
        "vr.checklist.max-stack" => {
            settings.vr.checklist.max_stack = parse_u8(dot_key, raw)?;
            Ok(())
        }
        "vr.checklist.dismiss-ms" => {
            settings.vr.checklist.dismiss_ms = parse_u32(dot_key, raw)?;
            Ok(())
        }

        _ => Err(RuntimeError::UnknownSettingsKey {
            key: dot_key.to_string(),
        }),
    }
}

// ── Parse helpers ──────────────────────────────────────────────

fn some_unless_empty(raw: &str) -> Option<String> {
    if raw.is_empty() {
        None
    } else {
        Some(raw.to_string())
    }
}

fn parse_f32(key: &str, raw: &str) -> Result<f32, RuntimeError> {
    let value = raw
        .parse::<f32>()
        .map_err(|e| RuntimeError::SettingsValueParse {
            key: key.to_string(),
            message: e.to_string(),
        })?;
    if !value.is_finite() {
        return Err(RuntimeError::SettingsValueParse {
            key: key.to_string(),
            message: format!("expected a finite number, got '{raw}'"),
        });
    }
    Ok(value)
}

fn parse_bool(key: &str, raw: &str) -> Result<bool, RuntimeError> {
    match raw.to_lowercase().as_str() {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(RuntimeError::SettingsValueParse {
            key: key.to_string(),
            message: format!("expected 'true' or 'false', got '{raw}'"),
        }),
    }
}

fn parse_u8(key: &str, raw: &str) -> Result<u8, RuntimeError> {
    raw.parse::<u8>()
        .map_err(|e| RuntimeError::SettingsValueParse {
            key: key.to_string(),
            message: e.to_string(),
        })
}

fn parse_u32(key: &str, raw: &str) -> Result<u32, RuntimeError> {
    raw.parse::<u32>()
        .map_err(|e| RuntimeError::SettingsValueParse {
            key: key.to_string(),
            message: e.to_string(),
        })
}

fn parse_u64(key: &str, raw: &str) -> Result<u64, RuntimeError> {
    raw.parse::<u64>()
        .map_err(|e| RuntimeError::SettingsValueParse {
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
        assert!(matches!(err, RuntimeError::UnknownSettingsKey { .. }));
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
    fn set_field_unknown_key_errors() {
        let mut s = Settings::default();
        let err = set_field(&mut s, "nonexistent.key", "value").unwrap_err();
        assert!(matches!(err, RuntimeError::UnknownSettingsKey { .. }));
    }

    #[test]
    fn set_field_invalid_float_errors() {
        let mut s = Settings::default();
        let err = set_field(&mut s, "audio.input-volume", "not-a-number").unwrap_err();
        assert!(matches!(err, RuntimeError::SettingsValueParse { .. }));
    }

    #[test]
    fn set_field_rejects_nan_and_inf() {
        let mut s = Settings::default();
        for val in &["NaN", "inf", "-inf", "Infinity"] {
            let err = set_field(&mut s, "audio.input-volume", val).unwrap_err();
            assert!(
                matches!(err, RuntimeError::SettingsValueParse { .. }),
                "expected SettingsValueParse for '{val}'"
            );
        }
    }

    #[test]
    fn set_field_invalid_bool_errors() {
        let mut s = Settings::default();
        let err = set_field(&mut s, "dcs.auto-detect", "yes").unwrap_err();
        assert!(matches!(err, RuntimeError::SettingsValueParse { .. }));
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
