use cpal::traits::{DeviceTrait, HostTrait};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[tauri::command]
pub fn get_input_devices() -> Result<Vec<AudioDevice>, String> {
    let host = cpal::default_host();
    let default_input = host.default_input_device();
    let default_name = default_input
        .as_ref()
        .and_then(|d| d.description().ok())
        .map(|d| d.name().to_string());

    let mut devices = Vec::new();
    let input_devices = host.input_devices().map_err(|e| e.to_string())?;

    for device in input_devices {
        if let Ok(desc) = device.description() {
            let name = desc.name().to_string();
            devices.push(AudioDevice {
                id: name.clone(),
                name: name.clone(),
                is_default: Some(&name) == default_name.as_ref(),
            });
        }
    }
    Ok(devices)
}

#[tauri::command]
pub fn get_output_devices() -> Result<Vec<AudioDevice>, String> {
    let host = cpal::default_host();
    let default_output = host.default_output_device();
    let default_name = default_output
        .as_ref()
        .and_then(|d| d.description().ok())
        .map(|d| d.name().to_string());

    let mut devices = Vec::new();
    let output_devices = host.output_devices().map_err(|e| e.to_string())?;

    for device in output_devices {
        if let Ok(desc) = device.description() {
            let name = desc.name().to_string();
            devices.push(AudioDevice {
                id: name.clone(),
                name: name.clone(),
                is_default: Some(&name) == default_name.as_ref(),
            });
        }
    }
    Ok(devices)
}
