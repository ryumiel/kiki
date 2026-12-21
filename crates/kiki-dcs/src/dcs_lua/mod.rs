pub mod client;
pub mod commands;
pub mod protocol;

pub use client::DcsLuaClient;
pub use commands::DcsCommandBuilder;
pub use protocol::{
    CommSendPayload, DcsCommand, DcsEvent, DcsResponse, DeviceActionPayload, HelloPayload,
    JesterCommandPayload, MissionChangePayload, QueryStatePayload, TelemetryPayload,
};

pub const DCS_LUA_DEFAULT_PORT: u16 = 44100;
const MAX_AIRCRAFT_TYPE_LEN_BYTES: usize = 64;

/// Convert a DCS Lua `TelemetryPayload` into the domain `LuaSnapshot` type.
///
/// Legacy scalar fields narrow to `f32`; ownship coordinates/heading retain `f64`.
/// The mission clock consumes model time directly from an admitted producer capture.
/// `updated_at` is left as `None` — the WorldModel sets it on receipt.
pub fn lua_payload_to_snapshot(payload: &TelemetryPayload) -> kiki_core::context_v2::LuaSnapshot {
    use kiki_core::context_v2::{LuaSnapshot, WeaponStation};

    let weapon_stations = payload
        .weapon_stations
        .as_ref()
        .map(|stations| {
            stations
                .iter()
                .map(|s| WeaponStation {
                    index: s.index,
                    count: s.count,
                    weapon_name: s.name.clone(),
                })
                .collect()
        })
        .unwrap_or_default();

    LuaSnapshot {
        engine_rpm_pct_l: payload.engine_rpm_pct_l.map(|v| v as f32),
        engine_rpm_pct_r: payload.engine_rpm_pct_r.map(|v| v as f32),
        engine_tit_c_l: payload.engine_tit_c_l.map(|v| v as f32),
        engine_tit_c_r: payload.engine_tit_c_r.map(|v| v as f32),
        engine_ff_kgs_l: payload.engine_ff_kgs_l.map(|v| v as f32),
        engine_ff_kgs_r: payload.engine_ff_kgs_r.map(|v| v as f32),
        afterburner_l: payload.afterburner_l,
        afterburner_r: payload.afterburner_r,

        fuel_internal_kg: payload.fuel_internal_kg.map(|v| v as f32),
        fuel_external_kg: payload.fuel_external_kg.map(|v| v as f32),

        ias_kts: payload.indicated_airspeed_kt.map(|v| v as f32),
        vs_fpm: payload.vertical_speed_fpm.map(|v| v as f32),
        mach_number: payload.mach_number.map(|v| v as f32),
        radar_alt_ft: payload.radar_alt_ft.map(|v| v as f32),
        g_force: payload.g_force.map(|v| v as f32),
        heading_rad: payload.heading_rad.map(|v| v as f32),
        ownship_position: payload.ownship_position.and_then(|value| value.validated()),
        magnetic_heading_deg: payload
            .magnetic_yaw_rad
            .and_then(kiki_core::context_v2::magnetic_yaw_degrees),
        pitch_rad: payload.pitch_rad.map(|v| v as f32),
        bank_rad: payload.bank_rad.map(|v| v as f32),
        tas_ms: payload.true_airspeed_ms.map(|v| v as f32),
        slip_ball: payload.slip_ball.map(|v| v as f32),

        altitude_ft_fallback: payload.altitude_ft_fallback.map(|v| v as f32),

        aircraft_type: payload.aircraft_type.as_deref().map(cap_aircraft_type_len),
        pilot_name: payload.pilot_name.clone(),
        mission_start_s: payload.mission_start_s,

        weapon_stations,
        cannon_shells: payload
            .cannon_shells
            .filter(|v| (0.0..=f64::from(u16::MAX)).contains(v) && v.fract() == 0.0)
            .map(|v| v as u16),

        // Fields intentionally left at default:
        // - updated_at: WorldModel sets on receipt
        // - altitude_ft: derived from fallback during merge
        // - aoa_deg: not present in TelemetryPayload
        ..Default::default()
    }
}

