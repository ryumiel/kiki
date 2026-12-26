use eframe::egui::{self, Color32, Pos2, Rect, Stroke};
use eframe::epaint::{Mesh, Vertex};
use glam::Vec3;

use crate::layout::{compute_tangent_quads, QuadSlice, WidgetPlacement};

use super::PreviewData;

pub fn draw(
    ui: &mut egui::Ui,
    atlas_texture: &egui::TextureHandle,
    data: &PreviewData,
    placements: &[WidgetPlacement],
    slice_count: Option<u8>,
    fov_horizontal_rad: f32,
) {
    let (rect, _response) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(
        rect,
        egui::CornerRadius::ZERO,
        Color32::from_rgb(20, 22, 26),
    );

    draw_wireframe(&painter, rect, placements, fov_horizontal_rad);
    draw_textured_quads(
        &painter,
        rect,
        atlas_texture,
        data,
        placements,
        slice_count,
        fov_horizontal_rad,
    );
    draw_fov_gizmo(&painter, rect, fov_horizontal_rad);
}

fn draw_textured_quads(
    painter: &egui::Painter,
    rect: Rect,
    atlas_texture: &egui::TextureHandle,
    data: &PreviewData,
    placements: &[WidgetPlacement],
    slice_count: Option<u8>,
    fov_horizontal_rad: f32,
) {
    let mut mesh = Mesh::with_texture(atlas_texture.id());

    for (widget, placement) in data.widgets.iter().zip(placements.iter()) {
        let widget_uv = widget.entry.uv_rect;
        for slice in
            compute_tangent_quads(placement, slice_count.unwrap_or(widget.entry.slice_count))
        {
            append_slice(
                &mut mesh,
                rect,
                fov_horizontal_rad,
                &slice,
                widget_uv,
                Color32::WHITE,
            );
        }
    }

    painter.add(egui::Shape::mesh(mesh));
}

