use naval_aviation_core::paths::AppPaths;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use crate::ptt::handler::PttTxSlot;
use jarvis_vr::VrSettings;

const DEFAULT_SPEECH_SESSION_TIMEOUT_SECS: u64 = 20;
const MIN_SPEECH_SESSION_TIMEOUT_SECS: u64 = 5;
const MAX_SPEECH_SESSION_TIMEOUT_SECS: u64 = 120;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub version: u32,
    pub settings_folder: Option<String>,
    pub audio: AudioSettings,
    pub ptt: PttSettings,
    pub dcs: DcsSettings,
    pub services: ServiceSettings,
    #[serde(default)]
    pub xai: XaiSettings,
    #[serde(default)]
    pub vr: VrSettings,
    #[serde(default = "default_speech_session_timeout_secs")]
    pub speech_session_timeout_secs: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: 0,
            settings_folder: None,
            audio: AudioSettings::default(),
            ptt: PttSettings::default(),
            dcs: DcsSettings::default(),
            services: ServiceSettings::default(),
            xai: XaiSettings::default(),
            vr: VrSettings::default(),
            speech_session_timeout_secs: default_speech_session_timeout_secs(),
        }
    }
}

fn default_speech_session_timeout_secs() -> u64 {
    DEFAULT_SPEECH_SESSION_TIMEOUT_SECS
}

fn normalize_speech_session_timeout_secs(value: u64) -> u64 {
    value.clamp(
        MIN_SPEECH_SESSION_TIMEOUT_SECS,
        MAX_SPEECH_SESSION_TIMEOUT_SECS,
    )
}

pub(crate) fn resolve_speech_session_timeout_secs(settings: &Settings) -> u64 {
    normalize_speech_session_timeout_secs(settings.speech_session_timeout_secs)
}

fn normalize_timeout_field_in_json(value: &mut serde_json::Value) {
    let raw = value.get("speech_session_timeout_secs");
    let normalized = match raw {
        None => default_speech_session_timeout_secs(),
        Some(v) => {
            if let Some(parsed) = v.as_u64() {
                let clamped = normalize_speech_session_timeout_secs(parsed);
                if clamped != parsed {
                    log::warn!(
                        "[settings] speech_session_timeout_secs={} out of range; clamped to {} (bounds {}..={})",
                        parsed,
                        clamped,
                        MIN_SPEECH_SESSION_TIMEOUT_SECS,
                        MAX_SPEECH_SESSION_TIMEOUT_SECS,
                    );
                }
                clamped
            } else {
                log::warn!(
                    "[settings] malformed speech_session_timeout_secs={}; using default {}",
                    v,
                    DEFAULT_SPEECH_SESSION_TIMEOUT_SECS,
                );
                default_speech_session_timeout_secs()
            }
        }
    };

    if let Some(obj) = value.as_object_mut() {
        obj.insert(
            "speech_session_timeout_secs".to_string(),
            serde_json::Value::from(normalized),
        );
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct XaiSettings {
    pub voice: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioSettings {
    pub input_device: Option<String>,
    pub output_device: Option<String>,
    pub input_volume: f32,
    pub output_volume: f32,
    #[serde(default = "default_volume")]
    pub agent_volume: f32,
    #[serde(default = "default_volume")]
    pub sfx_volume: f32,
    #[serde(default = "default_volume")]
    pub system_volume: f32,
}

fn default_volume() -> f32 {
    1.0
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            input_device: None,
            output_device: None,
            input_volume: 1.0,
            output_volume: 1.0,
            agent_volume: 1.0,
            sfx_volume: 1.0,
            system_volume: 1.0,
        }
    }
}

/// PTT binding configuration for a single TX slot.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PttBindingConfig {
    pub device_uuid: Option<String>,
    pub device_name: String,
    pub button_code: u32,
    pub display_name: String,
}

/// v3 PTT settings with multi-binding support (HashMap<PttTxSlot, PttBindingConfig>).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PttSettings {
    pub enabled: bool,
    #[serde(default)]
    pub bindings: HashMap<PttTxSlot, PttBindingConfig>,
}

impl Default for PttSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            bindings: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DcsSettings {
    pub install_path: Option<String>,
    pub saved_games_path: Option<String>,
    pub auto_detect: bool,
}

