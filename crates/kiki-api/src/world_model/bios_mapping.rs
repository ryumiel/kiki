use kiki_core::context_v2::{update_phase_v2, GearState as SnapshotGearState, PowerState};
use kiki_dcs::dcs_bios::F14Telemetry;
use kiki_dcs::dcs_lua::TelemetryPayload;

use super::{WorldModel, SOURCE_DCS_BIOS, SOURCE_DCS_LUA};

impl WorldModel {
    pub(super) fn update_bios_sections(&mut self, telemetry: &F14Telemetry) {
        if let Some(v) = telemetry.hyd_press_comb {
            self.snapshot_v2.systems.hyd_press_comb = Some(v);
        }
        if let Some(v) = telemetry.hyd_press_fly {
            self.snapshot_v2.systems.hyd_press_fly = Some(v);
        }
        if let Some(v) = telemetry.gen_l_sw {
            self.snapshot_v2.systems.gen_l_sw = Some(v);
        }
        if let Some(v) = telemetry.gen_r_sw {
            self.snapshot_v2.systems.gen_r_sw = Some(v);
        }
        if let Some(v) = telemetry.emerg_gen_sw {
            self.snapshot_v2.systems.emerg_gen_sw = Some(v);
        }
        if let Some(v) = telemetry.afcs_pitch {
            self.snapshot_v2.systems.afcs_pitch = Some(v);
        }
        if let Some(v) = telemetry.afcs_roll {
            self.snapshot_v2.systems.afcs_roll = Some(v);
        }
        if let Some(v) = telemetry.master_caution {
            self.snapshot_v2.systems.master_caution = Some(v);
        }
        if let Some(v) = telemetry.master_arm {
            self.snapshot_v2.systems.master_arm = Some(v);
        }
        if let Some(v) = telemetry.gun_rate_high {
            self.snapshot_v2.systems.gun_rate_high = Some(v);
        }
        if let Some(v) = telemetry.gun_rate_low {
            self.snapshot_v2.systems.gun_rate_low = Some(v);
        }

        self.snapshot_v2.power_state =
            determine_power_state(telemetry.gun_rate_high, telemetry.gun_rate_low);

        if let Some(v) = telemetry.speedbrake_ind {
            self.snapshot_v2.controls.speedbrake_normalized = Some(v);
        }
        if let Some(v) = telemetry.spoiler_ind_il {
            self.snapshot_v2.controls.spoiler_il = Some(v);
        }
        if let Some(v) = telemetry.spoiler_ind_ir {
            self.snapshot_v2.controls.spoiler_ir = Some(v);
        }

        self.snapshot_v2.controls.gear = Some(SnapshotGearState {
            lever_down: telemetry.gear.lever_down,
            nose_down: telemetry.gear.nose_down,
            left_down: telemetry.gear.left_down,
            right_down: telemetry.gear.right_down,
        });

        if let Some(v) = telemetry.weight_on_wheels {
            self.snapshot_v2.controls.weight_on_wheels = Some(v);
        }

        if let Some(v) = telemetry.warn_bingo {
            self.snapshot_v2
                .warnings
                .warnings
                .insert("warn_bingo".to_string(), v);
        }
        if let Some(v) = telemetry.warn_lgen {
            self.snapshot_v2
                .warnings
                .warnings
                .insert("warn_lgen".to_string(), v);
        }
        if let Some(v) = telemetry.warn_rgen {
            self.snapshot_v2
                .warnings
                .warnings
                .insert("warn_rgen".to_string(), v);
        }
        if let Some(v) = telemetry.warn_fuel_low_l {
            self.snapshot_v2
                .warnings
                .warnings
                .insert("warn_fuel_low_l".to_string(), v);
        }
        if let Some(v) = telemetry.warn_fuel_low_r {
            self.snapshot_v2
                .warnings
                .warnings
                .insert("warn_fuel_low_r".to_string(), v);
        }

        if let Some(v) = telemetry.engine_rpm_l {
            self.snapshot_v2.engine.left.rpm_indicated = Some(v);
        }
        if let Some(v) = telemetry.engine_rpm_r {
            self.snapshot_v2.engine.right.rpm_indicated = Some(v);
        }
        if let Some(v) = telemetry.engine_tit_l {
            self.snapshot_v2.engine.left.tit_indicated = Some(v);
        }
        if let Some(v) = telemetry.engine_tit_r {
            self.snapshot_v2.engine.right.tit_indicated = Some(v);
        }
        if let Some(v) = telemetry.engine_nozzle_l {
            self.snapshot_v2.engine.left.nozzle_pos = Some(v);
        }
        if let Some(v) = telemetry.engine_nozzle_r {
            self.snapshot_v2.engine.right.nozzle_pos = Some(v);
        }
        if let Some(v) = telemetry.afterburner_zone_l {
            self.snapshot_v2.engine.left.afterburner_zone = Some(v);
        }
        if let Some(v) = telemetry.afterburner_zone_r {
            self.snapshot_v2.engine.right.afterburner_zone = Some(v);
        }

        if let Some(v) = telemetry.airspeed_normalized {
            self.snapshot_v2.kinematics.ias_kts = Some(v * 850.0);
        }
        if let Some(v) = telemetry.altitude_ft {
            self.snapshot_v2.kinematics.altitude_ft = Some(v);
        }
        if let Some(v) = telemetry.aoa_units {
            self.snapshot_v2.kinematics.aoa_deg = Some(v * 30.0);
        }
        if let Some(v) = telemetry.radar_alt_normalized {
            self.snapshot_v2.kinematics.radar_alt_ft = Some(v * 5000.0);
        }

        let now = std::time::Instant::now();
        self.snapshot_v2.systems_meta.source = Some(SOURCE_DCS_BIOS.to_string());
        self.snapshot_v2.systems_meta.updated_at = Some(now);
        self.snapshot_v2.controls_meta.source = Some(SOURCE_DCS_BIOS.to_string());
        self.snapshot_v2.controls_meta.updated_at = Some(now);
        self.snapshot_v2.warnings_meta.source = Some(SOURCE_DCS_BIOS.to_string());
        self.snapshot_v2.warnings_meta.updated_at = Some(now);
        self.snapshot_v2.engine_meta.source = Some(SOURCE_DCS_BIOS.to_string());
        self.snapshot_v2.engine_meta.updated_at = Some(now);
        self.snapshot_v2.kinematics_meta.source = Some(SOURCE_DCS_BIOS.to_string());
        self.snapshot_v2.kinematics_meta.updated_at = Some(now);

        let (phase, confidence) = update_phase_v2(&self.snapshot_v2);
        self.snapshot_v2.phase = phase;
        self.snapshot_v2.phase_confidence = confidence;
    }

