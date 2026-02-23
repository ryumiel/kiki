// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod bridge;
mod env_config;
mod overlay;
mod overlay_bridge;
mod platform;
mod ptt;
mod settings;
mod supervisor;

use audio::{
    resample_to_device_rate, AudioCapture, AudioCaptureStatus, AudioLane, AudioMixer, SfxBank,
    SfxId,
};
use bridge::stream::BridgeClient;
use naval_aviation_core::{
    api::build_unified_state,
    contracts::{ToolRequest, CONTRACT_VERSION},
    intents::catalog::{IntentCatalog, IntentEntry},
    runtime::AudioPlaybackSink,
    speech::{
        actor::{Dropped as SpeechDropped, SpeechHandle},
        fallback::{AgentFallbackSender, DEFAULT_AGENT_URL},
        grammar::{GrammarManager, GrammarTokens},
        recipient_resolver::RecipientResolver,
        orchestrator::{FallbackRequest, RecognitionOrchestrator, RecognitionResult},
        pipeline::PttPressOutcome,
        structured_payload::build_structured_payload,
        RecipientClass,
    },
    world_model::{ActiveTx, WorldModel},
    CoreRuntime,
    CoreRuntimeConfig,
};
use ogg::PacketReader;
use opusic_c::{Channels, Decoder as OpusDecoder, SampleRate};
use parking_lot::Mutex;
use ptt::{
    channel::{PttChannelContext, RecipientType},
    start_joystick_listener, CapturedBinding, PttBinding, PttEvent, PttHandler,
    PttState, PttTxSlot,
};
use serde_json::{json, Value};
use settings::PttBindingConfig;
use std::fs::File;
use std::io::{Read, Seek};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use supervisor::{ProcessManager, ProcessStatus};
use tauri::{
    menu::{MenuBuilder, MenuItemBuilder},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, RunEvent, State,
};
use tokio::sync::{broadcast, mpsc, watch, Mutex as TokioMutex, RwLock};

#[derive(Debug, Clone, PartialEq, Eq)]
enum SessionOwner {
    Idle,
    #[allow(dead_code)] // Reserved for future PTT event loop guard integration
    Ptt(PttTxSlot),
    Test(RecipientClass),
}

struct MixerHandle {
    mixer: Arc<Mutex<AudioMixer>>,
}

impl AudioPlaybackSink for MixerHandle {
    fn write_samples(&self, pcm16_bytes: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
        let mixer = self.mixer.lock();
        mixer.write_samples(AudioLane::Agent, pcm16_bytes)
    }

    fn finish(&self) {
        let mixer = self.mixer.lock();
        mixer.finish(AudioLane::Agent);
    }

    fn flush(&self) {
        let mixer = self.mixer.lock();
        mixer.flush(AudioLane::Agent);
    }
}

struct AppState {
    process_manager: Arc<ProcessManager>,
    shutdown_tx: broadcast::Sender<()>,
    audio_capture: Arc<AudioCapture>,
    audio_mixer: Arc<Mutex<AudioMixer>>,
    sfx_bank: Arc<Mutex<SfxBank>>,
    ptt_handler: Arc<PttHandler>,
    bridge_client: Arc<TokioMutex<BridgeClient>>,
    // Ownership anchors — closures hold their own Arc clones; these keep the
    // original allocations alive for the lifetime of the app.
    _core_runtime: Arc<RwLock<CoreRuntime>>,
    world_model: Arc<RwLock<WorldModel>>,
    agent_connected: Arc<AtomicBool>,
    speech_handle: Arc<SpeechHandle>,
    intent_catalog: Arc<IntentCatalog>,
    session_owner: Arc<Mutex<SessionOwner>>,
    /// Monotonically increasing counter — each test session gets a unique generation.
    /// Old audio producers compare their generation and exit if stale.
    test_session_generation: Arc<AtomicU64>,
    /// Workspace root directory for resolving test fixtures and other resources.
    workspace_path: PathBuf,
}

#[cfg(windows)]
struct VrHandleState(Arc<jarvis_vr::VrOverlayHandle>);

struct PreviewProcess(Mutex<Option<std::process::Child>>);

const VOICE_SAMPLE_CHANNELS: u16 = 1;
const VOICE_SAMPLE_RATE: u32 = 48_000;

fn resolve_sfx_dir() -> PathBuf {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest_dir.join("../../sound_effect_source")
}

fn ptt_binding_to_config(binding: PttBinding) -> PttBindingConfig {
    PttBindingConfig {
        device_uuid: binding.button.device_uuid,
        device_name: binding.button.device_name,
        button_code: binding.button.button_code,
        display_name: binding.display_name,
    }
}

fn ptt_binding_config_to_binding(config: PttBindingConfig) -> PttBinding {
    PttBinding {
        button: ptt::JoystickButton {
            device_uuid: config.device_uuid,
            device_name: config.device_name,
            button_code: config.button_code,
        },
        display_name: config.display_name,
    }
}

fn apply_ptt_binding_to_settings(
    settings: &mut settings::Settings,
    channel: PttTxSlot,
    binding: Option<PttBinding>,
) {
    match binding {
        Some(binding) => {
            settings
                .ptt
                .bindings
                .insert(channel, ptt_binding_to_config(binding));
        }
        None => {
            settings.ptt.bindings.remove(&channel);
        }
    }
}

fn load_saved_ptt_bindings_into_handler(ptt_handler: &PttHandler, settings: &settings::Settings) {
    for (channel, binding) in &settings.ptt.bindings {
        ptt_handler.set_binding(
            *channel,
            Some(ptt_binding_config_to_binding(binding.clone())),
        );
    }
}

#[derive(serde::Serialize)]
struct DcsPathsResult {
    install_path: Option<String>,
    saved_games_path: Option<String>,
}

#[tauri::command]
fn detect_dcs_paths() -> DcsPathsResult {
    match jarvis_utils::patcher::detect_dcs_installation() {
        Some(installation) => DcsPathsResult {
            install_path: Some(installation.root.display().to_string()),
            saved_games_path: Some(installation.saved_games.display().to_string()),
        },
        None => DcsPathsResult {
            install_path: None,
            saved_games_path: None,
        },
    }
}

fn decode_ogg_opus_pcm16_mono_48khz<R>(reader: R) -> Result<Vec<u8>, String>
where
    R: Read + Seek,
{
    let mut packet_reader = PacketReader::new(reader);
    let opus_head_packet = packet_reader
        .read_packet()
        .map_err(|error| format!("Failed to read OGG OpusHead packet: {error}"))?
        .ok_or_else(|| "Missing OpusHead packet".to_string())?;

    let opus_head = &opus_head_packet.data;
    if opus_head.len() < 19 {
        return Err("Invalid OpusHead packet: header too short".to_string());
    }

    if &opus_head[0..8] != b"OpusHead" {
        return Err("Invalid Opus stream: missing OpusHead magic".to_string());
    }

    if opus_head[8] != 1 {
        return Err(format!(
            "Unsupported OpusHead version: expected 1, got {}",
            opus_head[8]
        ));
    }

    if opus_head[9] != VOICE_SAMPLE_CHANNELS as u8 {
        return Err(format!(
            "Invalid Opus channel count: expected mono (1), got {}",
            opus_head[9]
        ));
    }

    let pre_skip = u16::from_le_bytes([opus_head[10], opus_head[11]]) as usize;

    let opus_tags_packet = packet_reader
        .read_packet()
        .map_err(|error| format!("Failed to read OGG OpusTags packet: {error}"))?
        .ok_or_else(|| "Missing OpusTags packet".to_string())?;
    if opus_tags_packet.data.len() < 8 || &opus_tags_packet.data[0..8] != b"OpusTags" {
        return Err("Invalid Opus stream: missing OpusTags packet".to_string());
    }

    let mut decoder = OpusDecoder::new(Channels::Mono, SampleRate::Hz48000)
        .map_err(|error| format!("Failed to create Opus decoder: {error:?}"))?;

    let mut decoded_samples = Vec::<i16>::new();
    let mut remaining_pre_skip = pre_skip;

    while let Some(packet) = packet_reader
        .read_packet()
        .map_err(|error| format!("Failed to read OGG Opus packet: {error}"))?
    {
        if packet.data.is_empty() {
            continue;
        }

        let mut packet_samples = [0u16; 5760];
        let decoded_count = decoder
            .decode_to_slice(&packet.data, &mut packet_samples, false)
            .map_err(|error| format!("Failed to decode Opus packet: {error:?}"))?;

        for raw_sample in packet_samples.iter().take(decoded_count) {
            if remaining_pre_skip > 0 {
                remaining_pre_skip -= 1;
                continue;
            }

            decoded_samples.push(*raw_sample as i16);
        }
    }

    let mut bytes = Vec::with_capacity(decoded_samples.len() * 2);
    for sample in decoded_samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }

    Ok(bytes)
}

