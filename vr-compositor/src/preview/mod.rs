use eframe::egui;

use crate::layout::{compute_layout, CylinderConfig, LayoutWidget, WidgetPlacement};
use crate::protocol::WidgetEntry;

pub mod editor_2d;
pub mod sim_3d;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewMode {
    Atlas2d,
    Simulation3d,
}

#[derive(Debug, Clone)]
pub struct PreviewWidget {
    pub label: String,
    pub entry: WidgetEntry,
}

impl PreviewWidget {
    pub fn layout_widget(&self) -> LayoutWidget {
        let width_m = self.entry.cylinder_placement[2].max(0.01);
        let depth_m = self.entry.cylinder_placement[3].max(0.01);
        LayoutWidget { width_m, depth_m }
    }
}

#[derive(Debug, Clone)]
pub struct PreviewData {
    pub atlas_width: usize,
    pub atlas_height: usize,
    pub atlas_rgba: Vec<u8>,
    pub widgets: Vec<PreviewWidget>,
}

impl PreviewData {
    pub fn widget_layout_inputs(&self) -> Vec<LayoutWidget> {
        self.widgets
            .iter()
            .map(PreviewWidget::layout_widget)
            .collect()
    }
}

pub struct PreviewApp {
    mode: PreviewMode,
    data: PreviewData,
    atlas_texture: Option<egui::TextureHandle>,
    cylinder_config: CylinderConfig,
    placements: Vec<WidgetPlacement>,
    slice_count: u8,
    fov_horizontal_rad: f32,
}

impl PreviewApp {
    pub fn new(data: PreviewData) -> Self {
        let mut app = Self {
            mode: PreviewMode::Atlas2d,
            data,
            atlas_texture: None,
            cylinder_config: CylinderConfig::default(),
            placements: Vec::new(),
            slice_count: 12,
            fov_horizontal_rad: std::f32::consts::FRAC_PI_2,
        };
        app.recompute_layout();
        app
    }

    fn ensure_texture(&mut self, ctx: &egui::Context) {
        if self.atlas_texture.is_some() {
            return;
        }

        let image = egui::ColorImage::from_rgba_unmultiplied(
            [self.data.atlas_width, self.data.atlas_height],
            &self.data.atlas_rgba,
        );
        self.atlas_texture =
            Some(ctx.load_texture("preview-atlas", image, egui::TextureOptions::LINEAR));
    }

    fn recompute_layout(&mut self) {
        let layout_widgets = self.data.widget_layout_inputs();
        self.placements = compute_layout(&layout_widgets, &self.cylinder_config);
    }

    fn draw_mode_selector(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.mode, PreviewMode::Atlas2d, "2D Atlas View");
            ui.selectable_value(&mut self.mode, PreviewMode::Simulation3d, "3D Simulation");
        });
    }

    fn draw_controls(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;

        changed |= ui
            .add(
                egui::Slider::new(&mut self.cylinder_config.radius_m, 0.5..=3.5)
                    .text("Cylinder Radius (m)"),
            )
            .changed();
        changed |= ui
            .add(
                egui::Slider::new(&mut self.cylinder_config.vertical_offset_m, -1.2..=1.2)
                    .text("Vertical Offset (m)"),
            )
            .changed();

        if changed {
            self.recompute_layout();
        }
    }
}

impl eframe::App for PreviewApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.ensure_texture(ctx);

        egui::TopBottomPanel::top("preview-toolbar").show(ctx, |ui| {
            self.draw_mode_selector(ui);
            self.draw_controls(ui);
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            let Some(texture) = self.atlas_texture.as_ref() else {
                ui.label("Atlas texture unavailable");
                return;
            };

            match self.mode {
                PreviewMode::Atlas2d => {
                    editor_2d::draw(ui, texture, &self.data, &self.placements);
                }
                PreviewMode::Simulation3d => {
                    sim_3d::draw(
                        ui,
                        texture,
                        &self.data,
                        &self.placements,
                        self.slice_count,
                        self.fov_horizontal_rad,
                    );
                }
            }
        });
    }
}
