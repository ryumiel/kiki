/// RGBA colour stored as `[f32; 4]` (0.0–1.0 per channel).
pub type Rgba = [f32; 4];

/// Complete set of style parameters for rendering VR overlay widgets.
///
/// `Default` returns the exact values from `widgets::style` (the "Dark" preset).
#[derive(Debug, Clone, PartialEq)]
pub struct StyleConfig {
    pub subtitle_font_size: f32,
    pub title_font_size: f32,
    pub body_font_size: f32,
    pub label_font_size: f32,

    pub subtitle_padding: f32,
    pub card_padding: f32,
    pub checklist_padding: f32,

    pub subtitle_max_width: u32,
    pub card_max_width: u32,
    pub checklist_max_width: u32,

    pub background_panel: Rgba,
    pub background_panel_alt: Rgba,

    pub text_primary: Rgba,
    pub text_muted: Rgba,
    pub text_info: Rgba,
    pub text_warning: Rgba,
    pub text_error: Rgba,
    pub text_executed: Rgba,
    pub text_blocked: Rgba,

    pub line_height_factor: f32,

    /// When `true`, a shape indicator is blitted before severity-coloured text.
    pub shape_coding_enabled: bool,
    /// Size (px) of the shape indicator square when `shape_coding_enabled`.
    pub shape_size: u32,
    /// Horizontal gap (px) between shape indicator and text when `shape_coding_enabled`.
    pub shape_padding: u32,
}

impl Default for StyleConfig {
    fn default() -> Self {
        Self {
            subtitle_font_size: 34.0,
            title_font_size: 30.0,
            body_font_size: 24.0,
            label_font_size: 20.0,

            subtitle_padding: 18.0,
            card_padding: 20.0,
            checklist_padding: 20.0,

            subtitle_max_width: 1500,
            card_max_width: 920,
            checklist_max_width: 920,

            background_panel: [0.04, 0.06, 0.09, 0.94],
            background_panel_alt: [0.07, 0.10, 0.14, 0.95],

            text_primary: [0.92, 0.95, 0.99, 1.0],
            text_muted: [0.66, 0.74, 0.84, 1.0],
            text_info: [0.74, 0.90, 1.0, 1.0],
            text_warning: [1.0, 0.78, 0.40, 1.0],
            text_error: [1.0, 0.42, 0.42, 1.0],
            text_executed: [0.55, 1.0, 0.68, 1.0],
            text_blocked: [1.0, 0.53, 0.53, 1.0],

            line_height_factor: 1.0,

            shape_coding_enabled: false,
            shape_size: 32,
            shape_padding: 8,
        }
    }
}

impl StyleConfig {
    /// Produce a new config where non-`None` overrides replace `self` values.
    pub fn with_overrides(&self, overrides: &StyleOverrides) -> StyleConfig {
        macro_rules! merge {
            ($base:expr, $over:expr) => {
                $over.unwrap_or($base)
            };
        }

        StyleConfig {
            subtitle_font_size: merge!(self.subtitle_font_size, overrides.subtitle_font_size),
            title_font_size: merge!(self.title_font_size, overrides.title_font_size),
            body_font_size: merge!(self.body_font_size, overrides.body_font_size),
            label_font_size: merge!(self.label_font_size, overrides.label_font_size),

            subtitle_padding: merge!(self.subtitle_padding, overrides.subtitle_padding),
            card_padding: merge!(self.card_padding, overrides.card_padding),
            checklist_padding: merge!(self.checklist_padding, overrides.checklist_padding),

            subtitle_max_width: merge!(self.subtitle_max_width, overrides.subtitle_max_width),
            card_max_width: merge!(self.card_max_width, overrides.card_max_width),
            checklist_max_width: merge!(self.checklist_max_width, overrides.checklist_max_width),

            background_panel: merge!(self.background_panel, overrides.background_panel),
            background_panel_alt: merge!(self.background_panel_alt, overrides.background_panel_alt),

            text_primary: merge!(self.text_primary, overrides.text_primary),
            text_muted: merge!(self.text_muted, overrides.text_muted),
            text_info: merge!(self.text_info, overrides.text_info),
            text_warning: merge!(self.text_warning, overrides.text_warning),
            text_error: merge!(self.text_error, overrides.text_error),
            text_executed: merge!(self.text_executed, overrides.text_executed),
            text_blocked: merge!(self.text_blocked, overrides.text_blocked),

            line_height_factor: merge!(self.line_height_factor, overrides.line_height_factor),

            // shape_coding fields are not part of StyleOverrides — preserved from self
            shape_coding_enabled: self.shape_coding_enabled,
            shape_size: self.shape_size,
            shape_padding: self.shape_padding,
        }
    }
}