fn resolve_voice_path(voice_id: &str) -> Result<PathBuf, String> {
    // Guard against path traversal: reject any component that could escape the
    // voices directory (double-dot, separators, null bytes, Windows drive letters).
    if voice_id.contains("..")
        || voice_id.contains('/')
        || voice_id.contains('\\')
        || voice_id.contains('\0')
        || voice_id.get(1..2) == Some(":")
    {
        return Err(format!("Invalid voice ID: '{voice_id}'"));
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

    Err(format!("Voice sample '{voice_id}' not found"))
}

fn load_voice_sample_bytes(voice_id: &str) -> Result<Vec<u8>, String> {
    let voice_path = resolve_voice_path(voice_id)?;
    let file = File::open(&voice_path).map_err(|_error| {
        format!("Failed to open voice sample '{voice_id}'")
    })?;

    decode_ogg_opus_pcm16_mono_48khz(file)
}

#[tauri::command]
fn play_voice_sample(
    state: State<AppState>,
    voice_id: String,
    _device_name: Option<String>,
) -> Result<(), String> {
    let normalized_voice_id = voice_id.trim();
    if normalized_voice_id.is_empty() {
        return Err("Voice ID cannot be empty".to_string());
    }

    let pcm16 = load_voice_sample_bytes(normalized_voice_id)?;
    let mixer = state.audio_mixer.lock();
    let f32_samples =
        resample_to_device_rate(&pcm16, VOICE_SAMPLE_RATE, mixer.device_sample_rate());
    mixer.play_oneshot(AudioLane::System, &f32_samples);

    Ok(())
}

#[tauri::command]
fn show_window(app: AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.set_focus();
    }
}

#[tauri::command]
fn hide_window(app: AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
}

#[tauri::command]
fn start_core(_state: State<AppState>) -> Result<(), String> {
    Err("Core is embedded and starts automatically".to_string())
}

#[tauri::command]
fn stop_core(state: State<AppState>) -> Result<(), String> {
    state
        .shutdown_tx
        .send(())
        .map(|_| ())
        .map_err(|error| format!("Failed to signal core shutdown: {}", error))
}

#[tauri::command]
fn start_agent(state: State<AppState>) -> Result<(), String> {
    state.process_manager.start_agent()
}

#[tauri::command]
fn stop_agent(state: State<AppState>) -> Result<(), String> {
    state.process_manager.stop_agent()
}

#[tauri::command]
async fn restart_agent(state: State<'_, AppState>) -> Result<(), String> {
    state.process_manager.restart_agent().await
}

#[tauri::command]
fn get_process_status(state: State<AppState>) -> Vec<ProcessStatus> {
    state.process_manager.get_status()
}

#[tauri::command]
fn start_audio_capture(state: State<AppState>, device_name: Option<String>) -> Result<(), String> {
    state
        .audio_capture
        .start(device_name)
        .map_err(|e| format!("Failed to start audio capture: {}", e))
}

#[tauri::command]
fn stop_audio_capture(state: State<AppState>) {
    state.audio_capture.stop();
}

#[tauri::command]
fn get_audio_capture_status(state: State<AppState>) -> AudioCaptureStatus {
    state.audio_capture.get_status()
}

#[tauri::command]
fn get_audio_input_level(state: State<AppState>) -> f32 {
    state.audio_capture.get_rms_level()
}

#[tauri::command]
fn set_output_device(state: State<AppState>, device_name: String) -> Result<(), String> {
    println!("[Tauri] Set output device: {}", device_name);
    let selected_device = if device_name.trim().is_empty() {
        None
    } else {
        Some(device_name.clone())
    };

    let new_mixer = AudioMixer::new(selected_device.as_deref())
        .map_err(|e| format!("Failed to set output device: {}", e))?;
    let new_sfx_bank = SfxBank::load(&resolve_sfx_dir(), new_mixer.device_sample_rate())
        .map_err(|e| format!("Failed to reload sound effects: {}", e))?;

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
fn set_lane_volume(state: State<AppState>, lane: String, volume: f32) -> Result<(), String> {
    let audio_lane = match lane.as_str() {
        "agent" => AudioLane::Agent,
        "sfx" => AudioLane::Sfx,
        "system" => AudioLane::System,
        _ => return Err(format!("Invalid lane: {}", lane)),
    };

    state.audio_mixer.lock().set_volume(audio_lane, volume);

    if let Err(e) = (|| -> Result<(), String> {
        let mut settings = settings::get_settings()?;
        match audio_lane {
            AudioLane::Agent => settings.audio.agent_volume = volume,
            AudioLane::Sfx => settings.audio.sfx_volume = volume,
            AudioLane::System => settings.audio.system_volume = volume,
        }
        settings::save_settings(settings)
    })() {
        eprintln!("[Audio] Failed to persist lane volume: {}", e);
    }

    Ok(())
}

#[tauri::command]
fn get_ptt_state(state: State<AppState>) -> PttState {
    state.ptt_handler.get_state()
}

#[derive(serde::Serialize, Clone)]
pub struct SlotRecipient {
    pub callsign: String,
    pub category: String,
}

#[derive(serde::Serialize, Clone)]
pub struct PttSlotInfo {
    pub slot: PttTxSlot,
    pub label: String,
    pub radio_name: Option<String>,
    pub frequency_mhz: Option<f64>,
    pub recipients: Vec<SlotRecipient>,
}

#[tauri::command]
async fn get_ptt_slot_info(state: State<'_, AppState>) -> Result<Vec<PttSlotInfo>, String> {
    let model = state.world_model.read().await;

    // VAICOM radios array may include ICS (intercom=true) at index 0.
    // Filter to non-intercom radios so TX1/TX2 map to actual radios.
    let radios = model.comms.as_ref().map(|c| &c.radios).cloned().unwrap_or_default();
    let non_intercom_indices: Vec<usize> = radios
        .iter()
        .enumerate()
        .filter(|(_, r)| r.intercom != Some(true))
        .map(|(i, _)| i)
        .collect();

    let make_radio_slot = |slot: PttTxSlot, radio_idx: Option<usize>, fallback: &str| -> PttSlotInfo {
        match radio_idx {
            Some(idx) => {
                let rctx = model.resolve_radio_context(idx);
                PttSlotInfo {
                    slot,
                    label: rctx.radio_name.clone().unwrap_or_else(|| fallback.to_string()),
                    radio_name: rctx.radio_name.clone(),
                    frequency_mhz: rctx.frequency_mhz,
                    recipients: rctx
                        .recipients_on_frequency
                        .iter()
                        .map(|(cs, cat)| SlotRecipient {
                            callsign: cs.clone(),
                            category: cat.clone(),
                        })
                        .collect(),
                }
            }
            None => PttSlotInfo {
                slot,
                label: fallback.to_string(),
                radio_name: None,
                frequency_mhz: None,
                recipients: vec![],
            },
        }
    };

    let slots = vec![
        make_radio_slot(PttTxSlot::TX1, non_intercom_indices.first().copied(), "Radio 1"),
        make_radio_slot(PttTxSlot::TX2, non_intercom_indices.get(1).copied(), "Radio 2"),
        PttSlotInfo {
            slot: PttTxSlot::TX3,
            label: "ICS".to_string(),
            radio_name: None,
            frequency_mhz: None,
            recipients: vec![SlotRecipient {
                callsign: "Ground Crew".to_string(),
                category: "Crew".to_string(),
            }],
        },
        PttSlotInfo {
            slot: PttTxSlot::TX4,
            label: "System+Agent".to_string(),
            radio_name: None,
            frequency_mhz: None,
            recipients: vec![SlotRecipient {
                callsign: "Jarvis".to_string(),
                category: "System".to_string(),
            }],
        },
    ];
    Ok(slots)
}

#[tauri::command]
fn set_ptt_binding(state: State<AppState>, channel: PttTxSlot, binding: Option<PttBinding>) {
    let binding_for_settings = binding.clone();
    state.ptt_handler.set_binding(channel, binding);

    if let Err(error) = (|| -> Result<(), String> {
        let mut current_settings = settings::get_settings()?;
        apply_ptt_binding_to_settings(&mut current_settings, channel, binding_for_settings);
        settings::save_settings(current_settings)
    })() {
        eprintln!("[PTT] Failed to persist PTT binding: {}", error);
    }
}

#[tauri::command]
fn start_ptt_listening(state: State<AppState>, channel: PttTxSlot) {
    state.ptt_handler.start_listening(channel);
}

#[tauri::command]
fn stop_ptt_listening(state: State<AppState>) {
    state.ptt_handler.stop_listening();
}

#[tauri::command]
fn poll_captured_binding(state: State<AppState>) -> Option<CapturedBinding> {
    state.ptt_handler.try_get_captured_binding()
}

#[tauri::command]
fn simulate_ptt(state: State<AppState>, channel: PttTxSlot, pressed: bool) -> Result<(), String> {
    if pressed {
        state
            .ptt_handler
            .simulate_press(channel)
            .map_err(|active| format!("Channel {:?} already active", active))?;
    } else {
        state.ptt_handler.simulate_release(channel);
    }
    Ok(())
}

#[derive(serde::Serialize)]
struct PttSmokeResult {
    channel: PttTxSlot,
    hold_ms: u64,
    elapsed_ms: u64,
    session_active_after_release: bool,
}

#[tauri::command]
async fn run_ptt_smoke(
    state: State<'_, AppState>,
    channel: PttTxSlot,
    hold_ms: Option<u64>,
) -> Result<PttSmokeResult, String> {
    let hold_ms = hold_ms.unwrap_or(1200).clamp(100, 10_000);
    let started = Instant::now();

    state
        .ptt_handler
        .simulate_press(channel)
        .map_err(|active| format!("Channel {:?} already active", active))?;

    tokio::time::sleep(Duration::from_millis(hold_ms)).await;
    state.ptt_handler.simulate_release(channel);

    tokio::time::sleep(Duration::from_millis(250)).await;

    Ok(PttSmokeResult {
        channel,
        hold_ms,
        elapsed_ms: started.elapsed().as_millis() as u64,
        session_active_after_release: state.speech_handle.is_session_active(),
    })
}

#[tauri::command]
fn launch_preview(_app: AppHandle, state: State<'_, PreviewProcess>) -> Result<(), String> {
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
fn stop_preview(state: State<'_, PreviewProcess>) -> Result<(), String> {
    let mut guard = state.0.lock();
    if let Some(mut child) = guard.take() {
        child.kill().map_err(|e| format!("Failed to kill preview: {}", e))?;
        let _ = child.wait(); // reap zombie
    }
    Ok(())
}


#[tauri::command]
fn launch_preview_config(_app: AppHandle) -> Result<(), String> {
    // Deprecated: config-preview mode was removed in favor of Live Preview toggle (T9).
    // Use launch_preview() with --standalone mode instead.
    Err("launch_preview_config is deprecated. Use Live Preview toggle instead.".to_string())
}

#[cfg(windows)]
#[tauri::command]
fn update_vr_preview(
    state: State<'_, VrHandleState>,
    settings: jarvis_vr::VrSettings,
) -> Result<(), String> {
    state
        .0
        .send(jarvis_vr::handle::VrCommand::UpdateSettings(settings))
        .map_err(|e| format!("Failed to send VR settings: {}", e))
}

#[cfg(not(windows))]
#[tauri::command]
fn update_vr_preview(settings: jarvis_vr::VrSettings) -> Result<(), String> {
    let _ = settings;
    Err("VR overlay is only supported on Windows".to_string())
}

#[tauri::command]
fn get_core_health(_state: State<'_, AppState>) -> Result<Value, String> {
    Ok(json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION")
    }))
}

