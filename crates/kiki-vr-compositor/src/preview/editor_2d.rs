use eframe::egui::{self, Color32, Pos2, Rect, Stroke};

use crate::layout::WidgetPlacement;

use super::PreviewData;

pub fn draw(
    ui: &mut egui::Ui,
    atlas_texture: &egui::TextureHandle,
    data: &PreviewData,
    placements: &[WidgetPlacement],
) {
    ui.label(format!(
        "Atlas: {}x{} | Widgets: {}",
        data.atlas_width,
        data.atlas_height,
        data.widgets.len()
    ));

    let image_rect = draw_atlas_image(ui, atlas_texture, data);
    draw_widget_boxes(ui, image_rect, data);

    ui.separator();
    for (idx, (widget, placement)) in data.widgets.iter().zip(placements.iter()).enumerate() {
        ui.label(format!(
            "#{idx} {} | yaw={:.3} rad height={:.3} m width={:.3} m depth={:.3} m",
            widget.label,
            placement.yaw_rad,
            placement.height_m,
            placement.width_m,
            placement.depth_m,
        ));
    }
}

fn draw_atlas_image(
    ui: &mut egui::Ui,
    atlas_texture: &egui::TextureHandle,
    data: &PreviewData,
) -> Rect {
    let available = ui.available_width().max(1.0);
    let aspect = data.atlas_height as f32 / data.atlas_width as f32;
    let desired_size = egui::vec2(available, available * aspect);

    let response = ui.add(egui::Image::new((atlas_texture.id(), desired_size)));
    response.rect
}

fn draw_widget_boxes(ui: &mut egui::Ui, image_rect: Rect, data: &PreviewData) {
    let painter = ui.painter_at(image_rect);
    for (idx, widget) in data.widgets.iter().enumerate() {
        let uv = widget.entry.uv_rect;
        let min = Pos2::new(
            image_rect.left() + image_rect.width() * uv[0],
            image_rect.top() + image_rect.height() * uv[1],
        );
        let max = Pos2::new(
            image_rect.left() + image_rect.width() * uv[2],
            image_rect.top() + image_rect.height() * uv[3],
        );
        let rect = Rect::from_min_max(min, max);

        let color = color_for_index(idx);
        painter.rect_stroke(
            rect,
            egui::CornerRadius::ZERO,
            Stroke::new(2.0_f32, color),
            egui::StrokeKind::Outside,
        );
        painter.text(
            rect.left_top() + egui::vec2(4.0, 4.0),
            egui::Align2::LEFT_TOP,
            &widget.label,
            egui::FontId::monospace(11.0),
            color,
        );
    }
}

fn color_for_index(index: usize) -> Color32 {
    const COLORS: [Color32; 6] = [
        Color32::from_rgb(220, 80, 70),
        Color32::from_rgb(70, 190, 100),
        Color32::from_rgb(70, 155, 235),
        Color32::from_rgb(220, 180, 80),
        Color32::from_rgb(200, 100, 210),
        Color32::from_rgb(70, 210, 210),
    ];
    COLORS[index % COLORS.len()]
}
