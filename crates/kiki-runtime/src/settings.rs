#[cfg(test)]
use kiki_core::paths::AppPaths;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;

#[cfg(test)]
use crate::ptt::PttTxSlot;
use crate::ptt::{JoystickButton, PttBinding, PttHandler};
use crate::SettingsError;

#[cfg(test)]
use kiki_desktop_contracts::settings::DEFAULT_SPEECH_CONFIDENCE_THRESHOLD;
pub use kiki_desktop_contracts::settings::{
    AccessibilitySettingsCompat, AudioSettings, DcsSettings, EarconConfigCompat, PttBindingConfig,
    PttSettings, ServiceSettings, Settings, StyleOverridesCompat, VrSettingsCompat, XaiSettings,
    ZoneConfigCompat,
};

pub fn resolve_speech_confidence_threshold(settings: &Settings) -> f32 {
    settings.speech_recognition_confidence_threshold
}

pub fn resolve_speech_session_timeout_secs(settings: &Settings) -> u64 {
    settings.speech_session_timeout_secs
}

/// Clamp all ranged fields in `settings` to their FieldSpec bounds.
///
/// Iterates every Settings-file descriptor that has a Float, Int, or Enum range.
/// For each, reads the current value via the typed binding accessor, checks
/// against the descriptor's bounds, and if out-of-range, logs a warning and
/// writes the clamped value back.
pub(crate) fn clamp_settings_to_spec(settings: &mut Settings) {
    use crate::settings_binding::{find_binding, FieldAccessor};
    use kiki_core::config_registry::{all_keys, ConfigFile, FieldSpec};

    for key in all_keys().iter().filter(|k| k.file == ConfigFile::Settings) {
        let Some(accessor) = find_binding(key.key) else {
            continue;
        };

        match (&key.spec, accessor) {
            (FieldSpec::Float { min, max }, FieldAccessor::F32 { get, set }) => {
                let val = get(settings);
                if !val.is_finite() {
                    let fallback = key
                        .default_value
                        .and_then(|d| d.parse::<f32>().ok())
                        .unwrap_or(*min as f32);
                    log::warn!(
                        "[settings] {} = non-finite value; resetting to {}",
                        key.key,
                        fallback
                    );
                    set(settings, fallback);
                    continue;
                }
                // Clamp in f64 space to avoid f64-to-f32 bound truncation,
                // then narrow to f32 for storage.
                let clamped = (val as f64).clamp(*min, *max) as f32;
                if clamped != val {
                    log::warn!(
                        "[settings] {} = {} out of range [{}, {}]; clamped to {}",
                        key.key,
                        val,
                        min,
                        max,
                        clamped
                    );
                    set(settings, clamped);
                }
            }

            (FieldSpec::Int { min, max }, FieldAccessor::U8 { get, set }) => {
                // Widen to u64 for comparison against FieldSpec bounds, then narrow back.
                let val = get(settings) as u64;
                let clamped = val.clamp(*min, *max);
                if clamped != val {
                    log::warn!(
                        "[settings] {} = {} out of range [{}, {}]; clamped to {}",
                        key.key,
                        val,
                        min,
                        max,
                        clamped
                    );
                    set(settings, clamped as u8);
                }
            }

            (FieldSpec::Int { min, max }, FieldAccessor::U32 { get, set }) => {
                let val = get(settings) as u64;
                let clamped = val.clamp(*min, *max);
                if clamped != val {
                    log::warn!(
                        "[settings] {} = {} out of range [{}, {}]; clamped to {}",
                        key.key,
                        val,
                        min,
                        max,
                        clamped
                    );
                    set(settings, clamped as u32);
                }
            }

            (FieldSpec::Int { min, max }, FieldAccessor::U64 { get, set }) => {
                let val = get(settings);
                let clamped = val.clamp(*min, *max);
                if clamped != val {
                    log::warn!(
                        "[settings] {} = {} out of range [{}, {}]; clamped to {}",
                        key.key,
                        val,
                        min,
                        max,
                        clamped
                    );
                    set(settings, clamped);
                }
            }

            (FieldSpec::Enum { variants }, FieldAccessor::Str { get, set }) => {
                let val = get(settings);
                if !variants.contains(&val) {
                    let fallback = key
                        .default_value
                        .or(variants.first().copied())
                        .unwrap_or("");
                    log::warn!(
                        "[settings] {} = '{}' is not a valid option ({}); resetting to '{}'",
                        key.key,
                        val,
                        variants.join(", "),
                        fallback
                    );
                    set(settings, fallback.to_string());
                }
            }

            // Bool, String, OptionStr — no clamping needed
            _ => {}
        }
    }
}