#[tauri::command]
async fn get_app_mode() -> Result<String, String> {
    use naval_aviation_core::paths::{AppMode, AppPaths};

    let app_paths =
        AppPaths::resolve().map_err(|e| format!("Failed to resolve app paths: {}", e))?;

    let mode_str = match app_paths.mode {
        AppMode::Dev => "dev",
        AppMode::Installed => "installed",
        AppMode::Custom(_) => "custom",
    };

    Ok(mode_str.to_string())
}

#[tauri::command]
async fn get_core_state(state: State<'_, AppState>) -> Result<Value, String> {
    let world_model = state.world_model.read().await;
    let agent_connected = state.agent_connected.load(Ordering::SeqCst);
    Ok(build_unified_state(&world_model, agent_connected))
}

#[tauri::command]
fn list_recipient_classes(state: State<AppState>) -> Vec<RecipientClass> {
    state.intent_catalog.loaded_classes()
}

#[tauri::command]
fn list_intents_for_class(
    state: State<AppState>,
    class: RecipientClass,
) -> Vec<IntentEntry> {
    state.intent_catalog.intents_for_class(class).to_vec()
}

#[derive(serde::Serialize, Clone)]
struct TestRecognitionResult {
    status: String,
    intent_id: Option<String>,
    raw_transcript: Option<String>,
    recipient_class: RecipientClass,
}

#[tauri::command]
async fn start_test_recognition(
    state: State<'_, AppState>,
    app: AppHandle,
    class: RecipientClass,
) -> Result<(), String> {
    let stale = {
        let owner = state.session_owner.lock();
        match *owner {
            SessionOwner::Idle => false,
            SessionOwner::Test(stale_class) => {
                log::warn!(
                    "[TestRecognition] Cleaning up stale test session: {:?}",
                    stale_class
                );
                true
            }
            ref other => {
                return Err(format!("Cannot start test: session owned by {:?}", other));
            }
        }
    };

    if stale {
        state.audio_capture.on_ptt_release();
        state.test_session_generation.fetch_add(1, Ordering::SeqCst);
        let _ = state.speech_handle.stop_test().await;
    }

    *state.session_owner.lock() = SessionOwner::Test(class);

    if let Err(error) = state.speech_handle.start_test(class).await {
        *state.session_owner.lock() = SessionOwner::Idle;
        return Err(format!("Failed to start recognition: {error}"));
    }

    // Start audio capture (ensure running, then gate mic input)
    if !state.audio_capture.is_running() {
        let capture_err: Option<String> = state
            .audio_capture
            .start(None)
            .err()
            .map(|e| format!("Failed to start audio capture: {e}"));

        if let Some(error_msg) = capture_err {
            let _ = state.speech_handle.stop_test().await;
            *state.session_owner.lock() = SessionOwner::Idle;
            return Err(error_msg);
        }
    }
    let preroll_samples = state.audio_capture.on_ptt_press();
    if !preroll_samples.is_empty() {
        let _ = state.speech_handle.push_audio_chunk_24k(&preroll_samples);
    }

    // Spawn direct audio-to-speech actor loop.
    let generation = state
        .test_session_generation
        .fetch_add(1, Ordering::SeqCst)
        + 1;
    let generation_ref = state.test_session_generation.clone();
    let audio_capture_for_test = state.audio_capture.clone();
    let speech_handle_for_audio = state.speech_handle.clone();
    tauri::async_runtime::spawn(async move {
            log::info!("[TestRecognition:gen={generation}] Audio producer started");
            let mut chunk_count: u64 = 0;
            loop {
                if generation_ref.load(Ordering::SeqCst) != generation {
                    log::info!("[TestRecognition:gen={generation}] Superseded by newer session, exiting after {chunk_count} chunks");
                    break;
                }
                let chunk = audio_capture_for_test.recv_chunk().await;
                let Some(audio_chunk) = chunk else {
                    log::info!("[TestRecognition:gen={generation}] Channel closed after {chunk_count} chunks");
                    break;
                };
                chunk_count += 1;
                if chunk_count <= 3 || chunk_count.is_multiple_of(50) {
                    log::debug!(
                        "[TestRecognition:gen={generation}] Audio chunk #{chunk_count}: {} samples",
                        audio_chunk.len()
                    );
                }
                let _ = speech_handle_for_audio.push_audio_chunk_24k(&audio_chunk);
            }
            log::info!("[TestRecognition:gen={generation}] Audio producer exited (total chunks: {chunk_count})");
    });

    // Spawn partial update task
    let mut partial_rx = state.speech_handle.subscribe_partials();
    let app_handle = app.clone();
    let owner_ref = state.session_owner.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            if !matches!(*owner_ref.lock(), SessionOwner::Test(_)) {
                break;
            }
            if partial_rx.changed().await.is_err() {
                break;
            }
            let partial = partial_rx.borrow().clone();
            if let Some(text) = partial {
                let _ = app_handle.emit("test-recognition-partial", &text);
            }
        }
    });

    Ok(())
}

