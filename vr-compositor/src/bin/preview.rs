use eframe::egui;

use vr_compositor::atlas::{Atlas, AtlasError, AtlasRect};
use vr_compositor::preview::{PreviewApp, PreviewData, PreviewWidget};
use vr_compositor::protocol::{WidgetEntry, ATLAS_HEIGHT, ATLAS_WIDTH};
use vr_compositor::widgets::{
    ChecklistStatus, CommsStatus, Severity, WIDGET_KIND_CHECKLIST, WIDGET_KIND_COMMS_CARD,
    WIDGET_KIND_SUBTITLE,
};

fn main() -> eframe::Result<()> {
    let preview_data =
        build_preview_data().map_err(|err| eframe::Error::AppCreation(Box::new(err)))?;

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default().with_inner_size([1280.0, 820.0]),
        ..Default::default()
    };

    eframe::run_native(
        "VR Compositor Preview",
        options,
        Box::new(move |_cc| Ok(Box::new(PreviewApp::new(preview_data.clone())))),
    )
}

#[derive(Debug)]
struct PreviewBuildError {
    message: String,
}

impl std::fmt::Display for PreviewBuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for PreviewBuildError {}

fn build_preview_data() -> Result<PreviewData, PreviewBuildError> {
    let mut atlas = Atlas::new().map_err(atlas_error)?;
    atlas.clear();

    let subtitle_rect = atlas.render_subtitle("Marshal, Tomcat 101, inbound", Severity::Info);
    let comms_rect = atlas.render_comms_card(
        "Marshal",
        "carrier.inbound",
        CommsStatus::Executed,
        Some("Marshal, Tomcat 101, request marshal"),
        None,
    );
    let checklist_rect = atlas.render_checklist(
        "Approach Checklist",
        ChecklistStatus::Active,
        "Hook DOWN",
        Some("Flaps HALF"),
    );

    let widgets = vec![
        make_widget(
            "Subtitle",
            subtitle_rect,
            WIDGET_KIND_SUBTITLE,
            1.05,
            0.20,
            0,
        ),
        make_widget(
            "Comms Card",
            comms_rect,
            WIDGET_KIND_COMMS_CARD,
            0.95,
            0.34,
            1,
        ),
        make_widget(
            "Checklist",
            checklist_rect,
            WIDGET_KIND_CHECKLIST,
            0.95,
            0.36,
            2,
        ),
    ];

    Ok(PreviewData {
        atlas_width: ATLAS_WIDTH,
        atlas_height: ATLAS_HEIGHT,
        atlas_rgba: atlas.pixels().to_vec(),
        widgets,
    })
}

fn make_widget(
    label: &str,
    rect: AtlasRect,
    widget_kind: u8,
    width_m: f32,
    depth_m: f32,
    source: u32,
) -> PreviewWidget {
    PreviewWidget {
        label: label.to_string(),
        entry: WidgetEntry {
            source,
            uv_rect: uv_from_rect(rect),
            cylinder_placement: [0.0, 0.0, width_m, depth_m],
            slice_count: 12,
            widget_kind,
            visibility: 1,
            reserved: 0,
        },
    }
}

fn uv_from_rect(rect: AtlasRect) -> [f32; 4] {
    [
        rect.x as f32 / ATLAS_WIDTH as f32,
        rect.y as f32 / ATLAS_HEIGHT as f32,
        (rect.x + rect.width) as f32 / ATLAS_WIDTH as f32,
        (rect.y + rect.height) as f32 / ATLAS_HEIGHT as f32,
    ]
}

fn atlas_error(err: AtlasError) -> PreviewBuildError {
    PreviewBuildError {
        message: format!("failed to build preview atlas: {err:?}"),
    }
}
