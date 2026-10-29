use clap::Subcommand;
use std::collections::HashMap;
use std::path::PathBuf;

use chrono::Local;
use kiki_dcs::dcs_bios::gauge_lut;
use kiki_dcs::dcs_bios::{
    ControlDef, GaugeDiffEntry, GaugeExportEntry, GaugeReading, OutputDef, UdpListener,
};
use kiki_dcs::ingest::IngestCoordinator;
use kiki_tools::error::CliError;

#[derive(Debug)]
struct AircraftInfo {
    variant: &'static str,
    canonical: &'static str,
}

fn resolve_aircraft(canonical_id: &str) -> Result<AircraftInfo, CliError> {
    match canonical_id {
        "f-14" => Ok(AircraftInfo {
            variant: "F-14B",
            canonical: "f-14",
        }),
        _ => Err(CliError::UnknownAircraft {
            aircraft: canonical_id.to_string(),
        }),
    }
}

fn dcs_bios_json_dir() -> Result<std::path::PathBuf, CliError> {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir.join("../..");
    let json_dir = repo_root.join("third_party/dcs-bios/Scripts/DCS-BIOS/doc/json");
    if json_dir.is_dir() {
        Ok(json_dir)
    } else {
        kiki_dcs::resolve_dcs_bios_dir(None, true).ok_or(CliError::DcsBiosDirNotFound)
    }
}

fn gauge_lut_dir(canonical_id: &str) -> Option<std::path::PathBuf> {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = manifest_dir
        .join("../..")
        .join("contracts/aircraft")
        .join(canonical_id);
    if dir.is_dir() {
        Some(dir)
    } else {
        None
    }
}

fn gauge_lut_file(canonical_id: &str) -> Result<PathBuf, CliError> {
    let dir = gauge_lut_dir(canonical_id).ok_or_else(|| CliError::InvalidArgument {
        message: format!("gauge LUT directory not found for aircraft '{canonical_id}'"),
    })?;
    Ok(dir.join("gauge-luts.json"))
}

fn format_reading_human(reading: &GaugeReading) -> String {
    format!(
        "{:<28} raw={:<6} norm={:.3}  UNVERIFIED estimate={:.1} {}",
        reading.control_id, reading.raw, reading.normalized, reading.denormalized, reading.units
    )
}

fn format_reading_json(reading: &GaugeReading) -> String {
    serde_json::to_string(reading).expect("GaugeReading serialization cannot fail")
}

fn extract_raw_value(control: &ControlDef, memory: &[u8]) -> Option<(u16, u16)> {
    match control.outputs.first()? {
        OutputDef::Integer {
            address,
            mask,
            shift_by,
            max_value,
        } => {
            if *max_value <= 1 {
                return None;
            }
            let offset = *address as usize;
            if offset + 2 > memory.len() {
                return None;
            }
            let raw = u16::from_le_bytes([memory[offset], memory[offset + 1]]);
            let shifted = (raw & mask) >> shift_by;
            Some((shifted, *max_value))
        }
        OutputDef::Str { .. } => None,
    }
}

fn setup_coordinator(
    variant: &str,
    canonical: &str,
) -> Result<(IngestCoordinator, usize), CliError> {
    let json_dir = dcs_bios_json_dir()?;
    let lut_dir = gauge_lut_dir(canonical);
    let coordinator =
        IngestCoordinator::for_aircraft(variant, &json_dir, lut_dir.as_deref(), lut_dir.as_deref())
            .map_err(|source| CliError::DcsBiosLoad {
                aircraft: variant.to_string(),
                source,
            })?;
    let lut_count = gauge_lut::current_config().gauge_count();
    Ok((coordinator, lut_count))
}

