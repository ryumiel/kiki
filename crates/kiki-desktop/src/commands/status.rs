use crate::error::{DesktopCommandError, DesktopErrorCode};
use crate::events::{CommsChangedPayload, ConnectivityChangedPayload, FlightContextChangedPayload};
use crate::AppState;
use kiki_runtime::build_unified_state;
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Manager, State};

#[derive(serde::Serialize)]
pub struct DcsPathsResult {
    install_path: Option<String>,
    saved_games_path: Option<String>,
}

#[tauri::command]
pub fn detect_dcs_paths() -> DcsPathsResult {
    match kiki_tools::patcher::detect_dcs_installation() {
        Some(installation) => DcsPathsResult {
            install_path: Some(installation.root.display().to_string()),
            saved_games_path: Some(installation.saved_games.display().to_string()),
        },
        None => DcsPathsResult {
            install_path: None,
            saved_games_path: None,
        },
    }
}

#[tauri::command]
pub fn get_core_health(_state: State<'_, AppState>) -> Result<Value, DesktopCommandError> {
    Ok(json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION")
    }))
}

#[tauri::command]
pub async fn get_app_mode() -> Result<String, DesktopCommandError> {
    use kiki_runtime::{AppMode, AppPaths};

    let app_paths = AppPaths::resolve().map_err(|e| {
        DesktopCommandError::io(
            DesktopErrorCode::ResolveAppPaths,
            format!("Failed to resolve app paths: {}", e),
        )
    })?;

    let mode_str = match app_paths.mode {
        AppMode::Dev => "dev",
        AppMode::Installed => "installed",
        AppMode::Custom(_) => "custom",
    };

    Ok(mode_str.to_string())
}

#[tauri::command]
pub async fn get_core_state(state: State<'_, AppState>) -> Result<Value, DesktopCommandError> {
    let world_model = state.world_model.read().await;
    let rio_connected = state.rio_connected.load(Ordering::SeqCst);
    let audio_snapshot = Some({
        let mut snap = state.audio_capture.health_snapshot();
        let mixer = state.audio_mixer.lock();
        snap.mixer_error_flag = mixer.has_mixer_error();
        snap.mixer_last_error = mixer.mixer_last_error();
        snap
    });
    Ok(build_unified_state(
        &world_model,
        rio_connected,
        audio_snapshot,
    ))
}

pub fn connectivity_payload(
    world_model: &kiki_runtime::WorldModel,
    rio_connected: bool,
) -> ConnectivityChangedPayload {
    let snapshot = kiki_runtime::events::build_connectivity_snapshot(world_model, rio_connected);
    ConnectivityChangedPayload::from(&snapshot)
}

pub fn comms_payload(world_model: &kiki_runtime::WorldModel) -> CommsChangedPayload {
    let data = kiki_runtime::events::build_comms_snapshot(world_model)
        .unwrap_or_else(kiki_runtime::events::empty_comms_response_data);
    CommsChangedPayload::from(&data)
}

pub fn flight_context_payload(
    world_model: &kiki_runtime::WorldModel,
) -> FlightContextChangedPayload {
    let snapshot = kiki_runtime::events::build_flight_context_snapshot(world_model);
    FlightContextChangedPayload::from(&snapshot)
}

#[tauri::command]
pub async fn get_connectivity(app: AppHandle) -> ConnectivityChangedPayload {
    let state = app.state::<AppState>();
    let world_model = state.world_model.read().await;
    let rio_connected = state.rio_connected.load(Ordering::SeqCst);
    connectivity_payload(&world_model, rio_connected)
}

#[tauri::command]
pub async fn get_comms(app: AppHandle) -> CommsChangedPayload {
    let state = app.state::<AppState>();
    let world_model = state.world_model.read().await;
    comms_payload(&world_model)
}

