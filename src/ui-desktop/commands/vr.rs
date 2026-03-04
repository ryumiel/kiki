use crate::PreviewProcess;
use tauri::{AppHandle, State};

#[tauri::command]
pub fn launch_preview(_app: AppHandle, state: State<'_, PreviewProcess>) -> Result<(), String> {
    use std::process::Command;

    // Check if already running
    {
        let mut guard = state.0.lock();
        if guard.is_some() {
             match guard.as_mut().unwrap().try_wait() {
                Ok(Some(_)) => {
                     // Process finished, so we can restart
                     *guard = None;
                },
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
                .args(["run", "-p", "vr-compositor", "--bin", "preview"])
                .spawn()
                .map_err(|e| format!("Failed to spawn cargo run preview: {}", e))?
        }

        #[cfg(not(debug_assertions))]
        {
            if let Ok(current_exe) = std::env::current_exe() {
                if let Some(parent) = current_exe.parent() {
                    let preview_exe = parent.join("preview.exe");
                    if preview_exe.exists() {
                         Command::new(preview_exe)
                            .spawn()
                            .map_err(|e| format!("Failed to spawn preview.exe: {}", e))?
                    } else {
                        return Err("Preview binary not found (preview.exe)".to_string());
                    }
                } else {
                    return Err("Could not resolve parent directory of executable".to_string());
                }
            } else {
                return Err("Could not resolve current executable path".to_string());
            }
        }
    };

    // Store the child process
    let mut guard = state.0.lock();
    *guard = Some(child_handle);

    Ok(())
}

#[tauri::command]
pub fn stop_preview(state: State<'_, PreviewProcess>) -> Result<(), String> {
    let mut guard = state.0.lock();
    if let Some(mut child) = guard.take() {
        child.kill().map_err(|e| format!("Failed to kill preview: {}", e))?;
        let _ = child.wait(); // reap zombie
    }
    Ok(())
}


#[cfg(windows)]
#[tauri::command]
pub fn update_vr_preview(
    state: State<'_, crate::VrHandleState>,
    settings: jarvis_vr::VrSettings,
) -> Result<(), String> {
    state
        .0
        .send(jarvis_vr::handle::VrCommand::UpdateSettings(settings))
        .map_err(|e| format!("Failed to send VR settings: {}", e))
}

#[cfg(not(windows))]
#[tauri::command]
pub fn update_vr_preview(settings: jarvis_vr::VrSettings) -> Result<(), String> {
    let _ = settings;
    Err("VR overlay is only supported on Windows".to_string())
}

// ── Profile commands ────────────────────────────────────────────

/// List all available VR overlay profiles.
#[tauri::command]
pub fn list_vr_profiles() -> Vec<jarvis_vr::ProfileInfo> {
    jarvis_vr::ProfileStore::list()
        .into_iter()
        .map(|(id, label)| jarvis_vr::ProfileInfo { id, label })
        .collect()
}

/// Detect which profile best matches the given settings.
#[tauri::command]
pub fn get_active_vr_profile(settings: jarvis_vr::VrSettings) -> jarvis_vr::ActiveProfile {
    let id = jarvis_vr::ProfileStore::detect(&settings);
    jarvis_vr::ActiveProfile {
        id,
        label: id.label(),
    }
}

/// Apply a profile to the given settings and return the updated settings.
///
/// The caller is responsible for persisting the returned settings.
#[tauri::command]
pub fn apply_vr_profile(
    profile_id: jarvis_vr::ProfileId,
    settings: jarvis_vr::VrSettings,
) -> jarvis_vr::VrSettings {
    jarvis_vr::ProfileStore::apply(profile_id, &settings)
}

/// Returns the current VR overlay health status.
///
/// - `producer_alive`: true if the Rust compositor has written at least one frame.
/// - `consumer_alive`: true if the C++ OpenXR overlay renderer is reading frames.
#[cfg(windows)]
#[tauri::command]
pub fn get_vr_health(state: State<'_, crate::VrHandleState>) -> jarvis_vr::VrHealthStatus {
    state.0.health_status()
}

#[cfg(not(windows))]
#[tauri::command]
pub fn get_vr_health() -> jarvis_vr::VrHealthStatus {
    jarvis_vr::VrHealthStatus { producer_alive: false, consumer_alive: false }
}
