// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod audio_status;
mod bootstrap;
mod bridge;
mod client;
#[cfg(target_os = "macos")]
mod client_transport;
mod commands;
mod env_config;
mod error;
mod events;
#[cfg(any(target_os = "macos", test))]
mod media_policy;
#[cfg(any(target_os = "macos", test))]
mod native_client;
#[cfg(any(target_os = "macos", test))]
mod native_media;
#[cfg(all(not(target_os = "macos"), not(test)))]
mod native_media {
    pub(crate) fn available_devices(_: bool) -> Vec<String> {
        Vec::new()
    }

    pub(crate) fn device_names(
        _: &[String],
        _: &[String],
    ) -> std::collections::BTreeMap<String, String> {
        std::collections::BTreeMap::new()
    }
}
mod overlay_bridge;
mod platform;
mod ptt;
mod settings;
mod supervisor;
mod ux_events;
mod wiring;

use audio::{AudioCapture, AudioMixer, MixerHandle, SfxBank};
use bootstrap::{BootstrapState, DeploymentMode};
use bridge::stream::BridgeClient;
use error::DesktopBootstrapError;
use kiki_runtime::ptt::AircraftPttStore;
use kiki_runtime::runtime::CoreRuntime;
use kiki_runtime::IntentCatalog;
use kiki_runtime::SpeechHandle;
use kiki_runtime::WorldModel;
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

pub(crate) use kiki_runtime::SessionOwner;

pub(crate) struct AppState {
    pub(crate) process_manager: Arc<ProcessManager>,
    pub(crate) shutdown_tx: broadcast::Sender<()>,
    pub(crate) audio_capture: Arc<AudioCapture>,
    pub(crate) audio_mixer: Arc<Mutex<AudioMixer>>,
    pub(crate) mixer_handle: Arc<MixerHandle>,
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
    pub(crate) rio_connected: Arc<AtomicBool>,
    pub(crate) speech_handle: Arc<SpeechHandle>,
    pub(crate) intent_catalog: Arc<IntentCatalog>,
    pub(crate) session_owner: Arc<Mutex<SessionOwner>>,
    /// Runtime-captured session directory shared with the EventLogger.
    pub(crate) session_dir: Option<PathBuf>,
    /// Monotonically increasing counter — each test session gets a unique generation.
    /// Old audio producers compare their generation and exit if stale.
    pub(crate) test_session_generation: Arc<AtomicU64>,
    /// Workspace root directory for resolving test fixtures and other resources.
    pub(crate) workspace_path: PathBuf,
    /// Per-aircraft PTT binding store — used by set_ptt_binding to route saves.
    pub(crate) aircraft_ptt_store: Arc<AircraftPttStore>,
}

#[cfg(windows)]
pub(crate) struct VrHandleState(pub(crate) Arc<kiki_vr::VrOverlayHandle>);

pub(crate) struct PreviewProcess(pub(crate) Mutex<Option<std::process::Child>>);

pub(crate) fn apply_ptt_binding_to_settings(
    settings: &mut settings::Settings,
    channel: PttTxSlot,
    binding: Option<PttBinding>,
) {
    match binding {
        Some(binding) => {
            settings.ptt.bindings.insert(
                channel,
                PttBindingConfig {
                    device_uuid: binding.button.device_uuid,
                    device_name: binding.button.device_name,
                    button_code: binding.button.button_code,
                    display_name: binding.display_name,
                },
            );
        }
        None => {
            settings.ptt.bindings.remove(&channel);
        }
    }
}

// Tray setup is wired on Linux and Windows; macOS builds keep it type-checked.
#[allow(dead_code)]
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