#[tauri::command]
async fn stop_test_recognition(
    state: State<'_, AppState>,
) -> Result<TestRecognitionResult, String> {
    let class = {
        let mut owner = state.session_owner.lock();
        match *owner {
            SessionOwner::Test(class) => {
                *owner = SessionOwner::Idle;
                class
            }
            _ => return Err("No active test session".to_string()),
        }
    };

    state.audio_capture.on_ptt_release();
    state.test_session_generation.fetch_add(1, Ordering::SeqCst);

    *state.session_owner.lock() = SessionOwner::Idle;

    let result = state.speech_handle.stop_test().await;
    log::info!("[TestRecognition] Recognition result: {:?}", result);

    Ok(recognition_result_to_dto(result, class))
}

/// Convert a [`RecognitionResult`] into the frontend-facing DTO.
fn recognition_result_to_dto(
    result: RecognitionResult,
    class: RecipientClass,
) -> TestRecognitionResult {
    match result {
        RecognitionResult::Dispatched {
            intent_id,
            raw_transcript,
        } => TestRecognitionResult {
            status: "matched".to_string(),
            intent_id: Some(intent_id),
            raw_transcript: Some(raw_transcript),
            recipient_class: class,
        },
        RecognitionResult::DispatchedWithParameter {
            intent_id,
            parameter,
        } => TestRecognitionResult {
            status: "matched".to_string(),
            intent_id: Some(format!("{intent_id} ({parameter})")),
            raw_transcript: Some(parameter),
            recipient_class: class,
        },
        RecognitionResult::DispatchedStructured {
            intent_id,
            resolved_class,
            command,
        } => TestRecognitionResult {
            status: "matched".to_string(),
            intent_id: Some(intent_id),
            raw_transcript: Some(command.raw_text),
            recipient_class: resolved_class,
        },
        RecognitionResult::Fallback => TestRecognitionResult {
            status: "no_match".to_string(),
            intent_id: None,
            raw_transcript: None,
            recipient_class: class,
        },
        RecognitionResult::Error(msg) => TestRecognitionResult {
            status: "error".to_string(),
            intent_id: None,
            raw_transcript: Some(msg),
            recipient_class: class,
        },
    }
}

// ── WAV fixture testing ──────────────────────────────────────────────────────

#[derive(serde::Serialize, Clone)]
struct WavFixture {
    /// Filename stem, e.g. "atc_request_takeoff_24k"
    name: String,
}

/// List WAV fixture files available for the given recipient class.
/// Scans `test-data/speech-fixtures/` for files whose stem starts with the
/// lowercase class prefix (e.g. "atc_" for ATC).
#[tauri::command]
fn list_wav_fixtures(state: State<AppState>, class: RecipientClass) -> Vec<WavFixture> {
    let fixtures_dir = state.workspace_path.join("test-data").join("speech-fixtures");
    if !fixtures_dir.is_dir() {
        return vec![];
    }

    let prefix = match class {
        RecipientClass::ATC => "atc_",
        RecipientClass::AWACS => "awacs_",
        RecipientClass::Carrier => "carrier_",
        RecipientClass::Crew => "crew_",
        RecipientClass::Flight => "flight_",
        RecipientClass::Ground => "ground_",
        RecipientClass::JTAC => "jtac_",
        RecipientClass::Tanker => "tanker_",
    };

    let mut fixtures = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&fixtures_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("wav") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    if stem.starts_with(prefix) {
                        fixtures.push(WavFixture {
                            name: stem.to_string(),
                        });
                    }
                }
            }
        }
    }
    fixtures.sort_by(|a, b| a.name.cmp(&b.name));
    fixtures
}

/// Run intent recognition on a pre-recorded WAV fixture.
/// Loads the file, feeds audio through the orchestrator in realistic chunks,
/// and returns the recognition result synchronously (no microphone needed).
#[tauri::command]
async fn test_recognition_with_wav(
    state: State<'_, AppState>,
    class: RecipientClass,
    fixture_name: String,
) -> Result<TestRecognitionResult, String> {
    #[cfg(not(feature = "vosk-recognition"))]
    return Err("Vosk recognition not available. Rebuild with: cargo tauri dev --features vosk-recognition".to_string());

    // 1. Validate fixture name (prevent path traversal)
    if fixture_name.contains("..")
        || fixture_name.contains('/')
        || fixture_name.contains('\\')
        || fixture_name.contains('\0')
        || fixture_name.contains(':')
    {
        return Err("Invalid fixture name".to_string());
    }

    let wav_path = state
        .workspace_path
        .join("test-data")
        .join("speech-fixtures")
        .join(format!("{fixture_name}.wav"));

    if !wav_path.is_file() {
        return Err(format!("Fixture not found: {fixture_name}"));
    }

    // 2. Load WAV samples (24 kHz mono 16-bit PCM, skip 44-byte header)
    const MAX_WAV_BYTES: u64 = 10 * 1024 * 1024; // 10 MB guard against OOM
    let file_size = std::fs::metadata(&wav_path)
        .map_err(|e| format!("Failed to stat WAV: {e}"))?
        .len();
    if file_size > MAX_WAV_BYTES {
        return Err(format!(
            "WAV fixture too large ({} bytes > {} byte limit)",
            file_size, MAX_WAV_BYTES
        ));
    }
    let data =
        std::fs::read(&wav_path).map_err(|e| format!("Failed to read WAV: {e}"))?;
    if data.len() <= 44 {
        return Err("WAV file too small".to_string());
    }
    if &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return Err("Invalid WAV file: missing RIFF/WAVE header".to_string());
    }
    let samples: Vec<i16> = data[44..]
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect();

    // 3. Acquire test session + run recognition through speech actor
    {
        let mut owner = state.session_owner.lock();
        match *owner {
            SessionOwner::Idle => {}
            SessionOwner::Test(_) => {
                log::warn!("[TestRecognition:WAV] Cleaning up stale test session");
            }
            ref other => {
                return Err(format!("Cannot test: session owned by {:?}", other));
            }
        }
        *owner = SessionOwner::Test(class);
    }

    if let Err(error) = state.speech_handle.start_test(class).await {
        *state.session_owner.lock() = SessionOwner::Idle;
        return Err(format!("Failed to start recognition: {error}"));
    }

    let chunk_size = 960;
    for chunk in samples.chunks(chunk_size) {
        let _ = state.speech_handle.push_audio_chunk_24k(chunk);
    }

    let result = state.speech_handle.stop_test().await;
    log::info!(
        "[TestRecognition:WAV] fixture={fixture_name} class={class:?} result={result:?}"
    );

    *state.session_owner.lock() = SessionOwner::Idle;

    Ok(recognition_result_to_dto(result, class))
}

fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let show_i = MenuItemBuilder::with_id("show", "Show").build(app)?;
    let hide_i = MenuItemBuilder::with_id("hide", "Hide").build(app)?;
    let quit_i = MenuItemBuilder::with_id("quit", "Quit").build(app)?;

    let menu = MenuBuilder::new(app)
        .items(&[&show_i, &hide_i, &quit_i])
        .build()?;

    let _ = TrayIconBuilder::with_id("tray")
        .icon(app.default_window_icon().unwrap().clone())
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id.as_ref() {
            "show" => {
                show_window(app.clone());
            }
            "hide" => {
                hide_window(app.clone());
            }
            "quit" => {
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                if let Some(window) = app.get_webview_window("main") {
                    let is_visible = window.is_visible().unwrap_or(false);
                    if is_visible {
                        let _ = window.hide();
                    } else {
                        let _ = window.unminimize();
                        let _ = window.show();
                        let _ = window.set_focus();
                    }
                }
            }
        })
        .build(app)?;

    Ok(())
}

