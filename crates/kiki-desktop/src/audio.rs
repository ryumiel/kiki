// Re-export from kiki-runtime — the real implementation lives there now.
pub use kiki_runtime::audio::*;
pub use kiki_runtime::audio::{codec, devices};

/// Thin Tauri command wrappers — the real logic is in kiki-runtime.
pub mod tauri_commands {
    use super::devices::AudioDevice;
    use crate::error::DesktopCommandError;

    #[tauri::command]
    pub fn get_input_devices() -> Result<Vec<AudioDevice>, DesktopCommandError> {
        Ok(super::devices::get_input_devices()?)
    }

    #[tauri::command]
    pub fn get_output_devices() -> Result<Vec<AudioDevice>, DesktopCommandError> {
        Ok(super::devices::get_output_devices()?)
    }
}
