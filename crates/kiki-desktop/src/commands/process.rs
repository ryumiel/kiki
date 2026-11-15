use crate::error::{DesktopCommandError, DesktopErrorCode};
use crate::supervisor::ProcessStatus;
use crate::RuntimeState;
use std::sync::atomic::{AtomicU32, Ordering};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Default)]
pub(crate) struct PresentationRevision(AtomicU32);

impl PresentationRevision {
    pub(crate) fn current(&self) -> u32 {
        self.0.load(Ordering::Acquire)
    }
}

#[tauri::command]
pub fn show_window(app: AppHandle) {
    let target = app.clone();
    let _ = app.run_on_main_thread(move || {
        show_main_window(&target);
    });
}

pub(crate) fn show_main_window(app: &AppHandle) -> bool {
    set_main_visibility(app, true)
        && app
            .get_webview_window("main")
            .is_some_and(|window| window.set_focus().is_ok())
}

#[tauri::command]
pub fn hide_window(app: AppHandle) {
    let target = app.clone();
    let _ = app.run_on_main_thread(move || {
        set_main_visibility(&target, false);
    });
}

pub(crate) fn set_main_visibility(app: &AppHandle, visible: bool) -> bool {
    let Some(window) = app.get_webview_window("main") else {
        return false;
    };
    let previous = window.is_visible().ok();
    let result = if visible {
        let _ = window.unminimize();
        window.show()
    } else {
        window.hide()
    };
    if result.is_err() {
        return false;
    }
    if !visible {
        crate::settings::retire_active_view(app);
    }
    if previous != Some(visible) && window.is_visible().ok() == Some(visible) {
        let revision = app.state::<PresentationRevision>().0.try_update(
            Ordering::Release,
            Ordering::Relaxed,
            |value| value.checked_add(1),
        );
        if let Ok(previous) = revision {
            let _ = window.emit_to(
                "main",
                "settings-presentation-visibility",
                crate::settings::SettingsPresentationVisibility {
                    visible,
                    revision: previous + 1,
                },
            );
        }
    }
    true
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
