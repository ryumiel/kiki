use crate::supervisor::ProcessStatus;
use crate::AppState;
use tauri::{AppHandle, Manager, State};

#[tauri::command]
pub fn show_window(app: AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.set_focus();
    }
}

#[tauri::command]
pub fn hide_window(app: AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
}

#[tauri::command]
pub fn start_core(_state: State<AppState>) -> Result<(), String> {
    Err("Core is embedded and starts automatically".to_string())
}

#[tauri::command]
pub fn stop_core(state: State<AppState>) -> Result<(), String> {
    state
        .shutdown_tx
        .send(())
        .map(|_| ())
        .map_err(|error| format!("Failed to signal core shutdown: {}", error))
}

#[tauri::command]
pub fn start_agent(state: State<AppState>) -> Result<(), String> {
    state
        .process_manager
        .start_agent()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn stop_agent(state: State<AppState>) -> Result<(), String> {
    state
        .process_manager
        .stop_agent()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn restart_agent(state: State<'_, AppState>) -> Result<(), String> {
    state
        .process_manager
        .restart_agent()
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn get_process_status(state: State<AppState>) -> Vec<ProcessStatus> {
    state.process_manager.get_status()
}
