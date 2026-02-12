use glam::{Quat, Vec2, Vec3};

#[derive(Debug, Clone, Copy)]
pub struct CylinderConfig {
    pub radius_m: f32,
    pub center_yaw: f32,
    pub vertical_offset_m: f32,
}

impl Default for CylinderConfig {
    fn default() -> Self {
        Self {
            radius_m: 1.5,
            center_yaw: 0.0,
            vertical_offset_m: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct LayoutWidget {
    pub width_m: f32,
    pub depth_m: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct WidgetPlacement {
    pub yaw_rad: f32,
    pub height_m: f32,
    pub width_m: f32,
    pub depth_m: f32,
    pub radius_m: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct UvSubRect {
    pub u_min: f32,
    pub v_min: f32,
    pub u_max: f32,
    pub v_max: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct QuadSlice {
    pub position: Vec3,
    pub rotation: Quat,
    pub uv_sub_rect: UvSubRect,
    pub size_meters: Vec2,
}

pub fn arc_length_to_angle(arc_m: f32, radius_m: f32) -> f32 {
    if radius_m.abs() <= f32::EPSILON {
        return 0.0;
    }

    arc_m / radius_m
}

pub fn cylinder_point(yaw_rad: f32, height_m: f32, radius_m: f32) -> (f32, f32, f32) {
    let x = radius_m * yaw_rad.cos();
    let z = radius_m * yaw_rad.sin();
    (x, height_m, z)
}

pub fn compute_layout(widgets: &[LayoutWidget], config: &CylinderConfig) -> Vec<WidgetPlacement> {
    if widgets.is_empty() {
        return Vec::new();
    }

    let radius_m = config.radius_m.max(f32::EPSILON);
    let max_width = std::f32::consts::PI * radius_m;
    let total_depth: f32 = widgets.iter().map(|widget| widget.depth_m.max(0.0)).sum();

    let mut cursor = config.vertical_offset_m + total_depth * 0.5;
    let mut placements = Vec::with_capacity(widgets.len());

    for widget in widgets {
        let depth_m = widget.depth_m.max(0.0);
        let width_m = widget.width_m.max(0.0).min(max_width);
        let height_m = cursor - depth_m * 0.5;

        placements.push(WidgetPlacement {
            yaw_rad: config.center_yaw,
            height_m,
            width_m,
            depth_m,
            radius_m,
        });

        cursor -= depth_m;
    }

    placements
}

pub fn compute_tangent_quads(placement: &WidgetPlacement, slice_count: u8) -> Vec<QuadSlice> {
    if slice_count == 0 {
        return Vec::new();
    }

    let slice_count_f = slice_count as f32;
    let radius_m = placement.radius_m.max(f32::EPSILON);
    let total_arc = placement
        .width_m
        .max(0.0)
        .min(std::f32::consts::PI * radius_m);
    let total_angle = arc_length_to_angle(total_arc, radius_m);
    let slice_arc = total_arc / slice_count_f;
    let slice_angle = total_angle / slice_count_f;
    let start_yaw = placement.yaw_rad - total_angle * 0.5 + slice_angle * 0.5;

    let mut slices = Vec::with_capacity(slice_count as usize);

    for idx in 0..slice_count {
        let idx_f = idx as f32;
        let yaw = start_yaw + slice_angle * idx_f;
        let point = cylinder_point(yaw, placement.height_m, radius_m);
        let position = Vec3::new(point.0, point.1, point.2);
        let forward = (-position).normalize_or_zero();
        let rotation = if forward.length_squared() > 0.0 {
            Quat::from_rotation_arc(Vec3::Z, forward)
        } else {
            Quat::IDENTITY
        };

        slices.push(QuadSlice {
            position,
            rotation,
            uv_sub_rect: UvSubRect {
                u_min: idx_f / slice_count_f,
                v_min: 0.0,
                u_max: (idx_f + 1.0) / slice_count_f,
                v_max: 1.0,
            },
            size_meters: Vec2::new(slice_arc, placement.depth_m.max(0.0)),
        });
    }

    slices
}

#[cfg(test)]
mod tests {
    use super::*;

    const EPSILON: f32 = 1e-5;

    #[test]
    fn single_widget_centered_at_yaw_zero_is_straight_ahead() {
        let config = CylinderConfig::default();
        let widgets = [LayoutWidget {
            width_m: 0.6,
            depth_m: 0.2,
        }];

        let placements = compute_layout(&widgets, &config);

        assert_eq!(placements.len(), 1);
        let placement = placements[0];
        assert_approx_eq(placement.yaw_rad, 0.0, EPSILON);
        assert_approx_eq(placement.height_m, config.vertical_offset_m, EPSILON);

        let (x, y, z) = cylinder_point(placement.yaw_rad, placement.height_m, placement.radius_m);
        assert_approx_eq(x, config.radius_m, EPSILON);
        assert_approx_eq(y, config.vertical_offset_m, EPSILON);
        assert_approx_eq(z, 0.0, EPSILON);
    }

    #[test]
    fn two_widgets_stack_vertically_without_overlap() {
        let widgets = [
            LayoutWidget {
                width_m: 0.5,
                depth_m: 0.3,
            },
            LayoutWidget {
                width_m: 0.5,
                depth_m: 0.4,
            },
        ];

        let placements = compute_layout(&widgets, &CylinderConfig::default());

        assert_eq!(placements.len(), 2);
        assert!(placements[0].height_m > placements[1].height_m);
        assert_non_overlap(placements[0], placements[1]);
    }

    #[test]
    fn three_widgets_are_vertically_stacked_and_centered() {
        let config = CylinderConfig {
            radius_m: 1.5,
            center_yaw: 0.25,
            vertical_offset_m: 1.0,
        };
        let widgets = [
            LayoutWidget {
                width_m: 0.3,
                depth_m: 0.2,
            },
            LayoutWidget {
                width_m: 0.4,
                depth_m: 0.3,
            },
            LayoutWidget {
                width_m: 0.5,
                depth_m: 0.25,
            },
        ];

        let placements = compute_layout(&widgets, &config);

        assert_eq!(placements.len(), 3);
        for placement in &placements {
            assert_approx_eq(placement.yaw_rad, config.center_yaw, EPSILON);
        }

        assert!(placements[0].height_m > placements[1].height_m);
        assert!(placements[1].height_m > placements[2].height_m);
        assert_non_overlap(placements[0], placements[1]);
        assert_non_overlap(placements[1], placements[2]);

        let top_edge = placements[0].height_m + placements[0].depth_m * 0.5;
        let bottom_edge = placements[2].height_m - placements[2].depth_m * 0.5;
        let group_center = (top_edge + bottom_edge) * 0.5;
        assert_approx_eq(group_center, config.vertical_offset_m, EPSILON);
    }

    #[test]
    fn tangent_quads_n1_returns_one_slice_at_widget_center() {
        let placement = WidgetPlacement {
            yaw_rad: 0.3,
            height_m: 0.6,
            width_m: 0.8,
            depth_m: 0.2,
            radius_m: 1.5,
        };

        let slices = compute_tangent_quads(&placement, 1);

        assert_eq!(slices.len(), 1);
        let expected_position = vec3_from_tuple(cylinder_point(
            placement.yaw_rad,
            placement.height_m,
            placement.radius_m,
        ));
        assert_vec3_approx_eq(slices[0].position, expected_position, EPSILON);
        assert_approx_eq(slices[0].uv_sub_rect.u_min, 0.0, EPSILON);
        assert_approx_eq(slices[0].uv_sub_rect.v_min, 0.0, EPSILON);
        assert_approx_eq(slices[0].uv_sub_rect.u_max, 1.0, EPSILON);
        assert_approx_eq(slices[0].uv_sub_rect.v_max, 1.0, EPSILON);
        assert_approx_eq(slices[0].size_meters.x, placement.width_m, EPSILON);
        assert_approx_eq(slices[0].size_meters.y, placement.depth_m, EPSILON);
    }

    #[test]
    fn tangent_quads_n4_have_even_arc_spacing_and_rotations() {
        let placement = WidgetPlacement {
            yaw_rad: 0.0,
            height_m: 0.0,
            width_m: 0.9,
            depth_m: 0.3,
            radius_m: 1.5,
        };

        let slices = compute_tangent_quads(&placement, 4);

        assert_eq!(slices.len(), 4);
        let total_angle = arc_length_to_angle(placement.width_m, placement.radius_m);
        let expected_step = total_angle / 4.0;
        let start_yaw = placement.yaw_rad - total_angle * 0.5 + expected_step * 0.5;

        for (idx, slice) in slices.iter().enumerate() {
            let yaw = slice.position.z.atan2(slice.position.x);
            let expected_yaw = start_yaw + expected_step * idx as f32;
            assert_approx_eq(yaw, expected_yaw, 1e-4);
            assert_approx_eq(slice.uv_sub_rect.u_min, idx as f32 * 0.25, EPSILON);
            assert_approx_eq(slice.uv_sub_rect.u_max, (idx as f32 + 1.0) * 0.25, EPSILON);
        }

        let yaw_delta_0 = slices[1].position.z.atan2(slices[1].position.x)
            - slices[0].position.z.atan2(slices[0].position.x);
        let yaw_delta_1 = slices[2].position.z.atan2(slices[2].position.x)
            - slices[1].position.z.atan2(slices[1].position.x);
        let yaw_delta_2 = slices[3].position.z.atan2(slices[3].position.x)
            - slices[2].position.z.atan2(slices[2].position.x);
        assert_approx_eq(yaw_delta_0, expected_step, 1e-4);
        assert_approx_eq(yaw_delta_1, expected_step, 1e-4);
        assert_approx_eq(yaw_delta_2, expected_step, 1e-4);
    }

    #[test]
    fn arc_length_to_angle_round_trip_matches_within_f32_epsilon() {
        let radius_m = 1.37;
        let arc_m = 0.73;

        let angle = arc_length_to_angle(arc_m, radius_m);
        let round_trip_arc = angle * radius_m;

        assert!((round_trip_arc - arc_m).abs() <= f32::EPSILON);
    }

    #[test]
    fn cylinder_point_calculates_expected_xyz() {
        let (x, y, z) = cylinder_point(std::f32::consts::FRAC_PI_2, 0.4, 2.0);
        assert_approx_eq(x, 0.0, EPSILON);
        assert_approx_eq(y, 0.4, EPSILON);
        assert_approx_eq(z, 2.0, EPSILON);
    }

    #[test]
    fn widget_wider_than_half_cylinder_is_clamped() {
        let config = CylinderConfig::default();
        let widgets = [LayoutWidget {
            width_m: 100.0,
            depth_m: 0.2,
        }];

        let placements = compute_layout(&widgets, &config);

        assert_eq!(placements.len(), 1);
        let max_width = std::f32::consts::PI * config.radius_m;
        assert_approx_eq(placements[0].width_m, max_width, EPSILON);
    }

    #[test]
    fn tangent_quad_normals_point_toward_cylinder_center() {
        let placement = WidgetPlacement {
            yaw_rad: 0.2,
            height_m: 0.25,
            width_m: 0.8,
            depth_m: 0.2,
            radius_m: 1.5,
        };

        let slices = compute_tangent_quads(&placement, 4);

        for slice in slices {
            let normal = (slice.rotation * Vec3::Z).normalize();
            let to_center = (-slice.position).normalize();
            assert!(normal.dot(to_center) > 0.999);
        }
    }

    fn assert_approx_eq(left: f32, right: f32, epsilon: f32) {
        assert!(
            (left - right).abs() <= epsilon,
            "left={left} right={right} epsilon={epsilon}"
        );
    }

    fn assert_vec3_approx_eq(left: Vec3, right: Vec3, epsilon: f32) {
        assert_approx_eq(left.x, right.x, epsilon);
        assert_approx_eq(left.y, right.y, epsilon);
        assert_approx_eq(left.z, right.z, epsilon);
    }

    fn assert_non_overlap(upper: WidgetPlacement, lower: WidgetPlacement) {
        let upper_bottom = upper.height_m - upper.depth_m * 0.5;
        let lower_top = lower.height_m + lower.depth_m * 0.5;
        assert!(
            upper_bottom >= lower_top - EPSILON,
            "upper_bottom={upper_bottom} lower_top={lower_top}"
        );
    }

    fn vec3_from_tuple(point: (f32, f32, f32)) -> Vec3 {
        Vec3::new(point.0, point.1, point.2)
    }
}
