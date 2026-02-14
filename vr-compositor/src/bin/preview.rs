use eframe::egui;

use vr_compositor::atlas::{Atlas, AtlasError, AtlasRect};
use vr_compositor::config::{SettingsFile, VrPreviewConfig};
use vr_compositor::preview::{PreviewApp, PreviewData, PreviewWidget};
use vr_compositor::protocol::{WidgetEntry, ATLAS_HEIGHT, ATLAS_WIDTH};
use vr_compositor::widgets::{
    ChecklistStatus, CommsStatus, Severity, WIDGET_KIND_CHECKLIST, WIDGET_KIND_COMMS_CARD,
    WIDGET_KIND_SUBTITLE,
};
use vr_compositor::zone_layout::{compute_zone_placements, AnchorZone};

fn main() -> eframe::Result<()> {
    let config_path = parse_config_arg();

    let preview_data = match config_path {
        Some(path) => build_preview_data_from_config(&path)
            .map_err(|err| eframe::Error::AppCreation(Box::new(err)))?,
        None => build_preview_data().map_err(|err| eframe::Error::AppCreation(Box::new(err)))?,
    };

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

fn parse_config_arg() -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--config" {
            if i + 1 < args.len() {
                return Some(args[i + 1].clone());
            } else {
                eprintln!("error: --config requires a path argument");
                std::process::exit(1);
            }
        }
        i += 1;
    }
    None
}

fn load_config(path: &str) -> Result<VrPreviewConfig, PreviewBuildError> {
    let contents = std::fs::read_to_string(path).map_err(|err| PreviewBuildError {
        message: format!("failed to read config file '{path}': {err}"),
    })?;

    let settings: SettingsFile =
        serde_json::from_str(&contents).map_err(|err| PreviewBuildError {
            message: format!("failed to parse config file '{path}': {err}"),
        })?;

    Ok(settings.vr)
}

fn build_preview_data_from_config(path: &str) -> Result<PreviewData, PreviewBuildError> {
    let config = load_config(path)?;
    let style = config.resolved_style();
    let cylinder = config.cylinder_config();

    let mut atlas = Atlas::new().map_err(atlas_error)?;
    atlas.clear();

    let subtitle_rect =
        atlas.render_subtitle_styled("Marshal, Tomcat 101, inbound", Severity::Info, &style);
    let comms_rect = atlas.render_comms_card_styled(
        "Marshal",
        "carrier.inbound",
        CommsStatus::Executed,
        Some("Marshal, Tomcat 101, request marshal"),
        None,
        &style,
    );
    let checklist_rect = atlas.render_checklist_styled(
        "Approach Checklist",
        ChecklistStatus::Active,
        "Hook DOWN",
        Some("Flaps HALF"),
        &style,
    );

    struct WidgetRender {
        label: &'static str,
        rect: AtlasRect,
        kind: u8,
        zone: AnchorZone,
        width_m: f32,
        depth_m: f32,
        slice_count: u8,
        enabled: bool,
    }

    let widget_renders = [
        WidgetRender {
            label: "Subtitle",
            rect: subtitle_rect,
            kind: WIDGET_KIND_SUBTITLE,
            zone: config.subtitle.anchor_zone(),
            width_m: config.subtitle.width_m,
            depth_m: config.subtitle.depth_m,
            slice_count: config.subtitle.slice_count,
            enabled: config.subtitle.enabled,
        },
        WidgetRender {
            label: "Comms Card",
            rect: comms_rect,
            kind: WIDGET_KIND_COMMS_CARD,
            zone: config.comms_card.anchor_zone(),
            width_m: config.comms_card.width_m,
            depth_m: config.comms_card.depth_m,
            slice_count: config.comms_card.slice_count,
            enabled: config.comms_card.enabled,
        },
        WidgetRender {
            label: "Checklist",
            rect: checklist_rect,
            kind: WIDGET_KIND_CHECKLIST,
            zone: config.checklist.anchor_zone(),
            width_m: config.checklist.width_m,
            depth_m: config.checklist.depth_m,
            slice_count: config.checklist.slice_count,
            enabled: config.checklist.enabled,
        },
    ];

    let enabled: Vec<&WidgetRender> = widget_renders.iter().filter(|w| w.enabled).collect();

    let zone_inputs: Vec<(AnchorZone, f32, f32)> = enabled
        .iter()
        .map(|w| (w.zone, w.width_m, w.depth_m))
        .collect();

    let spacing = 0.02;
    let placements =
        compute_zone_placements(&zone_inputs, config.safe_zone_deg, &cylinder, spacing);

    let widgets: Vec<PreviewWidget> = enabled
        .iter()
        .zip(placements.iter())
        .enumerate()
        .map(|(i, (w, placement))| PreviewWidget {
            label: w.label.to_string(),
            entry: WidgetEntry {
                source: i as u32,
                uv_rect: uv_from_rect(w.rect),
                cylinder_placement: [
                    placement.yaw_rad,
                    placement.height_m,
                    placement.width_m,
                    placement.depth_m,
                ],
                slice_count: w.slice_count,
                widget_kind: w.kind,
                visibility: 1,
                reserved: 0,
            },
        })
        .collect();

    eprintln!(
        "[preview] loaded config: theme={}, safe_zone={}°, cylinder_r={}m, {} widgets",
        config.theme_preset,
        config.safe_zone_deg,
        config.cylinder_radius_m,
        widgets.len()
    );

    Ok(PreviewData {
        atlas_width: ATLAS_WIDTH,
        atlas_height: ATLAS_HEIGHT,
        atlas_rgba: atlas.pixels().to_vec(),
        widgets,
    })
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
