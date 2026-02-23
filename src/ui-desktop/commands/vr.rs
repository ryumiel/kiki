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


#[tauri::command]
pub fn launch_preview_config(_app: AppHandle) -> Result<(), String> {
    // Deprecated: config-preview mode was removed in favor of Live Preview toggle (T9).
    // Use launch_preview() with --standalone mode instead.
    Err("launch_preview_config is deprecated. Use Live Preview toggle instead.".to_string())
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
