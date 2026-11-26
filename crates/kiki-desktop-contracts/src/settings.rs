use crate::ptt::PttTxSlot;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

const DEFAULT_SPEECH_SESSION_TIMEOUT_SECS: u64 = 20;

/// Default confidence threshold shared by persisted settings and speech recognition.
pub const DEFAULT_SPEECH_CONFIDENCE_THRESHOLD: f32 = 0.3;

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
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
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
    /// Cross-platform accessibility fields; unknown storage fields remain retained.
    pub accessibility: AccessibilitySettingsCompat,
    /// Catch-all for forward compatibility — preserves unknown fields on round-trip.
    #[serde(flatten)]
    #[cfg_attr(feature = "typegen", ts(skip))]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
#[serde(default, deny_unknown_fields)]
pub struct AccessibilitySettingsCompat {
    pub shape_coding: bool,
    pub font_size_preset: String,
}
impl Default for AccessibilitySettingsCompat {
    fn default() -> Self {
        Self {
            shape_coding: false,
            font_size_preset: "readable".into(),
        }
    }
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
            accessibility: AccessibilitySettingsCompat::default(),
            extra: serde_json::Map::new(),
        }
    }
}

// ── EarconConfigCompat ──────────────────────────────────────────

/// Cross-platform mirror of `kiki_vr::vr_settings::EarconConfig`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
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

// ── ZoneConfigCompat ────────────────────────────────────────────

/// Cross-platform mirror of `kiki_vr::vr_settings::ZoneConfig`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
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

// ── StyleOverridesCompat ────────────────────────────────────────

/// Cross-platform mirror of `kiki_vr::vr_settings::StyleOverridesConfig`.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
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

// ── Settings ────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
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
    #[cfg_attr(feature = "typegen", ts(type = "number"))]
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct XaiSettings {
    #[serde(default = "default_xai_reasoning_effort")]
    pub reasoning_effort: String,
    pub voice: Option<String>,
    pub model: Option<String>,
}

fn default_xai_reasoning_effort() -> String {
    "high".to_string()
}

impl Default for XaiSettings {
    fn default() -> Self {
        Self {
            voice: None,
            model: None,
            reasoning_effort: default_xai_reasoning_effort(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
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
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct PttBindingConfig {
    pub device_uuid: Option<String>,
    pub device_name: String,
    pub button_code: u32,
    pub display_name: String,
}

/// v3 PTT settings with multi-binding support (HashMap<PttTxSlot, PttBindingConfig>).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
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
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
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
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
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
