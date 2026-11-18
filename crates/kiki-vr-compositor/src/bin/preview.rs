use eframe::egui;
use log::{info, warn};

use kiki_vr_compositor::atlas::{Atlas, AtlasError, AtlasRect};
use kiki_vr_compositor::config::{SettingsFile, VrPreviewConfig};
use kiki_vr_compositor::preview::{PreviewApp, PreviewData, PreviewWidget};
use kiki_vr_compositor::protocol::{WidgetEntry, ATLAS_HEIGHT, ATLAS_WIDTH};
use kiki_vr_compositor::widgets::{
    ChecklistStatus, ChecklistWidget, CommsCardWidget, CommsStatus, Severity, SubtitleWidget,
    WidgetRenderer, WIDGET_KIND_CHECKLIST, WIDGET_KIND_COMMS_CARD, WIDGET_KIND_SUBTITLE,
};
use kiki_vr_compositor::zone_layout::compute_zone_placements;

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
            let data = build_preview_data_with_config(&config, true)
                .map_err(|err| eframe::Error::AppCreation(Box::new(err)))?;
            let (capture_error, feedback) = std::sync::mpsc::channel();
            eframe::run_native(
                "VR Draft Preview",
                options,
                Box::new(move |_| {
                    Ok(Box::new(PreviewApp::new_draft(
                        data,
                        config.cylinder_config(),
                        ready_path.into(),
                        capture_error,
                    )))
                }),
            )?;
            if let Ok(error) = feedback.try_recv() {
                return Err(eframe::Error::AppCreation(Box::new(error)));
            }
            return Ok(());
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
    build_preview_data_with_config(&load_config(path)?, false)
}

fn build_preview_data_with_config(
    config: &VrPreviewConfig,
    draft: bool,
) -> Result<PreviewData, PreviewBuildError> {
    let style = config.resolved_style();
    let cylinder = config.cylinder_config();
    let mut atlas = Atlas::new().map_err(atlas_error)?;
    atlas.clear();

    let subtitle = SubtitleWidget {
        text: "Marshal, Tomcat 101, inbound".into(),
        sev: Severity::Info,
    };
    let comms = CommsCardWidget {
        recipient: "Marshal".into(),
        intent: "carrier.inbound".into(),
        status: CommsStatus::Executed,
        sev: Severity::Info,
        corrected_line: Some("Marshal, Tomcat 101, request marshal".into()),
        blocked_reason: None,
    };
    let checklist = ChecklistWidget {
        title: "Approach Checklist".into(),
        status: ChecklistStatus::Active,
        sev: Severity::Info,
        current_step: "Hook DOWN".into(),
        next_step: Some("Flaps HALF".into()),
    };
    let samples = [
        (
            "Subtitle",
            &config.subtitle,
            &subtitle as &dyn WidgetRenderer,
        ),
        (
            "Comms Card",
            &config.comms_card,
            &comms as &dyn WidgetRenderer,
        ),
        (
            "Checklist",
            &config.checklist,
            &checklist as &dyn WidgetRenderer,
        ),
    ];
    let mut enabled = Vec::new();
    for (label, zone, sample) in samples {
        if draft && !zone.enabled {
            continue;
        }
        let rect = if draft {
            atlas
                .try_render_widget(sample, &style)
                .map_err(atlas_error)?
        } else {
            atlas.render_widget(sample, &style)
        };
        if zone.enabled {
            enabled.push((label, zone, sample.kind_id(), rect));
        }
    }

    let zone_inputs: Vec<_> = enabled
        .iter()
        .map(|(_, zone, _, _)| (zone.anchor_zone(), zone.width_m, zone.depth_m))
        .collect();
    let placements = compute_zone_placements(&zone_inputs, config.safe_zone_deg, &cylinder, 0.02);
    if draft
        && placements.iter().any(|placement| {
            let half_depth = placement.depth_m * 0.5;
            !placement.yaw_rad.is_finite()
                || !(placement.height_m - half_depth).is_finite()
                || !(placement.height_m + half_depth).is_finite()
        })
    {
        return Err(PreviewBuildError {
            message: "draft widget layout cannot be represented by the renderer".into(),
        });
    }
    let widgets: Vec<_> = enabled
        .into_iter()
        .zip(placements)
        .enumerate()
        .map(
            |(index, ((label, zone, kind, rect), placement))| PreviewWidget {
                label: label.into(),
                entry: WidgetEntry {
                    source: index as u32,
                    uv_rect: uv_from_rect(rect),
                    cylinder_placement: [
                        placement.yaw_rad,
                        placement.height_m,
                        placement.width_m,
                        placement.depth_m,
                    ],
                    slice_count: zone.slice_count,
                    widget_kind: kind,
                    visibility: 1,
                    reserved: 0,
                },
            },
        )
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_draft_samples_do_not_allocate_or_render() {
        let mut config = VrPreviewConfig::default();
        config.subtitle.enabled = false;
        config.comms_card.enabled = false;
        config.checklist.enabled = false;
        let data = build_preview_data_with_config(&config, true).unwrap();
        assert!(data.widgets.is_empty());
        assert!(data.atlas_rgba.iter().all(|byte| *byte == 0));
    }

    #[test]
    fn draft_fails_if_zone_placement_overflows() {
        let mut config = VrPreviewConfig {
            cylinder_radius_m: 0.5,
            ..VrPreviewConfig::default()
        };
        config.subtitle.anchor = "middle-left".into();
        config.subtitle.width_m = 3.0e38;
        config.comms_card.anchor = "middle-left".into();
        assert!(build_preview_data_with_config(&config, true).is_err());
    }

    #[test]
    fn draft_fails_if_an_enabled_sample_does_not_fit_the_atlas() {
        let mut config = VrPreviewConfig::default();
        config.style_overrides.subtitle_padding = Some(1200.0);
        assert!(build_preview_data_with_config(&config, true).is_err());
    }
}
