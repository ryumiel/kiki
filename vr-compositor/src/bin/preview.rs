use eframe::egui;

use vr_compositor::atlas::{Atlas, AtlasError, AtlasRect};
use vr_compositor::config::{SettingsFile, VrPreviewConfig};
use vr_compositor::preview::{PreviewApp, PreviewData, PreviewWidget};
use vr_compositor::protocol::{
    AtlasHeader, LayoutDescriptor, WidgetEntry, ATLAS_HEIGHT, ATLAS_WIDTH,
};
use vr_compositor::widgets::{
    ChecklistStatus, CommsStatus, Severity, WIDGET_KIND_CHECKLIST, WIDGET_KIND_COMMS_CARD,
    WIDGET_KIND_SUBTITLE,
};
use vr_compositor::zone_layout::{compute_zone_placements, AnchorZone};

fn main() -> eframe::Result<()> {
    let args = parse_args();

    if args.headless {
        let output_path = args.output_path.as_deref().ok_or_else(|| {
            eframe::Error::AppCreation(Box::new(PreviewBuildError {
                message: "--headless requires --output <path>".to_string(),
            }))
        })?;

        let atlas = build_headless_atlas(args.config_path.as_deref())
            .map_err(|err| eframe::Error::AppCreation(Box::new(err)))?;
        write_headless_png(&atlas, output_path)
            .map_err(|err| eframe::Error::AppCreation(Box::new(err)))?;
        return Ok(());
    }

    if args.output_path.is_some() {
        return Err(eframe::Error::AppCreation(Box::new(PreviewBuildError {
            message: "--output can only be used with --headless".to_string(),
        })));
    }

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default().with_inner_size([1280.0, 820.0]),
        ..Default::default()
    };

    if args.config_preview {
        eprintln!("[preview] mode: config-preview");
        let config_path = args.config_path.as_deref().ok_or_else(|| {
            eframe::Error::AppCreation(Box::new(PreviewBuildError {
                message: "--config-preview requires --config <path>".to_string(),
            }))
        })?;
        let preview_data = build_preview_data_from_config(config_path)
            .map_err(|err| eframe::Error::AppCreation(Box::new(err)))?;
        let config =
            load_config(config_path).map_err(|err| eframe::Error::AppCreation(Box::new(err)))?;

        // Write to a separate SHM segment so we never conflict with live VrBridge
        use vr_compositor::shmem::{ShmConsumer, ShmProducer, CONFIG_PREVIEW_SHM_NAME};
        let producer = ShmProducer::new(CONFIG_PREVIEW_SHM_NAME).map_err(|err| {
            eframe::Error::AppCreation(Box::new(PreviewBuildError {
                message: format!("failed to create config-preview SHM producer: {err}"),
            }))
        })?;
        write_preview_to_shm(&producer, &preview_data, config.cylinder_radius_m);
        let consumer = ShmConsumer::open(CONFIG_PREVIEW_SHM_NAME).map_err(|err| {
            eframe::Error::AppCreation(Box::new(PreviewBuildError {
                message: format!("failed to open config-preview SHM consumer: {err}"),
            }))
        })?;

        eprintln!(
            "[preview] config-preview: wrote {} widgets to SHM '{}'",
            preview_data.widgets.len(),
            CONFIG_PREVIEW_SHM_NAME
        );

        // Keep producer alive for the window lifetime by moving it into the closure
        eframe::run_native(
            "VR Compositor Preview (Config)",
            options,
            Box::new(move |_cc| {
                let _keep_alive = producer;
                Ok(Box::new(PreviewApp::new_shm(consumer)))
            }),
        )
    } else if args.standalone {
        eprintln!("[preview] mode: standalone");
        let preview_data = match args.config_path {
            Some(path) => build_preview_data_from_config(&path)
                .map_err(|err| eframe::Error::AppCreation(Box::new(err)))?,
            None => {
                build_preview_data().map_err(|err| eframe::Error::AppCreation(Box::new(err)))?
            }
        };
        eframe::run_native(
            "VR Compositor Preview",
            options,
            Box::new(move |_cc| Ok(Box::new(PreviewApp::new_standalone(preview_data.clone())))),
        )
    } else {
        eprintln!("[preview] mode: shm-consumer");
        use vr_compositor::shmem::{ShmConsumer, DEFAULT_SHM_NAME};
        match ShmConsumer::open(DEFAULT_SHM_NAME) {
            Ok(consumer) => eframe::run_native(
                "VR Compositor Preview",
                options,
                Box::new(move |_cc| Ok(Box::new(PreviewApp::new_shm(consumer)))),
            ),
            Err(_) => {
                // No producer running — show informative message and fall back to standalone
                eprintln!(
                    "[preview] No SHM producer found. Run with --standalone for local preview."
                );
                eprintln!("[preview] Waiting mode requires VrBridge to be publishing.");
                let preview_data = build_preview_data()
                    .map_err(|err| eframe::Error::AppCreation(Box::new(err)))?;
                eframe::run_native(
                    "VR Compositor Preview (no SHM producer)",
                    options,
                    Box::new(move |_cc| {
                        Ok(Box::new(PreviewApp::new_standalone(preview_data.clone())))
                    }),
                )
            }
        }
    }
}

