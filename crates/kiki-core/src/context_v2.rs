use std::collections::HashMap;
use std::time::Instant;

use serde::{Deserialize, Serialize};

#[allow(deprecated)]
use crate::context::{AircraftConfig, ContextSnapshot, FlightPhase, Kinematics};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
pub struct GearState {
    pub lever_down: bool,
    pub nose_down: bool,
    pub left_down: bool,
    pub right_down: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SnapshotKinematics {
    pub ias_kts: Option<f32>,
    pub altitude_ft: Option<f32>,
    pub vs_fpm: Option<f32>,
    pub aoa_deg: Option<f32>,
    pub mach_number: Option<f32>,
    pub tas_ms: Option<f32>,
    pub g_force: Option<f32>,
    pub heading_rad: Option<f32>,
    pub pitch_rad: Option<f32>,
    pub bank_rad: Option<f32>,
    pub slip_ball: Option<f32>,
    pub radar_alt_ft: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct EngineData {
    pub rpm_pct: Option<f32>,
    pub tit_c: Option<f32>,
    pub ff_kgs: Option<f32>,
    pub rpm_indicated: Option<f32>,
    pub tit_indicated: Option<f32>,
    pub nozzle_pos: Option<f32>,
    pub afterburner_zone: Option<u16>,
    pub afterburner_l: Option<bool>,
    pub afterburner_r: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SnapshotEngine {
    pub left: EngineData,
    pub right: EngineData,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SnapshotFuel {
    pub total_lbs: Option<f32>,
    pub internal_kg: Option<f32>,
    pub external_kg: Option<f32>,
    pub bingo_lbs: Option<f32>,
    pub warn_bingo: Option<bool>,
    pub warn_fuel_low_l: Option<bool>,
    pub warn_fuel_low_r: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SnapshotFlightControls {
    pub gear: Option<GearState>,
    pub flaps_normalized: Option<f32>,
    pub hook_down: Option<bool>,
    pub speedbrake_normalized: Option<f32>,
    pub spoiler_il: Option<f32>,
    pub spoiler_ir: Option<f32>,
    pub wing_sweep_emergency: Option<u16>,
    pub weight_on_wheels: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SnapshotSystems {
    pub hyd_press_comb: Option<f32>,
    pub hyd_press_fly: Option<f32>,
    pub gen_l_sw: Option<bool>,
    pub gen_r_sw: Option<bool>,
    pub emerg_gen_sw: Option<bool>,
    pub afcs_pitch: Option<bool>,
    pub afcs_roll: Option<bool>,
    pub master_caution: Option<bool>,
    pub master_arm: Option<bool>,
    pub gun_rate_high: Option<bool>,
    pub gun_rate_low: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SnapshotWarnings {
    #[serde(default)]
    pub warnings: HashMap<String, bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct WeaponStation {
    pub index: u16,
    pub count: u16,
    pub weapon_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SnapshotArmament {
    pub weapon_stations: Vec<WeaponStation>,
    pub cannon_shells: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SnapshotIdentity {
    pub aircraft_type: Option<String>,
    pub pilot_name: Option<String>,
    pub mission_start_s: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub enum PowerState {
    #[default]
    Unknown,
    Unpowered,
    Running,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SectionMeta {
    pub source: Option<String>,
    #[serde(skip)]
    pub updated_at: Option<Instant>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ContextSnapshotV2 {
    pub kinematics: SnapshotKinematics,
    #[serde(skip_serializing, default)]
    pub kinematics_meta: SectionMeta,
    pub engine: SnapshotEngine,
    #[serde(skip_serializing, default)]
    pub engine_meta: SectionMeta,
    pub fuel: SnapshotFuel,
    #[serde(skip_serializing, default)]
    pub fuel_meta: SectionMeta,
    pub controls: SnapshotFlightControls,
    #[serde(skip_serializing, default)]
    pub controls_meta: SectionMeta,
    pub systems: SnapshotSystems,
    #[serde(skip_serializing, default)]
    pub systems_meta: SectionMeta,
    pub warnings: SnapshotWarnings,
    #[serde(skip_serializing, default)]
    pub warnings_meta: SectionMeta,
    pub armament: SnapshotArmament,
    #[serde(skip_serializing, default)]
    pub armament_meta: SectionMeta,
    pub identity: SnapshotIdentity,
    #[serde(skip_serializing, default)]
    pub identity_meta: SectionMeta,
    pub power_state: PowerState,
    #[serde(default)]
    pub phase: FlightPhase,
    #[serde(default)]
    pub phase_confidence: f32,
}

fn calculate_confidence_v2(snapshot: &ContextSnapshotV2) -> f32 {
    let mut confidence: f32 = 0.5;

    if snapshot.power_state != PowerState::Unknown {
        confidence += 0.2;
    }

    if snapshot.controls.gear.is_some() {
        confidence += 0.15;
    }

    if snapshot.kinematics.ias_kts.is_some() {
        confidence += 0.15;
    }

    confidence.min(1.0)
}

pub fn update_phase_v2(snapshot: &ContextSnapshotV2) -> (FlightPhase, f32) {
    if snapshot.power_state == PowerState::Unpowered {
        return (FlightPhase::Startup, 1.0);
    }

    if snapshot.power_state == PowerState::Unknown {
        let phase = calculate_phase_heuristic(snapshot);
        return (phase, 0.3);
    }

    let gear_down = snapshot
        .controls
        .gear
        .map(|gear| gear.lever_down || (gear.nose_down && gear.left_down && gear.right_down))
        .unwrap_or(false);

    if snapshot
        .kinematics
        .radar_alt_ft
        .map(|radar_alt| radar_alt < 1500.0)
        .unwrap_or(false)
        && gear_down
        && snapshot
            .kinematics
            .ias_kts
            .map(|ias| ias < 200.0)
            .unwrap_or(false)
    {
        let confidence = calculate_confidence_v2(snapshot);
        return (FlightPhase::Approach, confidence);
    }

    let phase = calculate_phase_heuristic(snapshot);
    let confidence = calculate_confidence_v2(snapshot);
    (phase, confidence)
}

#[allow(deprecated)]
fn calculate_phase_heuristic(snapshot: &ContextSnapshotV2) -> FlightPhase {
    let flaps_position = snapshot.controls.flaps_normalized.map(|flaps| {
        if flaps < 0.1 {
            "UP".to_string()
        } else if flaps < 0.5 {
            "HALF".to_string()
        } else {
            "FULL".to_string()
        }
    });

    let ias = snapshot.kinematics.ias_kts;
    let radar_alt_ft = snapshot.kinematics.radar_alt_ft;
    let weight_on_wheels = match (ias, radar_alt_ft) {
        (Some(ias), _) if ias < 5.0 => Some(true),
        (Some(ias), _) if ias >= 40.0 => Some(false),
        (_, Some(radar_alt)) if radar_alt > 50.0 => Some(false),
        _ => None,
    };

    let mut fallback = ContextSnapshot {
        timestamp: None,
        kinematics: Kinematics {
            indicated_airspeed_kt: ias,
            altitude_ft: snapshot
                .kinematics
                .altitude_ft
                .or(snapshot.kinematics.radar_alt_ft),
            vertical_speed_fpm: snapshot.kinematics.vs_fpm,
            aoa_units: snapshot.kinematics.aoa_deg,
            mach_number: snapshot.kinematics.mach_number,
            radar_alt_ft,
        },
        config: AircraftConfig {
            weight_on_wheels,
            gear_down: snapshot.controls.gear.map(|gear| {
                gear.lever_down || (gear.nose_down && gear.left_down && gear.right_down)
            }),
            flaps_position,
            hook_down: snapshot.controls.hook_down,
            dlc_armed: None,
        },
        radio: None,
        phase: FlightPhase::Startup,
        phase_confidence: 0.3,
    };

    fallback.update_phase();
    fallback.phase
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::context::FlightPhase;

    #[test]
    fn test_v2_default_is_safe() {
        let snapshot = ContextSnapshotV2::default();

        assert_eq!(snapshot.power_state, PowerState::Unknown);
        assert_eq!(snapshot.kinematics.ias_kts, None);
        assert_eq!(snapshot.engine.left.rpm_pct, None);
        assert_eq!(snapshot.engine.left.afterburner_l, None);
        assert_eq!(snapshot.engine.right.afterburner_r, None);
        assert_eq!(snapshot.fuel.total_lbs, None);
        assert_eq!(snapshot.controls.gear, None);
        assert_eq!(snapshot.systems.hyd_press_comb, None);
        assert!(snapshot.warnings.warnings.is_empty());
        assert!(snapshot.armament.weapon_stations.is_empty());
        assert_eq!(snapshot.armament.cannon_shells, None);
        assert_eq!(snapshot.identity.aircraft_type, None);
        assert_eq!(snapshot.kinematics_meta.source, None);
        assert_eq!(snapshot.engine_meta.source, None);
        assert_eq!(snapshot.fuel_meta.source, None);
        assert_eq!(snapshot.controls_meta.source, None);
        assert_eq!(snapshot.systems_meta.source, None);
        assert_eq!(snapshot.warnings_meta.source, None);
        assert_eq!(snapshot.armament_meta.source, None);
        assert_eq!(snapshot.identity_meta.source, None);
    }

    #[test]
    fn test_v2_serde_roundtrip() {
        let mut warning_map = HashMap::new();
        warning_map.insert("PLT_WARN_FUEL".to_string(), true);

        let snapshot = ContextSnapshotV2 {
            kinematics: SnapshotKinematics {
                ias_kts: Some(300.0),
                altitude_ft: Some(15000.0),
                ..Default::default()
            },
            engine: SnapshotEngine {
                left: EngineData {
                    rpm_pct: Some(92.0),
                    afterburner_l: Some(true),
                    ..Default::default()
                },
                right: EngineData {
                    rpm_pct: Some(91.0),
                    afterburner_r: Some(false),
                    ..Default::default()
                },
            },
            fuel: SnapshotFuel {
                total_lbs: Some(6400.0),
                ..Default::default()
            },
            controls: SnapshotFlightControls {
                hook_down: Some(false),
                ..Default::default()
            },
            systems: SnapshotSystems {
                master_caution: Some(false),
                ..Default::default()
            },
            warnings: SnapshotWarnings {
                warnings: warning_map,
            },
            armament: SnapshotArmament {
                weapon_stations: vec![],
                ..Default::default()
            },
            identity: SnapshotIdentity {
                aircraft_type: Some("F-14B".to_string()),
                ..Default::default()
            },
            power_state: PowerState::Running,
            ..Default::default()
        };

        let json = serde_json::to_value(&snapshot).unwrap();
        assert!(json.get("kinematics").is_some());
        assert!(json.get("engine").is_some());
        assert!(json.get("fuel").is_some());
        assert!(json.get("controls").is_some());
        assert!(json.get("systems").is_some());
        assert!(json.get("warnings").is_some());
        assert!(json.get("armament").is_some());
        assert!(json.get("identity").is_some());

        // Verify _meta fields are not serialized (skip_serializing)
        let obj = json.as_object().unwrap();
        for key in obj.keys() {
            assert!(!key.ends_with("_meta"), "Found _meta key in JSON: {}", key);
        }

        let roundtrip: ContextSnapshotV2 = serde_json::from_value(json).unwrap();
        assert_eq!(roundtrip, snapshot);
    }

    #[test]
    fn test_phase_v2_cold_dark_is_startup() {
        let mut snapshot = ContextSnapshotV2 {
            power_state: PowerState::Unpowered,
            ..Default::default()
        };
        snapshot.controls.gear = Some(GearState {
            lever_down: true,
            nose_down: true,
            left_down: true,
            right_down: true,
        });

        let (phase, confidence) = update_phase_v2(&snapshot);
        assert_eq!(phase, FlightPhase::Startup);
        assert_eq!(confidence, 1.0);
    }

    #[test]
    fn test_phase_v2_approach_with_radar_alt() {
        let mut snapshot = ContextSnapshotV2 {
            power_state: PowerState::Running,
            ..Default::default()
        };
        snapshot.kinematics.radar_alt_ft = Some(800.0);
        snapshot.kinematics.ias_kts = Some(150.0);
        snapshot.controls.gear = Some(GearState {
            lever_down: true,
            nose_down: true,
            left_down: true,
            right_down: true,
        });

        let (phase, confidence) = update_phase_v2(&snapshot);
        assert_eq!(phase, FlightPhase::Approach);
        assert!(confidence > 0.0 && confidence <= 1.0);
    }

    #[test]
    fn test_v2_section_meta_tracks_provenance() {
        let meta = SectionMeta {
            source: Some("dcs_bios".to_string()),
            ..Default::default()
        };

        let json = serde_json::to_value(&meta).unwrap();
        assert_eq!(json["source"], "dcs_bios");
    }

    #[test]
    fn test_v2_phase_fields_exist() {
        let snapshot = ContextSnapshotV2::default();
        // Test that phase field exists and defaults to Startup
        assert_eq!(snapshot.phase, FlightPhase::Startup);
        // Test that phase_confidence field exists and defaults to 0.0
        assert_eq!(snapshot.phase_confidence, 0.0);
    }

    #[test]
    fn test_v2_serde_includes_phase() {
        let snapshot = ContextSnapshotV2 {
            phase: FlightPhase::Approach,
            phase_confidence: 0.75,
            ..Default::default()
        };

        let json = serde_json::to_value(&snapshot).unwrap();
        assert!(json.get("phase").is_some());
        assert!(json.get("phase_confidence").is_some());
        assert_eq!(json["phase"], "Approach");
        assert_eq!(json["phase_confidence"], 0.75);
    }

    #[test]
    fn test_update_phase_v2_returns_confidence() {
        let mut snapshot = ContextSnapshotV2 {
            power_state: PowerState::Running,
            ..Default::default()
        };
        snapshot.kinematics.ias_kts = Some(150.0);
        snapshot.kinematics.radar_alt_ft = Some(800.0);
        snapshot.controls.gear = Some(GearState {
            lever_down: true,
            nose_down: true,
            left_down: true,
            right_down: true,
        });

        let (phase, confidence) = update_phase_v2(&snapshot);
        assert_eq!(phase, FlightPhase::Approach);
        // Confidence should be between 0.0 and 1.0
        assert!((0.0..=1.0).contains(&confidence));
    }

    #[test]
    fn test_weapon_station_serde_roundtrip() {
        let weapon_station = WeaponStation {
            index: 1,
            count: 2,
            weapon_name: Some("AIM-54C".to_string()),
        };

        let json = serde_json::to_value(&weapon_station).unwrap();
        let roundtrip: WeaponStation = serde_json::from_value(json).unwrap();
        assert_eq!(roundtrip, weapon_station);
    }

    #[test]
    fn test_armament_no_master_arm_duplicate() {
        let armament = SnapshotArmament::default();
        // Verify that SnapshotArmament does not have a master_arm field
        // (it should only exist in SnapshotSystems)
        assert_eq!(armament.cannon_shells, None);
        assert!(armament.weapon_stations.is_empty());
    }
}
