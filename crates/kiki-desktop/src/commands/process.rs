use crate::error::{DesktopCommandError, DesktopErrorCode};
use crate::supervisor::ProcessStatus;
use crate::RuntimeState;
use tauri::{AppHandle, Manager};

#[tauri::command]
pub fn show_window(app: AppHandle) {
    show_main_window(&app);
}

pub(crate) fn show_main_window(app: &AppHandle) -> bool {
    app.get_webview_window("main")
        .is_some_and(|window| window.show().and_then(|()| window.set_focus()).is_ok())
}

#[tauri::command]
pub fn hide_window(app: AppHandle) {
    crate::frontend_preferences::retire_settings(&app);
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
}

#[tauri::command]
pub async fn start_core(app: AppHandle) -> Result<(), DesktopCommandError> {
    let state = app.state::<crate::DesktopRuntime>();
    state.commands.lock().take();
    state.application.restart_runtime().await.map_err(|error| {
        DesktopCommandError::state(DesktopErrorCode::CoreEmbedded, error.to_string())
    })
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
