use eframe::egui;
use log::{info, warn};

use kiki_vr_compositor::atlas::{Atlas, AtlasError, AtlasRect};
use kiki_vr_compositor::config::{SettingsFile, VrPreviewConfig};
use kiki_vr_compositor::preview::{PreviewApp, PreviewData, PreviewWidget};
use kiki_vr_compositor::protocol::{WidgetEntry, ATLAS_HEIGHT, ATLAS_WIDTH};
use kiki_vr_compositor::widgets::{
    ChecklistStatus, CommsStatus, Severity, WIDGET_KIND_CHECKLIST, WIDGET_KIND_COMMS_CARD,
    WIDGET_KIND_SUBTITLE,
};
use kiki_vr_compositor::zone_layout::{compute_zone_placements, AnchorZone};

fn main() -> eframe::Result<()> {
    // Mirrors kiki_core::logging::init_logging() format — kept inline to
    // avoid pulling the full kiki-core dependency into this lightweight preview tool.
    {
        use std::io::Write;
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
            .format(|buf, record| {
                let ts = buf.timestamp_seconds();
                writeln!(
                    buf,
                    "{} [{}] [{}] {}",
                    ts,
                    record.level(),
                    record.module_path().unwrap_or("unknown"),
                    record.args()
                )
            })
            .init();
    }

    let args = parse_args();

    if args.ready_path.is_some()
        && (!args.standalone || args.config_path.is_none() || args.headless)
    {
        return Err(eframe::Error::AppCreation(Box::new(PreviewBuildError {
            message: "--ready-file requires windowed --standalone --config".into(),
        })));
    }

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

    if args.standalone {
        if let Some(ready_path) = args.ready_path {
            let config = load_config(args.config_path.as_deref().expect("validated draft mode"))
                .map_err(|err| eframe::Error::AppCreation(Box::new(err)))?;
            let data = build_preview_data_with_config(&config)
                .map_err(|err| eframe::Error::AppCreation(Box::new(err)))?;
            return eframe::run_native(
                "VR Draft Preview",
                options,
                Box::new(move |_| {
                    Ok(Box::new(PreviewApp::new_draft(
                        data,
                        config.cylinder_config(),
                        ready_path.into(),
                    )))
                }),
            );
        }
        info!("mode: standalone");
        let preview_data = build_preview_data_for_config(args.config_path.as_deref())
            .map_err(|err| eframe::Error::AppCreation(Box::new(err)))?;
        eframe::run_native(
            "VR Compositor Preview",
            options,
            Box::new(move |_cc| Ok(Box::new(PreviewApp::new_standalone(preview_data.clone())))),
        )
    } else {
        info!("mode: shm-consumer");
        #[cfg(windows)]
        {
            use kiki_vr_compositor::shmem::{ShmConsumer, DEFAULT_SHM_NAME};
            match ShmConsumer::open_preview(DEFAULT_SHM_NAME) {
                Ok(consumer) => eframe::run_native(
                    "VR Compositor Preview",
                    options,
                    Box::new(move |_cc| Ok(Box::new(PreviewApp::new_shm(consumer)))),
                ),
                Err(_) => {
                    // No producer running — show informative message and fall back to standalone
                    warn!("No SHM producer found. Run with --standalone for local preview.");
                    warn!("Waiting mode requires VrBridge to be publishing.");
                    let preview_data = build_preview_data_for_config(args.config_path.as_deref())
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
        #[cfg(not(windows))]
        {
            warn!("SHM preview mode is only available on Windows; using standalone preview.");
            let preview_data = build_preview_data_for_config(args.config_path.as_deref())
                .map_err(|err| eframe::Error::AppCreation(Box::new(err)))?;
            eframe::run_native(
                "VR Compositor Preview (standalone)",
                options,
                Box::new(move |_cc| Ok(Box::new(PreviewApp::new_standalone(preview_data.clone())))),
            )
        }
    }
}

#[derive(Debug, Default)]
struct PreviewArgs {
    config_path: Option<String>,
    ready_path: Option<String>,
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
            "--ready-file" => {
                let Some(path) = args.get(i + 1) else {
                    eprintln!("error: --ready-file requires a path argument");
                    std::process::exit(1);
                };
                parsed.ready_path = Some(path.clone());
                i += 2;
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
        "VR Compositor Preview\n\nUSAGE:\n  preview [--config <path>]\n  preview --standalone [--config <path>]\n  preview --headless --output <path> [--config <path>]\n\nOPTIONS:\n  --config <path>     Load settings JSON and use vr section\n  --standalone        Use standalone mode (local atlas, no SHM). Default: Windows SHM consumer; non-Windows standalone fallback.\n  --headless          Render atlas without opening a window\n  --output <path>     PNG output path for headless render\n  -h, --help          Show this help"
    );
}

fn build_preview_data_for_config(
    config_path: Option<&str>,
) -> Result<PreviewData, PreviewBuildError> {
    match config_path {
        Some(path) => build_preview_data_from_config(path),
        None => build_preview_data(),
    }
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
        info!(
            "wrote headless atlas png: {output_path} ({} bytes)",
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
    build_preview_data_with_config(&load_config(path)?)
}

fn build_preview_data_with_config(
    config: &VrPreviewConfig,
) -> Result<PreviewData, PreviewBuildError> {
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

    info!(
        "loaded config: theme={}, safe_zone={}deg, cylinder_r={}m, {} widgets",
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