#[derive(Subcommand, Debug)]
pub enum GaugeAction {
    /// Stream live gauge readings to stdout
    Listen {
        /// Comma-separated control IDs to filter (default: all gauge LUT controls)
        #[arg(long, value_delimiter = ',')]
        ids: Option<Vec<String>>,
        /// Output as JSON (one object per line)
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// Watch a specific gauge control (or --all)
    Watch {
        /// Control ID to watch
        #[arg(required_unless_present = "all")]
        control_id: Option<String>,
        /// Watch all gauge LUT controls
        #[arg(long, conflicts_with = "control_id")]
        all: bool,
        /// Output as JSON (one object per line)
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// Discover actively changing integer controls for aircraft bring-up
    Discover {
        /// Minimum normalized change (percent) to display (default: 1.0)
        #[arg(long)]
        threshold: Option<f32>,
    },
    /// Capture a single frame of all gauge readings
    Snapshot {
        /// Output JSON file path (stdout if omitted)
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
    },
    /// Add or update a calibration point in the gauge LUT file
    Set {
        /// Control ID (e.g., PLT_AIRSPEED_NEEDLE)
        control_id: String,
        /// Normalized value (0.0-1.0)
        normalized: f32,
        /// Indicated/real-world value
        indicated: f32,
    },
    /// Remove a calibration point from the gauge LUT file
    Remove {
        /// Control ID
        control_id: String,
        /// Normalized value of the point to remove
        normalized: f32,
    },
    /// Reverse lookup: real-world value to normalized value
    Inverse {
        /// Control ID
        control_id: String,
        /// Indicated/real-world value to look up
        indicated: f32,
    },
    /// Export the gauge LUT configuration as JSON
    Export {
        /// Output file path (stdout if omitted)
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
    },
    /// Compare a gauge LUT file against the aircraft's active LUT
    Diff {
        /// File to compare against the aircraft's active LUT
        file: PathBuf,
    },
    /// Trigger hot-reload of gauge LUTs in running Core
    Reload,
}

pub async fn run_gauge(aircraft: &str, action: GaugeAction) -> Result<(), CliError> {
    eprintln!("Gauge LUT values are UNVERIFIED configuration estimates. Use the kiki-dcs gauge_capture example for source-bound observations.");
    match action {
        GaugeAction::Listen { ids, json } => run_listen(aircraft, ids, json).await,
        GaugeAction::Watch {
            control_id,
            all,
            json,
        } => run_watch(aircraft, control_id, all, json).await,
        GaugeAction::Discover { threshold } => run_discover(aircraft, threshold).await,
        GaugeAction::Snapshot { out } => run_snapshot(aircraft, out).await,
        GaugeAction::Set {
            control_id,
            normalized,
            indicated,
        } => run_set(aircraft, &control_id, normalized, indicated),
        GaugeAction::Remove {
            control_id,
            normalized,
        } => run_remove(aircraft, &control_id, normalized),
        GaugeAction::Inverse {
            control_id,
            indicated,
        } => run_inverse(aircraft, &control_id, indicated),
        GaugeAction::Export { out } => run_export(aircraft, out),
        GaugeAction::Diff { file } => run_diff(aircraft, &file),
        GaugeAction::Reload => run_reload(aircraft),
    }
}

async fn run_listen(aircraft: &str, ids: Option<Vec<String>>, json: bool) -> Result<(), CliError> {
    let info = resolve_aircraft(aircraft)?;
    let (coordinator, lut_count) = setup_coordinator(info.variant, info.canonical)?;
    let controls = coordinator.controls().clone();

    let filter: Box<dyn Fn(&str) -> bool> = match &ids {
        Some(id_list) => {
            for id in id_list {
                if !controls.contains_key(id.as_str()) {
                    return Err(CliError::ControlNotFound {
                        control_id: id.clone(),
                        aircraft: aircraft.to_string(),
                    });
                }
                if !gauge_lut::has_lut(id) {
                    eprintln!("warning: {id} has no gauge LUT, will not produce readings");
                }
            }
            let set: std::collections::HashSet<String> = id_list.iter().cloned().collect();
            Box::new(move |id: &str| set.contains(id))
        }
        None => Box::new(|id: &str| gauge_lut::has_lut(id)),
    };

    let total_controls = controls.len();

    if !json {
        eprintln!("Listening on 239.255.50.10:5010 (standalone, no Core required)");
        eprintln!(
            "Aircraft: {} ({}, {} controls loaded, {} gauge LUTs)",
            info.canonical, info.variant, total_controls, lut_count
        );
        eprintln!();
    }

    run_stream_loop(coordinator, &controls, &filter, json).await
}

async fn run_watch(
    aircraft: &str,
    control_id: Option<String>,
    all: bool,
    json: bool,
) -> Result<(), CliError> {
    let ids = if all {
        None
    } else {
        control_id.map(|id| vec![id])
    };
    run_listen(aircraft, ids, json).await
}

async fn run_stream_loop(
    mut coordinator: IngestCoordinator,
    controls: &HashMap<String, ControlDef>,
    filter: &dyn Fn(&str) -> bool,
    json: bool,
) -> Result<(), CliError> {
    let listener = UdpListener::start().map_err(|source| CliError::UdpBind {
        address: "0.0.0.0:5010".to_string(),
        source,
    })?;

    let mut prev_raw: HashMap<String, u16> = HashMap::new();

    loop {
        tokio::select! {
            _ = tokio::time::sleep(std::time::Duration::from_millis(30)) => {
                for packet in listener.recv_all() {
                    coordinator.process_dcs_bios_packet(&packet);
                }

                let memory = coordinator.parser_memory();
                for (id, def) in controls {
                    if !filter(id) {
                        continue;
                    }
                    if let Some((raw, max_value)) = extract_raw_value(def, memory) {
                        let prev = prev_raw.get(id.as_str()).copied();
                        if prev == Some(raw) {
                            continue;
                        }
                        prev_raw.insert(id.clone(), raw);

                        if let Some(reading) =
                            gauge_lut::denormalize_with_details(id, raw, max_value)
                        {
                            if json {
                                println!("{}", format_reading_json(&reading));
                            } else {
                                let ts = Local::now().format("%H:%M:%S%.3f");
                                println!("[{}] {}", ts, format_reading_human(&reading));
                            }
                        }
                    }
                }
            }
            _ = tokio::signal::ctrl_c() => {
                eprintln!("\nStopping.");
                break;
            }
        }
    }

    Ok(())
}

async fn run_discover(aircraft: &str, threshold: Option<f32>) -> Result<(), CliError> {
    let info = resolve_aircraft(aircraft)?;
    let (mut coordinator, _) = setup_coordinator(info.variant, info.canonical)?;
    let controls = coordinator.controls().clone();
    let threshold_pct = threshold.unwrap_or(1.0);

    eprintln!("Discovering active controls on 239.255.50.10:5010");
    eprintln!(
        "Aircraft: {} ({}, {} controls loaded)",
        info.canonical,
        info.variant,
        controls.len()
    );
    eprintln!("Threshold: {:.1}% normalized change", threshold_pct);
    eprintln!();

    let listener = UdpListener::start().map_err(|source| CliError::UdpBind {
        address: "0.0.0.0:5010".to_string(),
        source,
    })?;

    let mut prev_raw: HashMap<String, u16> = HashMap::new();
    let mut prev_norm: HashMap<String, f32> = HashMap::new();

    loop {
        tokio::select! {
            _ = tokio::time::sleep(std::time::Duration::from_millis(30)) => {
                for packet in listener.recv_all() {
                    coordinator.process_dcs_bios_packet(&packet);
                }

                let memory = coordinator.parser_memory();
                for (id, def) in &controls {
                    if let Some((raw, max_value)) = extract_raw_value(def, memory) {
                        let prev = prev_raw.get(id.as_str()).copied();
                        if prev == Some(raw) {
                            continue;
                        }
                        prev_raw.insert(id.clone(), raw);

                        let normalized = raw as f32 / max_value as f32;
                        let last_norm = prev_norm.get(id.as_str()).copied().unwrap_or(0.0);
                        let delta_pct = (normalized - last_norm).abs() * 100.0;
                        if delta_pct < threshold_pct && prev.is_some() {
                            continue;
                        }
                        prev_norm.insert(id.clone(), normalized);

                        let ts = Local::now().format("%H:%M:%S");
                        let lut_info = if gauge_lut::has_lut(id) {
                            if let Some(reading) =
                                gauge_lut::denormalize_with_details(id, raw, max_value)
                            {
                                format!("(gauge LUT: {})", reading.units)
                            } else {
                                "(gauge LUT: ?)".to_string()
                            }
                        } else {
                            "(no LUT)".to_string()
                        };

                        println!(
                            "[{}] {:<28} raw={:<6} norm={:.3}  max={:<6} {}",
                            ts, id, raw, normalized, max_value, lut_info
                        );
                    }
                }
            }
            _ = tokio::signal::ctrl_c() => {
                eprintln!("\nStopping.");
                break;
            }
        }
    }

    Ok(())
}

#[derive(Debug, serde::Serialize)]
struct IntegerSnapshot {
    control_id: String,
    raw: u16,
    normalized: f32,
    max_value: u16,
}

#[derive(Debug, serde::Serialize)]
struct SnapshotOutput<'a> {
    timestamp: String,
    aircraft: String,
    variant: String,
    gauge_readings: &'a [GaugeReading],
    integer_controls: &'a [IntegerSnapshot],
}

async fn run_snapshot(aircraft: &str, out: Option<PathBuf>) -> Result<(), CliError> {
    let info = resolve_aircraft(aircraft)?;
    let (mut coordinator, _) = setup_coordinator(info.variant, info.canonical)?;
    let controls = coordinator.controls().clone();

    eprintln!("Capturing snapshot from 239.255.50.10:5010...");

    let listener = UdpListener::start().map_err(|source| CliError::UdpBind {
        address: "0.0.0.0:5010".to_string(),
        source,
    })?;

    let capture_duration = std::time::Duration::from_secs(2);
    let deadline = tokio::time::Instant::now() + capture_duration;
    let timeout_ms = 5000u64;
    let hard_deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
    let mut got_any_data = false;

    loop {
        tokio::select! {
            _ = tokio::time::sleep(std::time::Duration::from_millis(30)) => {
                let packets = listener.recv_all();
                if !packets.is_empty() {
                    got_any_data = true;
                }
                for packet in packets {
                    coordinator.process_dcs_bios_packet(&packet);
                }

                if got_any_data && tokio::time::Instant::now() >= deadline {
                    break;
                }
                if tokio::time::Instant::now() >= hard_deadline {
                    if !got_any_data {
                        return Err(CliError::GaugeTimeout { timeout_ms });
                    }
                    break;
                }
            }
            _ = tokio::signal::ctrl_c() => {
                eprintln!("\nStopping.");
                return Ok(());
            }
        }
    }

    let memory = coordinator.parser_memory();
    let timestamp = Local::now();

    let mut gauge_readings: Vec<GaugeReading> = Vec::new();
    let mut integer_controls: Vec<IntegerSnapshot> = Vec::new();

    for (id, def) in &controls {
        if let Some((raw, max_value)) = extract_raw_value(def, memory) {
            if gauge_lut::has_lut(id) {
                if let Some(reading) = gauge_lut::denormalize_with_details(id, raw, max_value) {
                    gauge_readings.push(reading);
                }
            } else {
                let normalized = raw as f32 / max_value as f32;
                integer_controls.push(IntegerSnapshot {
                    control_id: id.clone(),
                    raw,
                    normalized,
                    max_value,
                });
            }
        }
    }

    gauge_readings.sort_by(|a, b| a.control_id.cmp(&b.control_id));
    integer_controls.sort_by(|a, b| a.control_id.cmp(&b.control_id));

    if let Some(out_path) = out {
        let snapshot = SnapshotOutput {
            timestamp: timestamp.to_rfc3339(),
            aircraft: info.canonical.to_string(),
            variant: info.variant.to_string(),
            gauge_readings: &gauge_readings,
            integer_controls: &integer_controls,
        };
        let json = serde_json::to_string_pretty(&snapshot).map_err(|source| CliError::Json {
            action: "serialize gauge snapshot",
            path: out_path.clone(),
            source,
        })?;
        std::fs::write(&out_path, &json).map_err(|source| CliError::Io {
            action: "write gauge snapshot",
            path: out_path.clone(),
            source,
        })?;
        eprintln!(
            "Snapshot written to {} ({} gauge readings, {} integer controls)",
            out_path.display(),
            gauge_readings.len(),
            integer_controls.len()
        );
    } else {
        println!("Snapshot captured at {}", timestamp.to_rfc3339());
        println!("Aircraft: {} ({})", info.canonical, info.variant);
        println!();
        println!("Controls with gauge LUTs:");
        for r in &gauge_readings {
            println!("  {}", format_reading_human(r));
        }
        println!();
        println!("Other integer controls (max_value > 1):");
        for c in &integer_controls {
            println!(
                "  {:<28} raw={:<6} norm={:.3}  max={}",
                c.control_id, c.raw, c.normalized, c.max_value
            );
        }
    }

    Ok(())
}

fn run_set(
    aircraft: &str,
    control_id: &str,
    normalized: f32,
    indicated: f32,
) -> Result<(), CliError> {
    let info = resolve_aircraft(aircraft)?;
    let lut_path = gauge_lut_file(info.canonical)?;
    gauge_lut::set_calibration_point(&lut_path, control_id, normalized, indicated)?;
    let export = gauge_lut::export_lut_file(&lut_path)?;
    if let Some(GaugeExportEntry::Piecewise { points, units }) = export.gauges.get(control_id) {
        println!(
            "Set {control_id}: normalized={normalized:.4} -> indicated={indicated:.1} {units}"
        );
        println!(
            "LUT file updated: {} ({} points)",
            lut_path.display(),
            points.len()
        );
    }
    Ok(())
}

fn run_remove(aircraft: &str, control_id: &str, normalized: f32) -> Result<(), CliError> {
    let info = resolve_aircraft(aircraft)?;
    let lut_path = gauge_lut_file(info.canonical)?;
    let old_export = gauge_lut::export_lut_file(&lut_path)?;
    let old_indicated = match old_export.gauges.get(control_id) {
        Some(GaugeExportEntry::Piecewise { points, .. }) => points
            .iter()
            .find(|p| (p[0] - normalized).abs() < 0.001)
            .map(|p| p[1]),
        _ => None,
    };

    gauge_lut::remove_calibration_point(&lut_path, control_id, normalized)?;

    if let Some(indicated) = old_indicated {
        println!("Removed {control_id}: normalized={normalized:.4} (was indicated={indicated:.1})");
    } else {
        println!("Removed {control_id}: normalized={normalized:.4}");
    }
    let export = gauge_lut::export_lut_file(&lut_path)?;
    if let Some(GaugeExportEntry::Piecewise { points, .. }) = export.gauges.get(control_id) {
        println!(
            "LUT file updated: {} ({} points)",
            lut_path.display(),
            points.len()
        );
    }
    Ok(())
}

fn run_inverse(aircraft: &str, control_id: &str, indicated: f32) -> Result<(), CliError> {
    let info = resolve_aircraft(aircraft)?;
    let lut_path = gauge_lut_file(info.canonical)?;
    let export = gauge_lut::export_lut_file(&lut_path)?;
    let units = match export.gauges.get(control_id) {
        Some(GaugeExportEntry::Linear { units, .. })
        | Some(GaugeExportEntry::Piecewise { units, .. }) => units.clone(),
        None => String::new(),
    };
    let normalized = gauge_lut::inverse_lookup(&lut_path, control_id, indicated)?;
    println!("{control_id}: indicated={indicated:.1} {units} -> normalized={normalized:.4}");
    Ok(())
}

fn run_export(aircraft: &str, out: Option<PathBuf>) -> Result<(), CliError> {
    let info = resolve_aircraft(aircraft)?;
    let lut_path = gauge_lut_file(info.canonical)?;
    let export = gauge_lut::export_lut_file(&lut_path)?;
    let json = serde_json::to_string_pretty(&export).map_err(|source| CliError::Json {
        action: "serialize gauge LUT export",
        path: lut_path.clone(),
        source,
    })?;
    if let Some(out_path) = out {
        std::fs::write(&out_path, &json).map_err(|source| CliError::Io {
            action: "write gauge LUT export",
            path: out_path.clone(),
            source,
        })?;
        eprintln!(
            "Exported {} gauges to {}",
            export.gauges.len(),
            out_path.display()
        );
    } else {
        println!("{json}");
    }
    Ok(())
}

fn run_diff(aircraft: &str, file: &std::path::Path) -> Result<(), CliError> {
    let info = resolve_aircraft(aircraft)?;
    let lut_path = gauge_lut_file(info.canonical)?;
    let diffs = gauge_lut::diff_lut_files(&lut_path, file)?;
    if diffs.is_empty() {
        println!("No differences.");
        return Ok(());
    }
    for diff in &diffs {
        match diff {
            GaugeDiffEntry::Added { control_id, entry } => {
                let desc = match entry {
                    GaugeExportEntry::Linear { .. } => "linear".to_string(),
                    GaugeExportEntry::Piecewise { points, .. } => {
                        format!("piecewise, {} points", points.len())
                    }
                };
                println!("+ {control_id} (new gauge, {desc})");
            }
            GaugeDiffEntry::Removed { control_id, .. } => {
                println!("- {control_id} (removed)");
            }
            GaugeDiffEntry::Changed {
                control_id,
                changes,
            } => {
                println!("{control_id}:");
                for change in changes {
                    println!("  {change}");
                }
            }
        }
    }
    Ok(())
}

fn run_reload(aircraft: &str) -> Result<(), CliError> {
    let info = resolve_aircraft(aircraft)?;
    let lut_path = gauge_lut_file(info.canonical)?;
    gauge_lut::reload(&lut_path)?;
    let config = gauge_lut::current_config();
    println!(
        "Gauge LUTs reloaded from {} ({} gauges loaded)",
        lut_path.display(),
        config.gauge_count()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_aircraft_f14() {
        let info = resolve_aircraft("f-14").unwrap();
        assert_eq!(info.variant, "F-14B");
        assert_eq!(info.canonical, "f-14");
    }

    #[test]
    fn resolve_aircraft_unknown() {
        let err = resolve_aircraft("a-10").unwrap_err();
        match err {
            CliError::UnknownAircraft { aircraft } => assert_eq!(aircraft, "a-10"),
            other => panic!("expected UnknownAircraft, got {:?}", other),
        }
    }

    #[test]
    fn format_reading_human_contains_fields() {
        let reading = GaugeReading {
            control_id: "PLT_AIRSPEED_NEEDLE".to_string(),
            raw: 26800,
            normalized: 0.409,
            denormalized: 287.3,
            units: "kts".to_string(),
            lut_type: kiki_dcs::dcs_bios::LutType::Piecewise { point_count: 14 },
            validation_status: "unverified_lut_estimate",
        };
        let line = format_reading_human(&reading);
        assert!(line.contains("PLT_AIRSPEED_NEEDLE"));
        assert!(line.contains("raw=26800"));
        assert!(line.contains("norm=0.409"));
        assert!(line.contains("UNVERIFIED estimate=287.3"));
        assert!(line.contains("kts"));
    }

    #[test]
    fn format_reading_json_is_valid() {
        let reading = GaugeReading {
            control_id: "PLT_ENGINE_RPM_L".to_string(),
            raw: 32768,
            normalized: 0.5,
            denormalized: 55.0,
            units: "pct".to_string(),
            lut_type: kiki_dcs::dcs_bios::LutType::Linear {
                scale: 110.0,
                offset: 0.0,
            },
            validation_status: "unverified_lut_estimate",
        };
        let json_str = format_reading_json(&reading);
        let parsed: serde_json::Value =
            serde_json::from_str(&json_str).expect("should be valid JSON");
        assert_eq!(parsed["control_id"], "PLT_ENGINE_RPM_L");
        assert_eq!(parsed["raw"], 32768);
    }
}