impl Default for DcsSettings {
    fn default() -> Self {
        Self {
            install_path: None,
            saved_games_path: None,
            auto_detect: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceSettings {
    pub auto_start: bool,
    pub start_on_boot: bool,
}

impl Default for ServiceSettings {
    fn default() -> Self {
        Self {
            auto_start: true,
            start_on_boot: false,
        }
    }
}

pub(crate) fn get_settings_path() -> PathBuf {
    match AppPaths::resolve() {
        Ok(paths) => paths.settings_file(),
        Err(_) => {
            // Fallback if AppPaths resolution fails entirely
            #[cfg(windows)]
            {
                let app_data = std::env::var("APPDATA").unwrap_or_else(|_| ".".to_string());
                PathBuf::from(app_data)
                    .join("Jarvis")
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
                    .join("jarvis")
                    .join("config")
                    .join("settings.json")
            }
        }
    }
}

/// Returns the legacy settings path for backward compatibility migration.
fn get_legacy_settings_path() -> PathBuf {
    #[cfg(windows)]
    {
        let app_data = std::env::var("APPDATA").unwrap_or_else(|_| ".".to_string());
        PathBuf::from(app_data).join("jarvis").join("settings.json")
    }

    #[cfg(unix)]
    {
        let config_dir = std::env::var("XDG_CONFIG_HOME").unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
            format!("{}/.config", home)
        });
        PathBuf::from(config_dir)
            .join("jarvis")
            .join("settings.json")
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
    // v2 bindings used PttChannel keys (Radio1/Radio2/Ics/JarvisDirect/ReservedMp)
    // which are incompatible with v3 PttTxSlot keys (TX1-TX4). Clear them.
    settings.ptt.bindings = HashMap::new();
}

#[tauri::command]
pub fn get_settings() -> Result<Settings, String> {
    let path = get_settings_path();

    if !path.exists() {
        let legacy_path = get_legacy_settings_path();
        if legacy_path.exists() && legacy_path != path {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create config directory: {}", e))?;
            }
            fs::copy(&legacy_path, &path)
                .map_err(|e| format!("Failed to migrate settings from legacy path: {}", e))?;
        } else {
            let settings = Settings {
                version: 3,
                ..Default::default()
            };
            return Ok(settings);
        }
    }

    let content =
        fs::read_to_string(&path).map_err(|e| format!("Failed to read settings: {}", e))?;

    let mut json_value: serde_json::Value =
        serde_json::from_str(&content).map_err(|e| format!("Failed to parse settings: {}", e))?;

    normalize_timeout_field_in_json(&mut json_value);

    let version = json_value
        .get("version")
        .and_then(|v| v.as_u64())
        .unwrap_or(1) as u32;

    let mut settings = if version == 1 {
        let mut s: Settings = serde_json::from_value(json_value)
            .map_err(|e| format!("Failed to deserialize v1 settings: {}", e))?;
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
        serde_json::from_value(json_mut)
            .map_err(|e| format!("Failed to deserialize v2 settings: {}", e))?
    } else {
        serde_json::from_value(json_value)
            .map_err(|e| format!("Failed to deserialize settings: {}", e))?
    };

    migrate_settings_to_v2(&mut settings);
    migrate_settings_to_v3(&mut settings);

    // Clamp volume fields that may be out-of-range in hand-edited settings files.
    settings.vr.earcons.clamp_volume();

    Ok(settings)
}

#[tauri::command]
pub fn save_settings(mut settings: Settings) -> Result<(), String> {
    if let Ok(paths) = AppPaths::resolve() {
        paths
            .ensure_dirs()
            .map_err(|e| format!("Failed to create app directories: {}", e))?;
    }

    let path = get_settings_path();

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create settings directory: {}", e))?;
    }

    settings.version = 3;
    let normalized_timeout = normalize_speech_session_timeout_secs(settings.speech_session_timeout_secs);
    if normalized_timeout != settings.speech_session_timeout_secs {
        log::warn!(
            "[settings] speech_session_timeout_secs={} out of range; clamped to {} (bounds {}..={})",
            settings.speech_session_timeout_secs,
            normalized_timeout,
            MIN_SPEECH_SESSION_TIMEOUT_SECS,
            MAX_SPEECH_SESSION_TIMEOUT_SECS,
        );
    }
    settings.speech_session_timeout_secs = normalized_timeout;

    let content = serde_json::to_string_pretty(&settings)
        .map_err(|e| format!("Failed to serialize settings: {}", e))?;

    fs::write(&path, content).map_err(|e| format!("Failed to write settings: {}", e))?;

