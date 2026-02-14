//! Standalone VR preview configuration.
//!
//! Mirrors the `VrSettings` JSON schema from `src/ui-desktop/vr_settings.rs`
//! so the preview binary can load a `settings.json` without depending on
//! `naval-aviation-core`.

use serde::Deserialize;

use crate::layout::CylinderConfig;
use crate::theme::{StyleConfig, StyleOverrides, ThemePreset};
use crate::zone_layout::AnchorZone;

// ── Top-level config ────────────────────────────────────────────

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct SettingsFile {
    pub vr: VrPreviewConfig,
}

impl Default for SettingsFile {
    fn default() -> Self {
        Self {
            vr: VrPreviewConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct VrPreviewConfig {
    pub safe_zone_deg: f32,
    pub cylinder_radius_m: f32,
    pub cylinder_vertical_offset_m: f32,
    pub theme_preset: String,
    pub style_overrides: StyleOverridesJson,
    pub subtitle: ZoneConfigJson,
    pub comms_card: ZoneConfigJson,
    pub checklist: ZoneConfigJson,
}

impl Default for VrPreviewConfig {
    fn default() -> Self {
        Self {
            safe_zone_deg: 5.0,
            cylinder_radius_m: 1.5,
            cylinder_vertical_offset_m: 0.0,
            theme_preset: "dark".to_string(),
            style_overrides: StyleOverridesJson::default(),
            subtitle: ZoneConfigJson::default_subtitle(),
            comms_card: ZoneConfigJson::default_comms_card(),
            checklist: ZoneConfigJson::default_checklist(),
        }
    }
}

impl VrPreviewConfig {
    pub fn cylinder_config(&self) -> CylinderConfig {
        CylinderConfig {
            radius_m: self.cylinder_radius_m,
            center_yaw: 0.0,
            vertical_offset_m: self.cylinder_vertical_offset_m,
        }
    }

    pub fn theme_preset(&self) -> ThemePreset {
        theme_preset_from_str(&self.theme_preset)
    }

    pub fn resolved_style(&self) -> StyleConfig {
        let base = self.theme_preset().base_config();
        let overrides = self.style_overrides.to_style_overrides();
        base.with_overrides(&overrides)
    }
}

// ── Zone config ─────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ZoneConfigJson {
    pub enabled: bool,
    pub anchor: String,
    pub max_stack: u8,
    pub dismiss_ms: u32,
    pub width_m: f32,
    pub depth_m: f32,
    pub slice_count: u8,
}

impl Default for ZoneConfigJson {
    fn default() -> Self {
        Self::default_subtitle()
    }
}

impl ZoneConfigJson {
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

    pub fn anchor_zone(&self) -> AnchorZone {
        anchor_from_str(&self.anchor)
    }
}

// ── Style overrides ─────────────────────────────────────────────

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct StyleOverridesJson {
    pub subtitle_font_size: Option<f32>,
    pub title_font_size: Option<f32>,
    pub body_font_size: Option<f32>,
    pub label_font_size: Option<f32>,

    pub subtitle_padding: Option<f32>,
    pub card_padding: Option<f32>,
    pub checklist_padding: Option<f32>,

    pub subtitle_max_width: Option<u32>,
    pub card_max_width: Option<u32>,
    pub checklist_max_width: Option<u32>,

    pub line_height_factor: Option<f32>,
}

impl StyleOverridesJson {
    pub fn to_style_overrides(&self) -> StyleOverrides {
        StyleOverrides {
            subtitle_font_size: self.subtitle_font_size,
            title_font_size: self.title_font_size,
            body_font_size: self.body_font_size,
            label_font_size: self.label_font_size,

            subtitle_padding: self.subtitle_padding,
            card_padding: self.card_padding,
            checklist_padding: self.checklist_padding,

            subtitle_max_width: self.subtitle_max_width,
            card_max_width: self.card_max_width,
            checklist_max_width: self.checklist_max_width,

            line_height_factor: self.line_height_factor,

            background_panel: None,
            background_panel_alt: None,
            text_primary: None,
            text_muted: None,
            text_info: None,
            text_warning: None,
            text_error: None,
            text_executed: None,
            text_blocked: None,
        }
    }
}

// ── Helpers ─────────────────────────────────────────────────────

/// Falls back to `BottomCenter` for unrecognised values.
pub fn anchor_from_str(s: &str) -> AnchorZone {
    match s {
        "top-left" => AnchorZone::TopLeft,
        "top-center" => AnchorZone::TopCenter,
        "top-right" => AnchorZone::TopRight,
        "middle-left" => AnchorZone::MiddleLeft,
        "center" => AnchorZone::Center,
        "middle-right" => AnchorZone::MiddleRight,
        "bottom-left" => AnchorZone::BottomLeft,
        "bottom-center" => AnchorZone::BottomCenter,
        "bottom-right" => AnchorZone::BottomRight,
        _ => {
            eprintln!("[vr-compositor] unknown anchor '{s}', falling back to bottom-center");
            AnchorZone::BottomCenter
        }
    }
}

/// Falls back to `Dark` for unrecognised values.
pub fn theme_preset_from_str(s: &str) -> ThemePreset {
    match s {
        "dark" => ThemePreset::Dark,
        "cockpit" => ThemePreset::Cockpit,
        "high_contrast" | "high-contrast" => ThemePreset::HighContrast,
        _ => {
            eprintln!("[vr-compositor] unknown theme preset '{s}', falling back to dark");
            ThemePreset::Dark
        }
    }
}

// ── Tests ───────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_vr_preview_config_matches_vr_settings_defaults() {
        let cfg = VrPreviewConfig::default();
        assert_eq!(cfg.safe_zone_deg, 5.0);
        assert_eq!(cfg.cylinder_radius_m, 1.5);
        assert_eq!(cfg.cylinder_vertical_offset_m, 0.0);
        assert_eq!(cfg.theme_preset, "dark");
        assert_eq!(cfg.subtitle.anchor, "bottom-center");
        assert_eq!(cfg.comms_card.anchor, "bottom-left");
        assert_eq!(cfg.checklist.anchor, "middle-right");
    }

