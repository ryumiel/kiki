use kiki_core::paths::AppPaths;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::ptt::{JoystickButton, PttBinding, PttHandler, PttTxSlot};
use crate::RuntimeError;

const DEFAULT_SPEECH_SESSION_TIMEOUT_SECS: u64 = 20;
const MIN_SPEECH_SESSION_TIMEOUT_SECS: u64 = 5;
const MAX_SPEECH_SESSION_TIMEOUT_SECS: u64 = 120;

/// Re-use the canonical default from the speech crate to avoid drift.
const DEFAULT_SPEECH_CONFIDENCE_THRESHOLD: f32 =
    kiki_speech::orchestrator::RecognitionOrchestrator::DEFAULT_CONFIDENCE_THRESHOLD;

// ── VrSettingsCompat ────────────────────────────────────────────

/// Cross-platform mirror of `kiki_vr::VrSettings`.
///
/// On Windows, `From` impls allow lossless conversion to/from the real
/// `kiki_vr::VrSettings`.  On non-Windows platforms the compat type is
/// the sole representation.
///
/// The `accessibility` field from the original `VrSettings` is intentionally
/// not mirrored as a typed field, because its concrete type
/// (`vr_compositor::config::AccessibilityConfig`) is only available when
/// `kiki-vr` is in scope (Windows only).  Unknown fields — including
/// `accessibility` — are preserved on round-trip via `#[serde(flatten)]`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct VrSettingsCompat {
    /// Horizontal "safe zone" span in degrees (0.0–20.0).
    pub safe_zone_deg: f32,
    /// Distance from the pilot's eyes to the virtual cylinder (0.5–3.5 m).
    pub cylinder_radius_m: f32,
    /// Global vertical offset for the cylinder centre (-1.2–1.2 m).
    pub cylinder_vertical_offset_m: f32,
    /// Theme preset name: "dark", "cockpit", or "high-contrast".
    pub theme_preset: String,
    /// Optional style overrides on top of the active theme.
    pub style_overrides: StyleOverridesCompat,
    /// Subtitle widget zone configuration.
    pub subtitle: ZoneConfigCompat,
    /// Comms-card widget zone configuration.
    pub comms_card: ZoneConfigCompat,
    /// Checklist widget zone configuration.
    pub checklist: ZoneConfigCompat,
    /// Flight phases during which non-warning overlays are suppressed (DND mode).
    pub dnd_phases: Vec<String>,
    /// Audio earcon configuration for overlay event feedback.
    pub earcons: EarconConfigCompat,
    /// Catch-all for forward compatibility — preserves unknown fields on round-trip.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl VrSettingsCompat {
    /// Returns `true` if the given phase name is a configured DND phase.
    pub fn is_dnd_phase(&self, phase: &str) -> bool {
        self.dnd_phases.iter().any(|p| p == phase)
    }
}

impl Default for VrSettingsCompat {
    fn default() -> Self {
        Self {
            safe_zone_deg: 5.0,
            cylinder_radius_m: 1.5,
            cylinder_vertical_offset_m: 0.0,
            theme_preset: "dark".to_string(),
            style_overrides: StyleOverridesCompat::default(),
            subtitle: ZoneConfigCompat::default_subtitle(),
            comms_card: ZoneConfigCompat::default_comms_card(),
            checklist: ZoneConfigCompat::default_checklist(),
            dnd_phases: vec!["Approach".to_string(), "Landing".to_string()],
            earcons: EarconConfigCompat::default(),
            extra: serde_json::Map::new(),
        }
    }
}

#[cfg(windows)]
impl From<kiki_vr::VrSettings> for VrSettingsCompat {
    fn from(v: kiki_vr::VrSettings) -> Self {
        // Preserve `accessibility` (and any other non-mirrored fields) in `extra`
        // so they survive the round-trip through VrSettingsCompat.
        let mut extra = serde_json::Map::new();
        if let Ok(val) = serde_json::to_value(&v.accessibility) {
            extra.insert("accessibility".to_string(), val);
        }
        Self {
            safe_zone_deg: v.safe_zone_deg,
            cylinder_radius_m: v.cylinder_radius_m,
            cylinder_vertical_offset_m: v.cylinder_vertical_offset_m,
            theme_preset: v.theme_preset,
            style_overrides: StyleOverridesCompat::from(v.style_overrides),
            subtitle: ZoneConfigCompat::from(v.subtitle),
            comms_card: ZoneConfigCompat::from(v.comms_card),
            checklist: ZoneConfigCompat::from(v.checklist),
            dnd_phases: v.dnd_phases,
            earcons: EarconConfigCompat::from(v.earcons),
            extra,
        }
    }
}

