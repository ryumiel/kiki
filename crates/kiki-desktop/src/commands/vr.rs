use crate::error::{DesktopCommandError, DesktopErrorCode};
use crate::PreviewProcess;
use tauri::{AppHandle, State};

#[tauri::command]
pub fn launch_preview(
    _app: AppHandle,
    state: State<'_, PreviewProcess>,
) -> Result<(), DesktopCommandError> {
    use std::process::Command;

    // Check if already running
    {
        let mut guard = state.0.lock();
        if guard.is_some() {
            match guard.as_mut().unwrap().try_wait() {
                Ok(Some(_)) => {
                    // Process finished, so we can restart
                    *guard = None;
                }
                Ok(None) => {
                    // Still running
                    return Ok(());
                }
                Err(_) => {
                    // Error checking, assume dead
                    *guard = None;
                }
            }
        }
    }

    let child_handle = {
        // In dev, we run via cargo. In prod, we expect 'preview.exe' next to the main binary.
        #[cfg(debug_assertions)]
        {
            // Preview reads SHM — no args needed.
            Command::new("cargo")
                .args(["run", "-p", "kiki-vr-compositor", "--bin", "preview"])
                .spawn()
                .map_err(|e| {
                    DesktopCommandError::io(
                        DesktopErrorCode::SpawnPreviewDev,
                        format!("Failed to spawn cargo run preview: {}", e),
                    )
                })?
        }

        #[cfg(not(debug_assertions))]
        {
            if let Ok(current_exe) = std::env::current_exe() {
                if let Some(parent) = current_exe.parent() {
                    let preview_exe = parent.join("preview.exe");
                    if preview_exe.exists() {
                        Command::new(preview_exe).spawn().map_err(|e| {
                            DesktopCommandError::io(
                                DesktopErrorCode::SpawnPreviewExe,
                                format!("Failed to spawn preview.exe: {}", e),
                            )
                        })?
                    } else {
                        return Err(DesktopCommandError::platform(
                            DesktopErrorCode::PreviewBinaryNotFound,
                            "Preview binary not found (preview.exe)",
                        ));
                    }
                } else {
                    return Err(DesktopCommandError::platform(
                        DesktopErrorCode::PreviewParentDirectoryUnavailable,
                        "Could not resolve parent directory of executable",
                    ));
                }
            } else {
                return Err(DesktopCommandError::platform(
                    DesktopErrorCode::PreviewCurrentExecutableUnavailable,
                    "Could not resolve current executable path",
                ));
            }
        }
    };

    // Store the child process
    let mut guard = state.0.lock();
    *guard = Some(child_handle);

    Ok(())
}

#[tauri::command]
pub fn stop_preview(state: State<'_, PreviewProcess>) -> Result<(), DesktopCommandError> {
    let mut guard = state.0.lock();
    if let Some(mut child) = guard.take() {
        child.kill().map_err(|e| {
            DesktopCommandError::io(
                DesktopErrorCode::KillPreview,
                format!("Failed to kill preview: {}", e),
            )
        })?;
        let _ = child.wait(); // reap zombie
    }
    Ok(())
}

#[cfg(windows)]
#[tauri::command]
pub fn update_vr_preview(
    state: crate::RuntimeState,
    settings: kiki_vr::VrSettings,
) -> Result<(), DesktopCommandError> {
    state
        .wiring
        .with_application_vr(|vr| {
            vr.send(kiki_vr::handle::VrCommand::UpdateSettings(settings))
                .map_err(|error| {
                    DesktopCommandError::state(
                        DesktopErrorCode::SendVrSettings,
                        format!("Failed to send VR settings: {error}"),
                    )
                })
        })
        .ok_or_else(|| {
            DesktopCommandError::state(DesktopErrorCode::SendVrSettings, "VR is retiring")
        })?
}

#[cfg(not(windows))]
#[tauri::command]
pub fn update_vr_preview(settings: kiki_vr::VrSettings) -> Result<(), DesktopCommandError> {
    let _ = settings;
    Err(DesktopCommandError::platform(
        DesktopErrorCode::VrOverlayNotSupported,
        "VR overlay is only supported on Windows",
    ))
}

// ── Profile commands ────────────────────────────────────────────

/// List all available VR overlay profiles.
#[tauri::command]
pub fn list_vr_profiles() -> Vec<kiki_vr::ProfileInfo> {
    kiki_vr::ProfileStore::list()
        .into_iter()
        .map(|(id, label)| kiki_vr::ProfileInfo { id, label })
        .collect()
}

/// Detect which profile best matches the given settings.
#[tauri::command]
pub fn get_active_vr_profile(settings: kiki_vr::VrSettings) -> kiki_vr::ActiveProfile {
    let id = kiki_vr::ProfileStore::detect(&settings);
    kiki_vr::ActiveProfile {
        id,
        label: id.label(),
    }
}

/// Apply a profile to the given settings and return the updated settings.
///
/// The caller is responsible for persisting the returned settings.
#[tauri::command]
pub fn apply_vr_profile(
    profile_id: kiki_vr::ProfileId,
    settings: kiki_vr::VrSettings,
) -> kiki_vr::VrSettings {
    kiki_vr::ProfileStore::apply(profile_id, &settings)
}

/// Returns the current VR overlay health status.
///
/// - `producer_alive`: an available bridge completed a worker tick in the last 5000 ms.
///   Payload and publication ages are historical observations, not liveness proof.
/// - `consumer_liveness_known`: true when shared memory exposes a trustworthy
///   renderer liveness signal.
/// - `consumer_alive`: valid only when `consumer_liveness_known` is true.
#[cfg(windows)]
#[tauri::command]
pub fn get_vr_health(state: crate::RuntimeState) -> kiki_vr::VrHealthStatus {
    state
        .wiring
        .with_application_vr(|vr| vr.health_status())
        .unwrap_or_default()
}

#[cfg(not(windows))]
#[tauri::command]
pub fn get_vr_health() -> kiki_vr::VrHealthStatus {
    kiki_vr::VrHealthStatus::default()
}
