use std::collections::HashMap;

use super::replay::ReplayHarness;
use crate::dcs_bios::ControlValue;
use crate::error::DcsError;
use kiki_core::context::FlightPhase;
use kiki_core::context_v2::{ContextSnapshotV2, PowerState};
use std::path::Path;

pub struct FlightCheckpoint {
    pub name: &'static str,
    pub offset_seconds: f64,
    pub expected_phase: FlightPhase,
    pub expected_wow: Option<bool>,
    pub expected_gear_down: bool,
    pub min_ias_kts: f32,
    pub max_ias_kts: f32,
}

pub const CHECKPOINTS: [FlightCheckpoint; 6] = [
    FlightCheckpoint {
        name: "Cold Start",
        offset_seconds: 686.0,
        expected_phase: FlightPhase::Startup,
        expected_wow: Some(true),
        expected_gear_down: true,
        min_ias_kts: 0.0,
        max_ias_kts: 5.0,
    },
    FlightCheckpoint {
        name: "Taxi",
        offset_seconds: 834.0,
        expected_phase: FlightPhase::Taxi,
        expected_wow: Some(true),
        expected_gear_down: true,
        min_ias_kts: 5.0,
        max_ias_kts: 30.0,
    },
    FlightCheckpoint {
        name: "Takeoff",
        offset_seconds: 931.0,
        expected_phase: FlightPhase::Takeoff,
        expected_wow: Some(false),
        expected_gear_down: false,
        min_ias_kts: 120.0,
        max_ias_kts: 300.0,
    },
    FlightCheckpoint {
        name: "Enroute",
        offset_seconds: 1087.0,
        expected_phase: FlightPhase::Enroute,
        expected_wow: Some(false),
        expected_gear_down: false,
        min_ias_kts: 200.0,
        max_ias_kts: 600.0,
    },
    FlightCheckpoint {
        name: "Approach",
        offset_seconds: 1561.0,
        expected_phase: FlightPhase::Approach,
        expected_wow: Some(false),
        expected_gear_down: true,
        min_ias_kts: 100.0,
        max_ias_kts: 550.0,
    },
    FlightCheckpoint {
        name: "Landing",
        offset_seconds: 1687.0,
        expected_phase: FlightPhase::Startup,
        expected_wow: Some(true),
        expected_gear_down: true,
        min_ias_kts: 0.0,
        max_ias_kts: 50.0,
    },
];

pub struct CheckpointResult {
    pub checkpoint: &'static str,
    pub frame_index: usize,
    pub timing: f64,
    pub snapshot: ContextSnapshotV2,
    pub passed: bool,
    pub failures: Vec<String>,
}

const CHECKPOINT_SEARCH_WINDOW_SECONDS: f64 = 400.0;

use kiki_core::context_v2::{gear_down_from_bios as gear_all_down_from_bios, wow_from_bios};

fn phase_matches(checkpoint: &FlightCheckpoint, snapshot: &ContextSnapshotV2) -> bool {
    if snapshot.derived.phase == checkpoint.expected_phase {
        return true;
    }

    let ias_available = snapshot.lua.ias_kts;
    let wow = wow_from_bios(&snapshot.bios);

    match checkpoint.name {
        "Taxi" => {
            wow == Some(true)
                && (ias_available
                    .map(|ias| ias >= checkpoint.min_ias_kts && ias <= checkpoint.max_ias_kts)
                    .unwrap_or(true))
        }
        "Takeoff" => {
            wow == Some(false)
                && (ias_available
                    .map(|ias| ias >= checkpoint.min_ias_kts && ias <= checkpoint.max_ias_kts)
                    .unwrap_or(true))
        }
        "Enroute" => {
            wow == Some(false)
                && snapshot
                    .lua
                    .altitude_ft
                    .map(|alt| alt > 500.0)
                    .unwrap_or(false)
        }
        "Approach" => {
            let gear_down = gear_all_down_from_bios(&snapshot.bios);
            wow == Some(false) && gear_down
        }
        _ => false,
    }
}