fn cap_aircraft_type_len(value: &str) -> String {
    if value.len() <= MAX_AIRCRAFT_TYPE_LEN_BYTES {
        return value.to_string();
    }

    let end = (0..=MAX_AIRCRAFT_TYPE_LEN_BYTES)
        .rev()
        .find(|index| value.is_char_boundary(*index))
        .unwrap_or(0);
    value[..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cannon_shells_require_a_representable_count() {
        for (raw, expected) in [
            (-1.0, None),
            (0.0, Some(0)),
            (0.5, None),
            (676.0, Some(676)),
            (65536.0, None),
            (f64::NAN, None),
        ] {
            let snapshot = lua_payload_to_snapshot(&TelemetryPayload {
                cannon_shells: Some(raw),
                ..Default::default()
            });
            assert_eq!(snapshot.cannon_shells, expected);
        }
    }

    #[test]
    fn ownship_keeps_geographic_precision_and_does_not_relabel_legacy_heading() {
        let payload: TelemetryPayload = serde_json::from_value(serde_json::json!({
            "ownship_position": {"latitude_deg": 36.236738491, "longitude_deg": -115.034124567, "altitude_m": null},
            "magnetic_yaw_rad": -std::f64::consts::FRAC_PI_2,
            "heading_rad": 1.0
        })).unwrap();
        let snapshot = lua_payload_to_snapshot(&payload);
        assert_eq!(
            snapshot.ownship_position.unwrap().latitude_deg,
            36.236738491
        );
        assert_eq!(snapshot.magnetic_heading_deg, Some(270.0));
        let legacy = lua_payload_to_snapshot(&TelemetryPayload {
            heading_rad: Some(1.0),
            ..Default::default()
        });
        assert_eq!(legacy.magnetic_heading_deg, None);
    }

    #[test]
    fn invalid_ownship_inputs_withdraw_independently() {
        use kiki_core::context_v2::{magnetic_yaw_degrees, OwnshipPosition};
        for (yaw, expected) in [
            (0.0, 0.0),
            (std::f64::consts::TAU, 0.0),
            (-std::f64::consts::TAU, 0.0),
            (std::f64::consts::FRAC_PI_2, 90.0),
            (-std::f64::consts::FRAC_PI_2, 270.0),
        ] {
            assert!((magnetic_yaw_degrees(yaw).unwrap() - expected).abs() < 1e-10);
        }
        for yaw in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(magnetic_yaw_degrees(yaw), None);
        }
        assert!(magnetic_yaw_degrees(-f64::MIN_POSITIVE).unwrap() < 360.0);
        for (latitude_deg, longitude_deg, altitude_m) in [
            (91.0, 0.0, None),
            (0.0, -181.0, None),
            (f64::NAN, 0.0, None),
            (0.0, 0.0, Some(f64::INFINITY)),
        ] {
            let payload = TelemetryPayload {
                ownship_position: Some(OwnshipPosition {
                    latitude_deg,
                    longitude_deg,
                    altitude_m,
                }),
                magnetic_yaw_rad: Some(0.0),
                ..Default::default()
            };
            let snapshot = lua_payload_to_snapshot(&payload);
            assert_eq!(snapshot.ownship_position, None);
            assert_eq!(snapshot.magnetic_heading_deg, Some(0.0));
        }
    }

    #[test]
    fn preserves_short_aircraft_type() {
        let payload = TelemetryPayload {
            aircraft_type: Some("F-14B".to_string()),
            ..Default::default()
        };

        let snapshot = lua_payload_to_snapshot(&payload);

        assert_eq!(snapshot.aircraft_type.as_deref(), Some("F-14B"));
    }

    #[test]
    fn preserves_aircraft_type_at_byte_limit() {
        let aircraft_type = "A".repeat(MAX_AIRCRAFT_TYPE_LEN_BYTES);
        let payload = TelemetryPayload {
            aircraft_type: Some(aircraft_type.clone()),
            ..Default::default()
        };

        let snapshot = lua_payload_to_snapshot(&payload);

        assert_eq!(
            snapshot.aircraft_type.as_deref(),
            Some(aircraft_type.as_str())
        );
    }

    #[test]
    fn caps_oversized_ascii_aircraft_type() {
        let payload = TelemetryPayload {
            aircraft_type: Some("A".repeat(MAX_AIRCRAFT_TYPE_LEN_BYTES + 1)),
            ..Default::default()
        };

        let snapshot = lua_payload_to_snapshot(&payload);

        assert_eq!(
            snapshot.aircraft_type.as_deref(),
            Some("A".repeat(MAX_AIRCRAFT_TYPE_LEN_BYTES).as_str())
        );
    }

    #[test]
    fn caps_oversized_multibyte_aircraft_type_at_char_boundary() {
        let payload = TelemetryPayload {
            aircraft_type: Some("あ".repeat(22)),
            ..Default::default()
        };

        let snapshot = lua_payload_to_snapshot(&payload);
        let aircraft_type = snapshot.aircraft_type.expect("aircraft_type");

        assert!(aircraft_type.len() <= MAX_AIRCRAFT_TYPE_LEN_BYTES);
        assert_eq!(aircraft_type, "あ".repeat(21));
    }
}