fn ensure_tcp_port_available(port: u16) -> Result<(), String> {
    match TcpListener::bind(("127.0.0.1", port)) {
        Ok(listener) => {
            drop(listener);
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => Err(format!(
            "Port {} already in use. Is another instance running?",
            port
        )),
        Err(err) => Err(format!("Port {} unavailable: {}", port, err)),
    }
}

#[allow(dead_code)]
fn coordinate_shutdown(app: &AppHandle) {
    let state = app.state::<AppState>();
    let _ = state.shutdown_tx.send(());
    let _ = state.process_manager.stop_agent();
}

#[allow(dead_code)]
fn create_stub_channel_context(channel: PttTxSlot) -> PttChannelContext {
    match channel {
        PttTxSlot::TX3 => PttChannelContext {
            channel,
            radio_name: None,
            frequency_mhz: None,
            recipient: Some("Ground Crew".to_string()),
            recipient_category: Some("Crew".to_string()),
            recipient_type: RecipientType::Ics,
        },
        PttTxSlot::TX4 => PttChannelContext {
            channel,
            radio_name: None,
            frequency_mhz: None,
            recipient: None,
            recipient_category: None,
            recipient_type: RecipientType::SystemAgent,
        },
        PttTxSlot::TX1 | PttTxSlot::TX2 => PttChannelContext {
            channel,
            radio_name: None,
            frequency_mhz: None,
            recipient: None,
            recipient_category: None,
            recipient_type: RecipientType::Radio,
        },
    }
}

fn has_listener_stub(context: &PttChannelContext) -> bool {
    match context.recipient_type {
        RecipientType::Ics | RecipientType::SystemAgent => true,
        RecipientType::Radio => context.recipient.is_some(),
    }
}

fn utc_timestamp_ms() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn utc_timestamp_epoch_ms() -> u64 {
    chrono::Utc::now().timestamp_millis() as u64
}

fn active_tx_for_slot(channel: PttTxSlot) -> ActiveTx {
    match channel {
        PttTxSlot::TX1 => ActiveTx::Radio(0),
        PttTxSlot::TX2 => ActiveTx::Radio(1),
        PttTxSlot::TX3 => ActiveTx::Ics,
        PttTxSlot::TX4 => ActiveTx::None,
    }
}


fn main() {
    naval_aviation_core::logging::init_logging();
    let speech_shutdown_started = Arc::new(AtomicBool::new(false));

    #[cfg(all(debug_assertions, windows))]
    unsafe {
        std::env::set_var(
            "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
            "--remote-debugging-port=9222 --disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection",
        );
    }

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            ensure_tcp_port_available(7200)
                .map_err(|error| std::io::Error::new(std::io::ErrorKind::AddrInUse, error))?;
            ensure_tcp_port_available(7201)
                .map_err(|error| std::io::Error::new(std::io::ErrorKind::AddrInUse, error))?;

            let (shutdown_tx, shutdown_rx) = broadcast::channel(1);
            #[allow(unused_variables)]
            let (core_runtime, world_model, _handles, agent_connected, overlay_tx, transcript_tx, agent_status_tx) = tauri::async_runtime::block_on(async {
                CoreRuntime::start_with_runtime(
                    CoreRuntimeConfig { vaicom_mode: true },
                    shutdown_rx,
                )
                .await
            });

            // Walk up from cwd to find the workspace root (directory containing agent-service/).
            let workspace_path = {
                let cwd = std::env::current_dir()
                    .unwrap_or_else(|_| std::path::PathBuf::from("."));
                let mut candidate = cwd.as_path();
                loop {
                    if candidate.join("agent-service").is_dir() {
                        break candidate.to_path_buf();
                    }
                    match candidate.parent() {
                        Some(parent) => candidate = parent,
                        None => {
                            log::warn!(
                                "Could not find workspace root (no agent-service/ dir). Falling back to {:?}",
                                cwd.parent().unwrap_or(&cwd)
                            );
                            break cwd.parent().unwrap_or(&cwd).to_path_buf();
                        }
                    }
                }
            };

            let (active_tx_tx, active_tx_rx) = watch::channel(ActiveTx::None);
            tauri::async_runtime::block_on(async {
                let mut model = world_model.write().await;
                model.set_active_tx_receiver(active_tx_rx);
            });

            let intent_dir = workspace_path.join("intent_definitions");
            let workspace_path_for_state = workspace_path.clone();
            let process_manager = Arc::new(ProcessManager::new(workspace_path)?);
            let audio_capture = Arc::new(AudioCapture::new());
            let initial_mixer =
                AudioMixer::new(None).expect("Failed to create lane-based audio mixer");
            let initial_sfx_bank = SfxBank::load(&resolve_sfx_dir(), initial_mixer.device_sample_rate())
                .expect("Failed to load sound effect bank");
            let audio_mixer = Arc::new(Mutex::new(initial_mixer));
            let sfx_bank = Arc::new(Mutex::new(initial_sfx_bank));
            let ptt_handler = Arc::new(PttHandler::new());
            let catalog = Arc::new(IntentCatalog::load(&intent_dir).map_err(|error| {
                std::io::Error::other(format!("Failed to load intent catalog: {error}"))
            })?);
            let catalog_for_state = Arc::clone(&catalog);
            let tokens = GrammarTokens::load(&intent_dir).map_err(|error| {
                std::io::Error::other(format!("Failed to load grammar tokens: {error}"))
            })?;
            let recipient_resolver = RecipientResolver::load(&intent_dir).map_err(|error| {
                std::io::Error::other(format!("Failed to load recipient resolver: {error}"))
            })?;
            let grammar_manager = Arc::new(GrammarManager::from_catalog_with_tokens(&catalog, tokens));
            let (fallback_tx, mut fallback_rx) = mpsc::channel::<FallbackRequest>(32);
            let fallback_sender = AgentFallbackSender::new(DEFAULT_AGENT_URL.to_string());

            tauri::async_runtime::spawn(async move {
                while let Some(request) = fallback_rx.recv().await {
                    if let Err(error) =
                        fallback_sender.send_audio_for_recognition(request.audio_samples, request.context)
                    {
                        log::warn!("[speech] fallback send failed: {error}");
                    }
                }
            });

            let orchestrator = RecognitionOrchestrator::with_resolver(
                catalog,
                naval_aviation_core::speech::create_default_backend(&workspace_path_for_state),
                fallback_tx,
                Arc::clone(&grammar_manager),
                recipient_resolver,
            );
            let speech_handle = Arc::new(SpeechHandle::new(orchestrator, grammar_manager));

            match settings::get_settings() {
                Ok(saved_settings) => {
                    load_saved_ptt_bindings_into_handler(&ptt_handler, &saved_settings);
                    
                    {
                        let mixer = audio_mixer.lock();
                        mixer.set_volume(AudioLane::Agent, saved_settings.audio.agent_volume);
                        mixer.set_volume(AudioLane::Sfx, saved_settings.audio.sfx_volume);
                        mixer.set_volume(AudioLane::System, saved_settings.audio.system_volume);
                    }
                }
                Err(error) => {
                    eprintln!("[PTT] Failed to load persisted PTT bindings: {}", error);
                }
            }

            // Wire VR overlay: VrOverlayHandle manages dedicated thread
            #[cfg(windows)]
            {
                let vr_settings = settings::get_settings()
                    .map(|s| s.vr.clone())
                    .unwrap_or_default();

                let vr_handle = Arc::new(jarvis_vr::VrOverlayHandle::new(&vr_settings));
                app.manage(VrHandleState(vr_handle.clone()));

                let mut overlay_rx = overlay_tx.subscribe();
                tauri::async_runtime::spawn(async move {
                    loop {
                        match overlay_rx.recv().await {
                            Ok(payload) => {
                                let _ = vr_handle.send(jarvis_vr::handle::VrCommand::Payload(payload));
                            }
                            Err(broadcast::error::RecvError::Lagged(n)) => {
                                eprintln!(
                                    "[VrOverlay] Lagged by {} messages",
                                    n
                                );
                            }
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                    }
                });
            }

            let bridge_client = Arc::new(TokioMutex::new(BridgeClient::new(audio_capture.clone())));

            {
                let speech_handle_for_observer = speech_handle.clone();
                tauri::async_runtime::block_on(async {
                    let mut client = bridge_client.lock().await;
                    client.set_chunk_observer(Some(Arc::new(move |samples: &[i16]| {
                        match speech_handle_for_observer.push_audio_chunk_24k(samples) {
                            Ok(()) => {}
                            Err(SpeechDropped::NoSession) => {}
                            Err(SpeechDropped::Overloaded) => {
                                log::warn!("[speech] actor audio queue overloaded; dropping chunk");
                            }
                            Err(SpeechDropped::Closed) => {
                                log::warn!("[speech] actor offline; dropping chunk");
                            }
                        }
                    })));
                });
            }

            let playback_handle = Arc::new(MixerHandle {
                mixer: audio_mixer.clone(),
            });
            tauri::async_runtime::block_on(async {
                let mut rt = core_runtime.write().await;
                rt.set_audio_playback(Some(playback_handle));
            });

            let bridge_connect = bridge_client.clone();
            tauri::async_runtime::spawn(async move {
                match BridgeClient::connect_ws("ws://localhost:8080/audio").await {
                    Ok((control_tx, audio_tx, writer_handle)) => {
                        let mut client = bridge_connect.lock().await;
                        if client.is_connected_and_alive() {
                            writer_handle.abort();
                        } else {
                            client.install_writer(control_tx, audio_tx, writer_handle);
                        }
                    }
                    Err(_) => {
                        println!("[Bridge] Agent Service not running at ws://localhost:8080 — audio bridge will connect on PTT press");
                    }
                }
            });

            let session_owner: Arc<Mutex<SessionOwner>> =
                Arc::new(Mutex::new(SessionOwner::Idle));

            let ptt_events = ptt_handler.get_event_rx();
            let bridge_events = bridge_client.clone();
            let audio_capture_for_ptt = audio_capture.clone();
            let audio_mixer_for_ptt = audio_mixer.clone();
            let sfx_bank_for_ptt = sfx_bank.clone();
            let app_for_ptt = app.handle().clone();
            let world_model_for_ptt = world_model.clone();
            let core_runtime_for_ptt = core_runtime.clone();
            let active_tx_for_ptt = active_tx_tx.clone();
            let speech_handle_for_ptt = speech_handle.clone();
            let session_owner_for_ptt = session_owner.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    let (event, drained_count, recv_wait) = {
                        let mut rx = ptt_events.lock().await;
                        let recv_started_at = Instant::now();
                        let first_event = rx.recv().await;
                        let recv_wait = recv_started_at.elapsed();

                        let Some(mut event) = first_event else {
                            break;
                        };

                        let mut drained = 0u32;
                        while let Ok(next) = rx.try_recv() {
                            event = next;
                            drained = drained.saturating_add(1);
                        }

                        (event, drained, recv_wait)
                    };

                    if drained_count > 0 {
                        log::warn!(
                            "[{}] PTT EventLoop: coalesced {} stale events, processing final {:?}",
                            utc_timestamp_ms(),
                            drained_count,
                            event
                        );
                    }

                    log::info!(
                        "[{}] PTT EventLoop: received {:?} (recv_wait_ms={}, queue_event_age_ms=unknown)",
                        utc_timestamp_ms(),
                        event,
                        recv_wait.as_millis()
                    );

                    match event {
                        PttEvent::Pressed(channel) => {
                            // Guard: skip if a test session owns the pipeline
                            {
                                let owner = session_owner_for_ptt.lock();
                                if !matches!(*owner, SessionOwner::Idle) {
                                    log::warn!(
                                        "[{}] PTT Pressed: ignored — session owned by {:?}",
                                        utc_timestamp_ms(),
                                        *owner
                                    );
                                    continue;
                                }
                            }

                            log::info!(
                                "[{}] PTT Pressed: begin channel={:?}",
                                utc_timestamp_ms(),
                                channel
                            );

                            log::debug!(
                                "[{}] PTT Pressed: audio_capture running={}",
                                utc_timestamp_ms(),
                                audio_capture_for_ptt.is_running()
                            );

                            if !audio_capture_for_ptt.is_running() {
                                match audio_capture_for_ptt.start(None) {
                                    Ok(()) => {
                                        log::info!(
                                            "[{}] PTT Pressed: audio capture started (default device)",
                                            utc_timestamp_ms()
                                        );
                                    }
                                    Err(error) => {
                                        log::warn!(
                                            "[{}] PTT Pressed: audio capture start failed: {}",
                                            utc_timestamp_ms(),
                                            error
                                        );
                                    }
                                }
                            }

                            // Drain stale audio chunks before capturing preroll
                            log::debug!(
                                "[{}] PTT Pressed: draining pending chunks...",
                                utc_timestamp_ms()
                            );
                            audio_capture_for_ptt.drain_pending_chunks().await;
                            log::debug!(
                                "[{}] PTT Pressed: drain complete, capturing preroll",
                                utc_timestamp_ms()
                            );
                            let preroll_samples = audio_capture_for_ptt.on_ptt_press();
                            let ptt_start_ms = utc_timestamp_epoch_ms();
                            let preroll: Vec<u8> =
                                preroll_samples.iter().flat_map(|s| s.to_le_bytes()).collect();
                            if let Some(ptt_sfx) = sfx_bank_for_ptt.lock().get(SfxId::PttPushed) {
                                audio_mixer_for_ptt
                                    .lock()
                                    .play_oneshot(AudioLane::Sfx, ptt_sfx);
                            }
                            log::info!(
                                "[{}] PTT Pressed: on_ptt_press captured preroll_samples={}",
                                utc_timestamp_ms(),
                                preroll_samples.len()
                            );

                            let previous_active_tx = *active_tx_for_ptt.borrow();
                            let next_active_tx = active_tx_for_slot(channel);
                            if let Err(error) = active_tx_for_ptt.send(next_active_tx) {
                                log::warn!(
                                    "[{}] ActiveTx update failed {:?} -> {:?}: {}",
                                    utc_timestamp_ms(),
                                    previous_active_tx,
                                    next_active_tx,
                                    error
                                );
                            } else {
                                log::info!(
                                    "[{}] ActiveTx: {:?} -> {:?}",
                                    utc_timestamp_ms(),
                                    previous_active_tx,
                                    next_active_tx
                                );
                            }

                            // Resolve context for ALL TX slots (Vosk-first)
                            let (bridge_context, radio_ctx) = match channel {
                                PttTxSlot::TX1 | PttTxSlot::TX2 => {
                                    let radio_index = match channel {
                                        PttTxSlot::TX1 => 0usize,
                                        _ => 1,
                                    };
                                    let rctx = {
                                        let model = world_model_for_ptt.read().await;
                                        model.resolve_radio_context(radio_index)
                                    };
                                    let bridge_ctx = PttChannelContext {
                                        channel,
                                        radio_name: rctx.radio_name.clone(),
                                        frequency_mhz: rctx.frequency_mhz,
                                        recipient: rctx.recipient.clone(),
                                        recipient_category: rctx.recipient_category.clone(),
                                        recipient_type: RecipientType::Radio,
                                    };
                                    (bridge_ctx, Some(rctx))
                                }
                                PttTxSlot::TX3 => {
                                    use naval_aviation_core::world_model::RadioContext;
                                    let ics_ctx = RadioContext {
                                        radio_index: 0,
                                        radio_name: None,
                                        frequency_mhz: None,
                                        player_callsign: None,
                                        recipient: Some("Ground Crew".to_string()),
                                        recipient_category: Some("Crew".to_string()),
                                        recipients_on_frequency: vec![
                                            ("Ground Crew".to_string(), "Crew".to_string()),
                                        ],
                                    };
                                    (create_stub_channel_context(channel), Some(ics_ctx))
                                }
                                PttTxSlot::TX4 => {
                                    use naval_aviation_core::world_model::RadioContext;
                                    let sys_ctx = RadioContext {
                                        radio_index: 0,
                                        radio_name: None,
                                        frequency_mhz: None,
                                        player_callsign: None,
                                        recipient: Some("Jarvis".to_string()),
                                        recipient_category: Some("System".to_string()),
                                        recipients_on_frequency: vec![
                                            ("Jarvis".to_string(), "System".to_string()),
                                        ],
                                    };
                                    (create_stub_channel_context(channel), Some(sys_ctx))
                                }
                            };
                            let has_listener = match (&bridge_context.recipient_type, &radio_ctx) {
                                (RecipientType::Radio, Some(rctx)) => rctx.has_listener(),
                                _ => has_listener_stub(&bridge_context),
                            };
                            log::info!(
                                "[{}] PTT Pressed: context resolved channel={:?} listener={}",
                                utc_timestamp_ms(),
                                channel,
                                has_listener
                            );

                            if !has_listener {
                                overlay_bridge::emit_overlay(
                                    &app_for_ptt,
                                    "No listener on this frequency",
                                    Some(3000),
                                );
                                log::warn!(
                                    "[{}] PTT Pressed: no listener on frequency, skipping stream start",
                                    utc_timestamp_ms()
                                );
                                continue;
                            }

                            // Start Vosk session for all channels that have a radio context.
                            if let Some(ref rctx) = radio_ctx {
                                let press_outcome = speech_handle_for_ptt.press(rctx.clone()).await;
                                match press_outcome {
                                    PttPressOutcome::SessionStarted { recipient_class } => {
                                        log::info!(
                                            "[{}] Vosk session started class={recipient_class}",
                                            utc_timestamp_ms()
                                        );
                                    }
                                    PttPressOutcome::UnmappedCategory { category } => {
                                        log::debug!(
                                            "[{}] Vosk skipped: unmapped category {category:?}",
                                            utc_timestamp_ms()
                                        );
                                    }
                                    PttPressOutcome::Error(e) => {
                                        log::warn!(
                                            "[{}] Vosk start failed: {e}",
                                            utc_timestamp_ms()
                                        );
                                    }
                                }
                            }

                            // Feed preroll samples to Vosk so early speech is not lost
                            if radio_ctx.is_some() && !preroll_samples.is_empty() {
                                let _ = speech_handle_for_ptt.push_audio_chunk_24k(&preroll_samples);
                            }

                            // Start audio capture producer (feeds Vosk via chunk_observer)
                            {
                                let mut client = bridge_events.lock().await;
                                client.start_capture();
                            }

                            // Background WS connect (non-blocking, optional for agent fallback path)
                            let should_connect = {
                                let mut client = bridge_events.lock().await;
                                if client.is_connected_and_alive() {
                                    false
                                } else {
                                    client.mark_disconnected();
                                    true
                                }
                            };

                            if should_connect {
                                log::info!("[Bridge] Not connected — initiating background connection to ws://localhost:8080/audio");
                                let bridge_for_ws = bridge_events.clone();
                                tokio::spawn(async move {
                                    match BridgeClient::connect_ws("ws://localhost:8080/audio").await {
                                        Ok((control_tx, audio_tx, writer_handle)) => {
                                            let mut client = bridge_for_ws.lock().await;
                                            if client.is_connected_and_alive() {
                                                writer_handle.abort();
                                            } else {
                                                client.install_writer(control_tx, audio_tx, writer_handle);
                                            }
                                        }
                                        Err(e) => log::warn!("[Bridge] Background WS connect failed: {e}"),
                                    }
                                });
                            }

                            // Optionally send WS start command if already connected (non-blocking)
                            {
                                let mut client = bridge_events.lock().await;
                                if client.is_connected_and_alive() {
                                    match client.prepare_start_audio_streaming(
                                        Some(bridge_context),
                                        preroll,
                                        ptt_start_ms,
                                    ) {
                                        Ok((control_tx, command)) => {
                                            if let Err(error) = control_tx.try_send(command) {
                                                client.mark_disconnected();
                                                log::warn!(
                                                    "[{}] BridgeClient: start_audio_streaming send failed: {}",
                                                    utc_timestamp_ms(),
                                                    error
                                                );
                                            } else {
                                                log::info!(
                                                    "[{}] PTT Pressed: WS streaming started",
                                                    utc_timestamp_ms()
                                                );
                                            }
                                        }
                                        Err(error) => {
                                            log::debug!(
                                                "[{}] BridgeClient: WS not ready, Vosk-only mode: {}",
                                                utc_timestamp_ms(),
                                                error
                                            );
                                        }
                                    }
                                }
                            }
                        }
                        PttEvent::Released(channel) => {
                            log::info!(
                                "[{}] PTT Released: begin channel={:?}",
                                utc_timestamp_ms(),
                                channel
                            );

                            let remaining_samples = {
                                let mut client = bridge_events.lock().await;
                                let samples = client.stop_capture();
                                client.send_final_frame(&samples);
                                samples
                            };

                            if !remaining_samples.is_empty() {
                                let _ = speech_handle_for_ptt.push_audio_chunk_24k(&remaining_samples);
                            }

                            // Resolve release context for all TX slots
                            let release_ctx = match channel {
                                PttTxSlot::TX1 | PttTxSlot::TX2 => {
                                    let radio_index = match channel {
                                        PttTxSlot::TX1 => 0usize,
                                        _ => 1,
                                    };
                                    let model = world_model_for_ptt.read().await;
                                    let rctx = model.resolve_radio_context(radio_index);
                                    let vctx = model.validation_context();
                                    drop(model);
                                    Some((rctx, vctx))
                                }
                                PttTxSlot::TX3 => {
                                    use naval_aviation_core::world_model::RadioContext;
                                    let ics_ctx = RadioContext {
                                        radio_index: 0,
                                        radio_name: None,
                                        frequency_mhz: None,
                                        player_callsign: None,
                                        recipient: Some("Ground Crew".to_string()),
                                        recipient_category: Some("Crew".to_string()),
                                        recipients_on_frequency: vec![
                                            ("Ground Crew".to_string(), "Crew".to_string()),
                                        ],
                                    };
                                    let model = world_model_for_ptt.read().await;
                                    let vctx = model.validation_context();
                                    drop(model);
                                    Some((ics_ctx, vctx))
                                }
                                PttTxSlot::TX4 => {
                                    // SystemAgent: skip Vosk recognition, fallback handled by orchestrator
                                    None
                                }
                            };

                            if let Some((radio_ctx, validation_ctx)) = release_ctx {
                                let result = speech_handle_for_ptt.release().await;
                                match &result {
                                    RecognitionResult::Dispatched { intent_id, .. }
                                    | RecognitionResult::DispatchedWithParameter { intent_id, .. }
                                    | RecognitionResult::DispatchedStructured { intent_id, .. } => {
                                        let mut payload = serde_json::Map::new();
                                        let mut skip_dispatch = false;
                                        if let Some(recipient) = radio_ctx.recipient.as_ref() {
                                            payload.insert("recipient".to_string(), json!(recipient));
                                        }

                                        match &result {
                                            RecognitionResult::DispatchedWithParameter { parameter, .. } => {
                                                payload.insert("parameter".to_string(), json!(parameter));
                                            }
                                            RecognitionResult::DispatchedStructured { resolved_class, command, .. } => {
                                                let structured_payload =
                                                    build_structured_payload(&radio_ctx, *resolved_class, command);
                                                if structured_payload.recipient_ambiguous
                                                    && radio_ctx.recipients_on_frequency.len() > 1
                                                {
                                                    log::info!(
                                                        "[{}] Vosk structured recipient ambiguous; routing to fallback",
                                                        utc_timestamp_ms()
                                                    );
                                                    skip_dispatch = true;
                                                }
                                                payload.extend(structured_payload.payload);
                                            }
                                            _ => {}
                                        }

                                        if !skip_dispatch {
                                            let request = ToolRequest {
                                                version: CONTRACT_VERSION.to_string(),
                                                intent: intent_id.clone(),
                                                payload: if payload.is_empty() {
                                                    None
                                                } else {
                                                    Some(serde_json::Value::Object(payload))
                                                },
                                                context_id: "cli".to_string(),
                                                trace_id: None,
                                                timestamp: None,
                                            };

                                            let mut runtime = core_runtime_for_ptt.write().await;
                                            let response = runtime.process_tool_request(&validation_ctx, request);
                                            drop(runtime);

                                            if response.executed {
                                                log::info!(
                                                    "[{}] Vosk dispatched: {intent_id}",
                                                    utc_timestamp_ms()
                                                );
                                            } else {
                                                log::warn!(
                                                    "[{}] Vosk blocked: {intent_id} ({:?})",
                                                    utc_timestamp_ms(),
                                                    response.blocked_reason
                                                );
                                            }
                                        } else {
                                            log::info!(
                                                "[{}] Vosk structured dispatch skipped due to ambiguous recipient",
                                                utc_timestamp_ms()
                                            );
                                        }
                                    }
                                    RecognitionResult::Fallback => {
                                        log::info!(
                                            "[{}] Vosk fallback triggered",
                                            utc_timestamp_ms()
                                        );
                                    }
                                    RecognitionResult::Error(msg) => {
                                        log::warn!(
                                            "[{}] Vosk error: {msg}",
                                            utc_timestamp_ms()
                                        );
                                    }
                                }
                            }

                            let previous_active_tx = *active_tx_for_ptt.borrow();
                            if let Err(error) = active_tx_for_ptt.send(ActiveTx::None) {
                                log::warn!(
                                    "[{}] ActiveTx update failed {:?} -> {:?}: {}",
                                    utc_timestamp_ms(),
                                    previous_active_tx,
                                    ActiveTx::None,
                                    error
                                );
                            } else {
                                log::info!(
                                    "[{}] ActiveTx: {:?} -> {:?}",
                                    utc_timestamp_ms(),
                                    previous_active_tx,
                                    ActiveTx::None
                                );
                            }

                            log::info!(
                                "[{}] BridgeClient: stop_capture + final_frame complete",
                                utc_timestamp_ms()
                            );
                        }
                    }
                }
            });

            let joystick_stop = Arc::new(AtomicBool::new(false));
            start_joystick_listener(ptt_handler.clone(), joystick_stop);

            // Subscribe to transcript events and emit to Tauri frontend
            let mut transcript_rx = transcript_tx.subscribe();
            let app_for_transcript = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while let Ok(event) = transcript_rx.recv().await {
                    #[derive(Clone, serde::Serialize)]
                    struct TranscriptPayload {
                        text: String,
                        speaker: String,
                        is_final: bool,
                        timestamp: u64,
                    }
                    
                    let payload = TranscriptPayload {
                        text: event.text,
                        speaker: event.speaker.unwrap_or_else(|| "Unknown".to_string()),
                        is_final: event.is_final.unwrap_or(false),
                        timestamp: event.timestamp,
                    };
                    
                    if let Err(e) = app_for_transcript.emit("transcript-event", payload) {
                        eprintln!("[Tauri] Failed to emit transcript event: {}", e);
                    }
                }
            });

            // Subscribe to agent status events and emit to Tauri frontend
            let mut agent_status_rx = agent_status_tx.subscribe();
            let app_for_status = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while let Ok(state) = agent_status_rx.recv().await {
                    #[derive(Clone, serde::Serialize)]
                    struct AgentStatusPayload {
                        state: String,
                    }
                    
                    let payload = AgentStatusPayload { state };
                    
                    if let Err(e) = app_for_status.emit("agent-status", payload) {
                        eprintln!("[Tauri] Failed to emit agent-status event: {}", e);
                    }
                }
            });

            app.manage(AppState {
                process_manager,
                shutdown_tx,
                audio_capture,
                audio_mixer,
                sfx_bank,
                ptt_handler,
                bridge_client,
                _core_runtime: core_runtime,
                world_model,
                agent_connected,
                speech_handle,
                intent_catalog: catalog_for_state,
                session_owner: session_owner.clone(),
                test_session_generation: Arc::new(AtomicU64::new(0)),
                workspace_path: workspace_path_for_state,
            });
            app.manage(PreviewProcess(Mutex::new(None)));

            let state = app.state::<AppState>();
            let _ = state.bridge_client.clone();

            // On Linux: handle tray setup with fallback for environments without system tray
            #[cfg(target_os = "linux")]
            {
                let force_visible = platform::is_wsl();

                let tray_functional = if force_visible {
                    // WSL: D-Bus env var may exist but the socket is often
                    // non-functional, so the system tray never renders.
                    // Always show the window instead.
                    let _ = setup_tray(app.handle()); // best-effort, ignore result
                    false
                } else {
                    match setup_tray(app.handle()) {
                        Ok(()) => {
                            // Tray object created, but check if D-Bus is available
                            // (tray won't be visible without a D-Bus session bus)
                            platform::is_tray_functional(
                                std::env::var("DBUS_SESSION_BUS_ADDRESS").ok().as_deref()
                            )
                        }
                        Err(e) => {
                            eprintln!("Tray setup failed: {e}, falling back to visible window");
                            false
                        }
                    }
                };

                if !tray_functional {
                    if let Some(window) = app.get_webview_window("main") {
                        let _ = window.show();
                        let _ = window.set_focus();
                    }
                }
            }

            // On Windows: tray always works, keep existing behavior
            #[cfg(windows)]
            setup_tray(app.handle())?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            settings::get_settings,
            settings::save_settings,
            launch_preview,
            launch_preview_config,
            stop_preview,
            update_vr_preview,
            audio::devices::get_input_devices,
            audio::devices::get_output_devices,
            show_window,
            hide_window,
            start_core,
            stop_core,
            start_agent,
            stop_agent,
            restart_agent,
            get_process_status,
            detect_dcs_paths,
            start_audio_capture,
            stop_audio_capture,
            get_audio_capture_status,
            get_audio_input_level,
            set_output_device,
            set_lane_volume,
            play_voice_sample,
            get_ptt_state,
            get_ptt_slot_info,
            set_ptt_binding,
            start_ptt_listening,
            stop_ptt_listening,
            poll_captured_binding,
            simulate_ptt,
            run_ptt_smoke,
            get_core_health,
            get_app_mode,
            get_core_state,
            env_config::get_env_value,
            env_config::set_env_value,
            env_config::get_all_env_values,
            env_config::get_all_config_keys,
            list_recipient_classes,
            list_intents_for_class,
            start_test_recognition,
            stop_test_recognition,
            list_wav_fixtures,
            test_recognition_with_wav,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    let shutdown_guard = Arc::clone(&speech_shutdown_started);
    app.run(move |app_handle, event| {
        if !matches!(event, RunEvent::ExitRequested { .. } | RunEvent::Exit) {
            return;
        }

        if shutdown_guard.swap(true, Ordering::SeqCst) {
            return;
        }

        let state = app_handle.state::<AppState>();
        if let Err(error) = state.shutdown_tx.send(()) {
            log::warn!("[shutdown] failed to signal core shutdown: {error}");
        }
        let speech_handle = Arc::clone(&state.speech_handle);

        tauri::async_runtime::block_on(async move {
            speech_handle.shutdown().await;
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn make_binding(device_name: &str, button_code: u32) -> PttBinding {
        PttBinding {
            button: ptt::JoystickButton {
                device_uuid: Some(format!("{}-uuid", device_name)),
                device_name: device_name.to_string(),
                button_code,
            },
            display_name: format!("{} Button {}", device_name, button_code),
        }
    }

    #[test]
    fn test_ptt_binding_save_reload_round_trip() {
        let mut settings = settings::Settings {
            version: 3,
            ..Default::default()
        };
        let binding = make_binding("Warthog", 5);

        apply_ptt_binding_to_settings(&mut settings, PttTxSlot::TX1, Some(binding.clone()));

        let json = serde_json::to_string(&settings).unwrap();
        let reloaded_settings: settings::Settings = serde_json::from_str(&json).unwrap();

        let handler = PttHandler::new();
        load_saved_ptt_bindings_into_handler(&handler, &reloaded_settings);

        let loaded = handler.get_binding(PttTxSlot::TX1).unwrap();
        assert_eq!(loaded.button.device_uuid, binding.button.device_uuid);
        assert_eq!(loaded.button.device_name, binding.button.device_name);
        assert_eq!(loaded.button.button_code, binding.button.button_code);
        assert_eq!(loaded.display_name, binding.display_name);
    }

    #[test]
    fn test_ptt_binding_clear_removes_hashmap_entry() {
        let mut settings = settings::Settings {
            version: 3,
            ..Default::default()
        };

        apply_ptt_binding_to_settings(
            &mut settings,
            PttTxSlot::TX2,
            Some(make_binding("Warthog", 3)),
        );
        assert!(settings.ptt.bindings.contains_key(&PttTxSlot::TX2));

        apply_ptt_binding_to_settings(&mut settings, PttTxSlot::TX2, None);

        assert!(!settings.ptt.bindings.contains_key(&PttTxSlot::TX2));
    }
    const TEST_OPUS: &[u8] = include_bytes!("tests/fixtures/test_voice_sample.opus");

    #[test]
    fn test_decode_valid_ogg_opus_returns_pcm16_bytes() {
        let decoded = decode_ogg_opus_pcm16_mono_48khz(Cursor::new(TEST_OPUS)).unwrap();
        assert!(!decoded.is_empty());
        assert_eq!(decoded.len() % 2, 0);
    }

    #[test]
    fn test_decode_invalid_ogg_opus_returns_descriptive_error() {
        let error = decode_ogg_opus_pcm16_mono_48khz(Cursor::new([0xFF, 0xFF, 0xFF])).unwrap_err();
        assert!(error.contains("Opus") || error.contains("invalid") || error.contains("Invalid"));
    }

    #[test]
    fn test_resolve_voice_path_returns_error_for_nonexistent_id() {
        let error = resolve_voice_path("DefinitelyNonExistentVoiceId").unwrap_err();
        assert!(error.contains("not found"));
    }

}
