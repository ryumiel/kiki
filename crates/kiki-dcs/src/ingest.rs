use kiki_core::context_v2::{
    ContextSnapshotV2, EngineData, GearState as GearStateV2, SectionMeta, SnapshotArmament,
    SnapshotEngine, SnapshotFlightControls, SnapshotFuel, SnapshotKinematics, SnapshotSystems,
    SnapshotWarnings,
};
use crate::dcs_bios::{DcsBiosParser, F14Telemetry};
use std::collections::HashMap;
use std::time::Instant;

pub struct IngestCoordinator {
    parser: DcsBiosParser,
}

impl IngestCoordinator {
    pub fn new() -> Self {
        Self {
            parser: DcsBiosParser::new(),
        }
    }

    pub fn process_dcs_bios_packet(&mut self, data: &[u8]) {
        self.parser.parse_packet(data);
    }

    pub fn ingest_snapshot_v2(&self, telemetry: &F14Telemetry) -> ContextSnapshotV2 {
        let now = Instant::now();
        let section_meta = || SectionMeta {
            source: Some("dcs_bios".to_string()),
            updated_at: Some(now),
        };

        let mut warnings: HashMap<String, bool> = HashMap::new();
        if let Some(value) = telemetry.warn_bingo {
            warnings.insert("warn_bingo".to_string(), value);
        }
        if let Some(value) = telemetry.warn_lgen {
            warnings.insert("warn_lgen".to_string(), value);
        }
        if let Some(value) = telemetry.warn_rgen {
            warnings.insert("warn_rgen".to_string(), value);
        }
        if let Some(value) = telemetry.warn_fuel_low_l {
            warnings.insert("warn_fuel_low_l".to_string(), value);
        }
        if let Some(value) = telemetry.warn_fuel_low_r {
            warnings.insert("warn_fuel_low_r".to_string(), value);
        }

        ContextSnapshotV2 {
            kinematics: SnapshotKinematics {
                ias_kts: telemetry.airspeed_normalized,
                altitude_ft: telemetry.altitude_ft,
                vs_fpm: None,
                aoa_deg: telemetry.aoa_units.map(|a| a * 30.0),
                radar_alt_ft: telemetry.radar_alt_normalized.map(|v| v * 5000.0),
                ..Default::default()
            },
            kinematics_meta: section_meta(),
            engine: SnapshotEngine {
                left: EngineData {
                    rpm_indicated: telemetry.engine_rpm_l,
                    tit_indicated: telemetry.engine_tit_l,
                    nozzle_pos: telemetry.engine_nozzle_l,
                    afterburner_zone: telemetry.afterburner_zone_l,
                    ..Default::default()
                },
                right: EngineData {
                    rpm_indicated: telemetry.engine_rpm_r,
                    tit_indicated: telemetry.engine_tit_r,
                    nozzle_pos: telemetry.engine_nozzle_r,
                    afterburner_zone: telemetry.afterburner_zone_r,
                    ..Default::default()
                },
            },
            engine_meta: section_meta(),
            fuel: SnapshotFuel {
                total_lbs: telemetry.fuel_lbs.map(|v| v as f32),
                warn_bingo: telemetry.warn_bingo,
                warn_fuel_low_l: telemetry.warn_fuel_low_l,
                warn_fuel_low_r: telemetry.warn_fuel_low_r,
                ..Default::default()
            },
            fuel_meta: section_meta(),
            controls: SnapshotFlightControls {
                gear: Some(GearStateV2 {
                    lever_down: telemetry.gear.lever_down,
                    nose_down: telemetry.gear.nose_down,
                    left_down: telemetry.gear.left_down,
                    right_down: telemetry.gear.right_down,
                }),
                flaps_normalized: telemetry.flaps_position,
                hook_down: telemetry.hook_down,
                speedbrake_normalized: telemetry.speedbrake_ind,
                spoiler_il: telemetry.spoiler_ind_il,
                spoiler_ir: telemetry.spoiler_ind_ir,
                ..Default::default()
            },
            controls_meta: section_meta(),
            systems: SnapshotSystems {
                hyd_press_comb: telemetry.hyd_press_comb,
                hyd_press_fly: telemetry.hyd_press_fly,
                gen_l_sw: telemetry.gen_l_sw,
                gen_r_sw: telemetry.gen_r_sw,
                emerg_gen_sw: telemetry.emerg_gen_sw,
                afcs_pitch: telemetry.afcs_pitch,
                afcs_roll: telemetry.afcs_roll,
                master_caution: telemetry.master_caution,
                master_arm: telemetry.master_arm,
                gun_rate_high: telemetry.gun_rate_high,
                gun_rate_low: telemetry.gun_rate_low,
            },
            systems_meta: section_meta(),
            warnings: SnapshotWarnings { warnings },
            warnings_meta: section_meta(),
            armament: SnapshotArmament {
                weapon_stations: vec![],
                ..Default::default()
            },
            armament_meta: section_meta(),
            identity: Default::default(),
            identity_meta: section_meta(),
            power_state: Default::default(),
            phase: Default::default(),
            phase_confidence: 0.0,
        }
    }

    pub fn current_telemetry(&self) -> F14Telemetry {
        F14Telemetry::extract_from_memory(self.parser.memory())
    }
}

impl Default for IngestCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_process_packet_updates_state() {
        let mut ingest = IngestCoordinator::new();

        // Simulate a DCS-BIOS packet with gear lever down (bit 15 at 0x1200)
        let packet = [
            0x55, 0x55, 0x55, 0x55, // sync
            0x00, 0x12, // address 0x1200
            0x02, 0x00, // length 2
            0x00, 0x80, // data: bit 15 set (gear down)
        ];

        ingest.process_dcs_bios_packet(&packet);
        let telemetry = ingest.current_telemetry();
        assert!(telemetry.gear.lever_down);
    }

    #[test]
    fn test_ingest_v2_engine_section() {
        let telemetry = F14Telemetry {
            engine_rpm_l: Some(0.85),
            engine_tit_l: Some(0.6),
            engine_nozzle_l: Some(0.4),
            afterburner_zone_l: Some(0),
            ..Default::default()
        };

        let ingest = IngestCoordinator::new();
        let v2 = ingest.ingest_snapshot_v2(&telemetry);

        assert_eq!(v2.engine.left.rpm_indicated, Some(0.85));
        assert_eq!(v2.engine.left.tit_indicated, Some(0.6));
        assert_eq!(v2.engine.left.nozzle_pos, Some(0.4));
    }

    #[test]
    fn test_ingest_v2_systems_section() {
        let telemetry = F14Telemetry {
            gen_l_sw: Some(true),
            hyd_press_comb: Some(0.7),
            warn_bingo: Some(true),
            ..Default::default()
        };

        let ingest = IngestCoordinator::new();
        let v2 = ingest.ingest_snapshot_v2(&telemetry);

        assert_eq!(v2.systems.gen_l_sw, Some(true));
        assert_eq!(v2.systems.hyd_press_comb, Some(0.7));
        assert_eq!(v2.warnings.warnings.get("warn_bingo"), Some(&true));
    }

    #[test]
    fn test_ingest_v2_section_meta_is_bios() {
        let telemetry = F14Telemetry::default();

        let ingest = IngestCoordinator::new();
        let v2 = ingest.ingest_snapshot_v2(&telemetry);

        assert_eq!(v2.engine_meta.source, Some("dcs_bios".to_string()));
        assert_eq!(v2.systems_meta.source, Some("dcs_bios".to_string()));
    }
}
