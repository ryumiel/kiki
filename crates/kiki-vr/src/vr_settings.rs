#[cfg(windows)]
mod desktop_contracts;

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

// ── EarconConfig ────────────────────────────────────────────────

/// Audio earcon configuration for VR overlay feedback sounds.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EarconConfig {
    /// Whether earcon sounds are played on overlay events.
    pub enabled: bool,
    /// Volume multiplier applied to earcon playback (0.0–1.0).
    pub volume: f32,
}

impl EarconConfig {
    /// Clamps `volume` to the valid range `[0.0, 1.0]`.
    pub fn clamp_volume(&mut self) {
        self.volume = self.volume.clamp(0.0, 1.0);
    }
}

impl Default for EarconConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            volume: 1.0,
        }
    }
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
    /// Flight phases during which non-warning overlays are suppressed (DND mode).
    /// Overlays received during DND are queued (cap 16) and replayed on phase exit.
    /// Default: ["Approach", "Landing"].
    pub dnd_phases: Vec<String>,
    /// Audio earcon configuration for overlay event feedback.
    pub earcons: EarconConfig,
    /// Accessibility configuration (shape coding, font size preset).
    #[serde(default)]
    pub accessibility: kiki_vr_compositor::config::AccessibilityConfig,
}

impl VrSettings {
    /// Map the persisted VR fields to the standalone compositor's visual
    /// configuration using the same style mapping as the flight overlay.
    pub fn into_preview_config(self) -> kiki_vr_compositor::config::VrPreviewConfig {
        use kiki_vr_compositor::config::{VrPreviewConfig, ZoneConfigJson};

        let zone = |zone: ZoneConfig| ZoneConfigJson {
            enabled: zone.enabled,
            anchor: zone.anchor,
            max_stack: zone.max_stack,
            dismiss_ms: zone.dismiss_ms,
            width_m: zone.width_m,
            depth_m: zone.depth_m,
            slice_count: zone.slice_count,
        };

        VrPreviewConfig {
            safe_zone_deg: self.safe_zone_deg,
            cylinder_radius_m: self.cylinder_radius_m,
            cylinder_vertical_offset_m: self.cylinder_vertical_offset_m,
            theme_preset: self.theme_preset,
            style_overrides: self.style_overrides.to_style_overrides(),
            subtitle: zone(self.subtitle),
            comms_card: zone(self.comms_card),
            checklist: zone(self.checklist),
            accessibility: self.accessibility,
        }
    }