fn append_slice(
    mesh: &mut Mesh,
    rect: Rect,
    fov_horizontal_rad: f32,
    slice: &QuadSlice,
    widget_uv: [f32; 4],
    tint: Color32,
) {
    let [u_min, v_min, u_max, v_max] = widget_uv.map(|v| v.clamp(0.0, 1.0));
    let u0 = lerp(u_min, u_max, slice.uv_sub_rect.u_min);
    let u1 = lerp(u_min, u_max, slice.uv_sub_rect.u_max);
    let v0 = lerp(v_min, v_max, slice.uv_sub_rect.v_min);
    let v1 = lerp(v_min, v_max, slice.uv_sub_rect.v_max);

    let right = slice.rotation * Vec3::X;
    let up = slice.rotation * Vec3::Y;
    let half_w = slice.size_meters.x * 0.5;
    // Match OpenXR quad_math.cpp: depth reserves stack space, UV aspect sets height.
    let half_h = half_w * ((v1 - v0).max(0.0) / (u1 - u0).max(0.00001));

    let corners = [
        slice.position - right * half_w - up * half_h,
        slice.position + right * half_w - up * half_h,
        slice.position + right * half_w + up * half_h,
        slice.position - right * half_w + up * half_h,
    ];

    let Some(p0) = project_to_screen(corners[0], rect, fov_horizontal_rad) else {
        return;
    };
    let Some(p1) = project_to_screen(corners[1], rect, fov_horizontal_rad) else {
        return;
    };
    let Some(p2) = project_to_screen(corners[2], rect, fov_horizontal_rad) else {
        return;
    };
    let Some(p3) = project_to_screen(corners[3], rect, fov_horizontal_rad) else {
        return;
    };

    let base = mesh.vertices.len() as u32;
    mesh.vertices.push(Vertex {
        pos: p0,
        uv: Pos2::new(u0, v1),
        color: tint,
    });
    mesh.vertices.push(Vertex {
        pos: p1,
        uv: Pos2::new(u1, v1),
        color: tint,
    });
    mesh.vertices.push(Vertex {
        pos: p2,
        uv: Pos2::new(u1, v0),
        color: tint,
    });
    mesh.vertices.push(Vertex {
        pos: p3,
        uv: Pos2::new(u0, v0),
        color: tint,
    });

    mesh.indices
        .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

fn draw_wireframe(
    painter: &egui::Painter,
    rect: Rect,
    placements: &[WidgetPlacement],
    fov_horizontal_rad: f32,
) {
    let Some(radius) = placements.first().map(|placement| placement.radius_m) else {
        return;
    };

    let (mut min_height, mut max_height) = (f32::MAX, f32::MIN);
    for placement in placements {
        min_height = min_height.min(placement.height_m - placement.depth_m * 0.6);
        max_height = max_height.max(placement.height_m + placement.depth_m * 0.6);
    }
    if (max_height - min_height).abs() < 0.05 {
        max_height += 0.25;
        min_height -= 0.25;
    }

    let stroke = Stroke::new(1.0_f32, Color32::from_rgb(70, 80, 96));
    for level in 0..5 {
        let t = level as f32 / 4.0;
        let y = min_height + (max_height - min_height) * t;
        draw_ring(painter, rect, radius, y, fov_horizontal_rad, stroke);
    }

    for deg in [-45.0_f32, -22.5, 0.0, 22.5, 45.0] {
        let yaw = deg.to_radians();
        draw_vertical_line(
            painter,
            rect,
            Vec3::new(radius * yaw.cos(), min_height, radius * yaw.sin()),
            Vec3::new(radius * yaw.cos(), max_height, radius * yaw.sin()),
            fov_horizontal_rad,
            stroke,
        );
    }
}

fn draw_ring(
    painter: &egui::Painter,
    rect: Rect,
    radius: f32,
    y: f32,
    fov_horizontal_rad: f32,
    stroke: Stroke,
) {
    let sample_count = 64;
    let mut last = None;
    for idx in 0..=sample_count {
        let t = idx as f32 / sample_count as f32;
        let yaw = -std::f32::consts::PI + t * std::f32::consts::TAU;
        let world = Vec3::new(radius * yaw.cos(), y, radius * yaw.sin());
        if let Some(point) = project_to_screen(world, rect, fov_horizontal_rad) {
            if let Some(previous) = last {
                painter.line_segment([previous, point], stroke);
            }
            last = Some(point);
        } else {
            last = None;
        }
    }
}

fn draw_vertical_line(
    painter: &egui::Painter,
    rect: Rect,
    start: Vec3,
    end: Vec3,
    fov_horizontal_rad: f32,
    stroke: Stroke,
) {
    let Some(a) = project_to_screen(start, rect, fov_horizontal_rad) else {
        return;
    };
    let Some(b) = project_to_screen(end, rect, fov_horizontal_rad) else {
        return;
    };
    painter.line_segment([a, b], stroke);
}

fn draw_fov_gizmo(painter: &egui::Painter, rect: Rect, fov_horizontal_rad: f32) {
    let stroke = Stroke::new(2.0_f32, Color32::from_rgb(235, 120, 70));
    let center = rect.center_bottom() - egui::vec2(0.0, 26.0);
    let length = rect.width().min(rect.height()) * 0.17;
    let half = fov_horizontal_rad * 0.5;
    let left = center + egui::vec2(length * half.cos(), -length * half.sin());
    let right = center + egui::vec2(length * half.cos(), length * half.sin());

    painter.line_segment([center, left], stroke);
    painter.line_segment([center, right], stroke);
    painter.text(
        center + egui::vec2(0.0, 10.0),
        egui::Align2::CENTER_TOP,
        "FOV 90deg",
        egui::FontId::monospace(11.0),
        Color32::from_rgb(240, 180, 150),
    );
}

fn project_to_screen(world: Vec3, rect: Rect, fov_horizontal_rad: f32) -> Option<Pos2> {
    let cam_forward = world.x;
    if cam_forward <= 0.01 {
        return None;
    }

    let half_fov = fov_horizontal_rad * 0.5;
    let focal = 1.0 / half_fov.tan().max(0.001);

    let ndc_x = (world.z / cam_forward) * focal;
    let ndc_y = (world.y / cam_forward) * focal;

    let sx = rect.center().x + ndc_x * rect.width() * 0.48;
    let sy = rect.center().y - ndc_y * rect.height() * 0.48;
    (sx.is_finite() && sy.is_finite()).then(|| Pos2::new(sx, sy))
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{compute_layout, CylinderConfig, LayoutWidget};

    #[test]
    fn preview_uses_uv_height_and_keeps_reserved_stack_spacing() {
        let widget = LayoutWidget {
            width_m: 0.8,
            depth_m: 0.01,
        };
        let config = CylinderConfig {
            vertical_offset_m: -0.005,
            ..Default::default()
        };
        let placements = compute_layout(&[widget; 2], &config);
        assert!((placements[0].height_m - placements[1].height_m - 0.01).abs() < 1e-6);

        // The middle slice faces the camera at eye level.
        let slices = compute_tangent_quads(&placements[0], 3);
        let mut mesh = Mesh::default();
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(500.0, 500.0));
        append_slice(
            &mut mesh,
            rect,
            std::f32::consts::FRAC_PI_2,
            &slices[1],
            [0.25, 0.5, 0.75, 0.625],
            Color32::WHITE,
        );

        // OpenXR height = (0.8 / 3) * (0.125 / (0.5 / 3)) = 0.2 m.
        let pixels_per_meter = rect.height() * 0.48 / config.radius_m;
        let height = mesh.vertices[0].pos.y - mesh.vertices[3].pos.y;
        assert!((height / pixels_per_meter - 0.2).abs() < 1e-6);
    }
}
