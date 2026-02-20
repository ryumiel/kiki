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
    intents::catalog::IntentCatalog,
    runtime::AudioPlaybackSink,
    speech::{
        fallback::{AgentFallbackSender, DEFAULT_AGENT_URL},
        grammar::GrammarManager,
        orchestrator::{FallbackRequest, RecognitionOrchestrator, RecognitionResult},
        RecognitionOutcome, RecognizerBackend, RecipientClass, SessionConfig, SessionHandle,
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
    start_joystick_listener, CapturedBinding, PttBinding, PttChannel, PttEvent, PttHandler,
    PttState,
};
use serde_json::{json, Value};
use settings::PttBindingConfig;
use std::fs::File;
use std::io::{Read, Seek};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;
use supervisor::{ProcessManager, ProcessStatus};
use tauri::{
    menu::{MenuBuilder, MenuItemBuilder},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, State,
};
use tokio::sync::{broadcast, mpsc, watch, Mutex as TokioMutex, RwLock};

#[cfg(feature = "vosk-recognition")]
use naval_aviation_core::speech::worker::VoskInProcess;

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
    core_runtime: Arc<RwLock<CoreRuntime>>,
    world_model: Arc<RwLock<WorldModel>>,
    agent_connected: Arc<AtomicBool>,
    vosk_pipeline: Arc<VoskPipeline>,
}

struct VoskPipeline {
    orchestrator: Arc<Mutex<RecognitionOrchestrator>>,
    grammar_manager: Arc<GrammarManager>,
    radio_session_active: Arc<AtomicBool>,
}

struct NoopBackend;

impl RecognizerBackend for NoopBackend {
    fn start_session(&self, _config: SessionConfig) -> Result<SessionHandle, String> {
        Ok(SessionHandle::new(1))
    }

    fn push_audio(
        &self,
        _session: &SessionHandle,
        _chunk: &naval_aviation_core::speech::AudioChunk,
    ) -> Result<(), String> {
        Ok(())
    }

    fn swap_grammar(&self, _session: &SessionHandle, _grammar_json: &str) -> Result<(), String> {
        Ok(())
    }

    fn partial_result(&self, _session: &SessionHandle) -> Result<String, String> {
        Ok(String::new())
    }

    fn end_session(&self, _session: SessionHandle) -> Result<RecognitionOutcome, String> {
        Ok(RecognitionOutcome::Unknown {
            raw_text: "noop-backend".to_string(),
        })
    }
}

#[cfg(windows)]
struct VrHandleState(Arc<jarvis_vr::VrOverlayHandle>);

struct PreviewProcess(Mutex<Option<std::process::Child>>);

#[cfg(feature = "vosk-recognition")]
fn create_recognizer_backend() -> Box<dyn RecognizerBackend> {
    let model_path = naval_aviation_core::config_registry::resolve_vosk_model_path();
    Box::new(VoskInProcess::new(model_path))
}

#[cfg(not(feature = "vosk-recognition"))]
fn create_recognizer_backend() -> Box<dyn RecognizerBackend> {
    Box::new(NoopBackend)
}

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
    channel: PttChannel,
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

    let tried_paths = candidates
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");

    Err(format!(
        "Voice sample '{voice_id}' not found. Tried: {tried_paths}"
    ))
}

