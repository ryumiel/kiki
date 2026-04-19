use clap::Subcommand;
use std::collections::HashMap;
use std::path::PathBuf;

use chrono::Local;
use kiki_dcs::dcs_bios::gauge_lut;
use kiki_dcs::dcs_bios::{ControlDef, GaugeReading, OutputDef, UdpListener};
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

fn format_reading_human(reading: &GaugeReading) -> String {
    format!(
        "{:<28} raw={:<6} norm={:.3}  denorm={:.1} {}",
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
    let coordinator = IngestCoordinator::for_aircraft(
        variant,
        &json_dir,
        lut_dir.as_deref(),
        lut_dir.as_deref(),
    )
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
}

pub async fn run_gauge(aircraft: &str, action: GaugeAction) -> Result<(), CliError> {
    match action {
        GaugeAction::Listen { ids, json } => run_listen(aircraft, ids, json).await,
        GaugeAction::Watch {
            control_id,
            all,
            json,
        } => run_watch(aircraft, control_id, all, json).await,
        GaugeAction::Discover { threshold } => run_discover(aircraft, threshold).await,
        GaugeAction::Snapshot { out } => run_snapshot(aircraft, out).await,
    }
}

async fn run_listen(
    _aircraft: &str,
    _ids: Option<Vec<String>>,
    _json: bool,
) -> Result<(), CliError> {
    todo!("Task 5")
}

async fn run_watch(
    _aircraft: &str,
    _control_id: Option<String>,
    _all: bool,
    _json: bool,
) -> Result<(), CliError> {
    todo!("Task 5")
}

async fn run_discover(_aircraft: &str, _threshold: Option<f32>) -> Result<(), CliError> {
    todo!("Task 6")
}

async fn run_snapshot(_aircraft: &str, _out: Option<PathBuf>) -> Result<(), CliError> {
    todo!("Task 7")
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
        };
        let line = format_reading_human(&reading);
        assert!(line.contains("PLT_AIRSPEED_NEEDLE"));
        assert!(line.contains("raw=26800"));
        assert!(line.contains("norm=0.409"));
        assert!(line.contains("denorm=287.3"));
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
        };
        let json_str = format_reading_json(&reading);
        let parsed: serde_json::Value =
            serde_json::from_str(&json_str).expect("should be valid JSON");
        assert_eq!(parsed["control_id"], "PLT_ENGINE_RPM_L");
        assert_eq!(parsed["raw"], 32768);
    }
}
