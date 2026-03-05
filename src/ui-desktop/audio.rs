// Re-export from jarvis-platform — the real implementation lives there now.
pub use jarvis_platform::audio::*;
pub use jarvis_platform::audio::{codec, devices};

/// Thin Tauri command wrappers — the real logic is in jarvis-platform.
pub mod tauri_commands {
    use super::devices::AudioDevice;

    #[tauri::command]
    pub fn get_input_devices() -> Result<Vec<AudioDevice>, String> {
        super::devices::get_input_devices()
    }

    #[tauri::command]
    pub fn get_output_devices() -> Result<Vec<AudioDevice>, String> {
        super::devices::get_output_devices()
    }
}
