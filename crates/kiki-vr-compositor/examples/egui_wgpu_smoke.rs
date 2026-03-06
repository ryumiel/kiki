use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, CornerRadius, Rect, Vec2};

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default().with_inner_size([640.0, 360.0]),
        ..Default::default()
    };

    eframe::run_native(
        "egui+wgpu spike",
        options,
        Box::new(|_cc| Ok(Box::new(SmokeApp::new()))),
    )
}

struct SmokeApp {
    started: Instant,
}

impl SmokeApp {
    fn new() -> Self {
        Self {
            started: Instant::now(),
        }
    }
}

impl eframe::App for SmokeApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ctx, |ui| {
            let rect = Rect::from_center_size(ui.max_rect().center(), Vec2::new(360.0, 140.0));
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(14),
                Color32::from_rgb(50, 180, 130),
            );
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "egui + wgpu OK",
                egui::FontId::proportional(28.0),
                Color32::from_rgb(18, 24, 34),
            );
        });

        if self.started.elapsed() >= Duration::from_secs(1) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        ctx.request_repaint_after(Duration::from_millis(16));
    }
}
