// Re-export from kiki-runtime — the real implementation lives there now.
pub use kiki_runtime::audio::*;
pub use kiki_runtime::audio::{codec, devices};

/// Thin Tauri command wrappers — the real logic is in kiki-runtime.
pub mod tauri_commands {
    use super::devices::AudioDevice;

    #[tauri::command]
    pub fn get_input_devices() -> Result<Vec<AudioDevice>, String> {
        super::devices::get_input_devices().map_err(|error| error.to_string())
    }

    #[tauri::command]
    pub fn get_output_devices() -> Result<Vec<AudioDevice>, String> {
        super::devices::get_output_devices().map_err(|error| error.to_string())
    }
}
