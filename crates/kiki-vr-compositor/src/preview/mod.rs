use eframe::egui;
#[cfg(windows)]
use log::debug;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use crate::layout::{compute_layout, CylinderConfig, LayoutWidget, WidgetPlacement};
#[cfg(any(test, windows))]
use crate::protocol::LayoutDescriptor;
use crate::protocol::WidgetEntry;
#[cfg(windows)]
use crate::protocol::{ATLAS_HEIGHT, ATLAS_WIDTH, INVALID_FRAME_REF};
#[cfg(windows)]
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
    draft: Option<DraftFrame>,
    #[cfg(windows)]
    shm_consumer: Option<ShmConsumer>,
    #[cfg(windows)]
    shm_atlas_scratch: Vec<u8>,
    #[cfg(windows)]
    last_applied_frame: Option<(u64, u64)>,
}

struct DraftFrame {
    ready_path: Option<PathBuf>,
    capture_error: Sender<std::io::Error>,
    capture_tag: egui::UserData,
    next_capture: Instant,
}

impl DraftFrame {
    fn acknowledge(&mut self, ctx: &egui::Context) {
        if self.ready_path.is_none() {
            return;
        }

        // Eframe returns this event only after a real GPU frame readback.
        // Only the acknowledgement file leaves the renderer.
        let captured = ctx.input(|input| {
            input.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Screenshot { user_data, image, .. }
                        if *user_data == self.capture_tag && !image.pixels.is_empty()
                )
            })
        });
        if captured {
            if let Some(path) = self.ready_path.take() {
                if let Err(error) = std::fs::File::create_new(path) {
                    let _ = self.capture_error.send(error);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        } else if Instant::now() >= self.next_capture {
            const CAPTURE_RETRY: Duration = Duration::from_millis(250);
            self.next_capture = Instant::now() + CAPTURE_RETRY;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(self.capture_tag.clone()));
            ctx.request_repaint_after(CAPTURE_RETRY);
        }
    }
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
            draft: None,
            #[cfg(windows)]
            shm_consumer: None,
            #[cfg(windows)]
            shm_atlas_scratch: Vec::new(),
            #[cfg(windows)]
            last_applied_frame: None,
        };
        app.recompute_layout();
        app
    }

    pub fn new_draft(
        data: PreviewData,
        cylinder: CylinderConfig,
        ready_path: PathBuf,
        capture_error: Sender<std::io::Error>,
    ) -> Self {
        let mut app = Self::new_standalone(data);
        app.cylinder_config = cylinder;
        app.placements = app
            .data
            .widgets
            .iter()
            .map(|widget| {
                let [yaw_rad, height_m, width_m, depth_m] = widget.entry.cylinder_placement;
                WidgetPlacement {
                    yaw_rad,
                    height_m,
                    width_m,
                    depth_m,
                    radius_m: cylinder.radius_m,
                }
            })
            .collect();
        app.draft = Some(DraftFrame {
            ready_path: Some(ready_path),
            capture_error,
            capture_tag: egui::UserData::new(()),
            next_capture: Instant::now(),
        });
        app
    }

    #[cfg(windows)]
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
            draft: None,
            shm_consumer: Some(consumer),
            shm_atlas_scratch: Vec::new(),
            last_applied_frame: None,
        }
    }

    pub fn new(data: PreviewData) -> Self {
        Self::new_standalone(data)
    }

    fn ensure_texture(&mut self, ctx: &egui::Context) {
        if self.atlas_texture.is_some() {
            return;
        }

        let size = [self.data.atlas_width, self.data.atlas_height];
        let rgba = &self.data.atlas_rgba;
        let image = if cfg!(windows) && self.draft.is_some() {
            // Direct2D supplies premultiplied alpha for the Windows atlas.
            egui::ColorImage::from_rgba_premultiplied(size, rgba)
        } else {
            egui::ColorImage::from_rgba_unmultiplied(size, rgba)
        };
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
        if self.draft.is_some() {
            return;
        }
        #[cfg(windows)]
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

    #[cfg(any(test, windows))]
    fn layout_from_shm(layout: &LayoutDescriptor) -> (Vec<PreviewWidget>, Vec<WidgetPlacement>) {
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

        (widgets, placements)
    }

    #[cfg(windows)]
    fn refresh_shm(&mut self) {
        let Some(consumer) = self.shm_consumer.as_mut() else {
            return;
        };
        // Frame references can repeat after a producer restart. These header
        // reads are only a hint; the validated snapshot identifies the frame.
        let published = (
            consumer.producer_session_id(),
            consumer.latest_published_ref(),
        );
        if published.1 == INVALID_FRAME_REF || self.last_applied_frame == Some(published) {
            return;
        }
        let Some(frame) = consumer.acquire_latest_frame() else {
            debug!("preview could not acquire the newly published frame yet");
            return;
        };
        let Some(snapshot) = frame.snapshot_into(&mut self.shm_atlas_scratch) else {
            debug!("preview skipped a newly published frame because snapshot validation failed");
            return;
        };
        let (widgets, placements) = Self::layout_from_shm(&snapshot.layout);
        std::mem::swap(&mut self.data.atlas_rgba, &mut self.shm_atlas_scratch);
        self.data.atlas_width = (snapshot.atlas_header.width as usize).clamp(1, ATLAS_WIDTH);
        self.data.atlas_height = (snapshot.atlas_header.height as usize).clamp(1, ATLAS_HEIGHT);
        self.data.widgets = widgets;
        self.placements = placements;
        self.last_applied_frame = Some((snapshot.frame_session_id, snapshot.frame_ref));
        self.atlas_texture = None;
    }
}