/// Built-in theme presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreset {
    /// Current defaults — semi-transparent dark background, white text.
    Dark,
    /// Amber / green "glass cockpit" style, warmer tones, higher contrast.
    Cockpit,
    /// Solid black background, yellow/cyan text, larger font sizes.
    HighContrast,
}

impl ThemePreset {
    /// Parse a theme preset from a settings string.
    ///
    /// Accepts: "dark", "cockpit", "high_contrast", "high-contrast".
    ///
    /// Falls back to `Dark` for unknown strings with a warning.
    pub fn from_settings_str(s: &str) -> Self {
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

    /// Return the base [`StyleConfig`] for this preset.
    pub fn base_config(&self) -> StyleConfig {
        match self {
            Self::Dark => StyleConfig::default(),

            Self::Cockpit => StyleConfig {
                background_panel: [0.02, 0.06, 0.02, 0.92],
                background_panel_alt: [0.04, 0.09, 0.04, 0.93],

                text_primary: [0.90, 0.92, 0.80, 1.0],
                text_muted: [0.60, 0.68, 0.48, 1.0],
                text_info: [0.40, 0.90, 0.55, 1.0],
                text_warning: [1.0, 0.82, 0.30, 1.0],
                text_error: [1.0, 0.40, 0.30, 1.0],
                text_executed: [0.40, 0.95, 0.50, 1.0],
                text_blocked: [1.0, 0.50, 0.35, 1.0],

                line_height_factor: 1.05,

                ..StyleConfig::default()
            },

            Self::HighContrast => StyleConfig {
                background_panel: [0.0, 0.0, 0.0, 1.0],
                background_panel_alt: [0.08, 0.08, 0.08, 1.0],

                text_primary: [1.0, 1.0, 1.0, 1.0],
                text_muted: [0.85, 0.85, 0.85, 1.0],
                text_info: [0.0, 1.0, 1.0, 1.0],
                text_warning: [1.0, 1.0, 0.0, 1.0],
                text_error: [1.0, 0.20, 0.20, 1.0],
                text_executed: [0.0, 1.0, 0.40, 1.0],
                text_blocked: [1.0, 0.30, 0.30, 1.0],

                subtitle_font_size: 38.0,
                title_font_size: 34.0,
                body_font_size: 28.0,
                label_font_size: 24.0,

                line_height_factor: 1.1,

                ..StyleConfig::default()
            },
        }
    }
}

/// Optional per-field overrides for user customisation in `settings.json`.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StyleOverrides {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle_font_size: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title_font_size: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body_font_size: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label_font_size: Option<f32>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle_padding: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub card_padding: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checklist_padding: Option<f32>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle_max_width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub card_max_width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checklist_max_width: Option<u32>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_panel: Option<Rgba>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_panel_alt: Option<Rgba>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_primary: Option<Rgba>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_muted: Option<Rgba>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_info: Option<Rgba>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_warning: Option<Rgba>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_error: Option<Rgba>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_executed: Option<Rgba>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_blocked: Option<Rgba>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_height_factor: Option<f32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_widget_style_constants() {
        use crate::widgets::style;

        let cfg = StyleConfig::default();

        assert_eq!(cfg.subtitle_font_size, style::SUBTITLE_FONT_SIZE);
        assert_eq!(cfg.title_font_size, style::TITLE_FONT_SIZE);
        assert_eq!(cfg.body_font_size, style::BODY_FONT_SIZE);
        assert_eq!(cfg.label_font_size, style::LABEL_FONT_SIZE);

        assert_eq!(cfg.subtitle_padding, style::SUBTITLE_PADDING);
        assert_eq!(cfg.card_padding, style::CARD_PADDING);
        assert_eq!(cfg.checklist_padding, style::CHECKLIST_PADDING);

        assert_eq!(cfg.subtitle_max_width, style::SUBTITLE_MAX_WIDTH);
        assert_eq!(cfg.card_max_width, style::CARD_MAX_WIDTH);
        assert_eq!(cfg.checklist_max_width, style::CHECKLIST_MAX_WIDTH);

        assert_eq!(cfg.background_panel, style::BACKGROUND_PANEL);
        assert_eq!(cfg.background_panel_alt, style::BACKGROUND_PANEL_ALT);
        assert_eq!(cfg.text_primary, style::TEXT_PRIMARY);
        assert_eq!(cfg.text_muted, style::TEXT_MUTED);
        assert_eq!(cfg.text_info, style::TEXT_INFO);
        assert_eq!(cfg.text_warning, style::TEXT_WARNING);
        assert_eq!(cfg.text_error, style::TEXT_ERROR);
        assert_eq!(cfg.text_executed, style::TEXT_EXECUTED);
        assert_eq!(cfg.text_blocked, style::TEXT_BLOCKED);

