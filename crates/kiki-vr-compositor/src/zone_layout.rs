//! Zone-based layout engine mapping a 3×3 anchor grid to cylindrical
//! coordinates with per-zone stacking (widgets grow inward from edges).

use crate::layout::CylinderConfig;

const MAX_SAFE_ZONE_DEG: f32 = 20.0;

/// Default total FOV span (degrees). Matches the design doc default.
const DEFAULT_FOV_DEG: f32 = 90.0;

/// One of nine anchor positions on the 3×3 grid surrounding the pilot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnchorZone {
    TopLeft,
    TopCenter,
    TopRight,
    MiddleLeft,
    Center,
    MiddleRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl AnchorZone {
    /// Parse an anchor zone from a settings string.
    ///
    /// Accepts: "top-left", "top-center", "top-right", "middle-left", "center",
    /// "middle-right", "bottom-left", "bottom-center", "bottom-right".
    ///
    /// Falls back to `BottomCenter` for unknown strings with a warning.
    pub fn from_settings_str(s: &str) -> Self {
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

    fn col_factor(&self) -> f32 {
        match self {
            Self::TopLeft | Self::MiddleLeft | Self::BottomLeft => -1.0,
            Self::TopCenter | Self::Center | Self::BottomCenter => 0.0,
            Self::TopRight | Self::MiddleRight | Self::BottomRight => 1.0,
        }
    }

    fn row_factor(&self) -> f32 {
        match self {
            Self::TopLeft | Self::TopCenter | Self::TopRight => 1.0,
            Self::MiddleLeft | Self::Center | Self::MiddleRight => 0.0,
            Self::BottomLeft | Self::BottomCenter | Self::BottomRight => -1.0,
        }
    }

    /// Base cylinder placement `(yaw_rad, height_m)` for this anchor zone.
    ///
    /// **Yaw**: edge zones sit at the inner boundary of the safe-zone margin.
    /// With 90° total FOV and 5° safe zone the usable span is 80° (±40°).
    /// MiddleLeft/MiddleRight get ×1.4 outward push (−35°/+35° vs −25°/+25°
    /// per the design doc).
    ///
    /// **Height**: ±0.3 m × (radius/1.5) for top/bottom rows; 0 for middle.
    pub fn base_placement(
        &self,
        safe_zone_deg: f32,
        radius_m: f32,
        vertical_offset_m: f32,
    ) -> (f32, f32) {
        let clamped_sz = clamp_safe_zone(safe_zone_deg);

        let usable_half_deg = (DEFAULT_FOV_DEG - 2.0 * clamped_sz) / 2.0;
        let usable_half_rad = usable_half_deg.to_radians();

        let col = self.col_factor();
        let middle_row = matches!(self, Self::MiddleLeft | Self::MiddleRight);
        // ×1.4 scale for middle-left/right matches design doc spread ratio
        let horizontal_scale = if middle_row { 1.4 } else { 1.0 };
        let yaw_rad = col * usable_half_rad * horizontal_scale;

        let row = self.row_factor();
        let height_m = vertical_offset_m + row * 0.3 * (radius_m / 1.5);

        (yaw_rad, height_m)
    }

    fn stack_vertical_dir(&self) -> f32 {
        match self {
            Self::BottomLeft | Self::BottomCenter | Self::BottomRight => 1.0,
            _ => -1.0,
        }
    }

    fn stack_horizontal_dir(&self) -> f32 {
        match self {
            Self::MiddleLeft => 1.0,
            Self::MiddleRight => -1.0,
            _ => 0.0,
        }
    }
}

/// Computed placement for a single widget after zone layout + stacking.
///
/// Fields map directly to `WidgetEntry.cylinder_placement`:
/// `[yaw_rad, height_m, width_m, depth_m]`.
#[derive(Debug, Clone, Copy)]
pub struct ZonePlacement {
    pub yaw_rad: f32,
    pub height_m: f32,
    pub width_m: f32,
    pub depth_m: f32,
}

/// Compute zone-aware placements for a list of widgets.
///
/// Each entry in `widgets` is `(anchor_zone, width_m, depth_m)`.
/// Widgets sharing the same zone are stacked inward from edges:
/// top→down, bottom→up, left→right, right→left, center→down.
///
/// `spacing` is the gap (metres) between stacked widgets.
pub fn compute_zone_placements(
    widgets: &[(AnchorZone, f32, f32)],
    safe_zone_deg: f32,
    cylinder: &CylinderConfig,
    spacing: f32,
) -> Vec<ZonePlacement> {
    if widgets.is_empty() {
        return Vec::new();
    }

    let clamped_sz = clamp_safe_zone(safe_zone_deg);
    let radius = cylinder.radius_m.max(f32::EPSILON);

    struct ZoneState {
        vertical_cursor: f32,
        horizontal_cursor: f32,
    }

    use std::collections::HashMap;
    let mut zone_states: HashMap<AnchorZone, ZoneState> = HashMap::new();
    let mut placements = Vec::with_capacity(widgets.len());

    for &(zone, width_m, depth_m) in widgets {
        let (base_yaw, base_height) =
            zone.base_placement(clamped_sz, radius, cylinder.vertical_offset_m);

        let state = zone_states.entry(zone).or_insert(ZoneState {
            vertical_cursor: 0.0,
            horizontal_cursor: 0.0,
        });

        let v_dir = zone.stack_vertical_dir();
        let h_dir = zone.stack_horizontal_dir();

        // MiddleLeft/MiddleRight use pure horizontal stacking (shared height)
        let v_offset = if h_dir != 0.0 {
            0.0
        } else {
            state.vertical_cursor
        };
        let h_offset = state.horizontal_cursor;

        placements.push(ZonePlacement {
            yaw_rad: base_yaw + h_offset,
            height_m: base_height + v_offset,
            width_m,
            depth_m,
        });

        if h_dir != 0.0 {
            let arc_angle = crate::layout::arc_length_to_angle(width_m, radius);
            state.horizontal_cursor += h_dir * (arc_angle + spacing / radius);
        } else {
            state.vertical_cursor += v_dir * (depth_m + spacing);
        }
    }

    placements
}

fn clamp_safe_zone(deg: f32) -> f32 {
    let clamped = deg.clamp(0.0, MAX_SAFE_ZONE_DEG);
    if clamped == 0.0 {
        eprintln!("[vr-compositor] warning: safe_zone_deg is 0 — zones at maximum spread");
    }
    clamped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::CylinderConfig;

    const EPSILON: f32 = 1e-5;

    fn default_cylinder() -> CylinderConfig {
        CylinderConfig::default()
    }

    fn assert_approx(a: f32, b: f32, eps: f32) {
        assert!((a - b).abs() <= eps, "expected {b}, got {a} (eps={eps})");
    }

    #[test]
    fn top_left_has_negative_yaw_positive_height() {
        let (yaw, height) = AnchorZone::TopLeft.base_placement(5.0, 1.5, 0.0);
        assert!(yaw < 0.0, "TopLeft yaw should be negative, got {yaw}");
        assert!(
            height > 0.0,
            "TopLeft height should be positive, got {height}"
        );
    }

    #[test]
    fn bottom_right_has_positive_yaw_negative_height() {
        let (yaw, height) = AnchorZone::BottomRight.base_placement(5.0, 1.5, 0.0);
        assert!(yaw > 0.0, "BottomRight yaw should be positive, got {yaw}");
        assert!(
            height < 0.0,
            "BottomRight height should be negative, got {height}"
        );
    }

    #[test]
    fn center_near_zero_yaw_and_vertical_offset() {
        let offset = 0.42;
        let (yaw, height) = AnchorZone::Center.base_placement(5.0, 1.5, offset);
        assert_approx(yaw, 0.0, EPSILON);
        assert_approx(height, offset, EPSILON);
    }

    #[test]
    fn safe_zone_pushes_edges_inward() {
        let (yaw_no_margin, _) = AnchorZone::TopRight.base_placement(0.0, 1.5, 0.0);
        let (yaw_with_margin, _) = AnchorZone::TopRight.base_placement(10.0, 1.5, 0.0);

        assert!(
            yaw_with_margin.abs() < yaw_no_margin.abs(),
            "10° safe zone should push TopRight inward: {yaw_with_margin} vs {yaw_no_margin}"
        );
    }

    #[test]
    fn top_left_stacks_downward() {
        let widgets = vec![
            (AnchorZone::TopLeft, 0.4_f32, 0.15_f32),
            (AnchorZone::TopLeft, 0.4, 0.15),
            (AnchorZone::TopLeft, 0.4, 0.15),
        ];

        let placements = compute_zone_placements(&widgets, 5.0, &default_cylinder(), 0.02);

        assert_eq!(placements.len(), 3);
        assert!(
            placements[0].height_m > placements[1].height_m,
            "second below first"
        );
        assert!(
            placements[1].height_m > placements[2].height_m,
            "third below second"
        );
        let delta = placements[0].height_m - placements[1].height_m;
        assert_approx(delta, 0.15 + 0.02, 1e-4);
    }

    #[test]
    fn bottom_center_stacks_upward() {
        let widgets = vec![
            (AnchorZone::BottomCenter, 0.5_f32, 0.12_f32),
            (AnchorZone::BottomCenter, 0.5, 0.12),
            (AnchorZone::BottomCenter, 0.5, 0.12),
        ];

        let placements = compute_zone_placements(&widgets, 5.0, &default_cylinder(), 0.01);

        assert_eq!(placements.len(), 3);
        assert!(
            placements[1].height_m > placements[0].height_m,
            "second above first"
        );
        assert!(
            placements[2].height_m > placements[1].height_m,
            "third above second"
        );
        let delta = placements[1].height_m - placements[0].height_m;
        assert_approx(delta, 0.12 + 0.01, 1e-4);
    }

    #[test]
    fn safe_zone_zero_clamps_to_max_spread() {
        let (yaw, _) = AnchorZone::TopRight.base_placement(0.0, 1.5, 0.0);
        let expected_half_rad = (DEFAULT_FOV_DEG / 2.0).to_radians();
        assert_approx(yaw, expected_half_rad, 1e-4);
    }

    #[test]
    fn diagonal_symmetry_top_left_bottom_right() {
        let sz = 5.0;
        let r = 1.5;
        let (tl_yaw, tl_h) = AnchorZone::TopLeft.base_placement(sz, r, 0.0);
        let (br_yaw, br_h) = AnchorZone::BottomRight.base_placement(sz, r, 0.0);

        assert_approx(tl_yaw, -br_yaw, EPSILON);
        assert_approx(tl_h, -br_h, EPSILON);
    }

    #[test]
    fn middle_left_stacks_rightward() {
        let widgets = vec![
            (AnchorZone::MiddleLeft, 0.3_f32, 0.2_f32),
            (AnchorZone::MiddleLeft, 0.3, 0.2),
        ];

        let placements = compute_zone_placements(&widgets, 5.0, &default_cylinder(), 0.01);

        assert_eq!(placements.len(), 2);
        assert!(
            placements[1].yaw_rad > placements[0].yaw_rad,
            "MiddleLeft second widget should be to the right: {} vs {}",
            placements[1].yaw_rad,
            placements[0].yaw_rad
        );
        assert_approx(placements[0].height_m, placements[1].height_m, EPSILON);
    }

    #[test]
    fn middle_right_stacks_leftward() {
        let widgets = vec![
            (AnchorZone::MiddleRight, 0.3_f32, 0.2_f32),
            (AnchorZone::MiddleRight, 0.3, 0.2),
        ];

        let placements = compute_zone_placements(&widgets, 5.0, &default_cylinder(), 0.01);

        assert_eq!(placements.len(), 2);
        assert!(
            placements[1].yaw_rad < placements[0].yaw_rad,
            "MiddleRight second widget should be to the left: {} vs {}",
            placements[1].yaw_rad,
            placements[0].yaw_rad
        );
    }

    #[test]
    fn empty_input_returns_empty() {
        let placements = compute_zone_placements(&[], 5.0, &default_cylinder(), 0.01);
        assert!(placements.is_empty());
    }

    #[test]
    fn mixed_zones_independent_stacking() {
        let widgets = vec![
            (AnchorZone::TopLeft, 0.4_f32, 0.15_f32),
            (AnchorZone::BottomRight, 0.4, 0.15),
            (AnchorZone::TopLeft, 0.4, 0.15),
        ];

        let placements = compute_zone_placements(&widgets, 5.0, &default_cylinder(), 0.02);

        assert_eq!(placements.len(), 3);
        assert!(placements[0].height_m > placements[2].height_m);
        assert!(placements[1].yaw_rad > 0.0);
        assert!(placements[0].yaw_rad < 0.0);
    }

    // ── from_settings_str parsing ──────────────────────────────────

    #[test]
    fn from_settings_str_all_nine_zones() {
        assert_eq!(
            AnchorZone::from_settings_str("top-left"),
            AnchorZone::TopLeft
        );
        assert_eq!(
            AnchorZone::from_settings_str("top-center"),
            AnchorZone::TopCenter
        );
        assert_eq!(
            AnchorZone::from_settings_str("top-right"),
            AnchorZone::TopRight
        );
        assert_eq!(
            AnchorZone::from_settings_str("middle-left"),
            AnchorZone::MiddleLeft
        );
        assert_eq!(AnchorZone::from_settings_str("center"), AnchorZone::Center);
        assert_eq!(
            AnchorZone::from_settings_str("middle-right"),
            AnchorZone::MiddleRight
        );
        assert_eq!(
            AnchorZone::from_settings_str("bottom-left"),
            AnchorZone::BottomLeft
        );
        assert_eq!(
            AnchorZone::from_settings_str("bottom-center"),
            AnchorZone::BottomCenter
        );
        assert_eq!(
            AnchorZone::from_settings_str("bottom-right"),
            AnchorZone::BottomRight
        );
    }

    #[test]
    fn from_settings_str_unknown_defaults_to_bottom_center() {
        assert_eq!(
            AnchorZone::from_settings_str("nope"),
            AnchorZone::BottomCenter
        );
        assert_eq!(AnchorZone::from_settings_str(""), AnchorZone::BottomCenter);
        assert_eq!(
            AnchorZone::from_settings_str("invalid"),
            AnchorZone::BottomCenter
        );
    }
}
