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

/// Convert a DCS Lua `TelemetryPayload` into the domain `LuaSnapshot` type.
///
/// All `f64` fields are narrowed to `f32`.
/// `model_time_s` is intentionally ignored (no consumer).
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
        pitch_rad: payload.pitch_rad.map(|v| v as f32),
        bank_rad: payload.bank_rad.map(|v| v as f32),
        tas_ms: payload.true_airspeed_ms.map(|v| v as f32),
        slip_ball: payload.slip_ball.map(|v| v as f32),

        altitude_ft_fallback: payload.altitude_ft_fallback.map(|v| v as f32),

        aircraft_type: payload.aircraft_type.clone(),
        pilot_name: payload.pilot_name.clone(),
        mission_start_s: payload.mission_start_s,

        weapon_stations,
        cannon_shells: payload.cannon_shells.map(|v| v as u16),

        // Fields intentionally left at default:
        // - updated_at: WorldModel sets on receipt
        // - altitude_ft: derived from fallback during merge
        // - aoa_deg: not present in TelemetryPayload
        ..Default::default()
    }
}
