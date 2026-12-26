use crate::error::{DesktopCommandError, DesktopErrorCode};
use crate::supervisor::{ProcessStatus, RioPreferences};
use crate::RuntimeState;
use parking_lot::Mutex;
#[cfg(target_os = "macos")]
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

#[derive(Default)]
pub(crate) struct PresentationRevision {
    transition: Mutex<VisibilityTransition>,
    #[cfg(target_os = "macos")]
    application_hidden: AtomicBool,
}

#[derive(Default)]
struct VisibilityTransition {
    visible: Option<bool>,
    revision: u32,
}

impl VisibilityTransition {
    fn observe(&mut self, previous: Option<bool>, visible: bool) -> Option<u32> {
        let last = self.visible.or(previous);
        self.visible = Some(visible);
        if last == Some(visible) {
            return None;
        }
        self.revision = self.revision.checked_add(1)?;
        Some(self.revision)
    }
}

impl PresentationRevision {
    pub(crate) fn current(&self) -> u32 {
        self.transition.lock().revision
    }

    pub(crate) fn window_visibility(&self, window: &WebviewWindow) -> Option<bool> {
        #[cfg(target_os = "macos")]
        if self.application_hidden.load(Ordering::Acquire) {
            return Some(false);
        }
        window.is_visible().ok()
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
pub async fn hide_window(app: AppHandle) -> Result<(), DesktopCommandError> {
    let unavailable = |message| {
        DesktopCommandError::platform(DesktopErrorCode::CommandUnavailable, message)
    };
    let (send, receive) = tokio::sync::oneshot::channel();
    let target = app.clone();
    app.run_on_main_thread(move || {
        let _ = send.send(set_main_visibility(&target, false));
    })
    .map_err(|_| unavailable("Could not schedule the window hide."))?;
    match receive.await {
        Ok(true) => Ok(()),
        Ok(false) => Err(unavailable("Could not confirm the window was hidden.")),
        Err(_) => Err(unavailable("The window hide was interrupted.")),
    }
}

pub(crate) fn set_main_visibility(app: &AppHandle, visible: bool) -> bool {
    let Some(window) = app.get_webview_window("main") else {
        return false;
    };
    let state = app.state::<PresentationRevision>();
    let previous = state.window_visibility(&window);
    let result = if visible {
        let _ = window.unminimize();
        window.show()
    } else {
        window.hide()
    };
    if result.is_err() {
        return false;
    }
    let observed = state.window_visibility(&window);
    if !visible && observed != Some(false) {
        crate::settings::retire_active_view(app);
    }
    if let Some(observed) = observed {
        observe_visibility(app, &window, previous, observed);
    }
    visible || observed == Some(false)
}

#[cfg(target_os = "macos")]
pub(crate) fn application_visibility_changed(app: &AppHandle, visible: bool) {
    let state = app.state::<PresentationRevision>();
    state.application_hidden.store(!visible, Ordering::Release);
    if let Some(window) = app.get_webview_window("main") {
        if let Some(observed) = state.window_visibility(&window) {
            observe_visibility(app, &window, None, observed);
        }
    }
}

fn observe_visibility(
    app: &AppHandle,
    window: &WebviewWindow,
    previous: Option<bool>,
    visible: bool,
) {
    if !visible {
        crate::settings::retire_active_view(app);
    }
    let state = app.state::<PresentationRevision>();
    let transition = state.transition.lock().observe(previous, visible);
    if let Some(revision) = transition {
        let _ = window.emit_to(
            "main",
            "settings-presentation-visibility",
            crate::settings::SettingsPresentationVisibility { visible, revision },
        );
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

#[cfg(any(target_os = "linux", test))]
mod linux_rio_service {
    use super::{DesktopCommandError, DesktopErrorCode};

    fn unsupported() -> DesktopCommandError {
        DesktopCommandError::platform(
            DesktopErrorCode::CommandUnavailable,
            "Starting or restarting Rio from Dashboard is unsupported on Linux.",
        )
    }

    #[cfg_attr(target_os = "linux", tauri::command)]
    pub fn start_rio() -> Result<(), DesktopCommandError> {
        Err(unsupported())
    }

    #[cfg_attr(target_os = "linux", tauri::command)]
    pub fn restart_rio() -> Result<(), DesktopCommandError> {
        Err(unsupported())
    }

    #[test]
    fn linux_dashboard_commands_reject_without_a_process_manager() {
        for result in [start_rio(), restart_rio()] {
            let error = result.unwrap_err();
            assert_eq!(error.code, DesktopErrorCode::CommandUnavailable);
            assert_eq!(
                error.message,
                "Starting or restarting Rio from Dashboard is unsupported on Linux."
            );
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux_rio_service::*;

#[cfg(not(target_os = "linux"))]
#[tauri::command]
pub fn start_rio(state: RuntimeState) -> Result<(), DesktopCommandError> {
    if cfg!(any(windows, target_os = "macos")) {
        Ok(state
            .process_manager
            .start_integration_rio(&state.configuration_owner)?)
    } else {
        Ok(state.process_manager.start_rio()?)
    }
}

#[tauri::command]
pub fn stop_rio(state: RuntimeState) -> Result<(), DesktopCommandError> {
    Ok(state.process_manager.stop_rio()?)
}

#[cfg(not(target_os = "linux"))]
#[tauri::command]
pub async fn restart_rio(state: RuntimeState) -> Result<(), DesktopCommandError> {
    if cfg!(any(windows, target_os = "macos")) {
        run_rio_operation(move || {
            state
                .process_manager
                .restart_integration_rio(&state.configuration_owner)
        })
        .await
    } else {
        Ok(state.process_manager.restart_rio().await?)
    }
}

#[tauri::command]
pub fn get_rio_preferences(
    state: RuntimeState,
) -> Result<Option<RioPreferences>, DesktopCommandError> {
    if cfg!(any(windows, target_os = "macos")) {
        Ok(Some(
            state
                .process_manager
                .rio_preferences(&state.configuration_owner)?,
        ))
    } else {
        Ok(None)
    }
}

#[tauri::command]
pub async fn apply_rio_preferences(
    state: RuntimeState,
    preferences: RioPreferences,
    restart_if_running: Option<bool>,
) -> Result<RioPreferences, DesktopCommandError> {
    if !cfg!(any(windows, target_os = "macos")) {
        return Err(DesktopCommandError::state(
            DesktopErrorCode::CommandUnavailable,
            "Rio provider selection is available in Windows and macOS Integration",
        ));
    }
    run_rio_operation(move || {
        state.process_manager.apply_rio_preferences(
            &state.configuration_owner,
            preferences,
            restart_if_running.unwrap_or(false),
        )
    })
    .await
}

async fn run_rio_operation<T: Send + 'static>(
    operation: impl FnOnce() -> Result<T, kiki_runtime::RuntimeError> + Send + 'static,
) -> Result<T, DesktopCommandError> {
    Ok(tokio::task::spawn_blocking(operation).await.map_err(|_| {
        DesktopCommandError::state(
            DesktopErrorCode::ProcessWait,
            "Rio process operation did not complete",
        )
    })??)
}

#[tauri::command]
pub fn get_process_status(state: RuntimeState) -> Vec<ProcessStatus> {
    state.process_manager.get_status()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_admission_is_bound_to_one_visible_revision() {
        use crate::settings::SettingsPresentationVisibility;

        let mut transition = VisibilityTransition::default();
        let initial = SettingsPresentationVisibility {
            visible: true,
            revision: transition.observe(Some(false), true).unwrap(),
        };
        let hidden = SettingsPresentationVisibility {
            visible: false,
            revision: transition.observe(None, false).unwrap(),
        };
        let successor = SettingsPresentationVisibility {
            visible: true,
            revision: transition.observe(None, true).unwrap(),
        };
        assert_eq!(initial.admit(Some(initial.revision)), Ok(initial.revision));
        assert!(hidden.admit(Some(hidden.revision)).is_err());
        assert!(successor.admit(Some(initial.revision)).is_err());
        assert_eq!(
            successor.admit(Some(successor.revision)),
            Ok(successor.revision)
        );
    }

    #[test]
    fn application_visibility_changes_share_the_window_revision() {
        let mut transition = VisibilityTransition::default();
        assert_eq!(transition.observe(Some(false), true), Some(1));
        assert_eq!(transition.observe(None, false), Some(2));
        assert_eq!(transition.observe(Some(false), false), None);
        assert_eq!(transition.observe(None, true), Some(3));
        assert_eq!(transition.observe(Some(true), true), None);
    }
}