#[cfg(windows)]
impl From<VrSettingsCompat> for kiki_vr::VrSettings {
    fn from(v: VrSettingsCompat) -> Self {
        // Recover `accessibility` from the `extra` map where it was preserved
        // during From<VrSettings> for VrSettingsCompat, or deserialized from
        // settings.json via #[serde(flatten)].
        let accessibility = v
            .extra
            .get("accessibility")
            .and_then(|val| serde_json::from_value(val.clone()).ok())
            .unwrap_or_default();
        kiki_vr::VrSettings {
            safe_zone_deg: v.safe_zone_deg,
            cylinder_radius_m: v.cylinder_radius_m,
            cylinder_vertical_offset_m: v.cylinder_vertical_offset_m,
            theme_preset: v.theme_preset,
            style_overrides: kiki_vr::vr_settings::StyleOverridesConfig::from(v.style_overrides),
            subtitle: kiki_vr::vr_settings::ZoneConfig::from(v.subtitle),
            comms_card: kiki_vr::vr_settings::ZoneConfig::from(v.comms_card),
            checklist: kiki_vr::vr_settings::ZoneConfig::from(v.checklist),
            dnd_phases: v.dnd_phases,
            earcons: kiki_vr::vr_settings::EarconConfig::from(v.earcons),
            accessibility,
        }
    }
}

// ── EarconConfigCompat ──────────────────────────────────────────

/// Cross-platform mirror of `kiki_vr::vr_settings::EarconConfig`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EarconConfigCompat {
    /// Whether earcon sounds are played on overlay events.
    pub enabled: bool,
    /// Volume multiplier applied to earcon playback (0.0–1.0).
    pub volume: f32,
}

impl EarconConfigCompat {
    /// Clamps `volume` to the valid range `[0.0, 1.0]`.
    pub fn clamp_volume(&mut self) {
        self.volume = self.volume.clamp(0.0, 1.0);
    }
}

impl Default for EarconConfigCompat {
    fn default() -> Self {
        Self {
            enabled: true,
            volume: 1.0,
        }
    }
}

#[cfg(windows)]
impl From<kiki_vr::vr_settings::EarconConfig> for EarconConfigCompat {
    fn from(e: kiki_vr::vr_settings::EarconConfig) -> Self {
        Self {
            enabled: e.enabled,
            volume: e.volume,
        }
    }
}

#[cfg(windows)]
impl From<EarconConfigCompat> for kiki_vr::vr_settings::EarconConfig {
    fn from(e: EarconConfigCompat) -> Self {
        Self {
            enabled: e.enabled,
            volume: e.volume,
        }
    }
}

// ── ZoneConfigCompat ────────────────────────────────────────────

/// Cross-platform mirror of `kiki_vr::vr_settings::ZoneConfig`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ZoneConfigCompat {
    /// Whether this widget type is rendered at all.
    pub enabled: bool,
    /// Anchor zone name (e.g. "bottom-center").
    pub anchor: String,
    /// Maximum number of widgets stacked in this zone (1–8).
    pub max_stack: u8,
    /// Auto-dismiss timer in milliseconds. 0 = sticky (never dismissed).
    pub dismiss_ms: u32,
    /// Physical width on the virtual cylinder in metres.
    pub width_m: f32,
    /// Physical height (depth) per widget in metres.
    pub depth_m: f32,
    /// Number of cylinder slices used for curved rendering.
    pub slice_count: u8,
}

impl Default for ZoneConfigCompat {
    fn default() -> Self {
        Self::default_subtitle()
    }
}

impl ZoneConfigCompat {
    /// Defaults for the **subtitle** widget zone.
    pub fn default_subtitle() -> Self {
        Self {
            enabled: true,
            anchor: "bottom-center".to_string(),
            max_stack: 1,
            dismiss_ms: 5000,
            width_m: 1.05,
            depth_m: 0.20,
            slice_count: 8,
        }
    }

    /// Defaults for the **comms-card** widget zone.
    pub fn default_comms_card() -> Self {
        Self {
            enabled: true,
            anchor: "bottom-left".to_string(),
            max_stack: 2,
            dismiss_ms: 8000,
            width_m: 0.95,
            depth_m: 0.34,
            slice_count: 8,
        }
    }

