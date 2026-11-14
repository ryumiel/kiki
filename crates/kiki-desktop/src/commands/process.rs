use crate::error::{DesktopCommandError, DesktopErrorCode};
use crate::supervisor::ProcessStatus;
use crate::RuntimeState;
use tauri::{AppHandle, Manager};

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
pub fn start_core() -> Result<(), DesktopCommandError> {
    Err(DesktopCommandError::state(
        DesktopErrorCode::CoreEmbedded,
        "Core is embedded and starts automatically",
    ))
}

#[tauri::command]
pub fn stop_core(app: AppHandle) -> Result<(), DesktopCommandError> {
    let state = app.try_state::<crate::DesktopRuntime>().ok_or_else(|| {
        DesktopCommandError::state(
            DesktopErrorCode::CommandUnavailable,
            "Local runtime is unavailable",
        )
    })?;
    state.application.stop_runtime();
    state.commands.lock().take();
    Ok(())
}

#[tauri::command]
pub fn start_rio(state: RuntimeState) -> Result<(), DesktopCommandError> {
    Ok(state.process_manager.start_rio()?)
}

#[tauri::command]
pub fn stop_rio(state: RuntimeState) -> Result<(), DesktopCommandError> {
    Ok(state.process_manager.stop_rio()?)
}

#[tauri::command]
pub async fn restart_rio(state: RuntimeState) -> Result<(), DesktopCommandError> {
    Ok(state.process_manager.restart_rio().await?)
}

#[tauri::command]
pub fn get_process_status(state: RuntimeState) -> Vec<ProcessStatus> {
    state.process_manager.get_status()
}
