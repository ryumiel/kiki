use kiki_desktop_contracts::settings::{
    AccessibilitySettingsCompat, EarconConfigCompat, StyleOverridesCompat, VrSettingsCompat,
    ZoneConfigCompat,
};

impl From<super::VrSettings> for VrSettingsCompat {
    fn from(v: super::VrSettings) -> Self {
        let extra = serde_json::Map::new();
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
            accessibility: AccessibilitySettingsCompat {
                shape_coding: v.accessibility.shape_coding,
                font_size_preset: v.accessibility.font_size_preset,
            },
            extra,
        }
    }
}

impl From<VrSettingsCompat> for super::VrSettings {
    fn from(v: VrSettingsCompat) -> Self {
        let mut accessibility = super::VrSettings::default().accessibility;
        accessibility.shape_coding = v.accessibility.shape_coding;
        accessibility.font_size_preset = v.accessibility.font_size_preset;
        super::VrSettings {
            safe_zone_deg: v.safe_zone_deg,
            cylinder_radius_m: v.cylinder_radius_m,
            cylinder_vertical_offset_m: v.cylinder_vertical_offset_m,
            theme_preset: v.theme_preset,
            style_overrides: super::StyleOverridesConfig::from(v.style_overrides),
            subtitle: super::ZoneConfig::from(v.subtitle),
            comms_card: super::ZoneConfig::from(v.comms_card),
            checklist: super::ZoneConfig::from(v.checklist),
            dnd_phases: v.dnd_phases,
            earcons: super::EarconConfig::from(v.earcons),
            accessibility,
        }
    }
}

impl From<super::EarconConfig> for EarconConfigCompat {
    fn from(e: super::EarconConfig) -> Self {
        Self {
            enabled: e.enabled,
            volume: e.volume,
        }
    }
}

impl From<EarconConfigCompat> for super::EarconConfig {
    fn from(e: EarconConfigCompat) -> Self {
        Self {
            enabled: e.enabled,
            volume: e.volume,
        }
    }
}

impl From<super::ZoneConfig> for ZoneConfigCompat {
    fn from(z: super::ZoneConfig) -> Self {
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

impl From<ZoneConfigCompat> for super::ZoneConfig {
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

impl From<super::StyleOverridesConfig> for StyleOverridesCompat {
    fn from(s: super::StyleOverridesConfig) -> Self {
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

impl From<StyleOverridesCompat> for super::StyleOverridesConfig {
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