    /// Returns `true` if the given phase name is a configured DND phase.
    pub fn is_dnd_phase(&self, phase: &str) -> bool {
        self.dnd_phases.iter().any(|p| p == phase)
    }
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
            dnd_phases: vec!["Approach".to_string(), "Landing".to_string()],
            earcons: EarconConfig::default(),
            accessibility: kiki_vr_compositor::config::AccessibilityConfig::default(),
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

impl StyleOverridesConfig {
    /// Convert to the compositor's [`kiki_vr_compositor::theme::StyleOverrides`].
    ///
    /// Hex colours are parsed with [`hex_to_rgba`]; if a colour string is
    /// malformed the field is silently ignored (treated as `None`).
    /// `opacity` modulates the alpha channel of `background_panel` and
    /// `background_panel_alt` independently of any explicit `bg_color`.
    pub fn to_style_overrides(&self) -> kiki_vr_compositor::theme::StyleOverrides {
        let bg = self.bg_color.as_deref().and_then(hex_to_rgba);

        let text = self.text_color.as_deref().and_then(hex_to_rgba);

        // Apply opacity override to background colours when present.
        let apply_opacity = |rgba: Option<[f32; 4]>| -> Option<[f32; 4]> {
            match (rgba, self.opacity) {
                (Some([r, g, b, _a]), Some(op)) => Some([r, g, b, op.clamp(0.0, 1.0)]),
                (Some(c), None) => Some(c),
                (None, Some(op)) => Some([0.0, 0.0, 0.0, op.clamp(0.0, 1.0)]),
                (None, None) => None,
            }
        };

        kiki_vr_compositor::theme::StyleOverrides {
            subtitle_font_size: self.subtitle_font_size,
            // comms_font_size maps to body_font_size (used for comms card body text)
            body_font_size: self.comms_font_size,
            // checklist_font_size maps to label_font_size (used for checklist items)
            label_font_size: self.checklist_font_size,
            // padding_px applies uniformly across all widget padding fields
            subtitle_padding: self.padding_px,
            card_padding: self.padding_px,
            checklist_padding: self.padding_px,
            background_panel: apply_opacity(bg),
            background_panel_alt: apply_opacity(bg),
            text_primary: text,
            // All remaining fields left as None (use theme preset values).
            ..Default::default()
        }
    }
}

/// Parse a CSS hex colour string (`#RGB`, `#RRGGBB`, `#RRGGBBAA`) to `[f32; 4]`.
///
/// Returns `None` if the string cannot be parsed.
pub fn hex_to_rgba(hex: &str) -> Option<[f32; 4]> {
    let hex = hex.strip_prefix('#').unwrap_or(hex);
    if !hex.is_ascii() {
        return None;
    }
    let parse_byte = |s: &str| u8::from_str_radix(s, 16).ok();

    match hex.len() {
        3 => {
            // #RGB → #RRGGBB
            let r = parse_byte(&hex[0..1].repeat(2))?;
            let g = parse_byte(&hex[1..2].repeat(2))?;
            let b = parse_byte(&hex[2..3].repeat(2))?;
            Some([r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0])
        }
        6 => {
            let r = parse_byte(&hex[0..2])?;
            let g = parse_byte(&hex[2..4])?;
            let b = parse_byte(&hex[4..6])?;
            Some([r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0])
        }
        8 => {
            let r = parse_byte(&hex[0..2])?;
            let g = parse_byte(&hex[2..4])?;
            let b = parse_byte(&hex[4..6])?;
            let a = parse_byte(&hex[6..8])?;
            Some([
                r as f32 / 255.0,
                g as f32 / 255.0,
                b as f32 / 255.0,
                a as f32 / 255.0,
            ])
        }
        _ => None,
    }
}

// ── Tests ───────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_preview_maps_runtime_style_and_widget_geometry() {
        let settings = VrSettings {
            safe_zone_deg: 11.0,
            cylinder_radius_m: 2.0,
            cylinder_vertical_offset_m: -0.3,
            theme_preset: "cockpit".into(),
            comms_card: ZoneConfig {
                enabled: false,
                anchor: "top-left".into(),
                width_m: 1.8,
                depth_m: 0.55,
                slice_count: 17,
                ..ZoneConfig::default_comms_card()
            },
            style_overrides: StyleOverridesConfig {
                subtitle_font_size: Some(36.0),
                comms_font_size: Some(26.0),
                checklist_font_size: Some(21.0),
                padding_px: Some(11.0),
                bg_color: Some("#123456".into()),
                text_color: Some("#abcdef".into()),
                opacity: Some(0.75),
                ..Default::default()
            },
            ..VrSettings::default()
        };
        let preview = settings.into_preview_config();
        let json = serde_json::to_value(&preview).unwrap();
        let preview: kiki_vr_compositor::config::VrPreviewConfig =
            serde_json::from_value(json).unwrap();
        assert_eq!(preview.safe_zone_deg, 11.0);
        assert_eq!(preview.cylinder_config().radius_m, 2.0);
        assert_eq!(preview.cylinder_config().vertical_offset_m, -0.3);
        assert_eq!(preview.theme_preset, "cockpit");
        assert!(!preview.comms_card.enabled);
        assert_eq!(preview.comms_card.anchor, "top-left");
        assert_eq!(preview.comms_card.width_m, 1.8);
        assert_eq!(preview.comms_card.depth_m, 0.55);
        assert_eq!(preview.comms_card.slice_count, 17);

