// Re-export types from jarvis-platform — the real implementation lives there now.
pub use jarvis_platform::settings::{PttBindingConfig, Settings};

/// Thin `#[tauri::command]` wrappers — the actual logic is in `jarvis_platform::settings`.
#[tauri::command]
pub fn get_settings() -> Result<Settings, String> {
    jarvis_platform::settings::get_settings()
}

#[tauri::command]
pub fn save_settings(settings: Settings) -> Result<(), String> {
    jarvis_platform::settings::save_settings(settings)
}