fn ensure_tcp_port_available(host: &str, port: u16) -> Result<(), DesktopBootstrapError> {
    match TcpListener::bind((host, port)) {
        Ok(listener) => {
            drop(listener);
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => {
            Err(DesktopBootstrapError::PortInUse {
                host: host.to_string(),
                port,
            })
        }
        Err(source) => Err(DesktopBootstrapError::PortUnavailable {
            host: host.to_string(),
            port,
            source,
        }),
    }
}

fn admit_local_network(
    mode: Option<DeploymentMode>,
    resolve: impl FnOnce() -> kiki_core::config_registry::NetworkConfig,
) -> Result<Option<kiki_core::config_registry::NetworkConfig>, DesktopBootstrapError> {
    if mode != Some(DeploymentMode::LocalRuntime) {
        return Ok(None);
    }
    let network = resolve();
    ensure_tcp_port_available(&network.bind_host, network.ws_port)?;
    ensure_tcp_port_available(&network.bind_host, network.http_port)?;
    Ok(Some(network))
}

#[cfg(all(debug_assertions, windows))]
const DEBUG_WEBVIEW2_BROWSER_ARGUMENTS: &str =
    "--remote-debugging-port=9222 --disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection";

#[cfg(all(debug_assertions, windows))]
#[derive(Clone, Copy)]
enum NativeStartupStage {
    Preconstruction,
    SetupReached,
}

#[cfg(all(debug_assertions, windows))]
fn selected_cdp_port(value: &str) -> Option<u16> {
    let port = value.strip_prefix("--remote-debugging-port=")?;
    if port.is_empty() || port.len() > 5 || !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    port.parse::<u16>().ok().filter(|port| *port != 0)
}

#[cfg(all(debug_assertions, windows))]
fn native_startup_receipt(
    stage: NativeStartupStage,
    read_env: impl Fn(&str) -> Result<String, std::env::VarError>,
) -> String {
    let selected_cdp = read_env("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS")
        .ok()
        .and_then(|value| selected_cdp_port(&value))
        .map_or_else(|| "unknown".to_string(), |port| port.to_string());
    let profile_env = match read_env("WEBVIEW2_USER_DATA_FOLDER") {
        Ok(value) if value.is_empty() => "empty",
        Ok(_) => "present",
        Err(std::env::VarError::NotPresent) => "missing",
        Err(std::env::VarError::NotUnicode(_)) => "unreadable",
    };
    let (stage, setup_reached) = match stage {
        NativeStartupStage::Preconstruction => ("preconstruction", false),
        NativeStartupStage::SetupReached => ("setup-reached", true),
    };
    format!(
        "[native-startup] stage={stage} selected_cdp_input={selected_cdp} profile_env={profile_env} configured_api_cdp=9222 setup_reached={setup_reached}"
    )
}

#[cfg(all(debug_assertions, windows))]
fn emit_native_startup_receipt(
    stage: NativeStartupStage,
    read_env: impl Fn(&str) -> Result<String, std::env::VarError> + std::panic::UnwindSafe,
    emit: impl FnOnce(&str) + std::panic::UnwindSafe,
) {
    // Observation must not turn an otherwise successful startup into a failure.
    let _ = std::panic::catch_unwind(move || emit(&native_startup_receipt(stage, read_env)));
}

#[cfg(all(debug_assertions, windows))]
fn log_native_startup_receipt(stage: NativeStartupStage) {
    emit_native_startup_receipt(
        stage,
        |key| std::env::var(key),
        |receipt| log::info!("{receipt}"),
    );
}

fn desktop_context() -> tauri::Context<tauri::Wry> {
    let context = tauri::generate_context!();

    #[cfg(all(debug_assertions, windows))]
    {
        let mut context = context;
        for window in &mut context.config_mut().app.windows {
            window.additional_browser_args = Some(DEBUG_WEBVIEW2_BROWSER_ARGUMENTS.to_string());
        }
        log_native_startup_receipt(NativeStartupStage::Preconstruction);
        context
    }

    #[cfg(not(all(debug_assertions, windows)))]
    context
}

#[allow(dead_code)]
fn coordinate_shutdown(app: &AppHandle) {
    if let Some(state) = app.try_state::<AppState>() {
        let _ = state.shutdown_tx.send(());
        let _ = state.process_manager.stop_rio();
    }
    if let Some(client) = app.try_state::<client::ClientState>() {
        client.end();
    }
}

fn main() {
    kiki_runtime::logging::init_logging();
    let bootstrap = BootstrapState::load();
    let deployment_mode = bootstrap.mode();
    let client_endpoint = bootstrap.snapshot.lock().config_path.clone();
    let client_endpoint = std::path::Path::new(&client_endpoint)
        .parent()
        .and_then(|p| p.parent())
        .map(client::endpoint)
        .unwrap_or_else(|| "unavailable".into());
    let speech_shutdown_started = Arc::new(AtomicBool::new(false));

    // Create a tokio runtime context so `Handle::current()` works inside
    // Tauri's `setup` callback, which runs on the main thread outside any
    // async executor.  The guard keeps the context active for the app lifetime.
    let rt = tokio::runtime::Runtime::new().expect("Failed to create tokio runtime");
    let _rt_guard = rt.enter();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(bootstrap)
        .setup(move |app| {
            // Configured WebViews have been created; debugger readiness is still unknown.
            #[cfg(all(debug_assertions, windows))]
            log_native_startup_receipt(NativeStartupStage::SetupReached);
            let preflight_network = admit_local_network(
                deployment_mode,
                kiki_core::bootstrap::resolve_network_config,
            )
            .map_err(std::io::Error::from)?;
            if deployment_mode != Some(DeploymentMode::LocalRuntime) {
                if deployment_mode == Some(DeploymentMode::RioClient) {
                    #[cfg(target_os = "macos")]
                    app.manage(client::ClientState::attached(client_endpoint.clone()));
                    #[cfg(not(target_os = "macos"))]
                    app.manage(client::ClientState::unavailable(client_endpoint.clone()));
                }
                if let Some(window) = app.get_webview_window("main") {
                    window.show()?;
                    window.set_focus()?;
                }
                return Ok(());
            }
            // Resolve the single process-scoped NetworkConfig at the edge.
            // Threaded downstream into `RuntimeWiring::new` so every listener
            // and handshake in this process observes the same bind address and
            // ports.
            let preflight_network = preflight_network.expect("local mode has preflight network");

            let rt = tokio::runtime::Handle::current();
            let wiring = kiki_runtime::wiring::RuntimeWiring::new(rt, preflight_network)
                .map_err(DesktopBootstrapError::from)
                .map_err(std::io::Error::from)?;
            wiring::wire_tauri(wiring, app);

            // On Linux: handle tray setup with fallback for environments without system tray
            #[cfg(target_os = "linux")]
            {
                let force_visible = platform::is_wsl();

                let tray_functional = if force_visible {
                    let _ = setup_tray(app.handle());
                    false
                } else {
                    match setup_tray(app.handle()) {
                        Ok(()) => platform::is_tray_functional(
                            std::env::var("DBUS_SESSION_BUS_ADDRESS").ok().as_deref(),
                        ),
                        Err(e) => {
                            log::warn!("Tray setup failed: {e}, falling back to visible window");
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
        .invoke_handler({
            let runtime_handler: fn(tauri::ipc::Invoke) -> bool = tauri::generate_handler![
                bootstrap::get_bootstrap,
                bootstrap::save_deployment_mode,
                client::get_client_snapshot,
                audio_status::get_audio_status,
                client::client_connect,
                client::client_start,
                client::client_end,
                client::client_ptt,
                client::client_select_device,
                settings::get_settings,
                settings::save_settings,
                commands::vr::launch_preview,
                commands::vr::stop_preview,
                commands::vr::update_vr_preview,
                commands::vr::list_vr_profiles,
                commands::vr::get_active_vr_profile,
                commands::vr::apply_vr_profile,
                commands::vr::get_vr_health,
                audio::tauri_commands::get_input_devices,
                audio::tauri_commands::get_output_devices,
                commands::process::show_window,
                commands::process::hide_window,
                commands::process::start_core,
                commands::process::stop_core,
                commands::process::start_rio,
                commands::process::stop_rio,
                commands::process::restart_rio,
                commands::process::get_process_status,
                commands::status::detect_dcs_paths,
                commands::audio::start_audio_capture,
                commands::audio::stop_audio_capture,
                commands::audio::get_audio_capture_status,
                commands::audio::get_audio_input_level,
                commands::audio::set_output_device,
                commands::audio::set_lane_volume,
                commands::audio::play_voice_sample,
                commands::ptt::get_available_aircraft,
                commands::ptt::get_aircraft_tx_slots,
                commands::ptt::get_aircraft_ptt_bindings,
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
                commands::status::get_connectivity,
                commands::status::get_comms,
                commands::status::get_flight_context,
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
                commands::diagnostics::log_frontend_error,
            ];
            move |invoke: tauri::ipc::Invoke| {
                let mode = invoke
                    .message
                    .webview()
                    .app_handle()
                    .state::<BootstrapState>()
                    .mode();
                let command = invoke.message.command();
                let client_only = matches!(
                    command,
                    "get_client_snapshot"
                        | "get_audio_status"
                        | "client_connect"
                        | "client_start"
                        | "client_end"
                        | "client_ptt"
                        | "client_select_device"
                );
                let denied = (mode == Some(DeploymentMode::LocalRuntime) && client_only)
                    || (mode != Some(DeploymentMode::LocalRuntime)
                        && !client::command_allowed(
                            command,
                            mode == Some(DeploymentMode::RioClient),
                        ));
                if denied {
                    invoke.resolver.reject(error::DesktopCommandError::state(
                        error::DesktopErrorCode::CommandUnavailable,
                        format!("{command} is unavailable in this desktop composition"),
                    ));
                    return true;
                }
                runtime_handler(invoke)
            }
        })
        .build(desktop_context())
        .expect("error while building tauri application");

    let shutdown_guard = Arc::clone(&speech_shutdown_started);
    app.run(move |app_handle, event| {
        if !matches!(event, RunEvent::ExitRequested { .. } | RunEvent::Exit) {
            return;
        }

        if shutdown_guard.swap(true, Ordering::SeqCst) {
            return;
        }

        if let Some(client) = app_handle.try_state::<client::ClientState>() {
            client.end();
            client.close_for_restart();
        }
        let Some(state) = app_handle.try_state::<AppState>() else {
            return;
        };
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
        kiki_runtime::settings::restore_ptt_bindings(&handler, &reloaded_settings);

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

    #[test]
    fn client_admission_skips_network_resolution_even_with_occupied_port() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let network = kiki_core::config_registry::NetworkConfig {
            ws_port: port,
            ..Default::default()
        };
        let mut resolved = false;
        assert!(admit_local_network(Some(DeploymentMode::RioClient), || {
            resolved = true;
            network.clone()
        })
        .unwrap()
        .is_none());
        assert!(!resolved);
        assert!(matches!(
            admit_local_network(Some(DeploymentMode::LocalRuntime), || network),
            Err(DesktopBootstrapError::PortInUse { .. })
        ));
    }

    #[cfg(all(debug_assertions, windows))]
    #[test]
    fn debug_context_configures_webview2_remote_debugging_programmatically() {
        let context = desktop_context();

        assert!(!context.config().app.windows.is_empty());
        assert!(context.config().app.windows.iter().all(|window| {
            window.additional_browser_args.as_deref() == Some(DEBUG_WEBVIEW2_BROWSER_ARGUMENTS)
        }));
    }

    #[cfg(all(debug_assertions, windows))]
    #[test]
    fn native_startup_receipt_accepts_only_one_bounded_cdp_switch() {
        for port in [1, 54564, u16::MAX] {
            assert_eq!(
                selected_cdp_port(&format!("--remote-debugging-port={port}")),
                Some(port)
            );
        }
        for value in [
            "",
            "--remote-debugging-port=",
            "--remote-debugging-port=0",
            "--remote-debugging-port=65536",
            "--remote-debugging-port=000001",
            "--remote-debugging-port=-1",
            "--remote-debugging-port=+1",
            "--remote-debugging-port=５４５６４",
            " --remote-debugging-port=54564",
            "--remote-debugging-port=54564 ",
            "--remote-debugging-port=\"54564\"",
            "--remote-debugging-port=9222 --remote-debugging-port=54564",
            "--token=SECRET --remote-debugging-port=54564",
        ] {
            assert_eq!(selected_cdp_port(value), None);
        }
    }

    #[cfg(all(debug_assertions, windows))]
    #[test]
    fn native_startup_receipt_redacts_values_and_reports_stage() {
        for (stage, expected_stage, reached) in [
            (
                NativeStartupStage::Preconstruction,
                "preconstruction",
                false,
            ),
            (NativeStartupStage::SetupReached, "setup-reached", true),
        ] {
            let receipt = native_startup_receipt(stage, |key| {
                Ok(match key {
                    "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS" => {
                        "--remote-debugging-port=54564".into()
                    }
                    "WEBVIEW2_USER_DATA_FOLDER" => "C:\\private\\SECRET\nINJECTED".repeat(10000),
                    _ => panic!("unexpected environment key"),
                })
            });
            assert_eq!(receipt, format!("[native-startup] stage={expected_stage} selected_cdp_input=54564 profile_env=present configured_api_cdp=9222 setup_reached={reached}"));
            assert!(receipt.len() <= 1024);
            assert!(!receipt.contains("SECRET"));
            assert!(!receipt.contains('\n'));
        }
    }

    #[cfg(all(debug_assertions, windows))]
    #[test]
    fn native_startup_receipt_preserves_unknown_and_profile_presence_states() {
        use std::env::VarError;
        for (profile, expected) in [
            (Ok(String::new()), "empty"),
            (Err(VarError::NotPresent), "missing"),
            (Err(VarError::NotUnicode("SECRET".into())), "unreadable"),
        ] {
            let receipt = native_startup_receipt(NativeStartupStage::Preconstruction, |key| {
                if key == "WEBVIEW2_USER_DATA_FOLDER" {
                    profile.clone()
                } else {
                    Ok("--remote-debugging-port=54564\nSECRET".into())
                }
            });
            assert!(receipt.contains("selected_cdp_input=unknown"));
            assert!(receipt.contains(&format!("profile_env={expected} ")));
            assert!(!receipt.contains("SECRET"));
            assert!(receipt.len() <= 1024);
        }
        let receipt = native_startup_receipt(NativeStartupStage::SetupReached, |_| {
            Err(VarError::NotPresent)
        });
        assert!(receipt.contains("selected_cdp_input=unknown"));
    }

    #[cfg(all(debug_assertions, windows))]
    #[test]
    fn native_startup_receipt_observer_failures_do_not_escape() {
        emit_native_startup_receipt(
            NativeStartupStage::Preconstruction,
            |_| panic!("environment observer failure"),
            |_| panic!("must not emit"),
        );
        emit_native_startup_receipt(
            NativeStartupStage::SetupReached,
            |_| Err(std::env::VarError::NotPresent),
            |_| panic!("logger failure"),
        );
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
        let error_text = error.to_string();
        assert!(
            error_text.contains("Opus")
                || error_text.contains("invalid")
                || error_text.contains("Invalid")
        );
    }
}