    /// Defaults for the **checklist** widget zone.
    pub fn default_checklist() -> Self {
        Self {
            enabled: true,
            anchor: "middle-right".to_string(),
            max_stack: 1,
            dismiss_ms: 0,
            width_m: 0.95,
            depth_m: 0.36,
            slice_count: 8,
        }
    }
}

#[cfg(windows)]
impl From<kiki_vr::vr_settings::ZoneConfig> for ZoneConfigCompat {
    fn from(z: kiki_vr::vr_settings::ZoneConfig) -> Self {
        Self {
            enabled: z.enabled,
            anchor: z.anchor,
            max_stack: z.max_stack,
            dismiss_ms: z.dismiss_ms,
            width_m: z.width_m,
            depth_m: z.depth_m,
            slice_count: z.slice_count,
        }
    }
}

#[cfg(windows)]
impl From<ZoneConfigCompat> for kiki_vr::vr_settings::ZoneConfig {
    fn from(z: ZoneConfigCompat) -> Self {
        Self {
            enabled: z.enabled,
            anchor: z.anchor,
            max_stack: z.max_stack,
            dismiss_ms: z.dismiss_ms,
            width_m: z.width_m,
            depth_m: z.depth_m,
            slice_count: z.slice_count,
        }
    }
}

// ── StyleOverridesCompat ────────────────────────────────────────

/// Cross-platform mirror of `kiki_vr::vr_settings::StyleOverridesConfig`.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct StyleOverridesCompat {
    pub subtitle_font_size: Option<f32>,
    pub comms_font_size: Option<f32>,
    pub checklist_font_size: Option<f32>,
    pub padding_px: Option<f32>,
    pub bg_color: Option<String>,
    pub text_color: Option<String>,
    pub border_color: Option<String>,
    pub opacity: Option<f32>,
}

#[cfg(windows)]
impl From<kiki_vr::vr_settings::StyleOverridesConfig> for StyleOverridesCompat {
    fn from(s: kiki_vr::vr_settings::StyleOverridesConfig) -> Self {
        Self {
            subtitle_font_size: s.subtitle_font_size,
            comms_font_size: s.comms_font_size,
            checklist_font_size: s.checklist_font_size,
            padding_px: s.padding_px,
            bg_color: s.bg_color,
            text_color: s.text_color,
            border_color: s.border_color,
            opacity: s.opacity,
        }
    }
}

#[cfg(windows)]
impl From<StyleOverridesCompat> for kiki_vr::vr_settings::StyleOverridesConfig {
    fn from(s: StyleOverridesCompat) -> Self {
        Self {
            subtitle_font_size: s.subtitle_font_size,
            comms_font_size: s.comms_font_size,
            checklist_font_size: s.checklist_font_size,
            padding_px: s.padding_px,
            bg_color: s.bg_color,
            text_color: s.text_color,
            border_color: s.border_color,
            opacity: s.opacity,
        }
    }
}

// ── Settings ────────────────────────────────────────────────────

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
    pub vr: VrSettingsCompat,
    #[serde(default = "default_speech_session_timeout_secs")]
    pub speech_session_timeout_secs: u64,
    #[serde(default = "default_speech_confidence_threshold")]
    pub speech_recognition_confidence_threshold: f32,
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
            vr: VrSettingsCompat::default(),
            speech_session_timeout_secs: default_speech_session_timeout_secs(),
            speech_recognition_confidence_threshold: default_speech_confidence_threshold(),
        }
    }
}

fn default_speech_session_timeout_secs() -> u64 {
    DEFAULT_SPEECH_SESSION_TIMEOUT_SECS
}

fn default_speech_confidence_threshold() -> f32 {
    DEFAULT_SPEECH_CONFIDENCE_THRESHOLD
}

fn normalize_speech_confidence_threshold(value: f32) -> f32 {
    if !value.is_finite() {
        log::warn!(
            "[settings] non-finite speech_recognition_confidence_threshold={value}; using default {}",
            DEFAULT_SPEECH_CONFIDENCE_THRESHOLD,
        );
        return DEFAULT_SPEECH_CONFIDENCE_THRESHOLD;
    }
    value.clamp(0.0, 1.0)
}

pub fn resolve_speech_confidence_threshold(settings: &Settings) -> f32 {
    normalize_speech_confidence_threshold(settings.speech_recognition_confidence_threshold)
}

fn normalize_speech_session_timeout_secs(value: u64) -> u64 {
    value.clamp(
        MIN_SPEECH_SESSION_TIMEOUT_SECS,
        MAX_SPEECH_SESSION_TIMEOUT_SECS,
    )
}