        let style = preview.resolved_style();
        assert_eq!(style.subtitle_font_size, 36.0);
        assert_eq!(style.body_font_size, 26.0);
        assert_eq!(style.label_font_size, 21.0);
        assert_eq!(style.subtitle_padding, 11.0);
        assert_eq!(style.card_padding, 11.0);
        assert_eq!(style.checklist_padding, 11.0);
        assert_eq!(style.background_panel[3], 0.75);
        assert_eq!(style.text_primary, hex_to_rgba("#abcdef").unwrap());
        assert_eq!(hex_to_rgba("éa"), None);
    }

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

    // ── hex_to_rgba ─────────────────────────────────────────────

    #[test]
    fn hex_to_rgba_parses_six_digit() {
        let c = hex_to_rgba("#FF8000").unwrap();
        assert!((c[0] - 1.0).abs() < 0.005);
        assert!((c[1] - (128.0 / 255.0)).abs() < 0.005);
        assert!((c[2] - 0.0).abs() < 0.005);
        assert_eq!(c[3], 1.0);
    }

    #[test]
    fn hex_to_rgba_parses_eight_digit_with_alpha() {
        let c = hex_to_rgba("#000000CC").unwrap();
        assert_eq!(c[0], 0.0);
        assert_eq!(c[1], 0.0);
        assert_eq!(c[2], 0.0);
        assert!((c[3] - (0xCCu8 as f32 / 255.0)).abs() < 0.005);
    }

    #[test]
    fn hex_to_rgba_parses_three_digit_shorthand() {
        let c = hex_to_rgba("#FFF").unwrap();
        assert_eq!(c[0], 1.0);
        assert_eq!(c[1], 1.0);
        assert_eq!(c[2], 1.0);
        assert_eq!(c[3], 1.0);
    }

    #[test]
    fn hex_to_rgba_without_hash_prefix() {
        let c = hex_to_rgba("FFFFFF").unwrap();
        assert_eq!(c, [1.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn hex_to_rgba_invalid_returns_none() {
        assert!(hex_to_rgba("").is_none());
        assert!(hex_to_rgba("#GGGGGG").is_none());
        assert!(hex_to_rgba("not-a-color").is_none());
        assert!(hex_to_rgba("#12345").is_none()); // 5 digits — invalid length
    }

    // ── StyleOverridesConfig::to_style_overrides ────────────────

    #[test]
    fn style_overrides_all_none_produces_empty_overrides() {
        let cfg = StyleOverridesConfig::default();
        let so = cfg.to_style_overrides();
        assert!(so.subtitle_font_size.is_none());
        assert!(so.body_font_size.is_none());
        assert!(so.label_font_size.is_none());
        assert!(so.background_panel.is_none());
        assert!(so.text_primary.is_none());
    }

    #[test]
    fn style_overrides_font_sizes_propagate() {
        let cfg = StyleOverridesConfig {
            subtitle_font_size: Some(40.0),
            comms_font_size: Some(28.0),
            checklist_font_size: Some(22.0),
            ..Default::default()
        };
        let so = cfg.to_style_overrides();
        assert_eq!(so.subtitle_font_size, Some(40.0));
        assert_eq!(so.body_font_size, Some(28.0));
        assert_eq!(so.label_font_size, Some(22.0));
    }

    #[test]
    fn style_overrides_padding_applies_to_all_zones() {
        let cfg = StyleOverridesConfig {
            padding_px: Some(12.0),
            ..Default::default()
        };
        let so = cfg.to_style_overrides();
        assert_eq!(so.subtitle_padding, Some(12.0));
        assert_eq!(so.card_padding, Some(12.0));
        assert_eq!(so.checklist_padding, Some(12.0));
    }

    #[test]
    fn style_overrides_bg_color_parsed_correctly() {
        let cfg = StyleOverridesConfig {
            bg_color: Some("#000000".to_string()),
            ..Default::default()
        };
        let so = cfg.to_style_overrides();
        assert_eq!(so.background_panel, Some([0.0, 0.0, 0.0, 1.0]));
        assert_eq!(so.background_panel_alt, Some([0.0, 0.0, 0.0, 1.0]));
    }

    #[test]
    fn style_overrides_opacity_overrides_alpha() {
        let cfg = StyleOverridesConfig {
            bg_color: Some("#FFFFFF".to_string()),
            opacity: Some(0.5),
            ..Default::default()
        };
        let so = cfg.to_style_overrides();
        let panel = so.background_panel.unwrap();
        assert_eq!(panel[3], 0.5);
    }

    #[test]
    fn style_overrides_opacity_without_bg_color() {
        let cfg = StyleOverridesConfig {
            opacity: Some(0.8),
            ..Default::default()
        };
        let so = cfg.to_style_overrides();
        let panel = so.background_panel.unwrap();
        assert_eq!(panel[3], 0.8);
    }

    #[test]
    fn style_overrides_invalid_hex_ignored() {
        let cfg = StyleOverridesConfig {
            bg_color: Some("not-a-color".to_string()),
            ..Default::default()
        };
        let so = cfg.to_style_overrides();
        assert!(so.background_panel.is_none());
    }

    #[test]
    fn style_overrides_text_color_maps_to_text_primary() {
        let cfg = StyleOverridesConfig {
            text_color: Some("#FFFFFF".to_string()),
            ..Default::default()
        };
        let so = cfg.to_style_overrides();
        assert_eq!(so.text_primary, Some([1.0, 1.0, 1.0, 1.0]));
    }

    // ── dnd_phases ───────────────────────────────────────────────

    #[test]
    fn dnd_phases_default_contains_approach_and_landing() {
        let vr = VrSettings::default();
        assert!(vr.dnd_phases.contains(&"Approach".to_string()));
        assert!(vr.dnd_phases.contains(&"Landing".to_string()));
        assert_eq!(vr.dnd_phases.len(), 2);
    }

    #[test]
    fn is_dnd_phase_matches_configured_phases() {
        let vr = VrSettings::default();
        assert!(vr.is_dnd_phase("Approach"));
        assert!(vr.is_dnd_phase("Landing"));
        assert!(!vr.is_dnd_phase("Enroute"));
        assert!(!vr.is_dnd_phase("Startup"));
        assert!(!vr.is_dnd_phase(""));
    }

    #[test]
    fn dnd_phases_empty_means_no_dnd() {
        let vr = VrSettings {
            dnd_phases: vec![],
            ..VrSettings::default()
        };
        assert!(!vr.is_dnd_phase("Approach"));
        assert!(!vr.is_dnd_phase("Landing"));
    }

    #[test]
    fn dnd_phases_deserializes_from_json() {
        let json = r#"{"dnd_phases": ["Approach", "Bfm"]}"#;
        let vr: VrSettings = serde_json::from_str(json).unwrap();
        assert!(vr.is_dnd_phase("Approach"));
        assert!(vr.is_dnd_phase("Bfm"));
        assert!(!vr.is_dnd_phase("Landing"));
    }

    #[test]
    fn dnd_phases_empty_json_produces_default() {
        let vr: VrSettings = serde_json::from_str("{}").unwrap();
        assert!(vr.is_dnd_phase("Approach"));
        assert!(vr.is_dnd_phase("Landing"));
    }

    // ── EarconConfig ─────────────────────────────────────────────

    #[test]
    fn earcon_config_default_is_enabled_full_volume() {
        let cfg = EarconConfig::default();
        assert!(cfg.enabled);
        assert_eq!(cfg.volume, 1.0);
    }

    #[test]
    fn earcon_config_roundtrip_serialization() {
        let cfg = EarconConfig {
            enabled: false,
            volume: 0.5,
        };
        let json = serde_json::to_string(&cfg).unwrap();
        let restored: EarconConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(cfg.enabled, restored.enabled);
        assert_eq!(cfg.volume, restored.volume);
    }

    #[test]
    fn vr_settings_empty_json_earcons_defaults() {
        let vr: VrSettings = serde_json::from_str("{}").unwrap();
        assert!(vr.earcons.enabled);
        assert_eq!(vr.earcons.volume, 1.0);
    }

    #[test]
    fn vr_settings_earcons_partial_json_fills_defaults() {
        let json = r#"{"earcons": {"enabled": false}}"#;
        let vr: VrSettings = serde_json::from_str(json).unwrap();
        assert!(!vr.earcons.enabled);
        assert_eq!(vr.earcons.volume, 1.0);
    }
}
