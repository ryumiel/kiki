//! VR overlay profiles — named presets for [`VrSettings`].
//!
//! Profiles allow users to quickly switch between common overlay configurations.
//! Four built-in profiles are provided: Minimal, Standard, FullHud, and Custom.
//! Custom is a user-defined free-form profile stored alongside the built-ins.
//!
//! ## Design
//! - Built-in profiles are never persisted; they are computed on demand.
//! - Custom profile is stored in `VrSettings` and returned as-is.
//! - Profile application does **not** overwrite the `style_overrides` field
//!   so the user's colour/font tweaks survive a profile switch.

use serde::{Deserialize, Serialize};

use crate::vr_settings::{VrSettings, ZoneConfig};

// ── Profile ID ──────────────────────────────────────────────────

/// Named VR overlay profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileId {
    /// Only the subtitle zone; minimal visual footprint.
    Minimal,
    /// Subtitle + Comms Card; default for most missions.
    Standard,
    /// All three zones enabled; maximum information density.
    FullHud,
    /// User-defined profile (returns current settings unchanged).
    Custom,
}

impl ProfileId {
    pub fn label(&self) -> &'static str {
        match self {
            ProfileId::Minimal => "Minimal",
            ProfileId::Standard => "Standard",
            ProfileId::FullHud => "Full HUD",
            ProfileId::Custom => "Custom",
        }
    }

    /// Parse from a kebab/snake string, case-insensitive. Defaults to `Standard`.
    pub fn parse(s: &str) -> Self {
        match s.to_lowercase().replace('-', "_").as_str() {
            "minimal" => ProfileId::Minimal,
            "standard" => ProfileId::Standard,
            "full_hud" => ProfileId::FullHud,
            "custom" => ProfileId::Custom,
            _ => ProfileId::Standard,
        }
    }
}

// ── ProfileStore ─────────────────────────────────────────────────

/// Provides built-in profile definitions and applies them to [`VrSettings`].
pub struct ProfileStore;

impl ProfileStore {
    /// Return all available profile IDs and their labels.
    pub fn list() -> Vec<(ProfileId, &'static str)> {
        vec![
            (ProfileId::Minimal, ProfileId::Minimal.label()),
            (ProfileId::Standard, ProfileId::Standard.label()),
            (ProfileId::FullHud, ProfileId::FullHud.label()),
            (ProfileId::Custom, ProfileId::Custom.label()),
        ]
    }