pub fn resolve_speech_session_timeout_secs(settings: &Settings) -> u64 {
    normalize_speech_session_timeout_secs(settings.speech_session_timeout_secs)
}

fn normalize_confidence_threshold_in_json(value: &mut serde_json::Value) {
    let raw = value.get("speech_recognition_confidence_threshold");
    let normalized = match raw {
        None => default_speech_confidence_threshold(),
        Some(v) => {
            if let Some(parsed) = v.as_f64() {
                let clamped = normalize_speech_confidence_threshold(parsed as f32);
                if (clamped - parsed as f32).abs() > f32::EPSILON {
                    log::warn!(
                        "[settings] speech_recognition_confidence_threshold={} out of range; clamped to {} (bounds 0.0..=1.0)",
                        parsed,
                        clamped,
                    );
                }
                clamped
            } else {
                log::warn!(
                    "[settings] malformed speech_recognition_confidence_threshold={}; using default {}",
                    v,
                    DEFAULT_SPEECH_CONFIDENCE_THRESHOLD,
                );
                default_speech_confidence_threshold()
            }
        }
    };

    if let Some(obj) = value.as_object_mut() {
        obj.insert(
            "speech_recognition_confidence_threshold".to_string(),
            serde_json::Value::from(normalized),
        );
    }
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
    #[serde(default = "default_volume", alias = "agent_volume")]
    pub rio_volume: f32,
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
            rio_volume: 1.0,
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

/// Returns the legacy settings path for backward compatibility migration.
fn get_legacy_settings_path() -> PathBuf {
    #[cfg(windows)]
    {
        let app_data = std::env::var("APPDATA").unwrap_or_else(|_| ".".to_string());
        PathBuf::from(app_data).join("kiki").join("settings.json")
    }

    #[cfg(unix)]
    {
        let config_dir = std::env::var("XDG_CONFIG_HOME").unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
            format!("{}/.config", home)
        });
        PathBuf::from(config_dir).join("kiki").join("settings.json")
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
pub fn get_settings_from(path: &Path) -> Result<Settings, RuntimeError> {
    let content = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Settings {
                version: 3,
                ..Default::default()
            });
        }
        Err(source) => {
            return Err(RuntimeError::SettingsIo {
                path: path.to_path_buf(),
                source,
            });
        }
    };

    let mut json_value: serde_json::Value =
        serde_json::from_str(&content).map_err(|source| RuntimeError::SettingsParse {
            path: path.to_path_buf(),
            source,
        })?;

    // Normalize fields in JSON before deserialization
    normalize_timeout_field_in_json(&mut json_value);
    normalize_confidence_threshold_in_json(&mut json_value);

    let version = json_value
        .get("version")
        .and_then(|v| v.as_u64())
        .unwrap_or(1) as u32;

    let mut settings = if version == 1 {
        let mut s: Settings = serde_json::from_value(json_value).map_err(|source| {
            RuntimeError::SettingsDeserialize {
                path: path.to_path_buf(),
                version: 1,
                source,
            }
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
        serde_json::from_value(json_mut).map_err(|source| RuntimeError::SettingsDeserialize {
            path: path.to_path_buf(),
            version,
            source,
        })?
    } else {
        serde_json::from_value(json_value).map_err(|source| RuntimeError::SettingsDeserialize {
            path: path.to_path_buf(),
            version,
            source,
        })?
    };

    migrate_settings_to_v2(&mut settings);
    migrate_settings_to_v3(&mut settings);

    // Clamp volume fields that may be out-of-range in hand-edited settings files.
    settings.vr.earcons.clamp_volume();

    Ok(settings)
}

pub fn get_settings() -> Result<Settings, RuntimeError> {
    let path = get_settings_path();

    // Handle legacy migration (only in the parameterless version).
    // Use metadata() instead of exists() so permission errors propagate
    // rather than being silently treated as "file missing."
    match fs::metadata(&path) {
        Ok(_) => {} // file exists, skip migration
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let legacy_path = get_legacy_settings_path();
            match fs::metadata(&legacy_path) {
                Ok(_) if legacy_path != path => {
                    if let Some(parent) = path.parent() {
                        fs::create_dir_all(parent).map_err(|source| RuntimeError::SettingsIo {
                            path: parent.to_path_buf(),
                            source,
                        })?;
                    }
                    fs::copy(&legacy_path, &path).map_err(|source| RuntimeError::SettingsIo {
                        path: path.clone(),
                        source,
                    })?;
                }
                _ => {} // no legacy file or same path — fall through to defaults
            }
        }
        Err(source) => {
            return Err(RuntimeError::SettingsIo {
                path: path.clone(),
                source,
            });
        }
    }

    get_settings_from(&path)
}

