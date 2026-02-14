use serde::{Deserialize, Serialize};

/// Valid anchor zone strings for the 3x3 VR overlay grid.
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

/// Returns `true` if the given string is a recognised anchor zone name.
pub fn is_valid_anchor(anchor: &str) -> bool {
    VALID_ANCHORS.contains(&anchor)
}

// ── VrSettings ──────────────────────────────────────────────────

/// Top-level VR overlay configuration persisted in `settings.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct VrSettings {
    /// Horizontal "safe zone" span in degrees (0.0–20.0).
    pub safe_zone_deg: f32,
    /// Distance from the pilot's eyes to the virtual cylinder (0.5–3.5 m).
    pub cylinder_radius_m: f32,
    /// Global vertical offset for the cylinder centre (-1.2–1.2 m).
    pub cylinder_vertical_offset_m: f32,
    /// Theme preset name: "dark", "cockpit", or "high-contrast".
    pub theme_preset: String,
    /// Optional style overrides on top of the active theme.
    pub style_overrides: StyleOverridesConfig,
    /// Subtitle widget zone configuration.
    pub subtitle: ZoneConfig,
    /// Comms-card widget zone configuration.
    pub comms_card: ZoneConfig,
    /// Checklist widget zone configuration.
    pub checklist: ZoneConfig,
}

impl Default for VrSettings {
    fn default() -> Self {
        Self {
            safe_zone_deg: 5.0,
            cylinder_radius_m: 1.5,
            cylinder_vertical_offset_m: 0.0,
            theme_preset: "dark".to_string(),
            style_overrides: StyleOverridesConfig::default(),
            subtitle: ZoneConfig::default_subtitle(),
            comms_card: ZoneConfig::default_comms_card(),
            checklist: ZoneConfig::default_checklist(),
        }
    }
}

// ── ZoneConfig ──────────────────────────────────────────────────

/// Per-widget zone configuration (position, stacking, sizing).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ZoneConfig {
    /// Whether this widget type is rendered at all.
    pub enabled: bool,
    /// Anchor zone name (e.g. "bottom-center"). See [`VALID_ANCHORS`].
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

impl Default for ZoneConfig {
    fn default() -> Self {
        Self::default_subtitle()
    }
}