    /// Apply a profile to `base`, returning the modified settings.
    ///
    /// The `style_overrides`, `theme_preset`, `safe_zone_deg`,
    /// `cylinder_radius_m`, and `cylinder_vertical_offset_m` fields are
    /// preserved so user aesthetic preferences survive profile switches.
    /// Only zone enable/anchor/stack/dismiss/size fields are changed.
    pub fn apply(profile: ProfileId, base: &VrSettings) -> VrSettings {
        match profile {
            ProfileId::Minimal => VrSettings {
                subtitle: ZoneConfig {
                    enabled: true,
                    anchor: "bottom-center".to_string(),
                    max_stack: 1,
                    dismiss_ms: 4000,
                    width_m: 1.05,
                    depth_m: 0.18,
                    slice_count: 8,
                },
                comms_card: ZoneConfig {
                    enabled: false,
                    ..ZoneConfig::default_comms_card()
                },
                checklist: ZoneConfig {
                    enabled: false,
                    ..ZoneConfig::default_checklist()
                },
                // Preserve user preferences
                style_overrides: base.style_overrides.clone(),
                theme_preset: base.theme_preset.clone(),
                safe_zone_deg: base.safe_zone_deg,
                cylinder_radius_m: base.cylinder_radius_m,
                cylinder_vertical_offset_m: base.cylinder_vertical_offset_m,
                dnd_phases: base.dnd_phases.clone(),
                earcons: base.earcons.clone(),
                accessibility: base.accessibility.clone(),
            },

            ProfileId::Standard => VrSettings {
                subtitle: ZoneConfig {
                    enabled: true,
                    anchor: "bottom-center".to_string(),
                    max_stack: 1,
                    dismiss_ms: 5000,
                    width_m: 1.05,
                    depth_m: 0.20,
                    slice_count: 8,
                },
                comms_card: ZoneConfig {
                    enabled: true,
                    anchor: "bottom-left".to_string(),
                    max_stack: 2,
                    dismiss_ms: 8000,
                    width_m: 0.95,
                    depth_m: 0.34,
                    slice_count: 8,
                },
                checklist: ZoneConfig {
                    enabled: false,
                    ..ZoneConfig::default_checklist()
                },
                style_overrides: base.style_overrides.clone(),
                theme_preset: base.theme_preset.clone(),
                safe_zone_deg: base.safe_zone_deg,
                cylinder_radius_m: base.cylinder_radius_m,
                cylinder_vertical_offset_m: base.cylinder_vertical_offset_m,
                dnd_phases: base.dnd_phases.clone(),
                earcons: base.earcons.clone(),
                accessibility: base.accessibility.clone(),
            },

            ProfileId::FullHud => VrSettings {
                subtitle: ZoneConfig {
                    enabled: true,
                    anchor: "bottom-center".to_string(),
                    max_stack: 2,
                    dismiss_ms: 5000,
                    width_m: 1.10,
                    depth_m: 0.22,
                    slice_count: 8,
                },
                comms_card: ZoneConfig {
                    enabled: true,
                    anchor: "bottom-left".to_string(),
                    max_stack: 3,
                    dismiss_ms: 8000,
                    width_m: 0.95,
                    depth_m: 0.34,
                    slice_count: 8,
                },
                checklist: ZoneConfig {
                    enabled: true,
                    anchor: "middle-right".to_string(),
                    max_stack: 1,
                    dismiss_ms: 0,
                    width_m: 0.95,
                    depth_m: 0.36,
                    slice_count: 8,
                },
                style_overrides: base.style_overrides.clone(),
                theme_preset: base.theme_preset.clone(),
                safe_zone_deg: base.safe_zone_deg,
                cylinder_radius_m: base.cylinder_radius_m,
                cylinder_vertical_offset_m: base.cylinder_vertical_offset_m,
                dnd_phases: base.dnd_phases.clone(),
                earcons: base.earcons.clone(),
                accessibility: base.accessibility.clone(),
            },

            // Custom: return base unchanged
            ProfileId::Custom => base.clone(),
        }
    }

    /// Detect which profile best matches the given settings.
    ///
    /// Compares zone enable flags and anchor strings. Falls back to `Custom`
    /// if no built-in matches.
    pub fn detect(settings: &VrSettings) -> ProfileId {
        let candidates = [ProfileId::Minimal, ProfileId::Standard, ProfileId::FullHud];
        for profile in candidates {
            let applied = Self::apply(profile, settings);
            if zones_match(settings, &applied) {
                return profile;
            }
        }
        ProfileId::Custom
    }
}

/// Compare zone enable/anchor/max_stack only (not sizes, which users may tweak).
fn zones_match(a: &VrSettings, b: &VrSettings) -> bool {
    zone_key_match(&a.subtitle, &b.subtitle)
        && zone_key_match(&a.comms_card, &b.comms_card)
        && zone_key_match(&a.checklist, &b.checklist)
}

fn zone_key_match(a: &ZoneConfig, b: &ZoneConfig) -> bool {
    a.enabled == b.enabled && a.anchor == b.anchor && a.max_stack == b.max_stack
}

// ── Serialisable summary for the frontend ───────────────────────

/// Profile description returned by the `list_vr_profiles` command.
#[derive(Debug, Clone, Serialize)]
pub struct ProfileInfo {
    pub id: ProfileId,
    pub label: &'static str,
}

/// Result of `get_active_vr_profile`.
#[derive(Debug, Clone, Serialize)]
pub struct ActiveProfile {
    pub id: ProfileId,
    pub label: &'static str,
}