fn evaluate_checkpoint(
    checkpoint: &FlightCheckpoint,
    frame_index: usize,
    timing: f64,
    snapshot: ContextSnapshotV2,
) -> CheckpointResult {
    let mut failures = Vec::new();

    if !phase_matches(checkpoint, &snapshot) {
        failures.push(format!(
            "Phase: expected {:?}, got {:?}",
            checkpoint.expected_phase, snapshot.derived.phase
        ));
    }

    if let Some(expected_wow) = checkpoint.expected_wow {
        let actual_wow = wow_from_bios(&snapshot.bios);
        if actual_wow != Some(expected_wow) {
            failures.push(format!(
                "WoW: expected {:?}, got {:?}",
                expected_wow, actual_wow
            ));
        }
    }

    let gear_down = gear_all_down_from_bios(&snapshot.bios);
    if gear_down != checkpoint.expected_gear_down {
        failures.push(format!(
            "Gear: expected {}, got {}",
            if checkpoint.expected_gear_down {
                "down"
            } else {
                "up"
            },
            if gear_down { "down" } else { "up" }
        ));
    }

    if let Some(ias) = snapshot.lua.ias_kts {
        if ias < checkpoint.min_ias_kts || ias > checkpoint.max_ias_kts {
            failures.push(format!(
                "IAS: expected {:.0}-{:.0}kt, got {:.0}kt",
                checkpoint.min_ias_kts, checkpoint.max_ias_kts, ias
            ));
        }
    }

    CheckpointResult {
        checkpoint: checkpoint.name,
        frame_index,
        timing,
        snapshot,
        passed: failures.is_empty(),
        failures,
    }
}

fn is_better_candidate(candidate: &CheckpointResult, current_best: &CheckpointResult) -> bool {
    if candidate.failures.len() != current_best.failures.len() {
        return candidate.failures.len() < current_best.failures.len();
    }

    let candidate_delta = (candidate.timing - checkpoint_offset(candidate.checkpoint)).abs();
    let current_delta = (current_best.timing - checkpoint_offset(current_best.checkpoint)).abs();
    candidate_delta < current_delta
}

fn checkpoint_offset(name: &str) -> f64 {
    CHECKPOINTS
        .iter()
        .find(|checkpoint| checkpoint.name == name)
        .map(|checkpoint| checkpoint.offset_seconds)
        .unwrap_or(0.0)
}

fn derive_power_state(bios: &HashMap<String, ControlValue>) -> PowerState {
    kiki_core::context_v2::derive_power_state(bios)
}

fn snapshot_from_bios_map(bios_map: HashMap<String, ControlValue>) -> ContextSnapshotV2 {
    let power_state = derive_power_state(&bios_map);
    let mut snapshot = ContextSnapshotV2 {
        bios: bios_map,
        ..Default::default()
    };
    snapshot.derived.power_state = power_state;
    let (phase, confidence) = kiki_core::context_v2::update_phase_v2(&snapshot);
    snapshot.derived.phase = phase;
    snapshot.derived.phase_confidence = confidence;
    snapshot
}

pub fn run_checkpoint_test<P: AsRef<Path>>(path: P) -> Result<Vec<CheckpointResult>, DcsError> {
    let harness = ReplayHarness::from_json_file(path)?;
    Ok(collect_checkpoint_results(harness, &CHECKPOINTS))
}