fn load_voice_sample_bytes(voice_id: &str) -> Result<Vec<u8>, String> {
    let voice_path = resolve_voice_path(voice_id)?;
    let file = File::open(&voice_path).map_err(|error| {
        format!(
            "Failed to open voice sample {}: {error}",
            voice_path.display()
        )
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

#[tauri::command]
fn set_ptt_binding(state: State<AppState>, channel: PttChannel, binding: Option<PttBinding>) {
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
fn start_ptt_listening(state: State<AppState>, channel: PttChannel) {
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
fn simulate_ptt(state: State<AppState>, channel: PttChannel, pressed: bool) -> Result<(), String> {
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
fn create_stub_channel_context(channel: PttChannel) -> PttChannelContext {
    match channel {
        PttChannel::Ics => PttChannelContext {
            channel,
            radio_name: None,
            frequency_mhz: None,
            recipient: None,
            recipient_category: None,
            recipient_type: RecipientType::Ics,
        },
        PttChannel::JarvisDirect => PttChannelContext {
            channel,
            radio_name: None,
            frequency_mhz: None,
            recipient: None,
            recipient_category: None,
            recipient_type: RecipientType::JarvisDirect,
        },
        PttChannel::ReservedMp => PttChannelContext {
            channel,
            radio_name: None,
            frequency_mhz: None,
            recipient: None,
            recipient_category: None,
            recipient_type: RecipientType::ReservedMp,
        },
        PttChannel::Radio1 | PttChannel::Radio2 => PttChannelContext {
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
        RecipientType::Ics | RecipientType::JarvisDirect => true,
        RecipientType::Radio => context.recipient.is_some(),
        RecipientType::ReservedMp => false,
    }
}

fn utc_timestamp_ms() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn utc_timestamp_epoch_ms() -> u64 {
    chrono::Utc::now().timestamp_millis() as u64
}

fn active_tx_for_channel(channel: PttChannel) -> ActiveTx {
    match channel {
        PttChannel::Radio1 => ActiveTx::Radio(0),
        PttChannel::Radio2 => ActiveTx::Radio(1),
        PttChannel::Ics => ActiveTx::Ics,
        PttChannel::JarvisDirect | PttChannel::ReservedMp => ActiveTx::None,
    }
}

fn recipient_to_class(context: &PttChannelContext) -> Option<RecipientClass> {
    let category = context.recipient_category.as_deref()?;
    match category {
        "ATC" => Some(RecipientClass::ATC),
        "Carrier" => Some(RecipientClass::Carrier),
        "AWACS" => Some(RecipientClass::AWACS),
        "Tanker" => Some(RecipientClass::Tanker),
        "Wingman" | "Flight" => Some(RecipientClass::Flight),
        "Ground" | "Crew" => Some(RecipientClass::Crew),
        "JTAC" | "Jtac" => Some(RecipientClass::JTAC),
        _ => None,
    }
}

fn resolve_channel_context_from_world_model(
    model: &naval_aviation_core::world_model::WorldModel,
    channel: PttChannel,
) -> PttChannelContext {
    match channel {
        PttChannel::Ics => PttChannelContext {
            channel,
            radio_name: None,
            frequency_mhz: None,
            recipient: None,
            recipient_category: None,
            recipient_type: RecipientType::Ics,
        },
        PttChannel::JarvisDirect => PttChannelContext {
            channel,
            radio_name: None,
            frequency_mhz: None,
            recipient: None,
            recipient_category: None,
            recipient_type: RecipientType::JarvisDirect,
        },
        PttChannel::ReservedMp => PttChannelContext {
            channel,
            radio_name: None,
            frequency_mhz: None,
            recipient: None,
            recipient_category: None,
            recipient_type: RecipientType::ReservedMp,
        },
        PttChannel::Radio1 | PttChannel::Radio2 => {
            let radio_index = match channel {
                PttChannel::Radio1 => 0,
                PttChannel::Radio2 => 1,
                _ => unreachable!(),
            };

            let comms = model.comms.as_ref();
            let radio = comms.and_then(|c| c.radios.get(radio_index));

            let (radio_name, frequency_mhz) = match radio {
                Some(r) => (Some(r.name.clone()), Some(r.frequency_mhz)),
                None => (None, None),
            };

            let recipients = model.resolve_recipients_on_active_freq();
            let recipient = recipients.first().map(|(callsign, _category)| callsign.clone());
            let recipient_category = recipients
                .first()
                .map(|(_callsign, category)| category.clone());

            PttChannelContext {
                channel,
                radio_name,
                frequency_mhz,
                recipient,
                recipient_category,
                recipient_type: RecipientType::Radio,
            }
        }
    }
}

fn main() {
    naval_aviation_core::logging::init_logging();

    #[cfg(all(debug_assertions, windows))]
    unsafe {
        std::env::set_var(
            "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
            "--remote-debugging-port=9222 --disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection",
        );
    }

    tauri::Builder::default()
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

            let process_manager = Arc::new(ProcessManager::new(workspace_path)?);
            let audio_capture = Arc::new(AudioCapture::new());
            let initial_mixer =
                AudioMixer::new(None).expect("Failed to create lane-based audio mixer");
            let initial_sfx_bank = SfxBank::load(&resolve_sfx_dir(), initial_mixer.device_sample_rate())
                .expect("Failed to load sound effect bank");
            let audio_mixer = Arc::new(Mutex::new(initial_mixer));
            let sfx_bank = Arc::new(Mutex::new(initial_sfx_bank));
            let ptt_handler = Arc::new(PttHandler::new());

            let catalog = IntentCatalog::load(Path::new("intent_definitions")).map_err(|error| {
                std::io::Error::other(format!("Failed to load intent catalog: {error}"))
            })?;
            let grammar_manager = Arc::new(GrammarManager::from_catalog(&catalog));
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

            let orchestrator = RecognitionOrchestrator::new(
                Arc::new(catalog),
                create_recognizer_backend(),
                fallback_tx,
                Arc::clone(&grammar_manager),
            );
            let vosk_pipeline = Arc::new(VoskPipeline {
                orchestrator: Arc::new(Mutex::new(orchestrator)),
                grammar_manager,
                radio_session_active: Arc::new(AtomicBool::new(false)),
            });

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
                let vosk_pipeline_for_chunks = vosk_pipeline.clone();
                tauri::async_runtime::block_on(async {
                    let mut client = bridge_client.lock().await;
                    client.set_chunk_observer(Some(Arc::new(move |samples: &[i16]| {
                        if !vosk_pipeline_for_chunks
                            .radio_session_active
                            .load(Ordering::SeqCst)
                        {
                            return;
                        }
                        vosk_pipeline_for_chunks
                            .orchestrator
                            .lock()
                            .on_audio_chunk_24k(samples);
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

            let ptt_events = ptt_handler.get_event_rx();
            let bridge_events = bridge_client.clone();
            let audio_capture_for_ptt = audio_capture.clone();
            let audio_mixer_for_ptt = audio_mixer.clone();
            let sfx_bank_for_ptt = sfx_bank.clone();
            let app_for_ptt = app.handle().clone();
            let world_model_for_ptt = world_model.clone();
            let core_runtime_for_ptt = core_runtime.clone();
            let active_tx_for_ptt = active_tx_tx.clone();
            let vosk_pipeline_for_ptt = vosk_pipeline.clone();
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
                            log::info!(
                                "[{}] PTT Pressed: begin channel={:?}",
                                utc_timestamp_ms(),
                                channel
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
                            let next_active_tx = active_tx_for_channel(channel);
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

                            let context = {
                                let model = world_model_for_ptt.read().await;
                                resolve_channel_context_from_world_model(&model, channel)
                            };
                            log::info!(
                                "[{}] PTT Pressed: context resolved channel={:?} listener={}",
                                utc_timestamp_ms(),
                                channel,
                                has_listener_stub(&context)
                            );
                            
                            if !has_listener_stub(&context) {
                                vosk_pipeline_for_ptt
                                    .radio_session_active
                                    .store(false, Ordering::SeqCst);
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

                            if context.recipient_type == RecipientType::Radio {
                                if let Some(recipient_class) = recipient_to_class(&context) {
                                    let grammar_json = vosk_pipeline_for_ptt
                                        .grammar_manager
                                        .get_grammar_json(recipient_class)
                                        .to_string();
                                    let start_result = vosk_pipeline_for_ptt
                                        .orchestrator
                                        .lock()
                                        .on_ptt_start(recipient_class, grammar_json);
                                    match start_result {
                                        Ok(()) => {
                                            vosk_pipeline_for_ptt
                                                .radio_session_active
                                                .store(true, Ordering::SeqCst);
                                            log::info!(
                                                "[{}] Vosk orchestrator session started class={recipient_class}",
                                                utc_timestamp_ms()
                                            );
                                        }
                                        Err(error) => {
                                            vosk_pipeline_for_ptt
                                                .radio_session_active
                                                .store(false, Ordering::SeqCst);
                                            log::warn!(
                                                "[{}] Vosk orchestrator start failed: {}",
                                                utc_timestamp_ms(),
                                                error
                                            );
                                        }
                                    }
                                } else {
                                    vosk_pipeline_for_ptt
                                        .radio_session_active
                                        .store(false, Ordering::SeqCst);
                                    log::debug!(
                                        "[{}] Vosk orchestrator skipped: unmapped recipient category {:?}",
                                        utc_timestamp_ms(),
                                        context.recipient_category
                                    );
                                }
                            } else {
                                vosk_pipeline_for_ptt
                                    .radio_session_active
                                    .store(false, Ordering::SeqCst);
                            }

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
                                log::info!("[Bridge] Not connected — initiating connection to ws://localhost:8080/audio");
                                let mut new_connection = Some(
                                    match BridgeClient::connect_ws("ws://localhost:8080/audio").await {
                                        Ok(connection) => connection,
                                        Err(error) => {
                                            log::warn!(
                                                "[{}] BridgeClient: connect failed, cannot stream audio: {}",
                                                utc_timestamp_ms(),
                                                error
                                            );
                                            continue;
                                        }
                                    },
                                );

                                let mut client = bridge_events.lock().await;
                                if client.is_connected_and_alive() {
                                    if let Some((_control_tx, _audio_tx, writer_handle)) = new_connection.take() {
                                        writer_handle.abort();
                                        log::info!(
                                            "[{}] BridgeClient: concurrent connection already active; dropped duplicate",
                                            utc_timestamp_ms()
                                        );
                                    }
                                } else if let Some((control_tx, audio_tx, writer_handle)) =
                                    new_connection.take()
                                {
                                    client.install_writer(control_tx, audio_tx, writer_handle);
                                    log::info!(
                                        "[{}] BridgeClient: connection installed",
                                        utc_timestamp_ms()
                                    );
                                }
                            }

                            let start_command = {
                                let mut client = bridge_events.lock().await;
                                match client.prepare_start_audio_streaming(
                                    Some(context),
                                    preroll,
                                    ptt_start_ms,
                                ) {
                                    Ok(command) => command,
                                    Err(error) => {
                                        log::warn!(
                                            "[{}] BridgeClient: prepare start streaming failed: {}",
                                            utc_timestamp_ms(),
                                            error
                                        );
                                        continue;
                                    }
                                }
                            };

                            let (control_tx, command) = start_command;
                            if let Err(error) = control_tx.send(command).await {
                                let mut client = bridge_events.lock().await;
                                client.mark_disconnected();
                                log::warn!(
                                    "[{}] BridgeClient: start_audio_streaming send failed: {}",
                                    utc_timestamp_ms(),
                                    error
                                );
                            } else {
                                log::info!(
                                    "[{}] PTT Pressed: streaming started",
                                    utc_timestamp_ms()
                                );
                            }
                        }
                        PttEvent::Released(channel) => {
                            log::info!(
                                "[{}] PTT Released: begin channel={:?}",
                                utc_timestamp_ms(),
                                channel
                            );

                            let release_context = {
                                let model = world_model_for_ptt.read().await;
                                resolve_channel_context_from_world_model(&model, channel)
                            };

                            if vosk_pipeline_for_ptt
                                .radio_session_active
                                .swap(false, Ordering::SeqCst)
                            {
                                let recognition_result =
                                    vosk_pipeline_for_ptt.orchestrator.lock().on_ptt_release();
                                match recognition_result {
                                    RecognitionResult::Dispatched(intent_id) => {
                                        let request = ToolRequest {
                                            version: CONTRACT_VERSION.to_string(),
                                            intent: intent_id.clone(),
                                            payload: release_context.recipient.as_ref().map(
                                                |recipient| json!({ "recipient": recipient }),
                                            ),
                                            context_id: "cli".to_string(),
                                            trace_id: None,
                                            timestamp: None,
                                        };

                                        let validation_ctx = {
                                            let model = world_model_for_ptt.read().await;
                                            model.validation_context()
                                        };

                                        let response = {
                                            let mut runtime = core_runtime_for_ptt.write().await;
                                            runtime.process_tool_request(&validation_ctx, request)
                                        };

                                        if response.executed {
                                            log::info!(
                                                "[{}] Vosk intent dispatched via tool_bridge: {}",
                                                utc_timestamp_ms(),
                                                intent_id
                                            );
                                        } else {
                                            log::warn!(
                                                "[{}] Vosk intent blocked by tool_bridge: {} ({:?})",
                                                utc_timestamp_ms(),
                                                intent_id,
                                                response.blocked_reason
                                            );
                                        }
                                    }
                                    RecognitionResult::DispatchedWithParameter {
                                        intent_id,
                                        parameter,
                                    } => {
                                        let mut payload = serde_json::Map::new();
                                        if let Some(recipient) = release_context.recipient.as_ref()
                                        {
                                            payload.insert(
                                                "recipient".to_string(),
                                                json!(recipient),
                                            );
                                        }
                                        payload.insert(
                                            "parameter".to_string(),
                                            json!(parameter),
                                        );

                                        let request = ToolRequest {
                                            version: CONTRACT_VERSION.to_string(),
                                            intent: intent_id.clone(),
                                            payload: Some(serde_json::Value::Object(payload)),
                                            context_id: "cli".to_string(),
                                            trace_id: None,
                                            timestamp: None,
                                        };

                                        let validation_ctx = {
                                            let model = world_model_for_ptt.read().await;
                                            model.validation_context()
                                        };

                                        let response = {
                                            let mut runtime = core_runtime_for_ptt.write().await;
                                            runtime.process_tool_request(&validation_ctx, request)
                                        };

                                        if response.executed {
                                            log::info!(
                                                "[{}] Vosk intent dispatched with parameter via tool_bridge: {} (param: {})",
                                                utc_timestamp_ms(),
                                                intent_id,
                                                parameter
                                            );
                                        } else {
                                            log::warn!(
                                                "[{}] Vosk intent with parameter blocked by tool_bridge: {} ({:?})",
                                                utc_timestamp_ms(),
                                                intent_id,
                                                response.blocked_reason
                                            );
                                        }
                                    }
                                    RecognitionResult::Fallback => {
                                        log::info!(
                                            "[{}] Vosk recognition fallback triggered",
                                            utc_timestamp_ms()
                                        );
                                    }
                                    RecognitionResult::DispatchedStructured {
                                        intent_id,
                                        resolved_class,
                                        ..
                                    } => {
                                        let request = ToolRequest {
                                            version: CONTRACT_VERSION.to_string(),
                                            intent: intent_id.clone(),
                                            payload: Some(
                                                json!({ "recipient": resolved_class.to_string() }),
                                            ),
                                            context_id: "cli".to_string(),
                                            trace_id: None,
                                            timestamp: None,
                                        };

                                        let validation_ctx = {
                                            let model = world_model_for_ptt.read().await;
                                            model.validation_context()
                                        };

                                        let response = {
                                            let mut runtime = core_runtime_for_ptt.write().await;
                                            runtime.process_tool_request(&validation_ctx, request)
                                        };

                                        if response.executed {
                                            log::info!(
                                                "[{}] Vosk structured intent dispatched: {} (recipient: {})",
                                                utc_timestamp_ms(),
                                                intent_id,
                                                resolved_class
                                            );
                                        } else {
                                            log::warn!(
                                                "[{}] Vosk structured intent blocked: {} ({:?})",
                                                utc_timestamp_ms(),
                                                intent_id,
                                                response.blocked_reason
                                            );
                                        }
                                    }
                                    RecognitionResult::Error(msg) => {
                                        log::warn!(
                                            "[{}] Vosk recognition error: {}",
                                            utc_timestamp_ms(),
                                            msg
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

                            let mut client = bridge_events.lock().await;
                            client.stop_audio_streaming();
                            log::info!(
                                "[{}] BridgeClient: stop_audio_streaming",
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
                core_runtime,
                world_model,
                agent_connected,
                vosk_pipeline,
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
            set_ptt_binding,
            start_ptt_listening,
            stop_ptt_listening,
            poll_captured_binding,
            simulate_ptt,
            get_core_health,
            get_app_mode,
            get_core_state,
            env_config::get_env_value,
            env_config::set_env_value,
            env_config::get_all_env_values,
            env_config::get_all_config_keys,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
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
            version: 2,
            ..Default::default()
        };
        let binding = make_binding("Warthog", 5);

        apply_ptt_binding_to_settings(&mut settings, PttChannel::Radio1, Some(binding.clone()));

        let json = serde_json::to_string(&settings).unwrap();
        let reloaded_settings: settings::Settings = serde_json::from_str(&json).unwrap();

        let handler = PttHandler::new();
        load_saved_ptt_bindings_into_handler(&handler, &reloaded_settings);

        let loaded = handler.get_binding(PttChannel::Radio1).unwrap();
        assert_eq!(loaded.button.device_uuid, binding.button.device_uuid);
        assert_eq!(loaded.button.device_name, binding.button.device_name);
        assert_eq!(loaded.button.button_code, binding.button.button_code);
        assert_eq!(loaded.display_name, binding.display_name);
    }

    #[test]
    fn test_ptt_binding_clear_removes_hashmap_entry() {
        let mut settings = settings::Settings {
            version: 2,
            ..Default::default()
        };

        apply_ptt_binding_to_settings(
            &mut settings,
            PttChannel::Radio2,
            Some(make_binding("Warthog", 3)),
        );
        assert!(settings.ptt.bindings.contains_key(&PttChannel::Radio2));

        apply_ptt_binding_to_settings(&mut settings, PttChannel::Radio2, None);

        assert!(!settings.ptt.bindings.contains_key(&PttChannel::Radio2));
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

    #[test]
    fn test_resolve_channel_context_from_world_model_ics() {
        let model = naval_aviation_core::world_model::WorldModel::default();
        let context = resolve_channel_context_from_world_model(&model, PttChannel::Ics);
        
        assert_eq!(context.channel, PttChannel::Ics);
        assert_eq!(context.recipient_type, RecipientType::Ics);
        assert!(context.radio_name.is_none());
        assert!(context.frequency_mhz.is_none());
        assert!(context.recipient.is_none());
    }

    #[test]
    fn test_resolve_channel_context_from_world_model_radio_no_comms() {
        let model = naval_aviation_core::world_model::WorldModel::default();
        let context = resolve_channel_context_from_world_model(&model, PttChannel::Radio1);
        
        assert_eq!(context.channel, PttChannel::Radio1);
        assert_eq!(context.recipient_type, RecipientType::Radio);
        assert!(context.radio_name.is_none());
        assert!(context.frequency_mhz.is_none());
        assert!(context.recipient.is_none());
    }
}
