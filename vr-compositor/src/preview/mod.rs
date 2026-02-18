use eframe::egui;

use crate::layout::{compute_layout, CylinderConfig, LayoutWidget, WidgetPlacement};
use crate::protocol::{AtlasHeader, LayoutDescriptor, WidgetEntry, ATLAS_HEIGHT, ATLAS_WIDTH};
use crate::shmem::ShmConsumer;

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
    shm_consumer: Option<ShmConsumer>,
    last_heartbeat: u64,
}

impl PreviewApp {
    pub fn new_standalone(data: PreviewData) -> Self {
        let mut app = Self {
            mode: PreviewMode::Atlas2d,
            data,
            atlas_texture: None,
            cylinder_config: CylinderConfig::default(),
            placements: Vec::new(),
            slice_count: 12,
            fov_horizontal_rad: std::f32::consts::FRAC_PI_2,
            shm_consumer: None,
            last_heartbeat: 0,
        };
        app.recompute_layout();
        app
    }

    pub fn new_shm(consumer: ShmConsumer) -> Self {
        Self {
            mode: PreviewMode::Atlas2d,
            data: PreviewData {
                atlas_width: ATLAS_WIDTH,
                atlas_height: ATLAS_HEIGHT,
                atlas_rgba: vec![0; ATLAS_WIDTH * ATLAS_HEIGHT * 4],
                widgets: Vec::new(),
            },
            atlas_texture: None,
            cylinder_config: CylinderConfig::default(),
            placements: Vec::new(),
            slice_count: 12,
            fov_horizontal_rad: std::f32::consts::FRAC_PI_2,
            shm_consumer: Some(consumer),
            last_heartbeat: 0,
        }
    }

    pub fn new(data: PreviewData) -> Self {
        Self::new_standalone(data)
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
        if self.shm_consumer.is_some() {
            return;
        }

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

    fn snapshot_from_shm(
        layout: &LayoutDescriptor,
        atlas_header: AtlasHeader,
        pixels: &[u8],
    ) -> (PreviewData, Vec<WidgetPlacement>) {
        let radius = if layout.cylinder_radius_m > 0.0 {
            layout.cylinder_radius_m
        } else {
            1.5
        };

        let count = (layout.widget_count as usize).min(layout.widgets.len());
        let mut widgets = Vec::with_capacity(count);
        let mut placements = Vec::with_capacity(count);
        for i in 0..count {
            let entry = layout.widgets[i];
            widgets.push(PreviewWidget {
                label: format!("Widget {i}"),
                entry,
            });
            placements.push(WidgetPlacement {
                yaw_rad: entry.cylinder_placement[0],
                height_m: entry.cylinder_placement[1],
                width_m: entry.cylinder_placement[2],
                depth_m: entry.cylinder_placement[3],
                radius_m: radius,
            });
        }

        let atlas_width = (atlas_header.width as usize).clamp(1, ATLAS_WIDTH);
        let atlas_height = (atlas_header.height as usize).clamp(1, ATLAS_HEIGHT);
        let atlas_rgba_capacity = atlas_width
            .saturating_mul(atlas_height)
            .saturating_mul(4)
            .min(ATLAS_WIDTH * ATLAS_HEIGHT * 4);
        let copy_len = atlas_rgba_capacity.min(pixels.len());
        let mut atlas_rgba = vec![0; atlas_rgba_capacity];
        atlas_rgba[..copy_len].copy_from_slice(&pixels[..copy_len]);

        (
            PreviewData {
                atlas_width,
                atlas_height,
                atlas_rgba,
                widgets,
            },
            placements,
        )
    }
}

impl eframe::App for PreviewApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let mut shm_snapshot: Option<(PreviewData, Vec<WidgetPlacement>)> = None;
        if let Some(consumer) = self.shm_consumer.as_ref() {
            let heartbeat = consumer.heartbeat();
            if heartbeat != self.last_heartbeat {
                self.last_heartbeat = heartbeat;
                let layout = *consumer.read_layout();
                let (atlas_header, pixels) = consumer.read_atlas();
                shm_snapshot = Some(Self::snapshot_from_shm(&layout, *atlas_header, pixels));
            }
            ctx.request_repaint();
        }

        if let Some((data, placements)) = shm_snapshot {
            self.data = data;
            self.placements = placements;
            self.atlas_texture = None;
        }

        if let Some(consumer) = self.shm_consumer.as_ref() {
            if !consumer.is_alive() {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.centered_and_justified(|ui| {
                        ui.label("Waiting for VR overlay producer...");
                    });
                });
                return;
            }
        }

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