impl eframe::App for PreviewApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(windows)]
        self.refresh_shm();

        #[cfg(windows)]
        if let Some(consumer) = self.shm_consumer.as_ref() {
            ctx.request_repaint();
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
                        self.draft.is_none().then_some(self.slice_count),
                        self.fov_horizontal_rad,
                    );
                }
            }
        });
        if let Some(draft) = self.draft.as_mut() {
            draft.acknowledge(ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::WidgetEntry;

    #[cfg(windows)]
    #[test]
    fn live_preview_refreshes_when_restarted_producer_reuses_frame_ref() {
        use crate::protocol::AtlasHeader;
        use crate::shmem::ShmProducer;

        let name = format!("Local\\KikiPreviewRestartTest_{}", std::process::id());
        let producer = ShmProducer::new(&name).unwrap();
        let mut app = PreviewApp::new_shm(ShmConsumer::open_preview(&name).unwrap());
        let header = AtlasHeader {
            width: 1,
            height: 1,
            stride: 4,
            format: 1,
        };
        let mut layout = LayoutDescriptor {
            widget_count: 1,
            ..Default::default()
        };
        layout.widgets[0].source = 101;
        producer.write_atlas(&[7, 0, 0, 255], &header);
        producer.write_layout(&layout);
        app.refresh_shm();
        let first = app.last_applied_frame.unwrap();
        assert_eq!(app.data.atlas_rgba[0], 7);
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| app.ensure_texture(ctx));
        app.refresh_shm();
        assert!(app.atlas_texture.is_some());

        let restarted = ShmProducer::new(&name).unwrap();
        layout.widgets[0].source = 202;
        restarted.write_atlas(&[9, 0, 0, 255], &header);
        restarted.write_layout(&layout);
        assert_ne!(restarted.producer_session_id(), first.0);
        assert_eq!(restarted.latest_published_ref(), first.1);
        app.refresh_shm();
        assert_eq!(
            app.last_applied_frame,
            Some((restarted.producer_session_id(), first.1))
        );
        assert_eq!(app.data.atlas_rgba[0], 9);
        assert_eq!(app.data.widgets[0].entry.source, 202);
        assert!(app.atlas_texture.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn draft_texture_keeps_direct2d_premultiplied_opacity() {
        let pixel = [96, 64, 32, 128];
        let mut app = PreviewApp::new_draft(
            PreviewData {
                atlas_width: 1,
                atlas_height: 1,
                atlas_rgba: pixel.to_vec(),
                widgets: Vec::new(),
            },
            CylinderConfig::default(),
            PathBuf::new(),
            std::sync::mpsc::channel().0,
        );
        let context = egui::Context::default();
        let output = context.run(egui::RawInput::default(), |ctx| app.ensure_texture(ctx));
        let id = app.atlas_texture.as_ref().unwrap().id();
        let (_, atlas) = output
            .textures_delta
            .set
            .iter()
            .find(|(texture, _)| *texture == id)
            .unwrap();
        let egui::ImageData::Color(image) = &atlas.image;
        assert_eq!(image.pixels[0].to_array(), pixel);
    }

    #[test]
    fn widget_entry_to_placement_conversion_uses_cylinder_radius() {
        let mut layout = crate::protocol::LayoutDescriptor {
            widget_count: 2,
            cylinder_radius_m: 2.5,
            ..Default::default()
        };
        layout.widgets[0] = WidgetEntry {
            source: 1,
            uv_rect: [0.0, 0.0, 0.5, 1.0],
            cylinder_placement: [0.5, -0.3, 1.0, 0.4],
            slice_count: 8,
            widget_kind: 1,
            visibility: 1,
            reserved: 0,
        };
        layout.widgets[1] = WidgetEntry {
            source: 2,
            uv_rect: [0.5, 0.0, 1.0, 1.0],
            cylinder_placement: [-0.2, 0.1, 0.8, 0.3],
            slice_count: 4,
            widget_kind: 0,
            visibility: 1,
            reserved: 0,
        };

        let (widgets, placements) = PreviewApp::layout_from_shm(&layout);

        assert_eq!(widgets.len(), 2);
        assert_eq!(placements.len(), 2);

        assert!(
            (placements[0].radius_m - 2.5).abs() < 1e-6,
            "radius_m should be 2.5, got {}",
            placements[0].radius_m
        );
        assert!(
            (placements[1].radius_m - 2.5).abs() < 1e-6,
            "radius_m should be 2.5 for all widgets"
        );

        assert!((placements[0].yaw_rad - 0.5).abs() < 1e-6);
        assert!((placements[0].height_m - (-0.3)).abs() < 1e-6);
        assert!((placements[0].width_m - 1.0).abs() < 1e-6);
        assert!((placements[0].depth_m - 0.4).abs() < 1e-6);
    }

    #[test]
    fn widget_entry_to_placement_uses_fallback_radius_when_zero() {
        let mut layout = crate::protocol::LayoutDescriptor {
            widget_count: 1,
            cylinder_radius_m: 0.0,
            ..Default::default()
        };
        layout.widgets[0] = WidgetEntry {
            source: 1,
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            cylinder_placement: [0.0, 0.0, 1.0, 0.5],
            slice_count: 4,
            widget_kind: 0,
            visibility: 1,
            reserved: 0,
        };

        let (_widgets, placements) = PreviewApp::layout_from_shm(&layout);

        assert_eq!(placements.len(), 1);
        assert!(
            (placements[0].radius_m - 1.5).abs() < 1e-6,
            "should fall back to 1.5 when cylinder_radius_m is 0.0, got {}",
            placements[0].radius_m
        );
    }
}