#[derive(Debug, Default)]
struct PreviewArgs {
    config_path: Option<String>,
    config_preview: bool,
    headless: bool,
    output_path: Option<String>,
    standalone: bool,
}

fn parse_args() -> PreviewArgs {
    let args: Vec<String> = std::env::args().collect();
    let mut parsed = PreviewArgs::default();
    let mut i = 1;

    while i < args.len() {
        match args[i].as_str() {
            "--config" => {
                if i + 1 < args.len() {
                    parsed.config_path = Some(args[i + 1].clone());
                    i += 2;
                    continue;
                }
                eprintln!("error: --config requires a path argument");
                std::process::exit(1);
            }
            "--config-preview" => {
                parsed.config_preview = true;
                i += 1;
                continue;
            }
            "--headless" => {
                parsed.headless = true;
                i += 1;
                continue;
            }
            "--standalone" => {
                parsed.standalone = true;
                i += 1;
                continue;
            }
            "--output" => {
                if i + 1 < args.len() {
                    parsed.output_path = Some(args[i + 1].clone());
                    i += 2;
                    continue;
                }
                eprintln!("error: --output requires a path argument");
                std::process::exit(1);
            }
            "--help" | "-h" => {
                print_help();
                std::process::exit(0);
            }
            other => {
                eprintln!("error: unrecognized argument '{other}'");
                print_help();
                std::process::exit(1);
            }
        }
    }

    parsed
}

fn print_help() {
    println!(
        "VR Compositor Preview\n\nUSAGE:\n  preview [--config <path>]\n  preview --standalone [--config <path>]\n  preview --config-preview --config <path>\n  preview --headless --output <path> [--config <path>]\n\nOPTIONS:\n  --config <path>     Load settings JSON and use vr section\n  --config-preview    Preview saved config via mock SHM (requires --config)\n  --standalone        Use standalone mode (local atlas, no SHM). Default: shm-consumer mode.\n  --headless          Render atlas without opening a window\n  --output <path>     PNG output path for headless render\n  -h, --help          Show this help"
    );
}

fn build_headless_atlas(config_path: Option<&str>) -> Result<Atlas, PreviewBuildError> {
    let mut atlas = Atlas::new().map_err(atlas_error)?;
    atlas.clear();

    match config_path {
        Some(path) => {
            let config = load_config(path)?;
            let style = config.resolved_style();

            atlas.render_subtitle_styled("Marshal, Tomcat 101, inbound", Severity::Info, &style);
            atlas.render_comms_card_styled(
                "Marshal",
                "carrier.inbound",
                CommsStatus::Executed,
                Some("Marshal, Tomcat 101, request marshal"),
                None,
                &style,
            );
            atlas.render_checklist_styled(
                "Approach Checklist",
                ChecklistStatus::Active,
                "Hook DOWN",
                Some("Flaps HALF"),
                &style,
            );
        }
        None => {
            atlas.render_subtitle("Marshal, Tomcat 101, inbound", Severity::Info);
            atlas.render_comms_card(
                "Marshal",
                "carrier.inbound",
                CommsStatus::Executed,
                Some("Marshal, Tomcat 101, request marshal"),
                None,
            );
            atlas.render_checklist(
                "Approach Checklist",
                ChecklistStatus::Active,
                "Hook DOWN",
                Some("Flaps HALF"),
            );
        }
    }

    Ok(atlas)
}

fn write_headless_png(atlas: &Atlas, output_path: &str) -> Result<(), PreviewBuildError> {
    #[cfg(windows)]
    {
        atlas.write_png(output_path).map_err(atlas_error)?;
        let metadata = std::fs::metadata(output_path).map_err(|err| PreviewBuildError {
            message: format!("failed to stat output png '{output_path}': {err}"),
        })?;
        if metadata.len() == 0 {
            return Err(PreviewBuildError {
                message: format!("output png '{output_path}' is empty"),
            });
        }
        eprintln!(
            "[preview] wrote headless atlas png: {output_path} ({} bytes)",
            metadata.len()
        );
        Ok(())
    }

    #[cfg(not(windows))]
    {
        let _ = atlas;
        let _ = output_path;
        Err(PreviewBuildError {
            message: "--headless --output is only supported on Windows currently".to_string(),
        })
    }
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

#[cfg(windows)]
fn write_preview_to_shm(
    producer: &vr_compositor::shmem::ShmProducer,
    data: &PreviewData,
    cylinder_radius_m: f32,
) {
    let mut layout = LayoutDescriptor::default();
    layout.cylinder_radius_m = cylinder_radius_m;
    let count = data.widgets.len().min(vr_compositor::protocol::MAX_WIDGETS);
    layout.widget_count = count as u32;
    for (i, w) in data.widgets.iter().take(count).enumerate() {
        layout.widgets[i] = w.entry;
    }

    let atlas_header = AtlasHeader {
        width: data.atlas_width as u32,
        height: data.atlas_height as u32,
        stride: (data.atlas_width * 4) as u32,
        format: 1,
    };

    producer.write_atlas(&data.atlas_rgba, &atlas_header);
    producer.write_layout(&layout);
    producer.update_heartbeat();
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