    Ok(())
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
            "audio": {"input_device": null, "output_device": null, "input_volume": 1.0, "output_volume": 1.0, "agent_volume": 1.0, "sfx_volume": 1.0, "system_volume": 1.0},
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
            "audio": {"input_device": null, "output_device": null, "input_volume": 1.0, "output_volume": 1.0, "agent_volume": 1.0, "sfx_volume": 1.0, "system_volume": 1.0},
            "ptt": {"enabled": true, "bindings": {}},
            "dcs": {"install_path": null, "saved_games_path": null, "auto_detect": true},
            "services": {"auto_start": true, "start_on_boot": false},
            "xai": {"voice": "Ara", "model": null}
        }"#;

        let settings: Settings = serde_json::from_str(json).unwrap();
        assert_eq!(settings.xai.voice, Some("Ara".to_string()));
        assert_eq!(settings.xai.model, None);
    }

    #[test]
    fn test_xai_settings_backward_compat_no_xai_section() {
        let json = r#"{
            "version": 2,
            "settings_folder": null,
            "audio": {"input_device": null, "output_device": null, "input_volume": 1.0, "output_volume": 1.0, "agent_volume": 1.0, "sfx_volume": 1.0, "system_volume": 1.0},
            "ptt": {"enabled": true, "bindings": {}},
            "dcs": {"install_path": null, "saved_games_path": null, "auto_detect": true},
            "services": {"auto_start": true, "start_on_boot": false}
        }"#;

        let settings: Settings = serde_json::from_str(json).unwrap();
        assert_eq!(settings.xai.voice, None);
        assert_eq!(settings.xai.model, None);
    }

    #[test]
    fn test_xai_settings_roundtrip() {
        let settings = Settings {
            version: 2,
            xai: XaiSettings {
                voice: Some("Sal".to_string()),
                model: Some("grok-2".to_string()),
            },
            ..Default::default()
        };

        let json = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.xai.voice, Some("Sal".to_string()));
        assert_eq!(parsed.xai.model, Some("grok-2".to_string()));
    }

    // ── VR Settings Integration Tests ──

    #[test]
    fn test_vr_settings_backward_compat_no_vr_section() {
        let json = r#"{
            "version": 2,
            "settings_folder": null,
            "audio": {"input_device": null, "output_device": null, "input_volume": 1.0, "output_volume": 1.0, "agent_volume": 1.0, "sfx_volume": 1.0, "system_volume": 1.0},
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
            "agent_volume": 0.7,
            "sfx_volume": 0.9,
            "system_volume": 0.5
        }"#;

        let audio: AudioSettings = serde_json::from_str(json).unwrap();
        assert_eq!(audio.agent_volume, 0.7);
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
        assert_eq!(audio.agent_volume, 1.0);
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
            agent_volume: 0.7,
            sfx_volume: 0.9,
            system_volume: 0.5,
        };

        let json = serde_json::to_string(&audio).unwrap();
        let parsed: AudioSettings = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.agent_volume, 0.7);
        assert_eq!(parsed.sfx_volume, 0.9);
        assert_eq!(parsed.system_volume, 0.5);
    }

    #[test]
    fn test_audio_settings_default_lane_volumes() {
        let audio = AudioSettings::default();
        assert_eq!(audio.agent_volume, 1.0);
        assert_eq!(audio.sfx_volume, 1.0);
        assert_eq!(audio.system_volume, 1.0);
    }

    #[test]
    fn test_timeout_normalization_clamps_bounds() {
        assert_eq!(normalize_speech_session_timeout_secs(1), 5);
        assert_eq!(normalize_speech_session_timeout_secs(20), 20);
        assert_eq!(normalize_speech_session_timeout_secs(999), 120);
    }

    #[test]
    fn test_timeout_json_missing_defaults() {
        let mut json = serde_json::json!({
            "version": 3,
            "audio": {},
            "ptt": {"enabled": true, "bindings": {}},
            "dcs": {"install_path": null, "saved_games_path": null, "auto_detect": true},
            "services": {"auto_start": true, "start_on_boot": false}
        });

        normalize_timeout_field_in_json(&mut json);
        assert_eq!(
            json.get("speech_session_timeout_secs").and_then(|v| v.as_u64()),
            Some(20)
        );
    }

    #[test]
    fn test_timeout_json_malformed_defaults() {
        let mut json = serde_json::json!({
            "speech_session_timeout_secs": "abc"
        });
        normalize_timeout_field_in_json(&mut json);
        assert_eq!(
            json.get("speech_session_timeout_secs").and_then(|v| v.as_u64()),
            Some(20)
        );
    }

    #[test]
    fn test_timeout_json_out_of_range_clamps() {
        let mut json = serde_json::json!({
            "speech_session_timeout_secs": 999
        });
        normalize_timeout_field_in_json(&mut json);
        assert_eq!(
            json.get("speech_session_timeout_secs").and_then(|v| v.as_u64()),
            Some(120)
        );
    }
}