impl ZoneConfig {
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

// ── StyleOverridesConfig ────────────────────────────────────────

/// JSON-friendly style overrides. Every field is optional — `None` means
/// "use the value from the active theme preset".
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct StyleOverridesConfig {
    pub subtitle_font_size: Option<f32>,
    pub comms_font_size: Option<f32>,
    pub checklist_font_size: Option<f32>,
    pub padding_px: Option<f32>,
    pub bg_color: Option<String>,
    pub text_color: Option<String>,
    pub border_color: Option<String>,
    pub opacity: Option<f32>,
}

// ── Tests ───────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_vr_settings_values() {
        let vr = VrSettings::default();
        assert_eq!(vr.safe_zone_deg, 5.0);
        assert_eq!(vr.cylinder_radius_m, 1.5);
        assert_eq!(vr.cylinder_vertical_offset_m, 0.0);
        assert_eq!(vr.theme_preset, "dark");
    }

    #[test]
    fn test_default_zone_configs() {
        let vr = VrSettings::default();

        assert!(vr.subtitle.enabled);
        assert_eq!(vr.subtitle.anchor, "bottom-center");
        assert_eq!(vr.subtitle.max_stack, 1);
        assert_eq!(vr.subtitle.dismiss_ms, 5000);
        assert_eq!(vr.subtitle.width_m, 1.05);
        assert_eq!(vr.subtitle.depth_m, 0.20);
        assert_eq!(vr.subtitle.slice_count, 8);

        assert!(vr.comms_card.enabled);
        assert_eq!(vr.comms_card.anchor, "bottom-left");
        assert_eq!(vr.comms_card.max_stack, 2);
        assert_eq!(vr.comms_card.dismiss_ms, 8000);
        assert_eq!(vr.comms_card.width_m, 0.95);
        assert_eq!(vr.comms_card.depth_m, 0.34);

        assert!(vr.checklist.enabled);
        assert_eq!(vr.checklist.anchor, "middle-right");
        assert_eq!(vr.checklist.max_stack, 1);
        assert_eq!(vr.checklist.dismiss_ms, 0);
        assert_eq!(vr.checklist.width_m, 0.95);
        assert_eq!(vr.checklist.depth_m, 0.36);
    }

    #[test]
    fn test_vr_settings_roundtrip_serialization() {
        let original = VrSettings::default();
        let json = serde_json::to_string_pretty(&original).unwrap();
        let restored: VrSettings = serde_json::from_str(&json).unwrap();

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
    fn test_zone_config_roundtrip_serialization() {
        let zone = ZoneConfig::default_comms_card();
        let json = serde_json::to_string(&zone).unwrap();
        let restored: ZoneConfig = serde_json::from_str(&json).unwrap();

        assert_eq!(zone.enabled, restored.enabled);
        assert_eq!(zone.anchor, restored.anchor);
        assert_eq!(zone.max_stack, restored.max_stack);
        assert_eq!(zone.dismiss_ms, restored.dismiss_ms);
        assert_eq!(zone.width_m, restored.width_m);
        assert_eq!(zone.depth_m, restored.depth_m);
        assert_eq!(zone.slice_count, restored.slice_count);
    }

    #[test]
    fn test_style_overrides_roundtrip_serialization() {
        let overrides = StyleOverridesConfig {
            subtitle_font_size: Some(28.0),
            comms_font_size: None,
            checklist_font_size: Some(24.0),
            padding_px: Some(12.0),
            bg_color: Some("#000000CC".to_string()),
            text_color: Some("#FFFFFF".to_string()),
            border_color: None,
            opacity: Some(0.9),
        };

        let json = serde_json::to_string(&overrides).unwrap();
        let restored: StyleOverridesConfig = serde_json::from_str(&json).unwrap();

        assert_eq!(overrides.subtitle_font_size, restored.subtitle_font_size);
        assert_eq!(overrides.comms_font_size, restored.comms_font_size);
        assert_eq!(overrides.bg_color, restored.bg_color);
        assert_eq!(overrides.opacity, restored.opacity);
    }

    #[test]
    fn test_valid_anchor_strings_cover_all_nine_zones() {
        let all_anchors = [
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
        for anchor in &all_anchors {
            assert!(
                is_valid_anchor(anchor),
                "'{}' should be a valid anchor",
                anchor
            );
        }
        assert_eq!(all_anchors.len(), 9);
    }

    #[test]
    fn test_invalid_anchor_string_rejected() {
        assert!(!is_valid_anchor("top_left"));
        assert!(!is_valid_anchor("TopLeft"));
        assert!(!is_valid_anchor("nowhere"));
        assert!(!is_valid_anchor(""));
    }

    #[test]
    fn test_deserialize_empty_json_produces_defaults() {
        let vr: VrSettings = serde_json::from_str("{}").unwrap();
        let def = VrSettings::default();

        assert_eq!(vr.safe_zone_deg, def.safe_zone_deg);
        assert_eq!(vr.cylinder_radius_m, def.cylinder_radius_m);
        assert_eq!(vr.theme_preset, def.theme_preset);
        assert_eq!(vr.subtitle.anchor, def.subtitle.anchor);
        assert_eq!(vr.comms_card.dismiss_ms, def.comms_card.dismiss_ms);
        assert_eq!(vr.checklist.dismiss_ms, 0);
    }

    #[test]
    fn test_partial_json_fills_missing_fields_with_defaults() {
        let json = r#"{
            "safe_zone_deg": 10.0,
            "subtitle": { "anchor": "top-center", "max_stack": 3 }
        }"#;
        let vr: VrSettings = serde_json::from_str(json).unwrap();

        assert_eq!(vr.safe_zone_deg, 10.0);
        assert_eq!(vr.cylinder_radius_m, 1.5);
        assert_eq!(vr.subtitle.anchor, "top-center");
        assert_eq!(vr.subtitle.max_stack, 3);
        assert_eq!(vr.subtitle.dismiss_ms, 5000);
        assert_eq!(vr.comms_card.anchor, "bottom-left");
    }
}
