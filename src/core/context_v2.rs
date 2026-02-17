use std::collections::HashMap;
use std::time::Instant;

use serde::{Deserialize, Serialize};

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
pub struct SnapshotArmament {
    pub master_arm: Option<bool>,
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SectionMeta {
    pub source: Option<String>,
    #[serde(skip)]
    pub updated_at: Option<Instant>,
}

impl Default for SectionMeta {
    fn default() -> Self {
        Self {
            source: None,
            updated_at: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ContextSnapshotV2 {
    pub kinematics: SnapshotKinematics,
    pub kinematics_meta: SectionMeta,
    pub engine: SnapshotEngine,
    pub engine_meta: SectionMeta,
    pub fuel: SnapshotFuel,
    pub fuel_meta: SectionMeta,
    pub controls: SnapshotFlightControls,
    pub controls_meta: SectionMeta,
    pub systems: SnapshotSystems,
    pub systems_meta: SectionMeta,
    pub warnings: SnapshotWarnings,
    pub warnings_meta: SectionMeta,
    pub armament: SnapshotArmament,
    pub armament_meta: SectionMeta,
    pub identity: SnapshotIdentity,
    pub identity_meta: SectionMeta,
    pub power_state: PowerState,
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[test]
    fn test_v2_default_is_safe() {
        let snapshot = ContextSnapshotV2::default();

        assert_eq!(snapshot.power_state, PowerState::Unknown);
        assert_eq!(snapshot.kinematics.ias_kts, None);
        assert_eq!(snapshot.engine.left.rpm_pct, None);
        assert_eq!(snapshot.fuel.total_lbs, None);
        assert_eq!(snapshot.controls.gear, None);
        assert_eq!(snapshot.systems.hyd_press_comb, None);
        assert!(snapshot.warnings.warnings.is_empty());
        assert_eq!(snapshot.armament.master_arm, None);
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
                    ..Default::default()
                },
                right: EngineData {
                    rpm_pct: Some(91.0),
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
                master_arm: Some(false),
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

        let roundtrip: ContextSnapshotV2 = serde_json::from_value(json).unwrap();
        assert_eq!(roundtrip, snapshot);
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
}
