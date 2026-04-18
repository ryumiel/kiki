use crate::error::{DesktopCommandError, DesktopErrorCode};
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
pub fn start_core(_state: State<AppState>) -> Result<(), DesktopCommandError> {
    Err(DesktopCommandError::state(
        DesktopErrorCode::CoreEmbedded,
        "Core is embedded and starts automatically",
    ))
}

#[tauri::command]
pub fn stop_core(state: State<AppState>) -> Result<(), DesktopCommandError> {
    state.shutdown_tx.send(()).map(|_| ()).map_err(|error| {
        DesktopCommandError::state(
            DesktopErrorCode::CoreShutdownSignal,
            format!("Failed to signal core shutdown: {}", error),
        )
    })
}

#[tauri::command]
pub fn start_rio(state: State<AppState>) -> Result<(), DesktopCommandError> {
    Ok(state.process_manager.start_rio()?)
}

#[tauri::command]
pub fn stop_rio(state: State<AppState>) -> Result<(), DesktopCommandError> {
    Ok(state.process_manager.stop_rio()?)
}

#[tauri::command]
pub async fn restart_rio(state: State<'_, AppState>) -> Result<(), DesktopCommandError> {
    Ok(state.process_manager.restart_rio().await?)
}

#[tauri::command]
pub fn get_process_status(state: State<AppState>) -> Vec<ProcessStatus> {
    state.process_manager.get_status()
}