    #[test]
    fn deserialize_empty_json_produces_defaults() {
        let cfg: SettingsFile = serde_json::from_str("{}").unwrap();
        assert_eq!(cfg.vr.safe_zone_deg, 5.0);
        assert_eq!(cfg.vr.subtitle.width_m, 1.05);
    }

    #[test]
    fn deserialize_partial_json_fills_defaults() {
        let json = r#"{
            "vr": {
                "safe_zone_deg": 10.0,
                "theme_preset": "cockpit",
                "subtitle": { "anchor": "top-center", "width_m": 1.2 }
            }
        }"#;
        let cfg: SettingsFile = serde_json::from_str(json).unwrap();
        assert_eq!(cfg.vr.safe_zone_deg, 10.0);
        assert_eq!(cfg.vr.theme_preset, "cockpit");
        assert_eq!(cfg.vr.subtitle.anchor, "top-center");
        assert_eq!(cfg.vr.subtitle.width_m, 1.2);

        assert_eq!(cfg.vr.cylinder_radius_m, 1.5);
        assert_eq!(cfg.vr.comms_card.anchor, "bottom-left");
        assert_eq!(cfg.vr.subtitle.depth_m, 0.20);
    }

    #[test]
    fn anchor_from_str_all_nine() {
        assert_eq!(anchor_from_str("top-left"), AnchorZone::TopLeft);
        assert_eq!(anchor_from_str("top-center"), AnchorZone::TopCenter);
        assert_eq!(anchor_from_str("top-right"), AnchorZone::TopRight);
        assert_eq!(anchor_from_str("middle-left"), AnchorZone::MiddleLeft);
        assert_eq!(anchor_from_str("center"), AnchorZone::Center);
        assert_eq!(anchor_from_str("middle-right"), AnchorZone::MiddleRight);
        assert_eq!(anchor_from_str("bottom-left"), AnchorZone::BottomLeft);
        assert_eq!(anchor_from_str("bottom-center"), AnchorZone::BottomCenter);
        assert_eq!(anchor_from_str("bottom-right"), AnchorZone::BottomRight);
    }

    #[test]
    fn anchor_from_str_unknown_falls_back() {
        assert_eq!(anchor_from_str("nowhere"), AnchorZone::BottomCenter);
    }

    #[test]
    fn theme_preset_from_str_variants() {
        assert_eq!(theme_preset_from_str("dark"), ThemePreset::Dark);
        assert_eq!(theme_preset_from_str("cockpit"), ThemePreset::Cockpit);
        assert_eq!(
            theme_preset_from_str("high_contrast"),
            ThemePreset::HighContrast
        );
        assert_eq!(
            theme_preset_from_str("high-contrast"),
            ThemePreset::HighContrast
        );
        assert_eq!(theme_preset_from_str("unknown"), ThemePreset::Dark);
    }

    #[test]
    fn cylinder_config_from_vr_preview() {
        let cfg = VrPreviewConfig {
            cylinder_radius_m: 2.0,
            cylinder_vertical_offset_m: 0.3,
            ..Default::default()
        };
        let cyl = cfg.cylinder_config();
        assert_eq!(cyl.radius_m, 2.0);
        assert_eq!(cyl.vertical_offset_m, 0.3);
        assert_eq!(cyl.center_yaw, 0.0);
    }

    #[test]
    fn resolved_style_applies_overrides() {
        let cfg = VrPreviewConfig {
            theme_preset: "dark".to_string(),
            style_overrides: StyleOverridesJson {
                body_font_size: Some(42.0),
                ..Default::default()
            },
            ..Default::default()
        };
        let style = cfg.resolved_style();
        assert_eq!(style.body_font_size, 42.0);

        assert_eq!(style.subtitle_font_size, 34.0);
    }
}