    pub(super) fn update_lua_sections(&mut self, payload: &TelemetryPayload) {
        if let Some(v) = payload.engine_rpm_pct_l {
            self.snapshot_v2.engine.left.rpm_pct = Some(v as f32);
        }
        if let Some(v) = payload.engine_rpm_pct_r {
            self.snapshot_v2.engine.right.rpm_pct = Some(v as f32);
        }
        if let Some(v) = payload.engine_tit_c_l {
            self.snapshot_v2.engine.left.tit_c = Some(v as f32);
        }
        if let Some(v) = payload.engine_tit_c_r {
            self.snapshot_v2.engine.right.tit_c = Some(v as f32);
        }
        if let Some(v) = payload.engine_ff_kgs_l {
            self.snapshot_v2.engine.left.ff_kgs = Some(v as f32);
        }
        if let Some(v) = payload.engine_ff_kgs_r {
            self.snapshot_v2.engine.right.ff_kgs = Some(v as f32);
        }
        if let Some(v) = payload.afterburner_l {
            self.snapshot_v2.engine.left.afterburner_l = Some(v);
        }
        if let Some(v) = payload.afterburner_r {
            self.snapshot_v2.engine.right.afterburner_r = Some(v);
        }

        if let Some(v) = payload.fuel_internal_kg {
            self.snapshot_v2.fuel.internal_kg = Some(v as f32);
        }
        if let Some(v) = payload.fuel_external_kg {
            self.snapshot_v2.fuel.external_kg = Some(v as f32);
        }

        if let Some(v) = payload.indicated_airspeed_kt {
            self.snapshot_v2.kinematics.ias_kts = Some(v as f32);
        }
        if let Some(v) = payload.vertical_speed_fpm {
            self.snapshot_v2.kinematics.vs_fpm = Some(v as f32);
        }
        if let Some(v) = payload.mach_number {
            self.snapshot_v2.kinematics.mach_number = Some(v as f32);
        }
        if let Some(v) = payload.radar_alt_ft {
            self.snapshot_v2.kinematics.radar_alt_ft = Some(v as f32);
        }
        if let Some(v) = payload.altitude_ft_fallback {
            if self.snapshot_v2.kinematics.altitude_ft.is_none() {
                self.snapshot_v2.kinematics.altitude_ft = Some(v as f32);
            }
        }
        if let Some(v) = payload.g_force {
            self.snapshot_v2.kinematics.g_force = Some(v as f32);
        }
        if let Some(v) = payload.heading_rad {
            self.snapshot_v2.kinematics.heading_rad = Some(v as f32);
        }
        if let Some(v) = payload.pitch_rad {
            self.snapshot_v2.kinematics.pitch_rad = Some(v as f32);
        }
        if let Some(v) = payload.bank_rad {
            self.snapshot_v2.kinematics.bank_rad = Some(v as f32);
        }
        if let Some(v) = payload.true_airspeed_ms {
            self.snapshot_v2.kinematics.tas_ms = Some(v as f32);
        }
        if let Some(v) = payload.slip_ball {
            self.snapshot_v2.kinematics.slip_ball = Some(v as f32);
        }

        if let Some(v) = &payload.aircraft_type {
            self.snapshot_v2.identity.aircraft_type = Some(v.clone());
        }
        if let Some(v) = &payload.pilot_name {
            self.snapshot_v2.identity.pilot_name = Some(v.clone());
        }
        if let Some(v) = payload.mission_start_s {
            self.snapshot_v2.identity.mission_start_s = Some(v);
        }

        if let Some(stations) = &payload.weapon_stations {
            self.snapshot_v2.armament.weapon_stations = stations
                .iter()
                .map(|s| kiki_core::context_v2::WeaponStation {
                    index: s.index,
                    count: s.count,
                    weapon_name: s.name.clone(),
                })
                .collect();
        }
        if let Some(shells) = payload.cannon_shells {
            self.snapshot_v2.armament.cannon_shells = Some(shells as u16);
        }

        let now = std::time::Instant::now();
        self.snapshot_v2.engine_meta.source = Some(SOURCE_DCS_LUA.to_string());
        self.snapshot_v2.engine_meta.updated_at = Some(now);
        self.snapshot_v2.fuel_meta.source = Some(SOURCE_DCS_LUA.to_string());
        self.snapshot_v2.fuel_meta.updated_at = Some(now);
        self.snapshot_v2.kinematics_meta.source = Some(SOURCE_DCS_LUA.to_string());
        self.snapshot_v2.kinematics_meta.updated_at = Some(now);
        self.snapshot_v2.identity_meta.source = Some(SOURCE_DCS_LUA.to_string());
        self.snapshot_v2.identity_meta.updated_at = Some(now);
        self.snapshot_v2.armament_meta.source = Some(SOURCE_DCS_LUA.to_string());
        self.snapshot_v2.armament_meta.updated_at = Some(now);

        let (phase, confidence) = update_phase_v2(&self.snapshot_v2);
        self.snapshot_v2.phase = phase;
        self.snapshot_v2.phase_confidence = confidence;
    }
}