fn collect_checkpoint_results(
    mut harness: ReplayHarness,
    checkpoints: &[FlightCheckpoint],
) -> Vec<CheckpointResult> {
    let mut results = Vec::new();
    let mut checkpoint_idx = 0;
    let mut cumulative_time = 0.0;

    while let Some(frame) = harness.advance() {
        cumulative_time += frame.timing;

        if checkpoint_idx >= checkpoints.len() {
            break;
        }

        let checkpoint = &checkpoints[checkpoint_idx];

        if cumulative_time >= checkpoint.offset_seconds {
            let window_end = checkpoint.offset_seconds + CHECKPOINT_SEARCH_WINDOW_SECONDS;
            let snapshot = snapshot_from_bios_map(harness.current_bios_map());
            let mut best =
                evaluate_checkpoint(checkpoint, frame.frame_index, cumulative_time, snapshot);

            if best.passed {
                results.push(best);
                checkpoint_idx += 1;
                continue;
            }

            while cumulative_time <= window_end {
                let Some(next_frame) = harness.advance() else {
                    break;
                };

                cumulative_time += next_frame.timing;
                let next_snapshot = snapshot_from_bios_map(harness.current_bios_map());
                let candidate = evaluate_checkpoint(
                    checkpoint,
                    next_frame.frame_index,
                    cumulative_time,
                    next_snapshot,
                );

                if candidate.passed {
                    best = candidate;
                    break;
                }

                if is_better_candidate(&candidate, &best) {
                    best = candidate;
                }
            }

            results.push(best);
            checkpoint_idx += 1;
        }
    }

    results
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_core::context_v2::ContextSnapshotV2;
    use std::path::PathBuf;

    fn assert_snapshot_v2(_snapshot: &ContextSnapshotV2) {}

    #[test]
    fn checkpoint_search_evaluates_state_after_the_next_packet() {
        use super::super::json_loader::{ControlDef, OutputDef};

        let capture = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(
            capture.path(),
            r#"[
                {"timing": 0.25, "data": "55555555001202000000"},
                {"timing": 0.25, "data": "55555555001202000100"}
            ]"#,
        )
        .unwrap();
        let identifier = "PLT_GEAR_LEVER".to_string();
        let controls = HashMap::from([(
            identifier.clone(),
            ControlDef {
                identifier,
                category: String::new(),
                description: String::new(),
                outputs: vec![OutputDef::Integer {
                    address: 0x1200,
                    mask: 1,
                    shift_by: 0,
                    max_value: 1,
                }],
            },
        )]);
        let harness =
            ReplayHarness::from_json_file_with_controls(capture.path(), controls).unwrap();
        let checkpoints = [FlightCheckpoint {
            name: "Cold Start",
            offset_seconds: 0.25,
            expected_phase: FlightPhase::Startup,
            expected_wow: None,
            expected_gear_down: true,
            min_ias_kts: 0.0,
            max_ias_kts: 5.0,
        }];

        let results = collect_checkpoint_results(harness, &checkpoints);

        let [result] = results.as_slice() else {
            panic!("expected one checkpoint result");
        };
        assert!(result.passed, "{:?}", result.failures);
        assert_eq!((result.frame_index, result.timing), (1, 0.5));
        assert!(gear_all_down_from_bios(&result.snapshot.bios));
    }

    fn full_flight_capture_path() -> PathBuf {
        std::env::current_dir()
            .expect("test package directory")
            .join("../../test-data/dcs-bios/dcsbios_data_cold_start_takeoff_land_full.json")
    }

    // These tests inspect the same immutable capture. Replay it once per process
    // so each named assertion does not decode the full flight again.
    fn full_flight_results() -> &'static [CheckpointResult] {
        static RESULTS: std::sync::OnceLock<Vec<CheckpointResult>> = std::sync::OnceLock::new();
        RESULTS.get_or_init(|| {
            run_checkpoint_test(full_flight_capture_path()).expect("full flight replay should work")
        })
    }

    fn skip_if_missing(path: &Path) -> bool {
        if !path.exists() {
            println!("Skipping: {} not found", path.display());
            true
        } else {
            false
        }
    }

    #[test]
    fn test_checkpoint_result_snapshot_is_v2() {
        let path = full_flight_capture_path();
        if skip_if_missing(&path) {
            return;
        }

        let results = full_flight_results();
        let first = results
            .first()
            .expect("expected at least one checkpoint result");
        assert_snapshot_v2(&first.snapshot);
    }

    #[test]
    fn test_checkpoint_cold_start() {
        let path = full_flight_capture_path();
        if skip_if_missing(&path) {
            return;
        }

        let results = full_flight_results();
        let cold_start = results.iter().find(|r| r.checkpoint == "Cold Start");

        if let Some(result) = cold_start {
            println!(
                "Cold Start @ frame {}: {:?}",
                result.frame_index, result.snapshot.derived.phase
            );
            for failure in &result.failures {
                println!("  FAIL: {}", failure);
            }
            assert!(
                result.passed,
                "Checkpoint {} failed: {:?}",
                result.checkpoint, result.failures
            );
        }
    }

    #[test]
    fn test_checkpoint_taxi() {
        let path = full_flight_capture_path();
        if skip_if_missing(&path) {
            return;
        }

        let results = full_flight_results();
        let taxi = results.iter().find(|r| r.checkpoint == "Taxi");

        if let Some(result) = taxi {
            println!(
                "Taxi @ frame {}: {:?}",
                result.frame_index, result.snapshot.derived.phase
            );
            for failure in &result.failures {
                println!("  FAIL: {}", failure);
            }
            assert!(
                result.passed,
                "Checkpoint {} failed: {:?}",
                result.checkpoint, result.failures
            );
        }
    }

    #[test]
    fn test_checkpoint_takeoff() {
        let path = full_flight_capture_path();
        if skip_if_missing(&path) {
            return;
        }

        let results = full_flight_results();
        let takeoff = results.iter().find(|r| r.checkpoint == "Takeoff");

        if let Some(result) = takeoff {
            println!(
                "Takeoff @ frame {}: {:?}",
                result.frame_index, result.snapshot.derived.phase
            );
            for failure in &result.failures {
                println!("  FAIL: {}", failure);
            }
            assert!(
                result.passed,
                "Checkpoint {} failed: {:?}",
                result.checkpoint, result.failures
            );
        }
    }

    #[test]
    fn test_checkpoint_enroute() {
        let path = full_flight_capture_path();
        if skip_if_missing(&path) {
            return;
        }

        let results = full_flight_results();
        let enroute = results.iter().find(|r| r.checkpoint == "Enroute");

        if let Some(result) = enroute {
            println!(
                "Enroute @ frame {}: {:?}",
                result.frame_index, result.snapshot.derived.phase
            );
            for failure in &result.failures {
                println!("  FAIL: {}", failure);
            }
            assert!(
                result.passed,
                "Checkpoint {} failed: {:?}",
                result.checkpoint, result.failures
            );
        }
    }

    #[test]
    fn test_checkpoint_approach() {
        let path = full_flight_capture_path();
        if skip_if_missing(&path) {
            return;
        }

        let results = full_flight_results();
        let approach = results.iter().find(|r| r.checkpoint == "Approach");

        if let Some(result) = approach {
            println!(
                "Approach @ frame {}: {:?}",
                result.frame_index, result.snapshot.derived.phase
            );
            for failure in &result.failures {
                println!("  FAIL: {}", failure);
            }
            assert!(
                result.passed,
                "Checkpoint {} failed: {:?}",
                result.checkpoint, result.failures
            );
        }
    }

    #[test]
    fn test_checkpoint_landing() {
        let path = full_flight_capture_path();
        if skip_if_missing(&path) {
            return;
        }

        let results = full_flight_results();
        let landing = results.iter().find(|r| r.checkpoint == "Landing");

        if let Some(result) = landing {
            println!(
                "Landing @ frame {}: {:?}",
                result.frame_index, result.snapshot.derived.phase
            );
            for failure in &result.failures {
                println!("  FAIL: {}", failure);
            }
            assert!(
                result.passed,
                "Checkpoint {} failed: {:?}",
                result.checkpoint, result.failures
            );
        }
    }

    #[test]
    fn test_all_checkpoints_pass() {
        let path = full_flight_capture_path();
        if skip_if_missing(&path) {
            return;
        }

        let results = full_flight_results();
        assert_eq!(
            results
                .iter()
                .map(|result| result.checkpoint)
                .collect::<Vec<_>>(),
            CHECKPOINTS.map(|checkpoint| checkpoint.name),
        );

        println!("\n=== All Checkpoints Validation ===");
        for result in results {
            let status = if result.passed { "PASS" } else { "FAIL" };
            println!(
                "[{}] {} @ t={:.1}s, phase={:?}",
                status, result.checkpoint, result.timing, result.snapshot.derived.phase
            );
            for failure in &result.failures {
                println!("       {}", failure);
            }
        }

        let passed = results.iter().filter(|r| r.passed).count();
        let total = results.len();
        println!("\nResult: {}/{} checkpoints passed", passed, total);

        for result in results {
            assert!(
                result.passed,
                "Checkpoint {} failed: {:?}",
                result.checkpoint, result.failures
            );
        }
    }

    #[test]
    fn test_all_checkpoints_summary() {
        let path = full_flight_capture_path();
        if skip_if_missing(&path) {
            return;
        }

        let results = full_flight_results();

        println!("\n=== Checkpoint Summary ===");
        for result in results {
            let status = if result.passed { "PASS" } else { "FAIL" };
            println!(
                "[{}] {} @ t={:.1}s, phase={:?}",
                status, result.checkpoint, result.timing, result.snapshot.derived.phase
            );
            for failure in &result.failures {
                println!("       {}", failure);
            }
        }

        let passed = results.iter().filter(|r| r.passed).count();
        let total = results.len();
        println!("\nResult: {}/{} checkpoints passed", passed, total);
    }
}
