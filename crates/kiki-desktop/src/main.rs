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
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct NativeTokenObservation {
    integrity_rid: Option<u32>,
    elevated: Option<bool>,
}

#[cfg(all(debug_assertions, windows))]
const TOKEN_LABEL_MAX_BYTES: usize = 4096;

#[cfg(all(debug_assertions, windows))]
fn bounded_token_label_size(bytes: u32) -> Option<usize> {
    let bytes = usize::try_from(bytes).ok()?;
    (std::mem::size_of::<windows::Win32::Security::TOKEN_MANDATORY_LABEL>()..=TOKEN_LABEL_MAX_BYTES)
        .contains(&bytes)
        .then_some(bytes)
}

#[cfg(all(debug_assertions, windows))]
fn decode_token_integrity(storage: &[usize], bytes: usize) -> Option<u32> {
    use windows::Win32::Security::TOKEN_MANDATORY_LABEL;
    if bytes > std::mem::size_of_val(storage)
        || bounded_token_label_size(u32::try_from(bytes).ok()?).is_none()
    {
        return None;
    }
    // SAFETY: Initialized storage contains a complete label. Copying unaligned
    // avoids assuming alignment beyond the checked bounds.
    let label = unsafe {
        storage
            .as_ptr()
            .cast::<TOKEN_MANDATORY_LABEL>()
            .read_unaligned()
    };
    let offset = (label.Label.Sid.0 as usize).checked_sub(storage.as_ptr() as usize)?;
    if offset < std::mem::size_of::<TOKEN_MANDATORY_LABEL>()
        || offset % std::mem::align_of::<u32>() != 0
    {
        return None;
    }
    // SAFETY: bytes is within initialized storage. Never dereference the SID
    // pointer; validate its offset through slice bounds instead.
    let data = unsafe { std::slice::from_raw_parts(storage.as_ptr().cast::<u8>(), bytes) };
    let sid = data.get(offset..offset.checked_add(12)?)?;
    // Integrity labels have SID form S-1-16-RID: revision 1, one subauthority,
    // and SECURITY_MANDATORY_LABEL_AUTHORITY. Other shapes remain unknown.
    if sid[..8] != [1, 1, 0, 0, 0, 0, 0, 16] {
        return None;
    }
    Some(u32::from_le_bytes(sid[8..12].try_into().ok()?))
}

#[cfg(all(debug_assertions, windows))]
fn decode_token_elevation(
    value: windows::Win32::Security::TOKEN_ELEVATION,
    bytes: u32,
) -> Option<bool> {
    (usize::try_from(bytes).ok()? == std::mem::size_of_val(&value))
        .then_some(value.TokenIsElevated != 0)
}

#[cfg(all(debug_assertions, windows))]
fn native_token_observation_with<H>(
    open: impl FnOnce() -> Option<H>,
    integrity: impl FnOnce(&H) -> Option<u32>,
    elevation: impl FnOnce(&H) -> Option<bool>,
) -> NativeTokenObservation {
    let Some(handle) = open() else {
        return NativeTokenObservation::default();
    };
    NativeTokenObservation {
        integrity_rid: integrity(&handle),
        elevated: elevation(&handle),
    }
}

