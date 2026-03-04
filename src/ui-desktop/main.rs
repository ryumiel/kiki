// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod bridge;
mod commands;
mod env_config;
mod overlay_bridge;
mod platform;
mod ptt;
mod settings;
mod supervisor;
mod ux_events;
mod wiring;

use audio::{AudioCapture, AudioLane, AudioMixer, SfxBank};
use bridge::stream::BridgeClient;
use naval_aviation_core::{
    intents::catalog::IntentCatalog,
    runtime::AudioPlaybackSink,
    speech::{actor::SpeechHandle, RecipientClass},
    world_model::WorldModel,
    CoreRuntime,
};
use parking_lot::Mutex;
use ptt::{PttBinding, PttHandler, PttTxSlot};
use settings::PttBindingConfig;
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use supervisor::ProcessManager;
use tauri::{
    menu::{MenuBuilder, MenuItemBuilder},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, RunEvent,
};
use tokio::sync::{broadcast, Mutex as TokioMutex, RwLock};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SessionOwner {
    Idle,
    #[allow(dead_code)] // Reserved for future PTT event loop guard integration
    Ptt(PttTxSlot),
    Test(RecipientClass),
}

pub(crate) struct MixerHandle {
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

pub(crate) struct AppState {
    pub(crate) process_manager: Arc<ProcessManager>,
    pub(crate) shutdown_tx: broadcast::Sender<()>,
    pub(crate) audio_capture: Arc<AudioCapture>,
    pub(crate) audio_mixer: Arc<Mutex<AudioMixer>>,
    pub(crate) sfx_bank: Arc<Mutex<SfxBank>>,
    pub(crate) ptt_handler: Arc<PttHandler>,
    // Ownership anchor — the bridge client Arc is shared into the PTT event
    // loop; keeping it here ensures the allocation lives for the app lifetime.
    #[allow(dead_code)]
    pub(crate) bridge_client: Arc<TokioMutex<BridgeClient>>,
    // Ownership anchors — closures hold their own Arc clones; these keep the
    // original allocations alive for the lifetime of the app.
    pub(crate) core_runtime: Arc<RwLock<CoreRuntime>>,
    pub(crate) world_model: Arc<RwLock<WorldModel>>,
    pub(crate) agent_connected: Arc<AtomicBool>,
    pub(crate) speech_handle: Arc<SpeechHandle>,
    pub(crate) intent_catalog: Arc<IntentCatalog>,
    pub(crate) session_owner: Arc<Mutex<SessionOwner>>,
    /// Monotonically increasing counter — each test session gets a unique generation.
    /// Old audio producers compare their generation and exit if stale.
    pub(crate) test_session_generation: Arc<AtomicU64>,
    /// Workspace root directory for resolving test fixtures and other resources.
    pub(crate) workspace_path: PathBuf,
}

#[cfg(windows)]
pub(crate) struct VrHandleState(pub(crate) Arc<jarvis_vr::VrOverlayHandle>);

pub(crate) struct PreviewProcess(pub(crate) Mutex<Option<std::process::Child>>);

pub(crate) fn resolve_sfx_dir() -> PathBuf {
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

pub(crate) fn apply_ptt_binding_to_settings(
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
                commands::process::show_window(app.clone());
            }
            "hide" => {
                commands::process::hide_window(app.clone());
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

fn main() {
    naval_aviation_core::logging::init_logging();
    let speech_shutdown_started = Arc::new(AtomicBool::new(false));

    // Create a tokio runtime context so `Handle::current()` works inside
    // Tauri's `setup` callback, which runs on the main thread outside any
    // async executor.  The guard keeps the context active for the app lifetime.
    let rt = tokio::runtime::Runtime::new().expect("Failed to create tokio runtime");
    let _rt_guard = rt.enter();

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

            let rt = tokio::runtime::Handle::current();
            let wiring = wiring::RuntimeWiring::new(rt)
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            wiring
                .wire_tauri(app)
                .map_err(|e| std::io::Error::other(e.to_string()))?;

            // On Linux: handle tray setup with fallback for environments without system tray
            #[cfg(target_os = "linux")]
            {
                let force_visible = platform::is_wsl();

                let tray_functional = if force_visible {
                    let _ = setup_tray(app.handle());
                    false
                } else {
                    match setup_tray(app.handle()) {
                        Ok(()) => {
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

            #[cfg(windows)]
            setup_tray(app.handle())?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            settings::get_settings,
            settings::save_settings,
            commands::vr::launch_preview,
            commands::vr::stop_preview,
            commands::vr::update_vr_preview,
            commands::vr::list_vr_profiles,
            commands::vr::get_active_vr_profile,
            commands::vr::apply_vr_profile,
            commands::vr::get_vr_health,
            audio::devices::get_input_devices,
            audio::devices::get_output_devices,
            commands::process::show_window,
            commands::process::hide_window,
            commands::process::start_core,
            commands::process::stop_core,
            commands::process::start_agent,
            commands::process::stop_agent,
            commands::process::restart_agent,
            commands::process::get_process_status,
            commands::status::detect_dcs_paths,
            commands::audio::start_audio_capture,
            commands::audio::stop_audio_capture,
            commands::audio::get_audio_capture_status,
            commands::audio::get_audio_input_level,
            commands::audio::set_output_device,
            commands::audio::set_lane_volume,
            commands::audio::play_voice_sample,
            commands::ptt::get_ptt_state,
            commands::ptt::get_ptt_slot_info,
            commands::ptt::set_ptt_binding,
            commands::ptt::start_ptt_listening,
            commands::ptt::stop_ptt_listening,
            commands::ptt::poll_captured_binding,
            commands::ptt::simulate_ptt,
            commands::ptt::run_ptt_smoke,
            commands::status::get_core_health,
            commands::status::get_app_mode,
            commands::status::get_core_state,
            env_config::get_env_value,
            env_config::set_env_value,
            env_config::get_all_env_values,
            env_config::get_all_config_keys,
            commands::session_events::get_session_events,
            commands::test_recognition::list_recipient_classes,
            commands::test_recognition::list_intents_for_class,
            commands::test_recognition::list_capabilities,
            commands::test_recognition::start_test_recognition,
            commands::test_recognition::stop_test_recognition,
            commands::test_recognition::list_wav_fixtures,
            commands::test_recognition::test_recognition_with_wav,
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
    use audio::codec::decode_ogg_opus_pcm16_mono_48khz;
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
}