        assert_eq!(cfg.line_height_factor, 1.0);
    }

    #[test]
    fn presets_produce_valid_configs() {
        for preset in [
            ThemePreset::Dark,
            ThemePreset::Cockpit,
            ThemePreset::HighContrast,
        ] {
            let cfg = preset.base_config();

            assert!(
                cfg.subtitle_font_size > 0.0,
                "{preset:?} subtitle_font_size"
            );
            assert!(cfg.title_font_size > 0.0, "{preset:?} title_font_size");
            assert!(cfg.body_font_size > 0.0, "{preset:?} body_font_size");
            assert!(cfg.label_font_size > 0.0, "{preset:?} label_font_size");

            assert!(cfg.subtitle_padding >= 0.0, "{preset:?} subtitle_padding");
            assert!(cfg.card_padding >= 0.0, "{preset:?} card_padding");
            assert!(cfg.checklist_padding >= 0.0, "{preset:?} checklist_padding");

            assert!(cfg.subtitle_max_width > 0, "{preset:?} subtitle_max_width");
            assert!(cfg.card_max_width > 0, "{preset:?} card_max_width");
            assert!(
                cfg.checklist_max_width > 0,
                "{preset:?} checklist_max_width"
            );

            for (name, color) in [
                ("bg", cfg.background_panel),
                ("bg_alt", cfg.background_panel_alt),
                ("primary", cfg.text_primary),
                ("muted", cfg.text_muted),
                ("info", cfg.text_info),
                ("warning", cfg.text_warning),
                ("error", cfg.text_error),
                ("executed", cfg.text_executed),
                ("blocked", cfg.text_blocked),
            ] {
                for (i, ch) in color.iter().enumerate() {
                    assert!(
                        !ch.is_nan() && (0.0..=1.0).contains(ch),
                        "{preset:?} {name}[{i}] = {ch}"
                    );
                }
            }

            assert!(
                cfg.line_height_factor > 0.0 && cfg.line_height_factor.is_finite(),
                "{preset:?} line_height_factor"
            );
        }
    }

    #[test]
    fn override_single_field() {
        let base = ThemePreset::Dark.base_config();
        let overrides = StyleOverrides {
            body_font_size: Some(42.0),
            ..Default::default()
        };

        let merged = base.with_overrides(&overrides);

        assert_eq!(merged.body_font_size, 42.0);
        assert_eq!(merged.subtitle_font_size, base.subtitle_font_size);
        assert_eq!(merged.title_font_size, base.title_font_size);
        assert_eq!(merged.label_font_size, base.label_font_size);
        assert_eq!(merged.background_panel, base.background_panel);
        assert_eq!(merged.text_primary, base.text_primary);
        assert_eq!(merged.line_height_factor, base.line_height_factor);
    }

    #[test]
    fn override_none_preserves_base() {
        let base = ThemePreset::Cockpit.base_config();
        let overrides = StyleOverrides::default();

        let merged = base.with_overrides(&overrides);
        assert_eq!(merged, base);
    }

    #[test]
    fn style_overrides_serde_round_trip() {
        let overrides = StyleOverrides {
            subtitle_font_size: Some(40.0),
            text_warning: Some([1.0, 0.9, 0.1, 1.0]),
            card_max_width: Some(1024),
            ..Default::default()
        };

        let json = serde_json::to_string(&overrides).expect("serialize");
        let back: StyleOverrides = serde_json::from_str(&json).expect("deserialize");

        assert_eq!(overrides, back);
    }

    #[test]
    fn dark_preset_equals_default() {
        assert_eq!(ThemePreset::Dark.base_config(), StyleConfig::default());
    }

    #[test]
    fn high_contrast_has_larger_fonts() {
        let dark = ThemePreset::Dark.base_config();
        let hc = ThemePreset::HighContrast.base_config();

        assert!(hc.subtitle_font_size > dark.subtitle_font_size);
        assert!(hc.title_font_size > dark.title_font_size);
        assert!(hc.body_font_size > dark.body_font_size);
        assert!(hc.label_font_size > dark.label_font_size);
    }

    #[test]
    fn from_settings_str_all_presets() {
        assert_eq!(ThemePreset::from_settings_str("dark"), ThemePreset::Dark);
        assert_eq!(
            ThemePreset::from_settings_str("cockpit"),
            ThemePreset::Cockpit
        );
        assert_eq!(
            ThemePreset::from_settings_str("high_contrast"),
            ThemePreset::HighContrast
        );
        assert_eq!(
            ThemePreset::from_settings_str("high-contrast"),
            ThemePreset::HighContrast
        );
    }

    #[test]
    fn from_settings_str_unknown_defaults_to_dark() {
        assert_eq!(ThemePreset::from_settings_str("nope"), ThemePreset::Dark);
        assert_eq!(ThemePreset::from_settings_str(""), ThemePreset::Dark);
        assert_eq!(ThemePreset::from_settings_str("invalid"), ThemePreset::Dark);
    }
}