#[cfg(all(debug_assertions, windows))]
fn current_process_token_observation() -> NativeTokenObservation {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows::Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, HANDLE},
        Security::{
            GetTokenInformation, TokenElevation, TokenIntegrityLevel, TOKEN_ELEVATION, TOKEN_QUERY,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    native_token_observation_with(
        || {
            let mut token = HANDLE::default();
            // SAFETY: Query only this process's primary token. Output is
            // initialized; successful ownership transfers exactly once.
            unsafe {
                OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
                if token.is_invalid() {
                    return None;
                }
                Some(OwnedHandle::from_raw_handle(token.0))
            }
        },
        |token| {
            let handle = HANDLE(token.as_raw_handle());
            let mut required = 0;
            // SAFETY: Null/zero buffer requests size; required is a live DWORD.
            let error =
                unsafe { GetTokenInformation(handle, TokenIntegrityLevel, None, 0, &mut required) }
                    .err()?;
            if error.code() != windows::core::HRESULT::from_win32(ERROR_INSUFFICIENT_BUFFER.0) {
                return None;
            }
            let capacity = bounded_token_label_size(required)?;
            let mut storage = [0usize; TOKEN_LABEL_MAX_BYTES / std::mem::size_of::<usize>()];
            let mut returned = 0;
            // SAFETY: Initialized aligned storage covers the bounded request.
            // OwnedHandle keeps the query-only token alive until decoding ends.
            unsafe {
                GetTokenInformation(
                    handle,
                    TokenIntegrityLevel,
                    Some(storage.as_mut_ptr().cast()),
                    required,
                    &mut returned,
                )
                .ok()?;
            }
            let returned = usize::try_from(returned).ok()?;
            if returned > capacity {
                return None;
            }
            decode_token_integrity(&storage, returned)
        },
        |token| {
            let mut value = TOKEN_ELEVATION::default();
            let mut returned = 0;
            // SAFETY: Typed initialized output and size match TOKEN_ELEVATION;
            // token remains owned and valid. Decode checks returned length.
            unsafe {
                GetTokenInformation(
                    HANDLE(token.as_raw_handle()),
                    TokenElevation,
                    Some((&mut value as *mut TOKEN_ELEVATION).cast()),
                    std::mem::size_of_val(&value) as u32,
                    &mut returned,
                )
                .ok()?;
            }
            decode_token_elevation(value, returned)
        },
    )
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
fn configured_cdp_port(config: &tauri::utils::config::Config) -> Option<u16> {
    let mut ports = config.app.windows.iter().map(|window| {
        let mut switches = window
            .additional_browser_args
            .as_deref()?
            .split_ascii_whitespace()
            .filter(|value| value.starts_with("--remote-debugging-port"));
        let port = selected_cdp_port(switches.next()?)?;
        switches.next().is_none().then_some(port)
    });
    let port = ports.next()??;
    ports.all(|other| other == Some(port)).then_some(port)
}

#[cfg(all(debug_assertions, windows))]
fn native_startup_receipt(
    stage: NativeStartupStage,
    pid: u32,
    configured_cdp: Option<u16>,
    token: Option<NativeTokenObservation>,
    read_env: impl Fn(&str) -> Result<String, std::env::VarError>,
) -> String {
    let configured_cdp =
        configured_cdp.map_or_else(|| "unknown".to_owned(), |port| port.to_string());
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
    let integrity_rid = token
        .and_then(|value| value.integrity_rid)
        .map_or_else(|| "unknown".into(), |rid| rid.to_string());
    let elevated = token
        .and_then(|value| value.elevated)
        .map_or_else(|| "unknown".into(), |value| value.to_string());
    let token_query = if token.is_some() {
        "attempted"
    } else {
        "not-attempted"
    };
    format!(
        "[native-startup] stage={stage} pid={pid} selected_cdp_input={selected_cdp} profile_env={profile_env} configured_api_cdp={configured_cdp} setup_reached={setup_reached} token_query={token_query} integrity_rid={integrity_rid} elevated={elevated}"
    )
}

#[cfg(all(debug_assertions, windows))]
fn emit_native_startup_receipt(
    stage: NativeStartupStage,
    configured_cdp: Option<u16>,
    read_env: impl Fn(&str) -> Result<String, std::env::VarError> + std::panic::UnwindSafe,
    observe_token: impl FnOnce() -> Option<NativeTokenObservation> + std::panic::UnwindSafe,
    emit: impl FnOnce(&str) + std::panic::UnwindSafe,
) {
    // Observation must not turn an otherwise successful startup into a failure.
    let _ = std::panic::catch_unwind(move || {
        let token = observe_token();
        emit(&native_startup_receipt(
            stage,
            std::process::id(),
            configured_cdp,
            token,
            read_env,
        ));
    });
}

#[cfg(all(debug_assertions, windows))]
fn log_native_startup_receipt(stage: NativeStartupStage, config: &tauri::utils::config::Config) {
    emit_native_startup_receipt(
        stage,
        configured_cdp_port(config),
        |key| std::env::var(key),
        || match stage {
            NativeStartupStage::Preconstruction => Some(current_process_token_observation()),
            NativeStartupStage::SetupReached => None,
        },
        |receipt| log::info!("{receipt}"),
    );
}

#[cfg(all(debug_assertions, windows))]
fn configure_debug_webviews(config: &mut tauri::utils::config::Config) {
    for window in &mut config.app.windows {
        window
            .additional_browser_args
            .get_or_insert_with(|| DEBUG_WEBVIEW2_BROWSER_ARGUMENTS.to_owned());
    }
}

fn desktop_context() -> tauri::Context<tauri::Wry> {
    let context = tauri::generate_context!();

    #[cfg(all(debug_assertions, windows))]
    {
        let mut context = context;
        configure_debug_webviews(context.config_mut());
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
            log_native_startup_receipt(NativeStartupStage::SetupReached, app.config());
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
        .build({
            let context = desktop_context();
            #[cfg(all(debug_assertions, windows))]
            log_native_startup_receipt(NativeStartupStage::Preconstruction, context.config());
            context
        })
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
    fn selected_native_config_survives_debug_defaults() {
        let mut config: tauri::utils::config::Config = serde_json::from_value(serde_json::json!({
            "identifier": "com.kiki.desktop",
            "app": {
                "windows": [{
                    "title": "Kiki", "width": 800, "height": 600, "visible": false,
                    "additionalBrowserArgs": "--remote-debugging-port=56380 --disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection"
                }],
                "appDirectoriesOverride": {"localData": r"C:\private\owned-profile"}
            }
        })).unwrap();
        let original = config.clone();
        configure_debug_webviews(&mut config);
        assert_eq!(config, original);
    }

    #[cfg(all(debug_assertions, windows))]
    #[test]
    fn configured_cdp_observation_rejects_ambiguous_or_missing_ports() {
        let mut config = tauri::utils::config::Config::default();
        config.app.windows.push(Default::default());
        for (args, expected) in [
            (None, None),
            (
                Some("--remote-debugging-port=56380 --disable-features=msWebOOUI"),
                Some(56380),
            ),
            (Some("--remote-debugging-port=0"), None),
            (
                Some("--remote-debugging-port=56380 --remote-debugging-port=56380"),
                None,
            ),
            (
                Some("--remote-debugging-port=56380 --remote-debugging-port=1"),
                None,
            ),
            (Some("--remote-debugging-port=56380SECRET"), None),
        ] {
            config.app.windows[0].additional_browser_args = args.map(str::to_owned);
            assert_eq!(configured_cdp_port(&config), expected);
        }
        config.app.windows[0].additional_browser_args =
            Some(DEBUG_WEBVIEW2_BROWSER_ARGUMENTS.into());
        config.app.windows.push(Default::default());
        assert_eq!(configured_cdp_port(&config), None);
        config.app.windows[1].additional_browser_args =
            Some(DEBUG_WEBVIEW2_BROWSER_ARGUMENTS.into());
        assert_eq!(configured_cdp_port(&config), Some(9222));
        config.app.windows.clear();
        assert_eq!(configured_cdp_port(&config), None);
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
            let receipt = native_startup_receipt(stage, 42, Some(54564), None, |key| {
                Ok(match key {
                    "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS" => {
                        "--remote-debugging-port=54564".into()
                    }
                    "WEBVIEW2_USER_DATA_FOLDER" => "C:\\private\\SECRET\nINJECTED".repeat(10000),
                    _ => panic!("unexpected environment key"),
                })
            });
            assert_eq!(receipt, format!("[native-startup] stage={expected_stage} pid=42 selected_cdp_input=54564 profile_env=present configured_api_cdp=54564 setup_reached={reached} token_query=not-attempted integrity_rid=unknown elevated=unknown"));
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
            let receipt = native_startup_receipt(
                NativeStartupStage::Preconstruction,
                42,
                None,
                None,
                |key| {
                    if key == "WEBVIEW2_USER_DATA_FOLDER" {
                        profile.clone()
                    } else {
                        Ok("--remote-debugging-port=54564\nSECRET".into())
                    }
                },
            );
            assert!(receipt.contains("selected_cdp_input=unknown"));
            assert!(receipt.contains(&format!("profile_env={expected} ")));
            assert!(!receipt.contains("SECRET"));
            assert!(receipt.len() <= 1024);
        }
        let receipt =
            native_startup_receipt(NativeStartupStage::SetupReached, 42, None, None, |_| {
                Err(VarError::NotPresent)
            });
        assert!(receipt.contains("selected_cdp_input=unknown"));
    }

    #[cfg(all(debug_assertions, windows))]
    #[test]
    fn native_startup_receipt_observer_failures_do_not_escape() {
        emit_native_startup_receipt(
            NativeStartupStage::Preconstruction,
            None,
            |_| panic!("environment observer failure"),
            || None,
            |_| panic!("must not emit"),
        );
        emit_native_startup_receipt(
            NativeStartupStage::SetupReached,
            None,
            |_| Err(std::env::VarError::NotPresent),
            || None,
            |_| panic!("logger failure"),
        );
    }

    #[cfg(all(debug_assertions, windows))]
    #[test]
    fn native_token_decoder_checks_bounds_and_sid_shape() {
        use windows::Win32::Security::{PSID, TOKEN_MANDATORY_LABEL};
        let mut storage = [0usize; 8];
        let offset = std::mem::size_of::<TOKEN_MANDATORY_LABEL>();
        let size = offset + 12;
        let mut label = TOKEN_MANDATORY_LABEL::default();
        // SAFETY: Initialized aligned fixture storage fits label and its SID.
        unsafe {
            label.Label.Sid = PSID(storage.as_mut_ptr().cast::<u8>().add(offset).cast());
            storage
                .as_mut_ptr()
                .cast::<TOKEN_MANDATORY_LABEL>()
                .write(label);
            std::ptr::copy_nonoverlapping(
                [1u8, 1, 0, 0, 0, 0, 0, 16, 0, 48, 0, 0].as_ptr(),
                storage.as_mut_ptr().cast::<u8>().add(offset),
                12,
            );
        }
        assert_eq!(decode_token_integrity(&storage, size), Some(0x3000));
        for bytes in [
            0,
            offset - 1,
            size - 1,
            std::mem::size_of_val(&storage) + 1,
            TOKEN_LABEL_MAX_BYTES + 1,
        ] {
            assert_eq!(decode_token_integrity(&storage, bytes), None);
        }
        for (index, invalid) in [(0, 2), (1, 0), (1, 2), (7, 5)] {
            // SAFETY: Only mutate a byte within the initialized fixture SID.
            let byte = unsafe { storage.as_mut_ptr().cast::<u8>().add(offset + index) };
            let original = unsafe { *byte };
            unsafe { *byte = invalid };
            assert_eq!(decode_token_integrity(&storage, size), None);
            unsafe { *byte = original };
        }
        for pointer in [
            0usize,
            storage.as_ptr() as usize,
            storage.as_ptr() as usize - 1,
            storage.as_ptr() as usize + offset + 1,
            usize::MAX,
        ] {
            // SAFETY: Store but never dereference deliberately invalid pointers.
            unsafe {
                (*storage.as_mut_ptr().cast::<TOKEN_MANDATORY_LABEL>())
                    .Label
                    .Sid = PSID(pointer as *mut _)
            };
            assert_eq!(decode_token_integrity(&storage, size), None);
        }
    }

    #[cfg(all(debug_assertions, windows))]
    #[test]
    fn native_token_decoder_checks_sizes_and_elevation_independently() {
        use windows::Win32::Security::TOKEN_ELEVATION;
        assert_eq!(bounded_token_label_size(0), None);
        assert_eq!(
            bounded_token_label_size(TOKEN_LABEL_MAX_BYTES as u32 + 1),
            None
        );
        assert_eq!(
            bounded_token_label_size(TOKEN_LABEL_MAX_BYTES as u32),
            Some(TOKEN_LABEL_MAX_BYTES)
        );
        let bytes = std::mem::size_of::<TOKEN_ELEVATION>() as u32;
        assert_eq!(
            decode_token_elevation(TOKEN_ELEVATION { TokenIsElevated: 0 }, bytes),
            Some(false)
        );
        assert_eq!(
            decode_token_elevation(TOKEN_ELEVATION { TokenIsElevated: 1 }, bytes),
            Some(true)
        );
        assert_eq!(
            decode_token_elevation(TOKEN_ELEVATION { TokenIsElevated: 1 }, bytes - 1),
            None
        );
    }

    #[cfg(all(debug_assertions, windows))]
    #[test]
    fn native_token_observation_releases_handles_on_success_failure_and_unwind() {
        use std::cell::Cell;
        struct Handle<'a>(&'a Cell<usize>);
        impl Drop for Handle<'_> {
            fn drop(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }
        let closed = Cell::new(0);
        for (rid, elevated) in [(Some(0x3000), None), (None, Some(false)), (None, None)] {
            let result =
                native_token_observation_with(|| Some(Handle(&closed)), |_| rid, |_| elevated);
            assert_eq!(
                result,
                NativeTokenObservation {
                    integrity_rid: rid,
                    elevated
                }
            );
        }
        assert_eq!(closed.get(), 3);
        assert_eq!(
            native_token_observation_with(
                || None::<Handle<'_>>,
                |_| panic!("no handle"),
                |_| panic!("no handle")
            ),
            NativeTokenObservation::default()
        );
        assert_eq!(closed.get(), 3);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            native_token_observation_with(
                || Some(Handle(&closed)),
                |_| panic!("observer failure"),
                |_| None,
            )
        }));
        assert!(result.is_err());
        assert_eq!(closed.get(), 4);
    }

    #[cfg(all(debug_assertions, windows))]
    #[test]
    fn native_token_receipt_bounds_unknowns_and_contains_observer_failure() {
        for token in [
            NativeTokenObservation::default(),
            NativeTokenObservation {
                integrity_rid: Some(u32::MAX),
                elevated: Some(false),
            },
        ] {
            let receipt = native_startup_receipt(
                NativeStartupStage::Preconstruction,
                u32::MAX,
                None,
                Some(token),
                |_| Err(std::env::VarError::NotPresent),
            );
            assert!(receipt.contains("token_query=attempted"));
            assert!(receipt.contains(&format!(
                "integrity_rid={}",
                token
                    .integrity_rid
                    .map_or_else(|| "unknown".into(), |rid| rid.to_string())
            )));
            assert!(receipt.contains(&format!(
                "elevated={}",
                token
                    .elevated
                    .map_or_else(|| "unknown".into(), |value| value.to_string())
            )));
            assert!(receipt.len() <= 1024);
        }
        emit_native_startup_receipt(
            NativeStartupStage::Preconstruction,
            None,
            |_| Err(std::env::VarError::NotPresent),
            || panic!("token observer failure"),
            |_| panic!("must not emit"),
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