#[cfg(test)]
pub(crate) fn get_settings_path() -> PathBuf {
    match AppPaths::resolve() {
        Ok(paths) => paths.settings_file(),
        Err(_) => {
            // Fallback if AppPaths resolution fails entirely
            #[cfg(windows)]
            {
                let app_data = std::env::var("APPDATA").unwrap_or_else(|_| ".".to_string());
                PathBuf::from(app_data)
                    .join("Kiki")
                    .join("config")
                    .join("settings.json")
            }

            #[cfg(unix)]
            {
                let config_dir = std::env::var("XDG_CONFIG_HOME").unwrap_or_else(|_| {
                    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
                    format!("{}/.config", home)
                });
                PathBuf::from(config_dir)
                    .join("kiki")
                    .join("config")
                    .join("settings.json")
            }
        }
    }
}

fn migrate_settings_to_v2(settings: &mut Settings) {
    if settings.version >= 2 {
        return;
    }

    settings.version = 2;
    settings.ptt.bindings = HashMap::new();
}

fn migrate_settings_to_v3(settings: &mut Settings) {
    if settings.version >= 3 {
        return;
    }

    settings.version = 3;
    // v2 bindings used PttChannel keys (Radio1/Radio2/Ics/KikiDirect/ReservedMp)
    // which are incompatible with v3 PttTxSlot keys (TX1-TX4). Clear them.
    settings.ptt.bindings = HashMap::new();
}

/// Loads settings from an explicit file path.
///
/// If the file does not exist, default v3 settings are returned.
/// No legacy-path migration is performed — use [`get_settings`] for that.
pub fn get_settings_from(path: &Path) -> Result<Settings, SettingsError> {
    let content = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Settings {
                version: 3,
                ..Default::default()
            });
        }
        Err(source) => {
            return Err(SettingsError::Io {
                path: path.to_path_buf(),
                source,
            });
        }
    };

    let mut json_value: serde_json::Value =
        serde_json::from_str(&content).map_err(|source| SettingsError::Parse {
            path: path.to_path_buf(),
            source,
        })?;

    if let Some(object) = json_value.as_object_mut() {
        object.remove("_kiki_configuration");
    }

    let version = json_value
        .get("version")
        .and_then(|v| v.as_u64())
        .unwrap_or(1) as u32;

    let mut settings = if version == 1 {
        let mut s: Settings =
            serde_json::from_value(json_value).map_err(|source| SettingsError::Deserialize {
                path: path.to_path_buf(),
                version: 1,
                source,
            })?;
        s.version = 1;
        s.ptt = PttSettings {
            enabled: s.ptt.enabled,
            bindings: HashMap::new(),
        };
        s
    } else if version < 3 {
        // v2 bindings use old PttChannel keys (Radio1/Ics/etc.) that can't
        // deserialize into PttTxSlot. Clear them before deserializing so the
        // v3 migration succeeds.
        let mut json_mut = json_value;
        if let Some(ptt) = json_mut.get_mut("ptt") {
            // as_object_mut returns None for malformed ptt values (null/string);
            // valid v2 JSON always has ptt as an object so this is safe to skip.
            if let Some(obj) = ptt.as_object_mut() {
                obj.insert("bindings".to_string(), serde_json::json!({}));
            }
        }
        serde_json::from_value(json_mut).map_err(|source| SettingsError::Deserialize {
            path: path.to_path_buf(),
            version,
            source,
        })?
    } else {
        serde_json::from_value(json_value).map_err(|source| SettingsError::Deserialize {
            path: path.to_path_buf(),
            version,
            source,
        })?
    };

    migrate_settings_to_v2(&mut settings);
    migrate_settings_to_v3(&mut settings);

    // Clamp volume fields that may be out-of-range in hand-edited settings files.
    settings.vr.earcons.clamp_volume();

    // Clamp all ranged fields to their FieldSpec bounds.
    clamp_settings_to_spec(&mut settings);

    Ok(settings)
}

