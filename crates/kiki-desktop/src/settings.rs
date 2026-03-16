// Re-export types from kiki-runtime — the real implementation lives there now.
use crate::error::DesktopCommandError;
pub use kiki_runtime::settings::{PttBindingConfig, Settings};

/// Thin `#[tauri::command]` wrappers — the actual logic is in `kiki_runtime::settings`.
#[tauri::command]
pub fn get_settings() -> Result<Settings, DesktopCommandError> {
    Ok(kiki_runtime::settings::get_settings()?)
}

#[tauri::command]
pub fn save_settings(settings: Settings) -> Result<(), DesktopCommandError> {
    Ok(kiki_runtime::settings::save_settings(settings)?)
}
