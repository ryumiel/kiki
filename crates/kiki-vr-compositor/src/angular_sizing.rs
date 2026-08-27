//! Angular font-size model for VR overlay accessibility.
//!
//! Converts angular size in arcminutes to pixels at a given viewing distance
//! and screen density (PPI).

use std::f32::consts::PI;

/// Convert an angular size in arcminutes to pixels.
///
/// Formula:
/// ```text
/// px = 2 * distance_m * tan(angular_size_arcmin / 2 * PI / 10800) * ppi
/// ```
///
/// # Arguments
/// * `angular_size_arcmin` – Desired angular size in arcminutes.
/// * `distance_m` – Viewing distance in metres (e.g. `1.5` for a VR cylinder radius).
/// * `ppi` – Screen pixels per inch (e.g. `96.0` for a standard display).
pub fn angular_to_px(angular_size_arcmin: f32, distance_m: f32, ppi: f32) -> f32 {
    // Convert arcminutes to radians: 1 arcmin = PI / 10800 rad
    let half_angle_rad = angular_size_arcmin / 2.0 * PI / 10800.0;
    // Physical size in metres, then convert to inches, then to pixels
    let physical_m = 2.0 * distance_m * half_angle_rad.tan();
    let inches_per_metre = 39.3701_f32;
    physical_m * inches_per_metre * ppi
}

// ── Presets ──────────────────────────────────────────────────────────────────

/// "Readable at a glance" — large text comfortable during fast manoeuvres (~24 arcmin).
pub const PRESET_GLANCE_ARCMIN: f32 = 24.0;
/// "Standard readable" — comfortable reading at rest (~18 arcmin).
pub const PRESET_READABLE_ARCMIN: f32 = 18.0;
/// "Fine print" — detail-oriented, requires focused attention (~12 arcmin).
pub const PRESET_FINE_ARCMIN: f32 = 12.0;

/// Named font-size presets for the accessibility UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontSizePreset {
    /// ~24 arcmin — large, glanceable.
    Glance,
    /// ~18 arcmin — standard readable.
    Readable,
    /// ~12 arcmin — fine print.
    Fine,
    /// User-controlled raw pixel size.
    Custom,
}

impl FontSizePreset {
    /// Parse from a settings string.
    ///
    /// Accepts: `"glance"`, `"readable"`, `"fine"`, `"custom"`.
    /// Falls back to `Readable` for unknown strings.
    pub fn from_settings_str(s: &str) -> Self {
        match s {
            "glance" => Self::Glance,
            "readable" => Self::Readable,
            "fine" => Self::Fine,
            "custom" => Self::Custom,
            _ => Self::Readable,
        }
    }

    /// Arcminute value for this preset, or `None` for `Custom`.
    pub fn arcmin(self) -> Option<f32> {
        match self {
            Self::Glance => Some(PRESET_GLANCE_ARCMIN),
            Self::Readable => Some(PRESET_READABLE_ARCMIN),
            Self::Fine => Some(PRESET_FINE_ARCMIN),
            Self::Custom => None,
        }
    }