pub fn get_settings() -> Result<Settings, SettingsError> {
    let owner =
        crate::configuration::ConfigurationOwner::current().map_err(crate::SettingsError::from)?;
    let snapshot = owner
        .read(crate::configuration::ConfigurationResource::RuntimeSettings)
        .map_err(crate::SettingsError::from)?;
    match snapshot.document {
        crate::configuration::ConfigurationDocument::RuntimeSettings(s) => Ok(*s),
        _ => unreachable!(),
    }
}

/// Explicit-path fixture helper. Production writers must use ConfigurationOwner.
#[cfg(test)]
fn save_settings_to(mut settings: Settings, path: &Path) -> Result<(), SettingsError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| SettingsError::Io {
            path: parent.into(),
            source,
        })?;
    }
    settings.version = 3;
    clamp_settings_to_spec(&mut settings);
    fs::write(
        path,
        serde_json::to_vec_pretty(&settings)
            .map_err(|source| SettingsError::Serialize { source })?,
    )
    .map_err(|source| SettingsError::Io {
        path: path.into(),
        source,
    })
}

/// Restores saved PTT bindings from `settings` into the given `ptt_handler`.
pub fn restore_ptt_bindings(ptt_handler: &PttHandler, settings: &Settings) {
    for (channel, binding) in &settings.ptt.bindings {
        ptt_handler.set_binding(
            *channel,
            Some(PttBinding {
                button: JoystickButton {
                    device_uuid: binding.device_uuid.clone(),
                    device_name: binding.device_name.clone(),
                    button_code: binding.button_code,
                },
                display_name: binding.display_name.clone(),
            }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_settings() {
        let settings = Settings::default();
        assert_eq!(settings.version, 0);
        assert!(settings.audio.input_volume == 1.0);
        assert_eq!(settings.speech_session_timeout_secs, 20);
    }

    #[test]
    fn test_settings_serialization_roundtrip() {
        let settings = Settings {
            version: 1,
            ..Default::default()
        };
        let json = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.version, settings.version);
    }

    #[test]
    fn test_audio_settings_defaults() {
        let audio = AudioSettings::default();
        assert!(audio.input_device.is_none());
        assert_eq!(audio.input_volume, 1.0);
    }

    #[test]
    fn test_ptt_settings_defaults() {
        let ptt = PttSettings::default();
        assert!(ptt.enabled);
        assert!(ptt.bindings.is_empty());
    }

    #[test]
    fn test_settings_path_uses_app_paths() {
        let path = get_settings_path();
        let path_str = path.to_string_lossy();
        assert!(
            path_str.contains("config") && path_str.ends_with("settings.json"),
            "Expected AppPaths config/settings.json path, got: {}",
            path_str
        );
    }

    // ── v1 → v2 Migration Tests ──

    #[test]
    fn test_v1_to_v2_migration_drops_keyboard_binding() {
        let v1_json = r#"{
            "version": 1,
            "settings_folder": null,
            "audio": {"input_device": null, "output_device": null, "input_volume": 1.0, "output_volume": 1.0, "rio_volume": 1.0, "sfx_volume": 1.0, "system_volume": 1.0},
            "ptt": {"enabled": true, "binding": {"binding_type": "keyboard", "key": "F1"}},
            "dcs": {"install_path": null, "saved_games_path": null, "auto_detect": true},
            "services": {"auto_start": true, "start_on_boot": false}
        }"#;

        let json_value: serde_json::Value = serde_json::from_str(v1_json).unwrap();
        let mut settings: Settings = serde_json::from_value(json_value).unwrap();
        settings.version = 1;
        settings.ptt = PttSettings {
            enabled: settings.ptt.enabled,
            bindings: HashMap::new(),
        };

        assert_eq!(settings.version, 1);

        migrate_settings_to_v2(&mut settings);

        assert_eq!(settings.version, 2);
        assert!(
            settings.ptt.bindings.is_empty(),
            "v1 keyboard binding should be dropped"
        );
    }

    #[test]
    fn test_v3_fresh_install_has_empty_bindings() {
        let settings = Settings {
            version: 3,
            ..Default::default()
        };

        assert_eq!(settings.version, 3);
        assert!(settings.ptt.bindings.is_empty());
        assert!(settings.ptt.enabled);
    }

    #[test]
    fn test_ptt_binding_config_roundtrip_serialization() {
        let binding = PttBindingConfig {
            device_uuid: Some("uuid-warthog".to_string()),
            device_name: "Thrustmaster Warthog".to_string(),
            button_code: 5,
            display_name: "Warthog Button 5".to_string(),
        };

        let json = serde_json::to_string(&binding).unwrap();
        let parsed: PttBindingConfig = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.device_uuid, binding.device_uuid);
        assert_eq!(parsed.device_name, binding.device_name);
        assert_eq!(parsed.button_code, binding.button_code);
        assert_eq!(parsed.display_name, binding.display_name);
    }

    #[test]
    fn test_ptt_settings_v3_with_multiple_bindings() {
        let mut bindings = HashMap::new();
        bindings.insert(
            PttTxSlot::TX1,
            PttBindingConfig {
                device_uuid: Some("uuid-1".to_string()),
                device_name: "Warthog".to_string(),
                button_code: 0,
                display_name: "Warthog Button 0".to_string(),
            },
        );
        bindings.insert(
            PttTxSlot::TX2,
            PttBindingConfig {
                device_uuid: Some("uuid-2".to_string()),
                device_name: "Warthog".to_string(),
                button_code: 3,
                display_name: "Warthog Button 3".to_string(),
            },
        );

        let settings = Settings {
            version: 3,
            ptt: PttSettings {
                enabled: true,
                bindings,
            },
            ..Default::default()
        };

        let json = serde_json::to_string_pretty(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.version, 3);
        assert_eq!(parsed.ptt.bindings.len(), 2);
        assert!(parsed.ptt.bindings.contains_key(&PttTxSlot::TX1));
        assert!(parsed.ptt.bindings.contains_key(&PttTxSlot::TX2));
    }

    #[test]
    fn test_v2_to_v3_migration_clears_bindings() {
        let mut settings = Settings {
            version: 2,
            ..Default::default()
        };

        migrate_settings_to_v3(&mut settings);

        assert_eq!(settings.version, 3);
        assert!(
            settings.ptt.bindings.is_empty(),
            "v2 bindings should be cleared during v3 migration"
        );
    }

    #[test]
    fn test_v3_migration_is_idempotent() {
        let mut bindings = HashMap::new();
        bindings.insert(
            PttTxSlot::TX1,
            PttBindingConfig {
                device_uuid: Some("uuid-1".to_string()),
                device_name: "Warthog".to_string(),
                button_code: 0,
                display_name: "Warthog Button 0".to_string(),
            },
        );

        let mut settings = Settings {
            version: 3,
            ptt: PttSettings {
                enabled: true,
                bindings,
            },
            ..Default::default()
        };

        migrate_settings_to_v3(&mut settings);

        assert_eq!(settings.version, 3);
        assert_eq!(
            settings.ptt.bindings.len(),
            1,
            "v3 bindings should not be cleared"
        );
    }

    #[test]
    fn test_ptt_bindings_v3_roundtrip_serialization() {
        let mut bindings = HashMap::new();
        bindings.insert(
            PttTxSlot::TX1,
            PttBindingConfig {
                device_uuid: Some("uuid-1".to_string()),
                device_name: "Warthog".to_string(),
                button_code: 0,
                display_name: "Warthog Button 0".to_string(),
            },
        );
        bindings.insert(
            PttTxSlot::TX3,
            PttBindingConfig {
                device_uuid: Some("uuid-2".to_string()),
                device_name: "Virpil".to_string(),
                button_code: 7,
                display_name: "Virpil Button 7".to_string(),
            },
        );

        let ptt = PttSettings {
            enabled: true,
            bindings,
        };

        let json = serde_json::to_string(&ptt).unwrap();
        let parsed: PttSettings = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.bindings.len(), 2);
        assert!(parsed.bindings.contains_key(&PttTxSlot::TX1));
        assert!(parsed.bindings.contains_key(&PttTxSlot::TX3));
        assert_eq!(parsed.bindings[&PttTxSlot::TX1].button_code, 0);
        assert_eq!(parsed.bindings[&PttTxSlot::TX3].button_code, 7);
    }

    #[test]
    fn test_xai_settings_with_voice() {
        let json = r#"{
            "version": 2,
            "settings_folder": null,
            "audio": {"input_device": null, "output_device": null, "input_volume": 1.0, "output_volume": 1.0, "rio_volume": 1.0, "sfx_volume": 1.0, "system_volume": 1.0},
            "ptt": {"enabled": true, "bindings": {}},
            "dcs": {"install_path": null, "saved_games_path": null, "auto_detect": true},
            "services": {"auto_start": true, "start_on_boot": false},
            "xai": {"voice": "Ara", "model": null}
        }"#;

        let settings: Settings = serde_json::from_str(json).unwrap();
        assert_eq!(settings.xai.voice, Some("Ara".to_string()));
        assert_eq!(settings.xai.model, None);
        assert_eq!(settings.xai.reasoning_effort, "high");
    }

    #[test]
    fn test_xai_settings_backward_compat_no_xai_section() {
        let json = r#"{
            "version": 2,
            "settings_folder": null,
            "audio": {"input_device": null, "output_device": null, "input_volume": 1.0, "output_volume": 1.0, "rio_volume": 1.0, "sfx_volume": 1.0, "system_volume": 1.0},
            "ptt": {"enabled": true, "bindings": {}},
            "dcs": {"install_path": null, "saved_games_path": null, "auto_detect": true},
            "services": {"auto_start": true, "start_on_boot": false}
        }"#;

        let settings: Settings = serde_json::from_str(json).unwrap();
        assert_eq!(settings.xai.voice, None);
        assert_eq!(settings.xai.model, None);
        assert_eq!(settings.xai.reasoning_effort, "high");
    }

    #[test]
    fn test_xai_settings_roundtrip() {
        let settings = Settings {
            version: 2,
            xai: XaiSettings {
                voice: Some("Sal".to_string()),
                model: Some("grok-2".to_string()),
                reasoning_effort: "none".to_string(),
            },
            ..Default::default()
        };

        let json = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.xai.reasoning_effort, "none");
        assert_eq!(parsed.xai.voice, Some("Sal".to_string()));
        assert_eq!(parsed.xai.model, Some("grok-2".to_string()));
    }

    // ── VR Settings Integration Tests ──

    #[test]
    fn test_vr_settings_backward_compat_no_vr_section() {
        let json = r#"{
            "version": 2,
            "settings_folder": null,
            "audio": {"input_device": null, "output_device": null, "input_volume": 1.0, "output_volume": 1.0, "rio_volume": 1.0, "sfx_volume": 1.0, "system_volume": 1.0},
            "ptt": {"enabled": true, "bindings": {}},
            "dcs": {"install_path": null, "saved_games_path": null, "auto_detect": true},
            "services": {"auto_start": true, "start_on_boot": false}
        }"#;

        let settings: Settings = serde_json::from_str(json).unwrap();
        assert_eq!(settings.vr.safe_zone_deg, 5.0);
        assert_eq!(settings.vr.cylinder_radius_m, 1.5);
        assert_eq!(settings.vr.theme_preset, "dark");
        assert!(settings.vr.subtitle.enabled);
        assert_eq!(settings.vr.comms_card.anchor, "bottom-left");
        assert_eq!(settings.vr.checklist.dismiss_ms, 0);
    }

    #[test]
    fn test_vr_settings_roundtrip_in_settings() {
        let settings = Settings {
            version: 2,
            ..Default::default()
        };

        let json = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.vr.safe_zone_deg, settings.vr.safe_zone_deg);
        assert_eq!(parsed.vr.cylinder_radius_m, settings.vr.cylinder_radius_m);
        assert_eq!(parsed.vr.subtitle.anchor, settings.vr.subtitle.anchor);
        assert_eq!(
            parsed.vr.comms_card.max_stack,
            settings.vr.comms_card.max_stack
        );
        assert_eq!(parsed.vr.checklist.enabled, settings.vr.checklist.enabled);
    }

    // ── Lane Volume Tests (TDD) ──

    #[test]
    fn test_audio_settings_deserialize_with_lane_volumes() {
        let json = r#"{
            "input_device": null,
            "output_device": null,
            "input_volume": 1.0,
            "output_volume": 1.0,
            "rio_volume": 0.7,
            "sfx_volume": 0.9,
            "system_volume": 0.5
        }"#;

        let audio: AudioSettings = serde_json::from_str(json).unwrap();
        assert_eq!(audio.rio_volume, 0.7);
        assert_eq!(audio.sfx_volume, 0.9);
        assert_eq!(audio.system_volume, 0.5);
    }

    #[test]
    fn test_audio_settings_deserialize_without_lane_volumes_backward_compat() {
        let json = r#"{
            "input_device": null,
            "output_device": null,
            "input_volume": 1.0,
            "output_volume": 1.0
        }"#;

        let audio: AudioSettings = serde_json::from_str(json).unwrap();
        assert_eq!(audio.rio_volume, 1.0);
        assert_eq!(audio.sfx_volume, 1.0);
        assert_eq!(audio.system_volume, 1.0);
    }

    #[test]
    fn test_audio_settings_serialize_with_lane_volumes() {
        let audio = AudioSettings {
            input_device: None,
            output_device: None,
            input_volume: 1.0,
            output_volume: 1.0,
            rio_volume: 0.7,
            sfx_volume: 0.9,
            system_volume: 0.5,
        };

        let json = serde_json::to_string(&audio).unwrap();
        let parsed: AudioSettings = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.rio_volume, 0.7);
        assert_eq!(parsed.sfx_volume, 0.9);
        assert_eq!(parsed.system_volume, 0.5);
    }

    #[test]
    fn test_audio_settings_default_lane_volumes() {
        let audio = AudioSettings::default();
        assert_eq!(audio.rio_volume, 1.0);
        assert_eq!(audio.sfx_volume, 1.0);
        assert_eq!(audio.system_volume, 1.0);
    }

    #[test]
    fn test_clamp_settings_to_spec_clamps_timeout() {
        let mut settings = Settings {
            version: 3,
            speech_session_timeout_secs: 999,
            ..Default::default()
        };
        clamp_settings_to_spec(&mut settings);
        assert_eq!(settings.speech_session_timeout_secs, 120);
    }

    #[test]
    fn test_clamp_settings_to_spec_clamps_confidence_threshold() {
        let mut settings = Settings {
            version: 3,
            speech_recognition_confidence_threshold: 2.5,
            ..Default::default()
        };
        clamp_settings_to_spec(&mut settings);
        assert_eq!(settings.speech_recognition_confidence_threshold, 1.0);
    }

    #[test]
    fn test_clamp_settings_to_spec_resets_invalid_enum() {
        let mut settings = Settings {
            version: 3,
            ..Default::default()
        };
        settings.vr.theme_preset = "neon-garbage".to_string();
        clamp_settings_to_spec(&mut settings);
        // Enum fallback uses default_value ("dark") from the config registry.
        assert_eq!(settings.vr.theme_preset, "dark");
    }

    #[test]
    fn test_clamp_settings_to_spec_resets_non_finite_float() {
        let mut settings = Settings {
            version: 3,
            speech_recognition_confidence_threshold: f32::NAN,
            ..Default::default()
        };
        clamp_settings_to_spec(&mut settings);
        assert_eq!(
            settings.speech_recognition_confidence_threshold,
            DEFAULT_SPEECH_CONFIDENCE_THRESHOLD
        );
    }

    #[test]
    fn test_clamp_settings_to_spec_leaves_valid_values() {
        let mut settings = Settings {
            version: 3,
            speech_session_timeout_secs: 20,
            speech_recognition_confidence_threshold: 0.3,
            ..Default::default()
        };
        clamp_settings_to_spec(&mut settings);
        assert_eq!(settings.speech_session_timeout_secs, 20);
        assert!((settings.speech_recognition_confidence_threshold - 0.3).abs() < f32::EPSILON);
    }

    #[test]
    fn test_confidence_threshold_default() {
        let settings = Settings::default();
        assert_eq!(
            settings.speech_recognition_confidence_threshold,
            DEFAULT_SPEECH_CONFIDENCE_THRESHOLD
        );
    }

    // ── VrSettingsCompat Tests ──

    #[test]
    fn test_vr_settings_compat_default_values() {
        let vr = VrSettingsCompat::default();
        assert_eq!(vr.safe_zone_deg, 5.0);
        assert_eq!(vr.cylinder_radius_m, 1.5);
        assert_eq!(vr.cylinder_vertical_offset_m, 0.0);
        assert_eq!(vr.theme_preset, "dark");
        assert!(vr.earcons.enabled);
        assert_eq!(vr.earcons.volume, 1.0);
        assert!(vr.subtitle.enabled);
        assert_eq!(vr.subtitle.anchor, "bottom-center");
        assert_eq!(vr.comms_card.anchor, "bottom-left");
        assert_eq!(vr.checklist.anchor, "middle-right");
        assert_eq!(vr.checklist.dismiss_ms, 0);
        assert!(vr.dnd_phases.contains(&"Approach".to_string()));
        assert!(vr.dnd_phases.contains(&"Landing".to_string()));
        assert!(vr.extra.is_empty());
    }

    #[test]
    fn test_vr_settings_compat_roundtrip_serialization() {
        let original = VrSettingsCompat::default();
        let json = serde_json::to_string_pretty(&original).unwrap();
        let restored: VrSettingsCompat = serde_json::from_str(&json).unwrap();

        assert_eq!(original.safe_zone_deg, restored.safe_zone_deg);
        assert_eq!(original.cylinder_radius_m, restored.cylinder_radius_m);
        assert_eq!(
            original.cylinder_vertical_offset_m,
            restored.cylinder_vertical_offset_m
        );
        assert_eq!(original.theme_preset, restored.theme_preset);
        assert_eq!(original.subtitle.anchor, restored.subtitle.anchor);
        assert_eq!(original.comms_card.anchor, restored.comms_card.anchor);
        assert_eq!(original.checklist.anchor, restored.checklist.anchor);
    }

    #[test]
    fn test_vr_settings_compat_preserves_unknown_fields() {
        // Deserialize JSON with extra fields, serialize back, verify extras preserved.
        let json = r#"{
            "safe_zone_deg": 5.0,
            "cylinder_radius_m": 1.5,
            "cylinder_vertical_offset_m": 0.0,
            "theme_preset": "dark",
            "style_overrides": {},
            "subtitle": {"enabled": true, "anchor": "bottom-center", "max_stack": 1, "dismiss_ms": 5000, "width_m": 1.05, "depth_m": 0.20, "slice_count": 8},
            "comms_card": {"enabled": true, "anchor": "bottom-left", "max_stack": 2, "dismiss_ms": 8000, "width_m": 0.95, "depth_m": 0.34, "slice_count": 8},
            "checklist": {"enabled": true, "anchor": "middle-right", "max_stack": 1, "dismiss_ms": 0, "width_m": 0.95, "depth_m": 0.36, "slice_count": 8},
            "dnd_phases": ["Approach", "Landing"],
            "earcons": {"enabled": true, "volume": 1.0},
            "accessibility": {"shape_coding": true, "font_size_preset": "large"},
            "future_unknown_field": 42
        }"#;

        let vr: VrSettingsCompat = serde_json::from_str(json).unwrap();

        // Known fields are parsed correctly
        assert_eq!(vr.safe_zone_deg, 5.0);
        assert_eq!(vr.theme_preset, "dark");

        // Accessibility is typed; unknown fields remain captured in extra
        assert!(vr.accessibility.shape_coding);
        assert!(vr.extra.contains_key("future_unknown_field"));
        assert_eq!(
            vr.extra
                .get("future_unknown_field")
                .and_then(|v| v.as_i64()),
            Some(42)
        );

        // Round-trip: unknown fields survive serialization
        let serialized = serde_json::to_string(&vr).unwrap();
        let restored: serde_json::Value = serde_json::from_str(&serialized).unwrap();
        assert!(restored.get("accessibility").is_some());
        assert!(restored.get("future_unknown_field").is_some());
    }

    // ── Path-aware helpers tests ──

    #[test]
    fn get_settings_from_missing_file_returns_default() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("nonexistent.json");
        let settings = get_settings_from(&path).unwrap();
        assert_eq!(settings.version, 3);
        assert_eq!(settings.audio.input_volume, 1.0);
    }

    #[test]
    fn save_then_load_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        let mut settings = Settings::default();
        settings.audio.input_volume = 0.42;
        settings.dcs.auto_detect = false;
        save_settings_to(settings, &path).unwrap();

        let loaded = get_settings_from(&path).unwrap();
        assert_eq!(loaded.version, 3);
        assert!((loaded.audio.input_volume - 0.42).abs() < f32::EPSILON);
        assert!(!loaded.dcs.auto_detect);
    }
}