// ── Tests ─────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vr_settings::StyleOverridesConfig;

    fn base() -> VrSettings {
        VrSettings::default()
    }

    #[test]
    fn profile_id_from_str_known_values() {
        assert_eq!(ProfileId::parse("minimal"), ProfileId::Minimal);
        assert_eq!(ProfileId::parse("standard"), ProfileId::Standard);
        assert_eq!(ProfileId::parse("full_hud"), ProfileId::FullHud);
        assert_eq!(ProfileId::parse("custom"), ProfileId::Custom);
    }

    #[test]
    fn profile_id_from_str_case_insensitive() {
        assert_eq!(ProfileId::parse("MINIMAL"), ProfileId::Minimal);
        assert_eq!(ProfileId::parse("Full_HUD"), ProfileId::FullHud);
    }

    #[test]
    fn profile_id_from_str_unknown_defaults_to_standard() {
        assert_eq!(ProfileId::parse("unknown"), ProfileId::Standard);
        assert_eq!(ProfileId::parse(""), ProfileId::Standard);
    }

    #[test]
    fn minimal_profile_disables_comms_and_checklist() {
        let s = ProfileStore::apply(ProfileId::Minimal, &base());
        assert!(s.subtitle.enabled);
        assert!(!s.comms_card.enabled);
        assert!(!s.checklist.enabled);
    }

    #[test]
    fn standard_profile_enables_subtitle_and_comms_only() {
        let s = ProfileStore::apply(ProfileId::Standard, &base());
        assert!(s.subtitle.enabled);
        assert!(s.comms_card.enabled);
        assert!(!s.checklist.enabled);
    }

    #[test]
    fn full_hud_profile_enables_all_zones() {
        let s = ProfileStore::apply(ProfileId::FullHud, &base());
        assert!(s.subtitle.enabled);
        assert!(s.comms_card.enabled);
        assert!(s.checklist.enabled);
    }

    #[test]
    fn custom_profile_returns_base_unchanged() {
        let mut b = base();
        b.subtitle.anchor = "top-left".to_string();
        let s = ProfileStore::apply(ProfileId::Custom, &b);
        assert_eq!(s.subtitle.anchor, "top-left");
    }

    #[test]
    fn apply_preserves_style_overrides() {
        let mut b = base();
        b.style_overrides = StyleOverridesConfig {
            subtitle_font_size: Some(42.0),
            ..Default::default()
        };
        let s = ProfileStore::apply(ProfileId::Minimal, &b);
        assert_eq!(s.style_overrides.subtitle_font_size, Some(42.0));
    }

    #[test]
    fn apply_preserves_theme_preset() {
        let mut b = base();
        b.theme_preset = "cockpit".to_string();
        let s = ProfileStore::apply(ProfileId::Standard, &b);
        assert_eq!(s.theme_preset, "cockpit");
    }

    #[test]
    fn apply_preserves_dnd_phases() {
        let mut b = base();
        b.dnd_phases = vec!["Landing".to_string()];
        let s = ProfileStore::apply(ProfileId::FullHud, &b);
        assert_eq!(s.dnd_phases, vec!["Landing"]);
    }

    #[test]
    fn detect_minimal_from_applied_settings() {
        let s = ProfileStore::apply(ProfileId::Minimal, &base());
        assert_eq!(ProfileStore::detect(&s), ProfileId::Minimal);
    }

    #[test]
    fn detect_standard_from_applied_settings() {
        let s = ProfileStore::apply(ProfileId::Standard, &base());
        assert_eq!(ProfileStore::detect(&s), ProfileId::Standard);
    }

    #[test]
    fn detect_full_hud_from_applied_settings() {
        let s = ProfileStore::apply(ProfileId::FullHud, &base());
        assert_eq!(ProfileStore::detect(&s), ProfileId::FullHud);
    }

    #[test]
    fn detect_custom_when_no_match() {
        let mut s = base();
        s.subtitle.anchor = "top-left".to_string(); // non-standard anchor
        s.comms_card.enabled = true;
        s.checklist.enabled = true;
        assert_eq!(ProfileStore::detect(&s), ProfileId::Custom);
    }

    #[test]
    fn list_returns_all_four_profiles() {
        let list = ProfileStore::list();
        assert_eq!(list.len(), 4);
        let ids: Vec<ProfileId> = list.iter().map(|(id, _)| *id).collect();
        assert!(ids.contains(&ProfileId::Minimal));
        assert!(ids.contains(&ProfileId::Standard));
        assert!(ids.contains(&ProfileId::FullHud));
        assert!(ids.contains(&ProfileId::Custom));
    }
}