    /// Resolve to a pixel font size for the given viewing distance and PPI.
    ///
    /// Returns `None` for `Custom` — callers should use their own pixel value.
    pub fn to_px(self, distance_m: f32, ppi: f32) -> Option<f32> {
        self.arcmin().map(|am| angular_to_px(am, distance_m, ppi))
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// At 1.5 m, 96 PPI, 18 arcmin should resolve to a reasonable font size.
    ///
    /// Manual calculation:
    ///   half_angle = 18/2 * π/10800 = 0.002618 rad
    ///   physical_m = 2 * 1.5 * tan(0.002618) ≈ 0.007854 m
    ///   px = 0.007854 * 39.3701 * 96 ≈ 29.7 px
    #[test]
    fn readable_preset_at_standard_vr_distance() {
        let px = angular_to_px(PRESET_READABLE_ARCMIN, 1.5, 96.0);
        // 18 arcmin at 1.5 m / 96 PPI ≈ 29–30 px
        assert!(
            px > 25.0 && px < 35.0,
            "readable preset at 1.5 m / 96 ppi = {px:.2} px (expected 25–35)"
        );
    }

    /// Larger angular size should produce a larger pixel size.
    #[test]
    fn larger_arcmin_produces_larger_px() {
        let fine = angular_to_px(PRESET_FINE_ARCMIN, 1.5, 96.0);
        let readable = angular_to_px(PRESET_READABLE_ARCMIN, 1.5, 96.0);
        let glance = angular_to_px(PRESET_GLANCE_ARCMIN, 1.5, 96.0);
        assert!(
            fine < readable,
            "fine ({fine:.2}) should be smaller than readable ({readable:.2})"
        );
        assert!(
            readable < glance,
            "readable ({readable:.2}) should be smaller than glance ({glance:.2})"
        );
    }

    /// Greater viewing distance should produce larger pixel size for same arcmin.
    #[test]
    fn greater_distance_produces_larger_px() {
        let near = angular_to_px(PRESET_READABLE_ARCMIN, 1.0, 96.0);
        let far = angular_to_px(PRESET_READABLE_ARCMIN, 2.5, 96.0);
        assert!(
            far > near,
            "far ({far:.2}) should be larger than near ({near:.2})"
        );
    }

    /// Higher PPI should produce larger pixel size.
    #[test]
    fn higher_ppi_produces_larger_px() {
        let low = angular_to_px(PRESET_READABLE_ARCMIN, 1.5, 72.0);
        let high = angular_to_px(PRESET_READABLE_ARCMIN, 1.5, 144.0);
        assert!(
            high > low,
            "high PPI ({high:.2}) should be larger than low PPI ({low:.2})"
        );
    }

    #[test]
    fn font_size_preset_from_str_round_trips() {
        assert_eq!(
            FontSizePreset::from_settings_str("glance"),
            FontSizePreset::Glance
        );
        assert_eq!(
            FontSizePreset::from_settings_str("readable"),
            FontSizePreset::Readable
        );
        assert_eq!(
            FontSizePreset::from_settings_str("fine"),
            FontSizePreset::Fine
        );
        assert_eq!(
            FontSizePreset::from_settings_str("custom"),
            FontSizePreset::Custom
        );
        assert_eq!(
            FontSizePreset::from_settings_str("unknown"),
            FontSizePreset::Readable
        );
    }

    #[test]
    fn custom_preset_returns_none() {
        assert_eq!(FontSizePreset::Custom.arcmin(), None);
        assert_eq!(FontSizePreset::Custom.to_px(1.5, 96.0), None);
    }

    #[test]
    fn presets_return_some_px() {
        for preset in [
            FontSizePreset::Glance,
            FontSizePreset::Readable,
            FontSizePreset::Fine,
        ] {
            let px = preset.to_px(1.5, 96.0);
            assert!(px.is_some(), "{preset:?} should return Some(px)");
            assert!(px.unwrap() > 0.0, "{preset:?} px should be positive");
        }
    }

    /// Pixel coverage test for shape renderers — circle should cover roughly π/4 of pixels.
    #[test]
    fn circle_pixel_coverage() {
        use crate::atlas::render_circle_bgra;
        let size = 32u32;
        let buf = render_circle_bgra(size, [255, 255, 255, 255]);
        let total = (size * size) as usize;
        let filled = buf.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).count();
        // Circle area = π/4 * size², so filled/total ≈ 0.785
        let ratio = filled as f32 / total as f32;
        assert!(
            ratio > 0.70 && ratio < 0.90,
            "circle fill ratio {ratio:.3} out of expected range 0.70–0.90"
        );
    }

    /// Triangle should cover roughly half the bounding square.
    #[test]
    fn triangle_pixel_coverage() {
        use crate::atlas::render_triangle_bgra;
        let size = 32u32;
        let buf = render_triangle_bgra(size, [255, 255, 255, 255]);
        let total = (size * size) as usize;
        let filled = buf.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).count();
        let ratio = filled as f32 / total as f32;
        assert!(
            ratio > 0.35 && ratio < 0.65,
            "triangle fill ratio {ratio:.3} out of expected range 0.35–0.65"
        );
    }

    /// X-mark should cover some portion but not all.
    #[test]
    fn xmark_pixel_coverage() {
        use crate::atlas::render_xmark_bgra;
        let size = 32u32;
        let buf = render_xmark_bgra(size, [255, 255, 255, 255]);
        let total = (size * size) as usize;
        let filled = buf.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).count();
        let ratio = filled as f32 / total as f32;
        // X with ~20% stroke width covers roughly 30–50% of the square
        assert!(
            ratio > 0.15 && ratio < 0.70,
            "xmark fill ratio {ratio:.3} out of expected range 0.15–0.70"
        );
    }
}