/// Saves settings to an explicit file path.
///
/// Parent directories are created if necessary. The version is always
/// set to 3 and normalization is applied to timeout and confidence fields.
pub fn save_settings_to(mut settings: Settings, path: &Path) -> Result<(), RuntimeError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| RuntimeError::SettingsIo {
            path: parent.to_path_buf(),
            source,
        })?;
    }

    settings.version = 3;
    let normalized_timeout =
        normalize_speech_session_timeout_secs(settings.speech_session_timeout_secs);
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

    let normalized_threshold =
        normalize_speech_confidence_threshold(settings.speech_recognition_confidence_threshold);
    if (normalized_threshold - settings.speech_recognition_confidence_threshold).abs()
        > f32::EPSILON
    {
        log::warn!(
            "[settings] speech_recognition_confidence_threshold={} out of range; clamped to {} (bounds 0.0..=1.0)",
            settings.speech_recognition_confidence_threshold,
            normalized_threshold,
        );
    }
    settings.speech_recognition_confidence_threshold = normalized_threshold;

    let content = serde_json::to_string_pretty(&settings)
        .map_err(|source| RuntimeError::SettingsSerialize { source })?;

    fs::write(path, content).map_err(|source| RuntimeError::SettingsIo {
        path: path.to_path_buf(),
        source,
    })?;

    Ok(())
}

pub fn save_settings(settings: Settings) -> Result<(), RuntimeError> {
    if let Ok(paths) = AppPaths::resolve() {
        paths
            .ensure_dirs()
            .map_err(|source| RuntimeError::SettingsIo {
                path: paths.root.clone(),
                source,
            })?;
    }

    let path = get_settings_path();
    save_settings_to(settings, &path)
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
            json.get("speech_session_timeout_secs")
                .and_then(|v| v.as_u64()),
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
            json.get("speech_session_timeout_secs")
                .and_then(|v| v.as_u64()),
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
            json.get("speech_session_timeout_secs")
                .and_then(|v| v.as_u64()),
            Some(120)
        );
    }

    // ── Confidence threshold normalization tests ──

    #[test]
    fn test_confidence_threshold_normalization_clamps_bounds() {
        assert_eq!(normalize_speech_confidence_threshold(-0.5), 0.0);
        assert_eq!(normalize_speech_confidence_threshold(0.3), 0.3);
        assert_eq!(normalize_speech_confidence_threshold(1.5), 1.0);
    }

    #[test]
    fn test_confidence_threshold_default() {
        let settings = Settings::default();
        assert_eq!(
            settings.speech_recognition_confidence_threshold,
            DEFAULT_SPEECH_CONFIDENCE_THRESHOLD
        );
    }

    #[test]
    fn test_confidence_threshold_json_missing_defaults() {
        let mut json = serde_json::json!({
            "version": 3,
            "audio": {},
            "ptt": {"enabled": true, "bindings": {}},
            "dcs": {"install_path": null, "saved_games_path": null, "auto_detect": true},
            "services": {"auto_start": true, "start_on_boot": false}
        });

        normalize_confidence_threshold_in_json(&mut json);
        let val = json
            .get("speech_recognition_confidence_threshold")
            .and_then(|v| v.as_f64())
            .map(|v| v as f32);
        assert_eq!(val, Some(DEFAULT_SPEECH_CONFIDENCE_THRESHOLD));
    }

    #[test]
    fn test_confidence_threshold_json_out_of_range_clamps() {
        let mut json = serde_json::json!({
            "speech_recognition_confidence_threshold": 2.5
        });
        normalize_confidence_threshold_in_json(&mut json);
        let val = json
            .get("speech_recognition_confidence_threshold")
            .and_then(|v| v.as_f64())
            .map(|v| v as f32);
        assert_eq!(val, Some(1.0));
    }

    #[test]
    fn test_confidence_threshold_json_malformed_defaults() {
        let mut json = serde_json::json!({
            "speech_recognition_confidence_threshold": "abc"
        });
        normalize_confidence_threshold_in_json(&mut json);
        let val = json
            .get("speech_recognition_confidence_threshold")
            .and_then(|v| v.as_f64())
            .map(|v| v as f32);
        assert_eq!(val, Some(DEFAULT_SPEECH_CONFIDENCE_THRESHOLD));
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

        // Unknown fields are captured in extra
        assert!(vr.extra.contains_key("accessibility"));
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
