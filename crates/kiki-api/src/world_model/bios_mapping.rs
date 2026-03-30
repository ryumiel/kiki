use std::collections::HashMap;

use kiki_core::context_v2::{update_phase_v2, ControlValue, PowerState, WeaponStation};
use kiki_dcs::dcs_lua::TelemetryPayload;

use super::WorldModel;

fn derive_power_state(bios: &HashMap<String, ControlValue>) -> PowerState {
    let gun_high = match bios.get("PLT_GUN_RATE_HIGH") {
        Some(ControlValue::Bool(b)) => Some(*b),
        _ => None,
    };
    let gun_low = match bios.get("PLT_GUN_RATE_LOW") {
        Some(ControlValue::Bool(b)) => Some(*b),
        _ => None,
    };
    match (gun_high, gun_low) {
        (None, None) => PowerState::Unknown,
        (Some(h), Some(l)) => {
            if h || l {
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

impl WorldModel {
    pub(super) fn update_bios_sections(&mut self, bios_map: &HashMap<String, ControlValue>) {
        self.snapshot_v2.bios = bios_map.clone();
        self.snapshot_v2.derived.power_state = derive_power_state(&self.snapshot_v2.bios);

        let (phase, confidence) = update_phase_v2(&self.snapshot_v2);
        self.snapshot_v2.derived.phase = phase;
        self.snapshot_v2.derived.phase_confidence = confidence;
    }

    pub(super) fn update_lua_sections(&mut self, payload: &TelemetryPayload) {
        let lua = &mut self.snapshot_v2.lua;

        if let Some(v) = payload.engine_rpm_pct_l {
            lua.engine_rpm_pct_l = Some(v as f32);
        }
        if let Some(v) = payload.engine_rpm_pct_r {
            lua.engine_rpm_pct_r = Some(v as f32);
        }
        if let Some(v) = payload.engine_tit_c_l {
            lua.engine_tit_c_l = Some(v as f32);
        }
        if let Some(v) = payload.engine_tit_c_r {
            lua.engine_tit_c_r = Some(v as f32);
        }
        if let Some(v) = payload.engine_ff_kgs_l {
            lua.engine_ff_kgs_l = Some(v as f32);
        }
        if let Some(v) = payload.engine_ff_kgs_r {
            lua.engine_ff_kgs_r = Some(v as f32);
        }
        if let Some(v) = payload.afterburner_l {
            lua.afterburner_l = Some(v);
        }
        if let Some(v) = payload.afterburner_r {
            lua.afterburner_r = Some(v);
        }

        if let Some(v) = payload.fuel_internal_kg {
            lua.fuel_internal_kg = Some(v as f32);
        }
        if let Some(v) = payload.fuel_external_kg {
            lua.fuel_external_kg = Some(v as f32);
        }

        if let Some(v) = payload.indicated_airspeed_kt {
            lua.ias_kts = Some(v as f32);
        }
        if let Some(v) = payload.vertical_speed_fpm {
            lua.vs_fpm = Some(v as f32);
        }
        if let Some(v) = payload.mach_number {
            lua.mach_number = Some(v as f32);
        }
        if let Some(v) = payload.radar_alt_ft {
            lua.radar_alt_ft = Some(v as f32);
        }
        if let Some(v) = payload.altitude_ft_fallback {
            if lua.altitude_ft.is_none() {
                lua.altitude_ft = Some(v as f32);
            }
        }
        if let Some(v) = payload.g_force {
            lua.g_force = Some(v as f32);
        }
        if let Some(v) = payload.heading_rad {
            lua.heading_rad = Some(v as f32);
        }
        if let Some(v) = payload.pitch_rad {
            lua.pitch_rad = Some(v as f32);
        }
        if let Some(v) = payload.bank_rad {
            lua.bank_rad = Some(v as f32);
        }
        if let Some(v) = payload.true_airspeed_ms {
            lua.tas_ms = Some(v as f32);
        }
        if let Some(v) = payload.slip_ball {
            lua.slip_ball = Some(v as f32);
        }

        if let Some(v) = &payload.aircraft_type {
            lua.aircraft_type = Some(v.clone());
        }
        if let Some(v) = &payload.pilot_name {
            lua.pilot_name = Some(v.clone());
        }
        if let Some(v) = payload.mission_start_s {
            lua.mission_start_s = Some(v);
        }

        if let Some(stations) = &payload.weapon_stations {
            lua.weapon_stations = stations
                .iter()
                .map(|s| WeaponStation {
                    index: s.index,
                    count: s.count,
                    weapon_name: s.name.clone(),
                })
                .collect();
        }
        if let Some(shells) = payload.cannon_shells {
            lua.cannon_shells = Some(shells as u16);
        }

        lua.updated_at = Some(std::time::Instant::now());

        let (phase, confidence) = update_phase_v2(&self.snapshot_v2);
        self.snapshot_v2.derived.phase = phase;
        self.snapshot_v2.derived.phase_confidence = confidence;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_core::context::FlightPhase;
    use kiki_core::context_v2::PowerState;
    use kiki_dcs::dcs_lua::protocol::WeaponStationPayload;
    use kiki_dcs::dcs_lua::TelemetryPayload;

    fn make_bios_map(entries: &[(&str, ControlValue)]) -> HashMap<String, ControlValue> {
        entries
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    #[test]
    fn update_bios_sections_stores_bios_map() {
        let mut model = WorldModel::default();
        let bios = make_bios_map(&[
            ("PLT_GEAR_LEVER", ControlValue::Bool(true)),
            ("PLT_AIRSPEED_NEEDLE", ControlValue::Float(350.0)),
        ]);

        model.update_from_telemetry(&bios);

        assert_eq!(model.snapshot_v2.bios.len(), 2);
        assert_eq!(
            model.snapshot_v2.bios.get("PLT_GEAR_LEVER"),
            Some(&ControlValue::Bool(true))
        );
        assert_eq!(
            model.snapshot_v2.bios.get("PLT_AIRSPEED_NEEDLE"),
            Some(&ControlValue::Float(350.0))
        );
    }

    #[test]
    fn update_bios_replaces_previous_map() {
        let mut model = WorldModel::default();
        let bios1 = make_bios_map(&[("CTRL_A", ControlValue::Bool(true))]);
        model.update_from_telemetry(&bios1);
        assert!(model.snapshot_v2.bios.contains_key("CTRL_A"));

        let bios2 = make_bios_map(&[("CTRL_B", ControlValue::Integer(42))]);
        model.update_from_telemetry(&bios2);
        assert!(!model.snapshot_v2.bios.contains_key("CTRL_A"));
        assert!(model.snapshot_v2.bios.contains_key("CTRL_B"));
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
            model.snapshot_v2.lua.mach_number,
            Some(0.85f32),
            "mach_number should be propagated from TelemetryPayload to LuaSnapshot"
        );
    }

    #[test]
    fn test_bios_update_preserves_lua_fields_in_v2() {
        let mut model = WorldModel::default();
        let payload = TelemetryPayload {
            mach_number: Some(0.85),
            ..Default::default()
        };

        model.update_from_lua_telemetry(&payload);
        model.update_from_telemetry(&HashMap::new());

        assert_eq!(model.get_snapshot_v2().lua.mach_number, Some(0.85f32));
    }

    #[test]
    fn test_lua_update_preserves_bios_fields_in_v2() {
        let mut model = WorldModel::default();

        let bios = make_bios_map(&[
            ("PLT_GEAR_LEVER", ControlValue::Bool(true)),
            ("PLT_ALT_METER_10000", ControlValue::Integer(9830)),
            ("PLT_ALT_METER_1000", ControlValue::Integer(32768)),
            ("PLT_ALT_METER_100", ControlValue::Integer(0)),
        ]);

        model.update_from_telemetry(&bios);
        model.update_from_lua_telemetry(&TelemetryPayload {
            mach_number: Some(0.78),
            ..Default::default()
        });

        let snapshot_v2 = model.get_snapshot_v2();
        assert_eq!(
            snapshot_v2.bios.get("PLT_GEAR_LEVER"),
            Some(&ControlValue::Bool(true))
        );
        assert_eq!(snapshot_v2.lua.mach_number, Some(0.78f32));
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

        assert_eq!(model.snapshot_v2.lua.engine_rpm_pct_l, Some(85.0f32));
        assert_eq!(model.snapshot_v2.lua.fuel_internal_kg, Some(3000.0f32));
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
            model.snapshot_v2.lua.aircraft_type,
            Some("F-14B".to_string())
        );
        assert_eq!(
            model.snapshot_v2.lua.pilot_name,
            Some("Maverick".to_string())
        );
    }

    #[test]
    fn test_cold_dark_both_leds_off() {
        let mut model = WorldModel::default();
        let bios = make_bios_map(&[
            ("PLT_GUN_RATE_HIGH", ControlValue::Bool(false)),
            ("PLT_GUN_RATE_LOW", ControlValue::Bool(false)),
        ]);

        model.update_from_telemetry(&bios);

        assert_eq!(model.snapshot_v2.derived.power_state, PowerState::Unpowered);
    }

    #[test]
    fn test_running_gun_rate_high_on() {
        let mut model = WorldModel::default();
        let bios = make_bios_map(&[
            ("PLT_GUN_RATE_HIGH", ControlValue::Bool(true)),
            ("PLT_GUN_RATE_LOW", ControlValue::Bool(false)),
        ]);

        model.update_from_telemetry(&bios);

        assert_eq!(model.snapshot_v2.derived.power_state, PowerState::Running);
    }

    #[test]
    fn test_running_gun_rate_low_on() {
        let mut model = WorldModel::default();
        let bios = make_bios_map(&[
            ("PLT_GUN_RATE_HIGH", ControlValue::Bool(false)),
            ("PLT_GUN_RATE_LOW", ControlValue::Bool(true)),
        ]);

        model.update_from_telemetry(&bios);

        assert_eq!(model.snapshot_v2.derived.power_state, PowerState::Running);
    }

    #[test]
    fn test_power_state_unknown_no_data() {
        let mut model = WorldModel::default();
        let bios = make_bios_map(&[]);

        model.update_from_telemetry(&bios);

        assert_eq!(model.snapshot_v2.derived.power_state, PowerState::Unknown);
    }

    #[test]
    fn test_v2_phase_computed_after_bios_update() {
        let mut model = WorldModel::default();
        let bios = make_bios_map(&[
            ("PLT_GUN_RATE_HIGH", ControlValue::Bool(false)),
            ("PLT_GUN_RATE_LOW", ControlValue::Bool(false)),
        ]);

        model.update_from_telemetry(&bios);

        assert_eq!(model.snapshot_v2.derived.phase, FlightPhase::Startup);
        assert!(
            model.snapshot_v2.derived.phase_confidence >= 0.8,
            "phase confidence should be computed after BIOS update"
        );
    }

    #[test]
    fn test_v2_cold_dark_phase_is_startup() {
        let mut model = WorldModel::default();
        let bios = make_bios_map(&[
            ("PLT_GUN_RATE_HIGH", ControlValue::Bool(false)),
            ("PLT_GUN_RATE_LOW", ControlValue::Bool(false)),
        ]);

        model.update_from_telemetry(&bios);

        assert_eq!(model.snapshot_v2.derived.power_state, PowerState::Unpowered);
        assert_eq!(model.snapshot_v2.derived.phase, FlightPhase::Startup);
        assert!(
            model.snapshot_v2.derived.phase_confidence >= 0.8,
            "cold-dark startup phase should have high confidence"
        );
    }

    #[test]
    fn test_v2_approach_phase_detected_via_lua() {
        let mut model = WorldModel::default();
        let bios = make_bios_map(&[
            ("PLT_GUN_RATE_HIGH", ControlValue::Bool(true)),
            ("PLT_GUN_RATE_LOW", ControlValue::Bool(false)),
        ]);
        model.update_from_telemetry(&bios);

        model.update_from_lua_telemetry(&TelemetryPayload {
            indicated_airspeed_kt: Some(350.0),
            mach_number: Some(0.65),
            ..Default::default()
        });

        assert_eq!(model.snapshot_v2.derived.phase, FlightPhase::Enroute);
        assert!(
            model.snapshot_v2.derived.phase_confidence > 0.0,
            "phase should be recomputed after Lua update"
        );
    }

    #[test]
    fn test_v2_snapshot_accumulates_bios_and_lua_data() {
        let mut model = WorldModel::default();

        let bios = make_bios_map(&[("PLT_GEAR_LEVER", ControlValue::Bool(true))]);
        model.update_from_telemetry(&bios);

        let lua_payload = TelemetryPayload {
            mach_number: Some(0.92),
            g_force: Some(1.2),
            heading_rad: Some(1.57),
            pitch_rad: Some(0.05),
            bank_rad: Some(-0.1),
            true_airspeed_ms: Some(280.0),
            slip_ball: Some(0.01),
            ..Default::default()
        };
        model.update_from_lua_telemetry(&lua_payload);

        let v2 = model.get_snapshot_v2();
        assert_eq!(v2.lua.mach_number, Some(0.92f32));
        assert_eq!(v2.lua.g_force, Some(1.2f32));
        assert_eq!(v2.lua.heading_rad, Some(1.57f32));
        assert_eq!(v2.lua.pitch_rad, Some(0.05f32));
        assert_eq!(v2.lua.bank_rad, Some(-0.1f32));
        assert_eq!(v2.lua.tas_ms, Some(280.0f32));
        assert_eq!(v2.lua.slip_ball, Some(0.01f32));

        // BIOS data preserved
        assert_eq!(
            v2.bios.get("PLT_GEAR_LEVER"),
            Some(&ControlValue::Bool(true))
        );
    }

    #[test]
    fn test_v2_accessor_available() {
        let mut model = WorldModel::default();

        let v2_ref = model.get_snapshot_v2();
        assert!(
            v2_ref.bios.is_empty(),
            "default v2 should have no bios entries"
        );

        let bios = make_bios_map(&[("PLT_GEAR_LEVER", ControlValue::Bool(true))]);
        model.update_from_telemetry(&bios);
        let v2_ref = model.get_snapshot_v2();
        assert!(
            !v2_ref.bios.is_empty(),
            "v2 should have bios entries after BIOS update"
        );

        assert!(
            std::ptr::eq(model.get_snapshot_v2(), &model.snapshot_v2),
            "get_snapshot_v2() must return a reference to the internal snapshot_v2 field"
        );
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

        assert_eq!(model.snapshot_v2.lua.afterburner_l, Some(true));
        assert_eq!(model.snapshot_v2.lua.afterburner_r, Some(false));
    }

    #[test]
    fn test_lua_radar_alt_ft_flows_to_v2() {
        let mut model = WorldModel::default();
        let payload = TelemetryPayload {
            radar_alt_ft: Some(850.5),
            ..Default::default()
        };

        model.update_from_lua_telemetry(&payload);

        assert_eq!(model.snapshot_v2.lua.radar_alt_ft, Some(850.5f32));
    }

    #[test]
    fn test_lua_altitude_ft_fallback_flows_to_v2() {
        let mut model = WorldModel::default();
        let payload = TelemetryPayload {
            altitude_ft_fallback: Some(15_234.7),
            ..Default::default()
        };

        model.update_from_lua_telemetry(&payload);

        assert_eq!(model.snapshot_v2.lua.altitude_ft, Some(15_234.7f32));
    }

    #[test]
    fn test_lua_altitude_ft_fallback_does_not_overwrite_existing() {
        let mut model = WorldModel::default();
        // First Lua update sets altitude
        model.update_from_lua_telemetry(&TelemetryPayload {
            altitude_ft_fallback: Some(12_500.0),
            ..Default::default()
        });

        // Second Lua update should not overwrite since altitude_ft is already set
        model.update_from_lua_telemetry(&TelemetryPayload {
            altitude_ft_fallback: Some(15_234.7),
            ..Default::default()
        });

        assert_eq!(model.snapshot_v2.lua.altitude_ft, Some(12_500.0f32));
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

        assert_eq!(model.snapshot_v2.lua.weapon_stations.len(), 1);
        assert_eq!(model.snapshot_v2.lua.weapon_stations[0].index, 1);
        assert_eq!(model.snapshot_v2.lua.weapon_stations[0].count, 2);
        assert_eq!(
            model.snapshot_v2.lua.weapon_stations[0].weapon_name,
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

        assert_eq!(model.snapshot_v2.lua.cannon_shells, Some(480));
    }

    #[test]
    fn test_lua_mach_value_not_overwritten_by_bios_update() {
        let mut model = WorldModel::default();
        model.update_from_lua_telemetry(&TelemetryPayload {
            mach_number: Some(0.85),
            ..Default::default()
        });

        model.update_from_telemetry(&HashMap::new());

        assert_eq!(model.get_snapshot_v2().lua.mach_number, Some(0.85f32));
    }

    #[test]
    fn test_lua_updated_at_set() {
        let mut model = WorldModel::default();
        assert!(model.snapshot_v2.lua.updated_at.is_none());

        model.update_from_lua_telemetry(&TelemetryPayload {
            mach_number: Some(0.85),
            ..Default::default()
        });

        assert!(model.snapshot_v2.lua.updated_at.is_some());
    }

    #[test]
    fn test_derive_power_state_helper() {
        // Both off -> Unpowered
        assert_eq!(
            derive_power_state(&make_bios_map(&[
                ("PLT_GUN_RATE_HIGH", ControlValue::Bool(false)),
                ("PLT_GUN_RATE_LOW", ControlValue::Bool(false)),
            ])),
            PowerState::Unpowered
        );

        // High on -> Running
        assert_eq!(
            derive_power_state(&make_bios_map(&[
                ("PLT_GUN_RATE_HIGH", ControlValue::Bool(true)),
                ("PLT_GUN_RATE_LOW", ControlValue::Bool(false)),
            ])),
            PowerState::Running
        );

        // Low on -> Running
        assert_eq!(
            derive_power_state(&make_bios_map(&[
                ("PLT_GUN_RATE_HIGH", ControlValue::Bool(false)),
                ("PLT_GUN_RATE_LOW", ControlValue::Bool(true)),
            ])),
            PowerState::Running
        );

        // Neither present -> Unknown
        assert_eq!(derive_power_state(&make_bios_map(&[])), PowerState::Unknown);

        // Only one present and false -> Unknown
        assert_eq!(
            derive_power_state(&make_bios_map(&[(
                "PLT_GUN_RATE_HIGH",
                ControlValue::Bool(false)
            ),])),
            PowerState::Unknown
        );

        // Only one present and true -> Running
        assert_eq!(
            derive_power_state(&make_bios_map(&[(
                "PLT_GUN_RATE_LOW",
                ControlValue::Bool(true)
            ),])),
            PowerState::Running
        );
    }
}