pub(super) fn determine_power_state(
    gun_rate_high: Option<bool>,
    gun_rate_low: Option<bool>,
) -> PowerState {
    match (gun_rate_high, gun_rate_low) {
        (None, None) => PowerState::Unknown,
        (Some(high), Some(low)) => {
            if high || low {
                PowerState::Running
            } else {
                PowerState::Unpowered
            }
        }
        (Some(v), None) | (None, Some(v)) => {
            if v {
                PowerState::Running
            } else {
                PowerState::Unknown
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_core::context::FlightPhase;
    use kiki_core::context_v2::PowerState;
    use kiki_dcs::dcs_bios::F14Telemetry;
    use kiki_dcs::dcs_lua::protocol::WeaponStationPayload;
    use kiki_dcs::dcs_lua::TelemetryPayload;

    fn bios_telemetry_for_snapshot() -> F14Telemetry {
        F14Telemetry {
            airspeed_normalized: Some(320.0 / 850.0),
            altitude_ft: Some(15_000.0),
            ..Default::default()
        }
    }

    #[test]
    fn update_from_telemetry_populates_snapshot_fields() {
        let mut model = WorldModel::default();
        let telemetry = bios_telemetry_for_snapshot();
        model.update_from_telemetry(&telemetry);

        assert_eq!(model.snapshot_v2.kinematics.ias_kts, Some(320.0));
        assert_eq!(model.snapshot_v2.kinematics.altitude_ft, Some(15_000.0));
    }

    #[test]
    fn snapshot_v2_accessor_reflects_runtime_updates() {
        let mut model = WorldModel::default();
        model.update_from_telemetry(&bios_telemetry_for_snapshot());

        let snapshot_v2 = model.get_snapshot_v2();
        assert_eq!(snapshot_v2.kinematics.ias_kts, Some(320.0));
        assert_eq!(snapshot_v2.kinematics.altitude_ft, Some(15_000.0));
    }

    #[test]
    fn test_mach_orphan_resolved() {
        let (mut model, _tx) = WorldModel::new_with_active_tx_sender();
        let payload = TelemetryPayload {
            indicated_airspeed_kt: Some(320.0),
            vertical_speed_fpm: Some(500.0),
            mach_number: Some(0.85),
            model_time_s: Some(1234.5),
            ..Default::default()
        };

        model.update_from_lua_telemetry(&payload);

        assert_eq!(
            model.snapshot_v2.kinematics.mach_number,
            Some(0.85f32),
            "mach_number should be propagated from TelemetryPayload to Kinematics"
        );
    }

    #[test]
    fn test_bios_update_preserves_lua_fields_in_v2() {
        let mut model = WorldModel::default();
        let payload = TelemetryPayload {
            mach_number: Some(0.85),
            indicated_airspeed_kt: None,
            vertical_speed_fpm: None,
            model_time_s: None,
            ..Default::default()
        };

        model.update_from_lua_telemetry(&payload);
        model.update_from_telemetry(&F14Telemetry::default());

        assert_eq!(
            model.get_snapshot_v2().kinematics.mach_number,
            Some(0.85f32)
        );
    }

    #[test]
    fn test_lua_update_preserves_bios_fields_in_v2() {
        use kiki_dcs::dcs_bios::GearState as BiosGearState;
        let mut model = WorldModel::default();

        let bios_telemetry = F14Telemetry {
            airspeed_normalized: Some(320.0 / 850.0),
            altitude_ft: Some(15_000.0),
            gear: BiosGearState {
                lever_down: true,
                nose_down: true,
                left_down: true,
                right_down: true,
            },
            ..Default::default()
        };

        model.update_from_telemetry(&bios_telemetry);
        model.update_from_lua_telemetry(&TelemetryPayload {
            indicated_airspeed_kt: None,
            vertical_speed_fpm: None,
            mach_number: Some(0.78),
            model_time_s: None,
            ..Default::default()
        });

        let snapshot_v2 = model.get_snapshot_v2();
        assert_eq!(snapshot_v2.kinematics.ias_kts, Some(320.0));
        assert_eq!(snapshot_v2.kinematics.altitude_ft, Some(15_000.0));
        assert_eq!(snapshot_v2.controls.gear.map(|g| g.lever_down), Some(true));
    }

    #[test]
    fn test_section_meta_tracks_source() {
        let mut model = WorldModel::default();

        model.update_from_telemetry(&F14Telemetry::default());
        assert_eq!(
            model.get_snapshot_v2().systems_meta.source,
            Some("dcs_bios".to_string())
        );

        model.update_from_lua_telemetry(&TelemetryPayload {
            indicated_airspeed_kt: None,
            vertical_speed_fpm: None,
            mach_number: Some(0.79),
            model_time_s: None,
            ..Default::default()
        });
        assert_eq!(
            model.get_snapshot_v2().kinematics_meta.source,
            Some("dcs_lua".to_string())
        );
    }

    #[test]
    fn test_lua_engine_actuals_populate_v2() {
        let mut model = WorldModel::default();
        let payload = TelemetryPayload {
            engine_rpm_pct_l: Some(85.0),
            engine_tit_c_l: Some(650.0),
            engine_ff_kgs_l: Some(1.5),
            fuel_internal_kg: Some(3000.0),
            ..Default::default()
        };

        model.update_from_lua_telemetry(&payload);

        assert_eq!(model.snapshot_v2.engine.left.rpm_pct, Some(85.0f32));
        assert_eq!(model.snapshot_v2.fuel.internal_kg, Some(3000.0f32));
    }

    #[test]
    fn test_lua_identity_populates_v2() {
        let mut model = WorldModel::default();
        let payload = TelemetryPayload {
            aircraft_type: Some("F-14B".to_string()),
            pilot_name: Some("Maverick".to_string()),
            mission_start_s: Some(0.0),
            ..Default::default()
        };

        model.update_from_lua_telemetry(&payload);

        assert_eq!(
            model.snapshot_v2.identity.aircraft_type,
            Some("F-14B".to_string())
        );
        assert_eq!(
            model.snapshot_v2.identity.pilot_name,
            Some("Maverick".to_string())
        );
    }

    #[test]
    fn test_lua_provenance_is_dcs_lua() {
        let mut model = WorldModel::default();
        model.update_from_lua_telemetry(&TelemetryPayload::default());

        assert_eq!(
            model.snapshot_v2.engine_meta.source,
            Some("dcs_lua".to_string())
        );
        assert_eq!(
            model.snapshot_v2.identity_meta.source,
            Some("dcs_lua".to_string())
        );
    }

    #[test]
    fn test_bios_v2_systems_populated_at_runtime() {
        let mut model = WorldModel::default();
        let telemetry = F14Telemetry {
            gen_l_sw: Some(true),
            ..Default::default()
        };

        model.update_from_telemetry(&telemetry);

        assert_eq!(model.snapshot_v2.systems.gen_l_sw, Some(true));
    }

    #[test]
    fn test_bios_v2_power_state_works() {
        let mut model = WorldModel::default();
        let telemetry = F14Telemetry {
            gun_rate_high: Some(true),
            ..Default::default()
        };

        model.update_from_telemetry(&telemetry);

        assert_eq!(model.snapshot_v2.power_state, PowerState::Running);
    }

    #[test]
    fn test_bios_v2_engine_indicated_populated() {
        let mut model = WorldModel::default();
        let telemetry = F14Telemetry {
            engine_rpm_l: Some(0.81),
            ..Default::default()
        };

        model.update_from_telemetry(&telemetry);

        assert!(model.snapshot_v2.engine.left.rpm_indicated.is_some());
    }

    #[test]
    fn test_lua_mach_value_not_overwritten_by_bios_update() {
        let mut model = WorldModel::default();
        model.update_from_lua_telemetry(&TelemetryPayload {
            mach_number: Some(0.85),
            ..Default::default()
        });

        model.update_from_telemetry(&F14Telemetry::default());

        assert_eq!(
            model.get_snapshot_v2().kinematics.mach_number,
            Some(0.85f32)
        );
    }

    #[test]
    fn test_cold_dark_both_leds_off() {
        let mut model = WorldModel::default();
        let telemetry = F14Telemetry {
            gun_rate_high: Some(false),
            gun_rate_low: Some(false),
            ..Default::default()
        };

        model.update_from_telemetry(&telemetry);
        model.update_bios_sections(&telemetry);

        assert_eq!(model.snapshot_v2.power_state, PowerState::Unpowered);
    }

    #[test]
    fn test_running_gun_rate_high_on() {
        let mut model = WorldModel::default();
        let telemetry = F14Telemetry {
            gun_rate_high: Some(true),
            gun_rate_low: Some(false),
            ..Default::default()
        };

        model.update_from_telemetry(&telemetry);
        model.update_bios_sections(&telemetry);

        assert_eq!(model.snapshot_v2.power_state, PowerState::Running);
    }

    #[test]
    fn test_running_gun_rate_low_on() {
        let mut model = WorldModel::default();
        let telemetry = F14Telemetry {
            gun_rate_high: Some(false),
            gun_rate_low: Some(true),
            ..Default::default()
        };

        model.update_from_telemetry(&telemetry);
        model.update_bios_sections(&telemetry);

        assert_eq!(model.snapshot_v2.power_state, PowerState::Running);
    }

    #[test]
    fn test_power_state_unknown_no_data() {
        let mut model = WorldModel::default();
        let telemetry = F14Telemetry {
            gun_rate_high: None,
            gun_rate_low: None,
            ..Default::default()
        };

        model.update_from_telemetry(&telemetry);
        model.update_bios_sections(&telemetry);

        assert_eq!(model.snapshot_v2.power_state, PowerState::Unknown);
    }

    #[test]
    fn test_v2_phase_computed_after_bios_update() {
        let mut model = WorldModel::default();
        let telemetry = F14Telemetry {
            gun_rate_high: Some(false),
            gun_rate_low: Some(false),
            ..Default::default()
        };

        model.update_from_telemetry(&telemetry);

        assert_eq!(model.snapshot_v2.phase, FlightPhase::Startup);
        assert!(
            model.snapshot_v2.phase_confidence >= 0.8,
            "phase confidence should be computed after BIOS update"
        );
    }

    #[test]
    fn test_v2_cold_dark_phase_is_startup() {
        let mut model = WorldModel::default();
        let telemetry = F14Telemetry {
            gun_rate_high: Some(false),
            gun_rate_low: Some(false),
            ..Default::default()
        };

        model.update_from_telemetry(&telemetry);

        assert_eq!(model.snapshot_v2.power_state, PowerState::Unpowered);
        assert_eq!(model.snapshot_v2.phase, FlightPhase::Startup);
        assert!(
            model.snapshot_v2.phase_confidence >= 0.8,
            "cold-dark startup phase should have high confidence"
        );
    }

    #[test]
    fn test_v2_approach_phase_detected() {
        let mut model = WorldModel::default();
        let bios_telemetry = F14Telemetry {
            gun_rate_high: Some(true),
            gun_rate_low: Some(false),
            airspeed_normalized: Some(180.0 / 850.0),
            altitude_ft: Some(12_000.0),
            ..Default::default()
        };

        model.update_from_telemetry(&bios_telemetry);
        model.snapshot_v2.phase = FlightPhase::Startup;
        model.snapshot_v2.phase_confidence = 0.0;

        model.update_from_lua_telemetry(&TelemetryPayload {
            mach_number: Some(0.65),
            ..Default::default()
        });

        assert_eq!(model.snapshot_v2.phase, FlightPhase::Enroute);
        assert!(
            model.snapshot_v2.phase_confidence > 0.0,
            "phase should be recomputed after Lua update"
        );
    }

    #[test]
    fn test_v2_snapshot_accumulates_bios_and_lua_data() {
        let mut model = WorldModel::default();

        model.update_from_telemetry(&bios_telemetry_for_snapshot());

        let lua_payload = TelemetryPayload {
            mach_number: Some(0.92),
            g_force: Some(1.2),
            heading_rad: Some(1.57),
            pitch_rad: Some(0.05),
            bank_rad: Some(-0.1),
            true_airspeed_ms: Some(280.0),
            slip_ball: Some(0.01),
            indicated_airspeed_kt: None,
            vertical_speed_fpm: None,
            model_time_s: None,
            ..Default::default()
        };
        model.update_from_lua_telemetry(&lua_payload);

        let v2 = model.get_snapshot_v2();
        assert_eq!(v2.kinematics.mach_number, Some(0.92f32));
        assert_eq!(v2.kinematics.g_force, Some(1.2f32));
        assert_eq!(v2.kinematics.heading_rad, Some(1.57f32));
        assert_eq!(v2.kinematics.pitch_rad, Some(0.05f32));
        assert_eq!(v2.kinematics.bank_rad, Some(-0.1f32));
        assert_eq!(v2.kinematics.tas_ms, Some(280.0f32));
        assert_eq!(v2.kinematics.slip_ball, Some(0.01f32));

        assert_eq!(
            v2.kinematics.ias_kts,
            Some(320.0),
            "v2 should carry forward BIOS IAS via update_bios_sections"
        );
        assert_eq!(
            v2.kinematics.altitude_ft,
            Some(15_000.0),
            "v2 should carry forward BIOS altitude via update_bios_sections"
        );
    }

    #[test]
    fn test_v2_accessor_available() {
        let mut model = WorldModel::default();

        let v2_ref = model.get_snapshot_v2();
        assert!(
            v2_ref.kinematics.ias_kts.is_none(),
            "default v2 should have no IAS"
        );

        model.update_from_telemetry(&bios_telemetry_for_snapshot());
        let v2_ref = model.get_snapshot_v2();
        assert_eq!(
            v2_ref.kinematics.ias_kts,
            Some(320.0),
            "v2 accessor should reflect BIOS-sourced IAS"
        );
        assert_eq!(
            v2_ref.kinematics.altitude_ft,
            Some(15_000.0),
            "v2 accessor should reflect BIOS-sourced altitude"
        );

        assert!(
            std::ptr::eq(model.get_snapshot_v2(), &model.snapshot_v2),
            "get_snapshot_v2() must return a reference to the internal snapshot_v2 field"
        );
    }

    #[test]
    fn test_warnings_use_canonical_keys() {
        let mut model = WorldModel::default();
        let telemetry = F14Telemetry {
            warn_bingo: Some(true),
            warn_lgen: Some(false),
            warn_rgen: Some(true),
            warn_fuel_low_l: Some(false),
            warn_fuel_low_r: Some(true),
            ..Default::default()
        };

        model.update_from_telemetry(&telemetry);

        let warnings = &model.snapshot_v2.warnings.warnings;

        assert!(
            warnings.get("bingo").is_none(),
            "bare bingo key should not exist"
        );
        assert!(
            warnings.get("lgen").is_none(),
            "bare lgen key should not exist"
        );
        assert!(
            warnings.get("rgen").is_none(),
            "bare rgen key should not exist"
        );
        assert!(
            warnings.get("fuel_low_l").is_none(),
            "bare fuel_low_l key should not exist"
        );
        assert!(
            warnings.get("fuel_low_r").is_none(),
            "bare fuel_low_r key should not exist"
        );

        assert_eq!(warnings.get("warn_bingo"), Some(&true));
        assert_eq!(warnings.get("warn_lgen"), Some(&false));
        assert_eq!(warnings.get("warn_rgen"), Some(&true));
        assert_eq!(warnings.get("warn_fuel_low_l"), Some(&false));
        assert_eq!(warnings.get("warn_fuel_low_r"), Some(&true));
    }

    #[test]
    fn test_lua_afterburner_flows_to_v2() {
        let mut model = WorldModel::default();
        let payload = TelemetryPayload {
            afterburner_l: Some(true),
            afterburner_r: Some(false),
            ..Default::default()
        };

        model.update_from_lua_telemetry(&payload);

        assert_eq!(model.snapshot_v2.engine.left.afterburner_l, Some(true));
        assert_eq!(model.snapshot_v2.engine.right.afterburner_r, Some(false));
    }

    #[test]
    fn test_lua_radar_alt_ft_flows_to_v2() {
        let mut model = WorldModel::default();
        let payload = TelemetryPayload {
            radar_alt_ft: Some(850.5),
            ..Default::default()
        };

        model.update_from_lua_telemetry(&payload);

        assert_eq!(model.snapshot_v2.kinematics.radar_alt_ft, Some(850.5f32));
    }

    #[test]
    fn test_lua_altitude_ft_fallback_flows_to_v2() {
        let mut model = WorldModel::default();
        let payload = TelemetryPayload {
            altitude_ft_fallback: Some(15_234.7),
            ..Default::default()
        };

        model.update_from_lua_telemetry(&payload);

        assert_eq!(model.snapshot_v2.kinematics.altitude_ft, Some(15_234.7f32));
    }

    #[test]
    fn test_lua_altitude_ft_fallback_does_not_overwrite_bios() {
        let mut model = WorldModel::default();
        model.update_from_telemetry(&F14Telemetry {
            altitude_ft: Some(12_500.0),
            ..Default::default()
        });

        model.update_from_lua_telemetry(&TelemetryPayload {
            altitude_ft_fallback: Some(15_234.7),
            ..Default::default()
        });

        assert_eq!(model.snapshot_v2.kinematics.altitude_ft, Some(12_500.0));
    }

    #[test]
    fn test_lua_armament_populates_v2() {
        let mut model = WorldModel::default();
        let payload = TelemetryPayload {
            weapon_stations: Some(vec![WeaponStationPayload {
                index: 1,
                count: 2,
                name: Some("AIM-54C".to_string()),
            }]),
            ..Default::default()
        };

        model.update_from_lua_telemetry(&payload);

        assert_eq!(model.snapshot_v2.armament.weapon_stations.len(), 1);
        assert_eq!(model.snapshot_v2.armament.weapon_stations[0].index, 1);
        assert_eq!(model.snapshot_v2.armament.weapon_stations[0].count, 2);
        assert_eq!(
            model.snapshot_v2.armament.weapon_stations[0].weapon_name,
            Some("AIM-54C".to_string())
        );
    }

    #[test]
    fn test_lua_cannon_shells_in_v2() {
        let mut model = WorldModel::default();
        let payload = TelemetryPayload {
            cannon_shells: Some(480.0),
            ..Default::default()
        };

        model.update_from_lua_telemetry(&payload);

        assert_eq!(model.snapshot_v2.armament.cannon_shells, Some(480));
    }
}
