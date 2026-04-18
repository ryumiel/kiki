use crate::audio::{
    codec::decode_ogg_opus_pcm16_mono_48khz, resample_to_device_rate, AudioLane, AudioMixer,
    SfxBank,
};
use crate::error::{DesktopCommandError, DesktopErrorCode};
use crate::AppState;
use kiki_runtime::audio::resolve_sfx_dir;
use std::fs::File;
use std::path::PathBuf;
use tauri::State;

use log::{info, warn};

const VOICE_SAMPLE_RATE: u32 = 48_000;

fn resolve_voice_path(voice_id: &str) -> Result<PathBuf, DesktopCommandError> {
    // Guard against path traversal: reject any component that could escape the
    // voices directory (double-dot, separators, null bytes, Windows drive letters).
    if voice_id.contains("..")
        || voice_id.contains('/')
        || voice_id.contains('\\')
        || voice_id.contains('\0')
        || voice_id.get(1..2) == Some(":")
    {
        return Err(DesktopCommandError::validation(
            DesktopErrorCode::InvalidVoiceId,
            format!("Invalid voice ID: '{voice_id}'"),
        ));
    }

    let file_name = format!("{voice_id}.opus");
    let mut candidates = vec![
        // CWD = launcher/src-tauri/ (tauri dev)
        PathBuf::from("..")
            .join("src")
            .join("assets")
            .join("voices")
            .join(&file_name),
        // CWD = launcher/
        PathBuf::from("src")
            .join("assets")
            .join("voices")
            .join(&file_name),
        // CWD = repo root
        PathBuf::from("launcher")
            .join("src")
            .join("assets")
            .join("voices")
            .join(&file_name),
    ];

    if let Ok(current_exe) = std::env::current_exe() {
        if let Some(exe_dir) = current_exe.parent() {
            candidates.push(exe_dir.join("assets").join("voices").join(&file_name));
            candidates.push(exe_dir.join("voices").join(&file_name));
        }
    }

    if let Some(existing_path) = candidates.iter().find(|path| path.is_file()) {
        return Ok(existing_path.clone());
    }

    Err(DesktopCommandError::io(
        DesktopErrorCode::VoiceSampleNotFound,
        format!("Voice sample '{voice_id}' not found"),
    ))
}

fn load_voice_sample_bytes(voice_id: &str) -> Result<Vec<u8>, DesktopCommandError> {
    let voice_path = resolve_voice_path(voice_id)?;
    let file = File::open(&voice_path).map_err(|_error| {
        DesktopCommandError::io(
            DesktopErrorCode::VoiceSampleOpen,
            format!("Failed to open voice sample '{voice_id}'"),
        )
    })?;

    Ok(decode_ogg_opus_pcm16_mono_48khz(file).map_err(kiki_runtime::RuntimeError::from)?)
}

#[tauri::command]
pub fn play_voice_sample(
    state: State<AppState>,
    voice_id: String,
    _device_name: Option<String>,
) -> Result<(), DesktopCommandError> {
    let normalized_voice_id = voice_id.trim();
    if normalized_voice_id.is_empty() {
        return Err(DesktopCommandError::validation(
            DesktopErrorCode::EmptyVoiceId,
            "Voice ID cannot be empty",
        ));
    }

    let pcm16 = load_voice_sample_bytes(normalized_voice_id)?;
    let mixer = state.audio_mixer.lock();
    let f32_samples =
        resample_to_device_rate(&pcm16, VOICE_SAMPLE_RATE, mixer.device_sample_rate());
    mixer.play_oneshot(AudioLane::System, &f32_samples);

    Ok(())
}

#[tauri::command]
pub fn start_audio_capture(
    state: State<AppState>,
    device_name: Option<String>,
) -> Result<(), DesktopCommandError> {
    state.audio_capture.start(device_name).map_err(|e| {
        DesktopCommandError::runtime(
            DesktopErrorCode::StartAudioCapture,
            format!("Failed to start audio capture: {}", e),
        )
    })
}

#[tauri::command]
pub fn stop_audio_capture(state: State<AppState>) {
    state.audio_capture.stop();
}

#[tauri::command]
pub fn get_audio_capture_status(state: State<AppState>) -> crate::audio::AudioCaptureStatus {
    state.audio_capture.get_status()
}

#[tauri::command]
pub fn get_audio_input_level(state: State<AppState>) -> f32 {
    state.audio_capture.get_rms_level()
}

#[tauri::command]
pub fn set_output_device(
    state: State<AppState>,
    device_name: String,
) -> Result<(), DesktopCommandError> {
    info!("Set output device: {}", device_name);
    let selected_device = if device_name.trim().is_empty() {
        None
    } else {
        Some(device_name.clone())
    };

    // Step 1: Create new mixer (new CPAL stream starts, new consumers drain)
    let (new_mixer, new_rio_state) = AudioMixer::new(selected_device.as_deref()).map_err(|e| {
        DesktopCommandError::runtime(
            DesktopErrorCode::SetOutputDevice,
            format!("Failed to set output device: {}", e),
        )
    })?;
    let new_sfx_bank =
        SfxBank::load(&resolve_sfx_dir(), new_mixer.device_sample_rate()).map_err(|e| {
            DesktopCommandError::runtime(
                DesktopErrorCode::ReloadSoundEffects,
                format!("Failed to reload sound effects: {}", e),
            )
        })?;

    // Step 2: Swap Rio write state (new producer installed, writes flow to new buffer)
    state.mixer_handle.swap_state(new_rio_state);
    // Step 3: Replace old mixer (old stream stops, old consumers dropped)
    {
        let mut mixer = state.audio_mixer.lock();
        *mixer = new_mixer;
    }
    {
        let mut sfx_bank = state.sfx_bank.lock();
        *sfx_bank = new_sfx_bank;
    }

    Ok(())
}

#[tauri::command]
pub fn set_lane_volume(
    state: State<AppState>,
    lane: String,
    volume: f32,
) -> Result<(), DesktopCommandError> {
    let audio_lane = match lane.as_str() {
        "rio" => AudioLane::Rio,
        "sfx" => AudioLane::Sfx,
        "system" => AudioLane::System,
        _ => {
            return Err(DesktopCommandError::validation(
                DesktopErrorCode::InvalidAudioLane,
                format!("Invalid lane: {}", lane),
            ));
        }
    };

    state.audio_mixer.lock().set_volume(audio_lane, volume);

    if let Err(e) = (|| -> Result<(), DesktopCommandError> {
        let mut settings = crate::settings::get_settings()?;
        match audio_lane {
            AudioLane::Rio => settings.audio.rio_volume = volume,
            AudioLane::Sfx => settings.audio.sfx_volume = volume,
            AudioLane::System => settings.audio.system_volume = volume,
        }
        crate::settings::save_settings(settings)
    })() {
        warn!("Failed to persist lane volume: {}", e);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_resolve_voice_path_returns_error_for_nonexistent_id() {
        let error = resolve_voice_path("DefinitelyNonExistentVoiceId").unwrap_err();
        assert_eq!(error.code, DesktopErrorCode::VoiceSampleNotFound);
        assert!(error.message.contains("not found"));
    }
}
