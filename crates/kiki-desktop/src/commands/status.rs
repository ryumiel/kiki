use crate::error::DesktopCommandError;
use crate::AppState;
use kiki_api::build_unified_state;
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use tauri::State;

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
    use kiki_core::paths::{AppMode, AppPaths};

    let app_paths = AppPaths::resolve().map_err(|e| {
        DesktopCommandError::io(
            "resolve_app_paths",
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
    let agent_connected = state.agent_connected.load(Ordering::SeqCst);
    let audio_snapshot = Some(state.audio_capture.health_snapshot());
    Ok(build_unified_state(
        &world_model,
        agent_connected,
        audio_snapshot,
    ))
}