#[tauri::command]
pub async fn get_flight_context(app: AppHandle) -> FlightContextChangedPayload {
    let state = app.state::<AppState>();
    let world_model = state.world_model.read().await;
    flight_context_payload(&world_model)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_core::comms::{CommsRadio, MissionContext, PlayerInfo, VaicomSnapshot};
    use kiki_core::world_model_types::{
        SourceStatus, SOURCE_DCS_BIOS, SOURCE_DCS_LUA, SOURCE_VAICOM_EVENTS, SOURCE_VAICOM_STATE,
    };
    use std::time::Instant;

    fn source_status(connected: bool, stale: bool, epoch: u64) -> SourceStatus {
        SourceStatus {
            connected,
            stale,
            epoch,
            last_seen_at: connected.then(Instant::now),
            stale_threshold: None,
        }
    }

    #[test]
    fn comms_payload_normalizes_absent_comms_to_empty_shape() {
        let model = kiki_runtime::WorldModel::default();

        let payload = comms_payload(&model);

        assert_eq!(payload.mission, json!({}));
        assert_eq!(payload.player, json!({}));
        assert!(payload.radios.is_empty());
        assert_eq!(payload.recipients, json!({}));
    }

    #[test]
    fn comms_payload_maps_populated_comms() {
        let mut model = kiki_runtime::WorldModel::default();
        model.update_from_vaicom(&VaicomSnapshot {
            mission: MissionContext {
                theatre: Some("Caucasus".to_string()),
                ..Default::default()
            },
            player: PlayerInfo {
                callsign: Some("Viper 1-1".to_string()),
                ..Default::default()
            },
            radios: vec![CommsRadio {
                name: "UHF".to_string(),
                frequency_mhz: 251.0,
                modulation: Some("AM".to_string()),
                volume: Some(1.0),
                guard: Some(false),
                intercom: None,
                device_id: Some(3),
            }],
            ..Default::default()
        });

        let payload = comms_payload(&model);

        assert_eq!(payload.mission["theatre"], "Caucasus");
        assert_eq!(payload.player["callsign"], "Viper 1-1");
        assert_eq!(payload.radios.len(), 1);
        assert_eq!(payload.radios[0]["name"], "UHF");
        assert_eq!(payload.radios[0]["frequency_mhz"], 251.0);
        assert_eq!(payload.recipients, json!({}));
    }

    #[test]
    fn connectivity_payload_maps_runtime_snapshot() {
        let mut model = kiki_runtime::WorldModel::default();
        model
            .sources
            .insert(SOURCE_DCS_BIOS.to_string(), source_status(true, false, 11));
        model.sources.insert(
            SOURCE_VAICOM_STATE.to_string(),
            source_status(true, false, 12),
        );
        model.sources.insert(
            SOURCE_VAICOM_EVENTS.to_string(),
            source_status(false, true, 13),
        );
        model
            .sources
            .insert(SOURCE_DCS_LUA.to_string(), source_status(true, false, 14));

        let payload = connectivity_payload(&model, true);

        assert!(payload.dcs_bios.connected);
        assert!(!payload.dcs_bios.stale);
        assert_eq!(payload.dcs_bios.epoch, 11);
        assert_eq!(payload.vaicom_state.epoch, 12);
        assert!(!payload.vaicom_events.connected);
        assert!(payload.vaicom_events.stale);
        assert_eq!(payload.dcs_lua.epoch, 14);
        assert!(payload.rio.connected);
        assert!(!payload.rio.stale);
    }

    #[test]
    fn flight_context_payload_maps_runtime_snapshot() {
        let mut model = kiki_runtime::WorldModel::default();
        model.snapshot_v2.derived.phase = kiki_core::context::FlightPhase::Enroute;
        model.snapshot_v2.derived.phase_confidence = 0.75;
        model.snapshot_v2.derived.power_state = kiki_core::context_v2::PowerState::Running;
        model.snapshot_v2.lua.altitude_ft = Some(15_000.5);
        model.snapshot_v2.lua.ias_kts = Some(350.25);
        model.snapshot_v2.lua.aircraft_type = Some("F-14B".to_string());

        let payload = flight_context_payload(&model);

        assert_eq!(payload.phase, kiki_core::context::FlightPhase::Enroute);
        assert_eq!(payload.phase_confidence, 0.75);
        assert_eq!(
            payload.power_state,
            kiki_core::context_v2::PowerState::Running
        );
        assert_eq!(payload.altitude_ft, Some(15_000.5_f32 as f64));
        assert_eq!(payload.ias_kts, Some(350.25_f32 as f64));
        assert_eq!(payload.aircraft_type.as_deref(), Some("F-14B"));
    }
}
