// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod audio_status;
mod bootstrap;
#[cfg(test)]
mod bootstrap_file;
mod bridge;
mod client;
mod client_state;
#[cfg(target_os = "macos")]
mod client_transport;
mod commands;
#[cfg(test)]
mod contract_exports;
mod env_config;
mod error;
mod events;
mod frontend_preferences;
#[cfg(windows)]
mod integration_cli;
#[cfg(target_os = "macos")]
mod macos_quit;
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

use audio::{AudioCapture, AudioMixer};
use bootstrap::{ApplicationRole, BootstrapState, DeploymentMode};
use bridge::stream::BridgeClient;
use kiki_runtime::application::{
    integration::{IntegrationAdmission, IntegrationHost},
    DesktopApplication, HeadlessRetirement,
};
use kiki_runtime::audio::DesktopAudioLifecycle;
use kiki_runtime::ptt::AircraftPttStore;
use kiki_runtime::runtime::CoreRuntime;
use kiki_runtime::IntentCatalog;
use kiki_runtime::SpeechHandle;
use kiki_runtime::WorldModel;
use parking_lot::Mutex;
use ptt::{PttBinding, PttHandler, PttTxSlot};
use settings::PttBindingConfig;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use supervisor::ProcessManager;
use tauri::{
    menu::{MenuBuilder, MenuItemBuilder},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, RunEvent,
};
use tokio::sync::{Mutex as TokioMutex, RwLock};

pub(crate) use kiki_runtime::SessionOwner;

pub(crate) struct AppState {
    wiring: Arc<kiki_runtime::wiring::RuntimeWiring>,
    pub(crate) configuration_owner: Arc<kiki_runtime::configuration::ConfigurationOwner>,
    pub(crate) process_manager: Arc<ProcessManager>,
    pub(crate) audio_capture: Arc<AudioCapture>,
    pub(crate) audio_mixer: Arc<Mutex<AudioMixer>>,
    pub(crate) audio_lifecycle: DesktopAudioLifecycle,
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
    pub(crate) test_recognition_operation: TokioMutex<()>,
    /// Workspace root directory for resolving test fixtures and other resources.
    pub(crate) workspace_path: PathBuf,
    /// Per-aircraft PTT binding store — used by set_ptt_binding to route saves.
    pub(crate) aircraft_ptt_store: Arc<AircraftPttStore>,
}

struct DesktopRuntime {
    application: Arc<DesktopApplication>,
    commands: Mutex<Option<Arc<AppState>>>,
}

impl DesktopRuntime {
    fn command_state(&self) -> Result<Arc<AppState>, error::DesktopCommandError> {
        let mut commands = self.commands.lock();
        let Some(wiring) = self.application.wiring() else {
            *commands = None;
            return Err(error::DesktopCommandError::state(
                error::DesktopErrorCode::CommandUnavailable,
                "Local runtime is unavailable",
            ));
        };
        if !commands
            .as_ref()
            .is_some_and(|state| Arc::ptr_eq(&state.wiring, &wiring))
        {
            *commands = Some(Arc::new(wiring::command_state(wiring)));
        }
        Ok(commands.as_ref().expect("ready command state").clone())
    }
}

pub(crate) struct RuntimeState(Arc<AppState>);

impl std::ops::Deref for RuntimeState {
    type Target = AppState;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<'de, R: tauri::Runtime> tauri::ipc::CommandArg<'de, R> for RuntimeState {
    fn from_command(
        command: tauri::ipc::CommandItem<'de, R>,
    ) -> Result<Self, tauri::ipc::InvokeError> {
        let runtime = command.message.webview_ref().try_state::<DesktopRuntime>();
        runtime
            .ok_or_else(|| {
                error::DesktopCommandError::state(
                    error::DesktopErrorCode::CommandUnavailable,
                    "Local runtime is unavailable",
                )
            })?
            .command_state()
            .map(Self)
            .map_err(Into::into)
    }
}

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

fn handle_presentation_menu(app: &AppHandle, event: tauri::menu::MenuEvent) {
    match event.id.as_ref() {
        "show" => commands::process::show_window(app.clone()),
        "hide" => commands::process::hide_window(app.clone()),
        "quit" => app.exit(0),
        _ => {}
    }
}

#[cfg(windows)]
const INTEGRATION_MENU_LABELS: (&str, &str, &str) = (
    "Show Integration window",
    "Hide Integration window",
    "Quit Integration",
);

#[cfg(windows)]
fn setup_integration_menu(app: &AppHandle) -> tauri::Result<()> {
    let (show, hide, quit) = INTEGRATION_MENU_LABELS;
    let integration = tauri::menu::SubmenuBuilder::new(app, "Integration")
        .text("show", show)
        .text("hide", hide)
        .separator()
        .text("quit", quit)
        .build()?;
    let menu = MenuBuilder::new(app).item(&integration).build()?;
    app.set_menu(menu)?;
    Ok(())
}

// Linux and Windows use the builder's single menu-event handler for the tray;
// Windows also uses it for the independent native window menu.
#[allow(dead_code)]
fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    #[cfg(all(test, windows))]
    if tests::lifecycle_scenario() == Some(tests::LifecycleScenario::TrayUnavailable) {
        return Err(std::io::Error::other("injected tray construction failure").into());
    }
    #[cfg(windows)]
    let (show, hide, quit) = INTEGRATION_MENU_LABELS;
    #[cfg(not(windows))]
    let (show, hide, quit) = ("Show", "Hide", "Quit");
    let show_i = MenuItemBuilder::with_id("show", show).build(app)?;
    let hide_i = MenuItemBuilder::with_id("hide", hide).build(app)?;
    let quit_i = MenuItemBuilder::with_id("quit", quit).build(app)?;

    let menu = MenuBuilder::new(app)
        .items(&[&show_i, &hide_i, &quit_i])
        .build()?;

    let _ = TrayIconBuilder::with_id("tray")
        .icon(app.default_window_icon().unwrap().clone())
        .menu(&menu)
        .show_menu_on_left_click(false)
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
                        commands::process::set_main_visibility(app, false);
                    } else {
                        commands::process::show_main_window(app);
                    }
                }
            }
        })
        .build(app)?;

    Ok(())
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
const PROFILE_PATH_MAX_UTF16: usize = 32_768;

#[cfg(all(debug_assertions, windows))]
#[derive(Clone, Copy, Debug, PartialEq)]
enum NativeProfileAdmission {
    Match,
    Mismatch,
    Unknown,
}

#[cfg(all(debug_assertions, windows))]
fn expected_native_profile(
    config: &tauri::utils::config::Config,
    input: Option<std::ffi::OsString>,
) -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStrExt;
    use tauri::utils::config::AppDirectoriesOverride;

    let AppDirectoriesOverride::Directories(dirs) = config.app.app_directories_override.as_ref()?
    else {
        return None;
    };
    if dirs.config.is_some() || dirs.data.is_some() || dirs.cache.is_some() || dirs.log.is_some() {
        return None;
    }
    let expected = dirs.local_data.as_ref()?;
    let input = std::path::PathBuf::from(input?);
    let valid = |path: &std::path::Path| {
        let units = path
            .as_os_str()
            .encode_wide()
            .take(PROFILE_PATH_MAX_UTF16)
            .collect::<Vec<_>>();
        path.is_absolute() && units.len() < PROFILE_PATH_MAX_UTF16 && !units.contains(&0)
    };
    // Exact native-path equality only: no filesystem lookup or alias expansion.
    (valid(expected) && valid(&input) && expected == &input).then(|| expected.clone())
}

#[cfg(all(debug_assertions, windows))]
/// # Safety
/// On success, getter must keep raw valid through the returned owner until its
/// NUL terminator or PROFILE_PATH_MAX_UTF16 readable units, whichever is first.
unsafe fn native_profile_admission_with<H>(
    expected: Option<&std::path::Path>,
    getter: impl FnOnce(&mut windows_core::PWSTR) -> (bool, H),
) -> NativeProfileAdmission {
    use std::os::windows::ffi::OsStringExt;

    let Some(expected) = expected.filter(|path| path.is_absolute()) else {
        return NativeProfileAdmission::Unknown;
    };
    let mut raw = windows_core::PWSTR::null();
    let (succeeded, _allocation) = getter(&mut raw);
    if !succeeded || raw.is_null() {
        return NativeProfileAdmission::Unknown;
    }
    let mut units = Vec::new();
    for index in 0..PROFILE_PATH_MAX_UTF16 {
        // SAFETY: The caller supplies a valid owned COM string or bounded test buffer.
        let unit = unsafe { raw.as_ptr().add(index).read() };
        if unit == 0 {
            let actual = std::path::PathBuf::from(std::ffi::OsString::from_wide(&units));
            return if units.is_empty() || !actual.is_absolute() {
                NativeProfileAdmission::Unknown
            } else if actual == expected {
                NativeProfileAdmission::Match
            } else {
                NativeProfileAdmission::Mismatch
            };
        }
        units.push(unit);
    }
    NativeProfileAdmission::Unknown
}

#[cfg(all(debug_assertions, windows))]
fn emit_native_profile_receipt(
    port: Option<u16>,
    observe: impl FnOnce() -> NativeProfileAdmission + std::panic::UnwindSafe,
    emit: impl FnOnce(&str) + std::panic::UnwindSafe,
) {
    let admission = match std::panic::catch_unwind(observe) {
        Ok(NativeProfileAdmission::Match) => "match",
        Ok(NativeProfileAdmission::Mismatch) => "mismatch",
        Ok(NativeProfileAdmission::Unknown) | Err(_) => "unknown",
    };
    let port = port.map_or_else(|| "unknown".to_owned(), |port| port.to_string());
    let receipt = format!(
        "[native-profile] pid={} configured_api_cdp={port} admission={admission}",
        std::process::id(),
    );
    let _ = std::panic::catch_unwind(|| emit(&receipt));
}

#[cfg(all(debug_assertions, windows))]
fn schedule_native_profile_receipt(app: &tauri::App) {
    // This existing harness marker gates observation; it grants no resource authority.
    if std::env::var_os("KIKI_E2E_FRONTEND_PORT").is_none() {
        return;
    }
    // Read-only observer setup must not make ordinary application startup fail.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let port = configured_cdp_port(app.config());
        let expected = port.and_then(|_| {
            expected_native_profile(app.config(), std::env::var_os("WEBVIEW2_USER_DATA_FOLDER"))
        });
        let Some(window) = app.get_webview_window("main") else {
            return;
        };
        // A missing/undelivered receipt remains unknown; never wait or retry.
        let _ = window.with_webview(move |webview| {
            emit_native_profile_receipt(
                port,
                std::panic::AssertUnwindSafe(move || {
                    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment7;
                    use windows_core::Interface;
                    if expected.is_none() {
                        return NativeProfileAdmission::Unknown;
                    }
                    let Ok(environment) = webview.environment().cast::<ICoreWebView2Environment7>()
                    else {
                        return NativeProfileAdmission::Unknown;
                    };
                    // SAFETY: UserDataFolder returns a valid NUL-terminated COM string.
                    // The matching SDK owner retains it through the bounded read, including
                    // nonnull output on HRESULT failure, and frees it on every return.
                    unsafe {
                        native_profile_admission_with(expected.as_deref(), |raw| {
                            let result = environment.UserDataFolder(raw);
                            let allocation = webview2_com::CoTaskMemPWSTR::from(*raw);
                            (result.is_ok(), allocation)
                        })
                    }
                }),
                |receipt| log::info!("{receipt}"),
            );
        });
    }));
}

#[cfg(all(debug_assertions, windows))]
fn configure_debug_webviews(config: &mut tauri::utils::config::Config) {
    for window in &mut config.app.windows {
        window
            .additional_browser_args
            .get_or_insert_with(|| DEBUG_WEBVIEW2_BROWSER_ARGUMENTS.to_owned());
    }
}

fn desktop_context(role: ApplicationRole) -> tauri::Context<tauri::Wry> {
    let mut context = tauri::tauri_build_context!();
    let (identifier, title) = role.presentation();
    let config = context.config_mut();
    config.identifier = identifier.into();
    config.product_name = Some(title.into());
    for window in &mut config.app.windows {
        window.title = title.into();
    }
    #[cfg(all(debug_assertions, windows))]
    configure_debug_webviews(config);
    context
}

fn close_rio_client(app: &AppHandle) {
    if let Some(client) = app.try_state::<client::ClientState>() {
        client.end();
        client.close_for_restart();
    }
}

#[cfg(target_os = "macos")]
fn retire_frontend_for_exit<T>(
    custody: &Mutex<Option<T>>,
    started: &AtomicBool,
    retire: impl FnOnce(&T) -> bool,
) -> Option<T> {
    if started.swap(true, Ordering::AcqRel) {
        return None;
    }
    let guard = custody.lock().take().expect("primary Frontend custody");
    if retire(&guard) {
        return Some(guard);
    }
    *custody.lock() = Some(guard);
    // A later Quit can join a worker that finished after the bounded wait.
    started.store(false, Ordering::Release);
    None
}

#[cfg(windows)]
fn fence_failed_setup<E>(result: Result<(), E>, fence: impl FnOnce()) -> Result<(), E> {
    if result.is_err() {
        fence();
    }
    result
}

#[cfg(any(windows, target_os = "macos"))]
#[derive(Clone, Copy, Debug)]
enum ShutdownStatus {
    Incomplete,
    Failed,
}

#[cfg(any(windows, target_os = "macos"))]
impl ShutdownStatus {
    fn label(self) -> &'static str {
        match self {
            Self::Incomplete => "Shutdown incomplete",
            Self::Failed => "Shutdown failed",
        }
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn show_shutdown_status(app: &AppHandle, status: ShutdownStatus) {
    let message = format!("Kiki — {}", status.label());
    #[cfg(windows)]
    if let Some(tray) = app.tray_by_id("tray") {
        if let Err(error) = tray.set_tooltip(Some(message.as_str())) {
            log::warn!("[shutdown] Failed to update tray status: {error}");
        }
    }
    if let Some(window) = app.get_webview_window("main") {
        if let Err(error) = window.set_title(&message) {
            log::warn!("[shutdown] Failed to update window status: {error}");
        }
    }
    commands::process::show_window(app.clone());
}

#[cfg(windows)]
#[derive(Debug, thiserror::Error)]
#[error("{stage}: {detail}")]
struct ReadyStartupError {
    stage: &'static str,
    detail: String,
}

#[cfg(windows)]
fn show_startup_error_if_unattended(error: &(dyn std::error::Error + 'static)) {
    use std::ffi::c_void;
    use windows::{
        core::w,
        Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK},
    };
    #[repr(C)]
    struct UserObjectFlags {
        inherit: i32,
        reserved: i32,
        flags: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(which: u32) -> *mut c_void;
        fn GetFileType(handle: *mut c_void) -> u32;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetProcessWindowStation() -> *mut c_void;
        fn GetUserObjectInformationW(
            handle: *mut c_void,
            index: i32,
            info: *mut c_void,
            length: u32,
            needed: *mut u32,
        ) -> i32;
    }
    // SAFETY: native handles are only observed; flags is a properly sized output.
    unsafe {
        let stderr = GetStdHandle((-12i32) as u32);
        if !stderr.is_null() && stderr as isize != -1 && GetFileType(stderr) != 0 {
            return;
        }
        let mut flags = UserObjectFlags {
            inherit: 0,
            reserved: 0,
            flags: 0,
        };
        let station = GetProcessWindowStation();
        if station.is_null()
            || GetUserObjectInformationW(
                station,
                1,
                (&mut flags as *mut UserObjectFlags).cast(),
                std::mem::size_of::<UserObjectFlags>() as u32,
                std::ptr::null_mut(),
            ) == 0
            || flags.flags & 1 == 0
        {
            return;
        }
        let message = if error
            .downcast_ref::<kiki_runtime::application::identity::IdentityError>()
            .is_some()
            || matches!(
                error.downcast_ref::<kiki_runtime::IntegrationAdminError>(),
                Some(kiki_runtime::IntegrationAdminError::Security)
            ) {
            "Local Integration identity or endpoint was refused. With Integration stopped, initialize an absent identity or finish a matching pending identity before launch; also check the protected data root."
        } else if let Some(ready) = error.downcast_ref::<ReadyStartupError>() {
            match ready.stage {
                "WebView" => "Kiki could not create its WebView window. Check that WebView2 is installed and the window profile is accessible, then retry.",
                "Show dispatcher" => "Kiki could not schedule Frontend window activation. Restart Kiki and retry.",
                "Tray" => "Kiki could not create the Integration tray icon. Check that the Windows notification area is available, then retry.",
                "Window menu" => "Kiki could not create the Integration window menu. Check the Windows desktop session, then retry.",
                "Builder" => "Kiki could not build its desktop application. Check WebView2 and the desktop configuration, then retry.",
                _ => "Kiki could not finish starting its runtime. Check the protected data root and runtime configuration, then retry.",
            }
        } else {
            "Kiki startup was refused. Check the protected data root and whether another instance is starting, then retry."
        };
        let text: Vec<u16> = message.encode_utf16().chain(Some(0)).collect();
        let _ = MessageBoxW(
            None,
            windows::core::PCWSTR(text.as_ptr()),
            w!("Kiki startup failed"),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn main() -> std::process::ExitCode {
    #[cfg(windows)]
    if let Some(code) = integration_cli::run_if_requested() {
        return std::process::ExitCode::from(code);
    }
    match run_product() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Kiki startup refused: {error}");
            #[cfg(windows)]
            show_startup_error_if_unattended(error.as_ref());
            std::process::ExitCode::FAILURE
        }
    }
}

async fn admit_product_integration(
    paths: &kiki_core::paths::AppPaths,
    show: impl Fn() -> futures_util::future::BoxFuture<'static, bool> + Send + Sync + 'static,
) -> Result<IntegrationAdmission, Box<dyn std::error::Error>> {
    IntegrationHost::admit(paths, show).await
}

fn run_product() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(all(test, windows))]
    tests::native_child_stage("child-entry");
    #[cfg(all(test, windows))]
    let role = match std::env::var_os("KIKI_TEST_READY_FAILURE").as_deref() {
        Some(stage) if stage == "integration" => ApplicationRole::Integration,
        Some(stage) if stage == "frontend" => ApplicationRole::Frontend,
        _ if tests::lifecycle_scenario().is_some() => ApplicationRole::Integration,
        _ => ApplicationRole::from_target(env!("CARGO_BIN_NAME")).expect("known test role"),
    };
    #[cfg(not(all(test, windows)))]
    let role = ApplicationRole::from_target(env!("CARGO_BIN_NAME"))
        .ok_or("unknown desktop application role")?;
    // Complete synchronous launch admission before entering the runtime for Tauri setup.
    #[cfg(not(all(test, windows)))]
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    #[cfg(all(test, windows))]
    let args: Vec<std::ffi::OsString> = Vec::new();
    #[cfg(windows)]
    if !args.is_empty()
        && !(role == ApplicationRole::Frontend && args == ["--recover-stale-activation"])
    {
        use kiki_runtime::application::identity::{run_stopped_identity_action, IdentityAction};
        let action = match args.as_slice() {
            [flag] if role == ApplicationRole::Integration && flag == "--initialize-identity" => {
                IdentityAction::InitializeLegacy
            }
            [flag]
                if role == ApplicationRole::Integration && flag == "--finish-pending-identity" =>
            {
                IdentityAction::FinishPending
            }
            _ => return Err("unsupported desktop launch arguments".into()),
        };
        let paths = kiki_core::paths::AppPaths::resolve()?;
        run_stopped_identity_action(&paths, action)?;
        return Ok(());
    }
    kiki_runtime::logging::init_logging();
    let runtime = tokio::runtime::Runtime::new()?;
    #[cfg(all(test, windows))]
    tests::native_child_stage("runtime-ready");
    #[cfg(all(test, windows))]
    if std::env::var_os("KIKI_TEST_BLOCK_RUNTIME").is_some() {
        let (started, wait) = std::sync::mpsc::channel();
        runtime.spawn_blocking(move || {
            let _ = started.send(());
            std::thread::sleep(std::time::Duration::from_secs(30));
        });
        wait.recv()?;
    }
    let result = run_product_with_runtime(&runtime, role, args);
    #[cfg(windows)]
    if result.is_err() {
        runtime.shutdown_background();
    }
    result
}

fn run_product_with_runtime(
    runtime: &tokio::runtime::Runtime,
    role: ApplicationRole,
    args: Vec<std::ffi::OsString>,
) -> Result<(), Box<dyn std::error::Error>> {
    use kiki_runtime::application::frontend_activation::{
        claim_or_notify, recover_stale, FrontendActivationAdmission,
    };
    if role == ApplicationRole::Frontend && args == ["--recover-stale-activation"] {
        runtime.block_on(recover_stale())?;
        return Ok(());
    }
    let frontend = if role == ApplicationRole::Frontend {
        match runtime.block_on(claim_or_notify()) {
            FrontendActivationAdmission::Primary(guard) => Some(guard),
            FrontendActivationAdmission::ActivatedExisting => return Ok(()),
            FrontendActivationAdmission::Unproven(error) => return Err(error.into()),
        }
    } else {
        None
    };
    let paths = kiki_core::paths::AppPaths::resolve()?;
    let (show, show_receiver) = tokio::sync::watch::channel(None::<tauri::AppHandle>);
    #[cfg(windows)]
    let exit_observation = Arc::new(integration_cli::ExitObservation::default());
    #[cfg(windows)]
    let controls = integration_cli::dispatcher(show_receiver.clone(), exit_observation.clone());
    let integration = if role == ApplicationRole::Integration {
        let show_request = move || -> futures_util::future::BoxFuture<'static, bool> {
            let mut receiver = show_receiver.clone();
            Box::pin(async move {
                let app = match receiver.wait_for(|app| app.is_some()).await {
                    Ok(app) => app.as_ref().expect("provided app").clone(),
                    Err(_) => return false,
                };
                let (reply, shown) = tokio::sync::oneshot::channel();
                let target = app.clone();
                if app
                    .run_on_main_thread(move || {
                        if !reply.is_closed() {
                            let shown = commands::process::show_main_window(&target)
                                && target
                                    .get_webview_window("main")
                                    .and_then(|window| window.is_visible().ok())
                                    == Some(true);
                            let _ = reply.send(shown);
                        }
                    })
                    .is_err()
                {
                    return false;
                }
                shown.await.unwrap_or(false)
            })
        };
        let admission = runtime.block_on(admit_product_integration(&paths, show_request));
        match admission? {
            IntegrationAdmission::ActivatedExisting => return Ok(()),
            IntegrationAdmission::Primary(host) => {
                #[cfg(windows)]
                host.set_lifecycle_dispatcher(controls);
                Some(Arc::new(host))
            }
        }
    } else {
        None
    };
    let integration_setup = integration.clone();
    let _runtime_context = runtime.enter();
    let bootstrap = BootstrapState::fixed(role, &paths);
    let deployment_mode = Some(role.mode());
    let client_endpoint = client::endpoint(&paths.root);
    #[cfg(any(target_os = "macos", windows))]
    let frontend = Arc::new(Mutex::new(frontend));
    #[cfg(any(target_os = "macos", windows))]
    let frontend_setup = Arc::clone(&frontend);
    #[cfg(windows)]
    let frontend_outer = Arc::clone(&frontend);
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = frontend;
    #[cfg(windows)]
    let setup_failure = Arc::new(Mutex::new(None::<ReadyStartupError>));
    #[cfg(windows)]
    let setup_failure_callback = setup_failure.clone();
    #[cfg(windows)]
    let setup_failure_exit = setup_failure.clone();
    #[cfg(windows)]
    let frontend_quarantine = Arc::new(AtomicBool::new(false));
    #[cfg(windows)]
    let frontend_quarantine_exit = frontend_quarantine.clone();
    #[cfg(windows)]
    let mut context = desktop_context(role);
    #[cfg(all(test, windows))]
    tests::configure_native_child_webviews(context.config_mut());
    #[cfg(windows)]
    let window_configs = context.config().app.windows.clone();
    #[cfg(windows)]
    for config in &mut context.config_mut().app.windows {
        config.create = false;
    }
    #[cfg(windows)]
    let frontend_close = frontend.clone();

    let builder = tauri::Builder::default();
    #[cfg(all(test, windows))]
    let builder = builder.any_thread();
    #[cfg(any(target_os = "macos", windows))]
    let builder = builder.on_window_event(move |window, event| {
        if let tauri::WindowEvent::CloseRequested { api, .. } = event {
            #[cfg(windows)]
            if window.label() == "main"
                && window
                    .try_state::<frontend_preferences::FrontendPreferences>()
                    .is_some()
            {
                api.prevent_close();
                if let Some(guard) = frontend_close.lock().as_ref() {
                    guard.fence();
                }
                window
                    .state::<frontend_preferences::FrontendPreferences>()
                    .fence_settings_for_quit();
                window.state::<client_state::DocumentGate>().close();
                window.app_handle().exit(0);
                return;
            }
            if window.label() == "main" && window.try_state::<DesktopRuntime>().is_some() {
                api.prevent_close();
                if !commands::process::set_main_visibility(window.app_handle(), false) {
                    log::warn!("[window] Failed to hide the Runtime window");
                }
            }
        }
    });

    let app = builder
        .manage(client_state::DocumentGate::default())
        .manage(commands::process::PresentationRevision::default())
        .on_menu_event(handle_presentation_menu)
        .on_page_load(client_state::page_load)
        .on_window_event(client_state::window_event)
        .plugin(tauri_plugin_opener::init())
        .manage(bootstrap)
        .setup(move |app| {
            #[cfg(all(test, windows))]
            tests::native_child_stage("setup-entry");
            #[cfg(windows)]
            let mut setup_stage = "WebView";
            let setup_result: Result<(), Box<dyn std::error::Error>> = (|| {
                #[cfg(all(test, windows))]
                if std::env::var_os("KIKI_TEST_READY_FAILURE").as_deref()
                    == Some(std::ffi::OsStr::new("frontend"))
                {
                    tests::native_child_stage("frontend-failure-injected");
                    return Err(std::io::Error::other("injected pre-window failure").into());
                }
                #[cfg(windows)]
                for config in window_configs.iter().filter(|config| config.create) {
                    #[cfg(all(test, windows))]
                    tests::native_child_stage("webview-build-entry");
                    let window = tauri::WebviewWindowBuilder::from_config(app, config)?;
                    #[cfg(all(test, windows))]
                    // Elevated hosts can ignore WEBVIEW2_* environment overrides.
                    // Use the builder API; this pinned runtime does not propagate
                    // WindowConfig::data_directory into its WebviewAttributes.
                    let window = window.data_directory(paths.root.join("webview"));
                    #[cfg(all(test, windows))]
                    tests::native_child_stage("webview-build-call");
                    window.build()?;
                    #[cfg(all(test, windows))]
                    tests::native_child_stage("webview-ready");
                }
                // Configured WebViews have been created; debugger readiness is still unknown.
                #[cfg(all(debug_assertions, windows))]
                log_native_startup_receipt(NativeStartupStage::SetupReached, app.config());
                #[cfg(all(debug_assertions, windows))]
                schedule_native_profile_receipt(app);
                #[cfg(target_os = "macos")]
                {
                    let handle = app.handle().clone();
                    let visibility = handle.clone();
                    macos_quit::install(
                        move || {
                            log::debug!("[shutdown] AppKit requested Quit");
                            handle.exit(0);
                        },
                        move |visible| {
                            commands::process::application_visibility_changed(&visibility, visible)
                        },
                    )?;
                }
                if deployment_mode != Some(DeploymentMode::LocalRuntime) {
                    if deployment_mode == Some(DeploymentMode::RioClient) {
                        let (preferences, initial) =
                            frontend_preferences::FrontendPreferences::load(paths);
                        app.manage(preferences);
                        #[cfg(target_os = "macos")]
                        app.manage(client::ClientState::attached_with_preferences(
                            client_endpoint.clone(),
                            initial,
                        ));
                        #[cfg(not(target_os = "macos"))]
                        {
                            let _ = (initial.loaded, initial.input, initial.output);
                            app.manage(client::ClientState::unavailable(
                                client_endpoint.display().to_string(),
                            ));
                        }
                    }
                    if app.get_webview_window("main").is_some()
                        && !commands::process::show_main_window(app.handle())
                    {
                        return Err(
                            std::io::Error::other("Frontend window could not be shown").into()
                        );
                    }
                    #[cfg(target_os = "macos")]
                    if let Some(guard) = frontend_setup.lock().as_mut() {
                        let handle = app.handle().clone();
                        if !guard.set_show_dispatcher(move |request| {
                            let app = handle.clone();
                            let _ = handle.run_on_main_thread(move || {
                                request.run(|| commands::process::show_main_window(&app));
                            });
                        }) {
                            return Err(std::io::Error::other(
                                "Frontend Show dispatch unavailable",
                            )
                            .into());
                        }
                    }
                    #[cfg(windows)]
                    {
                        setup_stage = "Show dispatcher";
                    }
                    #[cfg(windows)]
                    if let Some(guard) = frontend_setup.lock().as_mut() {
                        let handle = app.handle().clone();
                        if !guard.set_show_dispatcher(move |request| {
                            let target = handle.clone();
                            handle
                                .run_on_main_thread(move || {
                                    request.run(|| commands::process::show_main_window(&target))
                                })
                                .is_ok()
                        }) {
                            return Err(std::io::Error::other(
                                "Frontend Show dispatch unavailable",
                            )
                            .into());
                        }
                    }
                    return Ok(());
                }
                #[cfg(windows)]
                {
                    setup_stage = "Runtime";
                }
                let application = wiring::start_application(
                    app.handle(),
                    integration_setup.as_deref().expect("admitted Integration"),
                )?;
                app.manage(integration_setup.clone().expect("admitted Integration"));
                show.send_replace(Some(app.handle().clone()));
                app.manage(DesktopRuntime {
                    application,
                    commands: Mutex::new(None),
                });
                app.manage(PreviewProcess(Mutex::new(None)));
                #[cfg(all(test, windows))]
                if std::env::var_os("KIKI_TEST_READY_FAILURE").as_deref()
                    == Some(std::ffi::OsStr::new("integration"))
                {
                    tests::native_child_stage("integration-failure-injected");
                    return Err(
                        std::io::Error::other("injected partial Integration failure").into(),
                    );
                }
                wiring::observe_startup(app.handle().clone());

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
                                log::warn!(
                                    "Tray setup failed: {e}, falling back to visible window"
                                );
                                false
                            }
                        }
                    };

                    if !tray_functional {
                        commands::process::show_main_window(app.handle());
                    }
                }

                #[cfg(windows)]
                {
                    // Duplicate launch can Show this same window even if the
                    // notification area is absent or later loses its icon.
                    setup_stage = "Window menu";
                    setup_integration_menu(app.handle())?;
                    setup_stage = "Tray";
                    if let Err(error) = setup_tray(app.handle()) {
                        log::warn!("Tray unavailable: {error}; using the Integration window menu");
                        if !commands::process::show_main_window(app.handle()) {
                            return Err(error.into());
                        }
                    }
                }
                #[cfg(target_os = "macos")]
                commands::process::show_main_window(app.handle());
                #[cfg(all(test, windows))]
                tests::start_lifecycle_driver(
                    app.handle().clone(),
                    &paths.root.join("lifecycle-ready"),
                )?;
                Ok(())
            })();
            #[cfg(not(windows))]
            {
                setup_result
            }
            #[cfg(windows)]
            {
                let setup_result = fence_failed_setup(setup_result, || {
                    show.send_replace(None);
                    if let Some(host) = integration_setup.as_ref() {
                        drop(host.retire());
                    }
                    if let Some(guard) = frontend_setup.lock().as_ref() {
                        guard.fence();
                    }
                    if let Some(preferences) =
                        app.try_state::<frontend_preferences::FrontendPreferences>()
                    {
                        preferences.fence_settings_for_quit();
                    }
                });
                if let Err(error) = setup_result {
                    *setup_failure_callback.lock() = Some(ReadyStartupError {
                        stage: setup_stage,
                        detail: error.to_string(),
                    });
                    app.handle().exit(1);
                }
                Ok(())
            }
        })
        .invoke_handler({
            let runtime_handler: fn(tauri::ipc::Invoke) -> bool = tauri::generate_handler![
                bootstrap::get_bootstrap,
                bootstrap::save_deployment_mode,
                client::get_client_snapshot,
                client::subscribe_native_state,
                client::read_native_state,
                client::unsubscribe_native_state,
                audio_status::get_audio_status,
                client::client_connect,
                client::client_start,
                client::client_owned_effect,
                client::client_end,
                client::client_ptt,
                client::client_select_device,
                frontend_preferences::get_frontend_selection,
                frontend_preferences::save_frontend_view,
                frontend_preferences::observe_frontend_dcs,
                frontend_preferences::read_frontend_dcs,
                frontend_preferences::stop_frontend_dcs,
                frontend_preferences::open_frontend_settings,
                frontend_preferences::close_frontend_settings,
                frontend_preferences::select_local_integration_target,
                settings::get_settings_presentation_visibility,
                settings::open_settings_session,
                settings::retire_settings_view,
                settings::close_settings_session,
                settings::wait_settings_disconnect,
                settings::settings_action,
                settings::get_settings,
                settings::configuration_read,
                settings::configuration_update,
                settings::configuration_application_state,
                settings::configuration_credential_status,
                settings::configuration_credential_replace,
                settings::configuration_credential_remove,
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
                commands::process::get_rio_preferences,
                commands::process::apply_rio_preferences,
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
                        | "subscribe_native_state"
                        | "read_native_state"
                        | "unsubscribe_native_state"
                        | "get_audio_status"
                        | "client_connect"
                        | "client_start"
                        | "client_owned_effect"
                        | "client_end"
                        | "client_ptt"
                        | "client_select_device"
                        | "get_frontend_selection"
                        | "save_frontend_view"
                        | "observe_frontend_dcs"
                        | "read_frontend_dcs"
                        | "stop_frontend_dcs"
                        | "open_frontend_settings"
                        | "close_frontend_settings"
                        | "select_local_integration_target"
                );
                let denied = (mode == Some(DeploymentMode::LocalRuntime) && client_only)
                    || (mode != Some(DeploymentMode::LocalRuntime)
                        && !client::command_allowed(
                            command,
                            mode == Some(DeploymentMode::RioClient),
                        ));
                let administration_lost = !client_only
                    && command != "show_window"
                    && command != "hide_window"
                    && command != "get_bootstrap"
                    && invoke
                        .message
                        .webview_ref()
                        .try_state::<Arc<IntegrationHost>>()
                        .is_some_and(|host| !host.allows_settings());
                if denied || administration_lost {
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
            #[cfg(not(windows))]
            let context = desktop_context(role);
            #[cfg(all(debug_assertions, windows))]
            log_native_startup_receipt(NativeStartupStage::Preconstruction, context.config());
            context
        });
    #[cfg(windows)]
    let app = match app {
        Ok(app) => app,
        Err(error) => {
            if let Some(guard) = frontend_outer.lock().take() {
                let _ = runtime.block_on(guard.finish());
            }
            if let Some(host) = integration {
                if !matches!(
                    runtime.block_on(tokio::time::timeout(
                        std::time::Duration::from_secs(5),
                        host.retire()
                    )),
                    Ok(true)
                ) {
                    std::mem::forget(host);
                }
            }
            return Err(Box::new(ReadyStartupError {
                stage: "Builder",
                detail: error.to_string(),
            }));
        }
    };
    #[cfg(not(windows))]
    let app = app?;
    #[cfg(all(test, windows))]
    tests::native_child_stage("builder-ready");

    let shutdown_started = Arc::new(AtomicBool::new(false));
    let exit_ready = Arc::new(AtomicBool::new(false));
    let callback = move |app_handle: &tauri::AppHandle, event| {
        if matches!(event, RunEvent::Exit) && !shutdown_started.swap(true, Ordering::AcqRel) {
            close_rio_client(app_handle);
        }
        let RunEvent::ExitRequested { api, code, .. } = event else {
            return;
        };
        #[cfg(all(test, windows))]
        tests::record_lifecycle_exit_request(app_handle);
        #[cfg(windows)]
        let startup_failed = setup_failure_exit.lock().is_some();
        if exit_ready.load(Ordering::Acquire) {
            #[cfg(windows)]
            if startup_failed || code == Some(0) {
                // A service desktop may never paint, even after confirmed retirement.
                // SAFETY: this callback runs on the owning event-loop thread.
                // Retirement has authorized exit; run_return still unwinds and
                // the caller releases custody and reports any saved startup error.
                unsafe {
                    windows::Win32::UI::WindowsAndMessaging::PostQuitMessage(code.unwrap_or(1))
                };
            }
            return;
        }
        let Some(state) = app_handle.try_state::<DesktopRuntime>() else {
            #[cfg(windows)]
            if role == ApplicationRole::Frontend {
                api.prevent_exit();
                if shutdown_started.swap(true, Ordering::AcqRel) {
                    return;
                }
                if let Some(guard) = frontend.lock().as_ref() {
                    guard.fence();
                }
                if let Some(preferences) =
                    app_handle.try_state::<frontend_preferences::FrontendPreferences>()
                {
                    preferences.fence_settings_for_quit();
                    let settings = preferences.settings.clone();
                    let app = app_handle.clone();
                    let exit_ready = exit_ready.clone();
                    let shutdown_started = shutdown_started.clone();
                    let quarantine = frontend_quarantine_exit.clone();
                    app.state::<client_state::DocumentGate>().close();
                    tauri::async_runtime::spawn(async move {
                        let local =
                            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                                if let Some(client) = app.try_state::<client::ClientState>() {
                                    client
                                        .retire_stale(
                                            app.state::<client_state::DocumentGate>().inner(),
                                        )
                                        .await;
                                }
                                let observation = app
                                    .state::<frontend_preferences::FrontendPreferences>()
                                    .wait_for_observation_retirement()
                                    .await;
                                observation && settings.wait_for_local_retirement().await
                            })
                            .await
                            .unwrap_or(false);
                        if local {
                            log::info!(
                                "[shutdown] Frontend Settings and observation retirement confirmed"
                            );
                            exit_ready.store(true, Ordering::Release);
                            app.exit(code.unwrap_or(0));
                        } else if startup_failed {
                            quarantine.store(true, Ordering::Release);
                            exit_ready.store(true, Ordering::Release);
                            app.exit(1);
                        } else {
                            log::error!(
                                "[shutdown] Frontend local retirement unconfirmed; retry Quit"
                            );
                            show_shutdown_status(&app, ShutdownStatus::Incomplete);
                            shutdown_started.store(false, Ordering::Release);
                        }
                    });
                } else {
                    exit_ready.store(true, Ordering::Release);
                    app_handle.exit(code.unwrap_or(1));
                }
                return;
            }
            #[cfg(target_os = "macos")]
            if role == ApplicationRole::Frontend {
                api.prevent_exit();
                let preferences = app_handle.state::<frontend_preferences::FrontendPreferences>();
                preferences.fence_settings_for_quit();
                let settings = preferences.settings.clone();
                if let Some(guard) =
                    retire_frontend_for_exit(&frontend, &shutdown_started, |guard| {
                        guard.fence();
                        close_rio_client(app_handle);
                        let complete = app_handle.state::<client::ClientState>().cleanup_complete();
                        if !complete {
                            log::error!(
                                "[shutdown] Frontend native cleanup unconfirmed; retry Quit"
                            );
                        }
                        complete
                    })
                {
                    let app = app_handle.clone();
                    let exit_ready = exit_ready.clone();
                    let shutdown_started = shutdown_started.clone();
                    let frontend = frontend.clone();
                    app.state::<client_state::DocumentGate>().close();
                    tauri::async_runtime::spawn(async move {
                        app.state::<client::ClientState>()
                            .retire_stale(app.state::<client_state::DocumentGate>().inner())
                            .await;
                        if !settings.wait_for_local_retirement().await {
                            log::error!("[shutdown] Frontend Settings local cleanup unconfirmed; retry Quit");
                            *frontend.lock() = Some(guard);
                            shutdown_started.store(false, Ordering::Release);
                            return;
                        }
                        match guard.finish().await {
                            Ok(()) => {
                                exit_ready.store(true, Ordering::Release);
                                app.exit(code.unwrap_or(0));
                            }
                            Err(error) => log::error!("[shutdown] {error}"),
                        }
                    });
                }
                return;
            }
            #[cfg(windows)]
            if role == ApplicationRole::Integration {
                api.prevent_exit();
                if shutdown_started.swap(true, Ordering::AcqRel) {
                    return;
                }
                let host = integration.clone().expect("admitted Integration");
                let app = app_handle.clone();
                let exit_ready = exit_ready.clone();
                let observation = exit_observation.clone();
                observation.phase(1);
                tauri::async_runtime::spawn(async move {
                    if matches!(
                        tokio::time::timeout(std::time::Duration::from_secs(5), host.retire())
                            .await,
                        Ok(true)
                    ) {
                        if !startup_failed {
                            if let Err(error) = host.publish_retirement() {
                                observation.phase(3);
                                log::error!("[shutdown] retirement publication failed: {error}");
                                exit_ready.store(true, Ordering::Release);
                                app.exit(1);
                                return;
                            }
                            observation.phase(4);
                        }
                        exit_ready.store(true, Ordering::Release);
                        app.exit(code.unwrap_or(1));
                    } else {
                        observation.phase(3);
                        log::error!("[shutdown] Integration startup rollback unconfirmed; retaining custody");
                        std::mem::forget(host);
                        exit_ready.store(true, Ordering::Release);
                        app.exit(1);
                    }
                });
                return;
            }
            if !shutdown_started.swap(true, Ordering::AcqRel) {
                close_rio_client(app_handle);
            }
            return;
        };
        api.prevent_exit();
        if shutdown_started.swap(true, Ordering::AcqRel) {
            return;
        }

        crate::settings::retire_active_view(app_handle);
        let mut quit = state.application.quit();
        state.commands.lock().take();
        close_rio_client(app_handle);
        let app = app_handle.clone();
        let exit_ready = exit_ready.clone();
        let integration = integration.clone().expect("admitted Integration");
        #[cfg(windows)]
        let observation = exit_observation.clone();
        #[cfg(windows)]
        observation.phase(1);
        #[cfg(windows)]
        if startup_failed {
            std::mem::forget(state.application.clone());
        }
        tauri::async_runtime::spawn(async move {
            let administration = integration.retire();
            #[cfg(all(test, windows))]
            let administration = tests::controlled_administration(&app, administration);
            let mut administration = std::pin::pin!(administration);
            let bounded_administration =
                tokio::time::timeout(std::time::Duration::from_secs(5), &mut administration);
            let (runtime, bounded_administration) =
                tokio::join!(quit.wait(), bounded_administration);
            #[cfg(windows)]
            if startup_failed {
                if runtime != HeadlessRetirement::Complete
                    || !matches!(bounded_administration, Ok(true))
                {
                    std::mem::forget(integration.clone());
                }
                exit_ready.store(true, Ordering::Release);
                app.exit(1);
                return;
            }
            if runtime != HeadlessRetirement::Complete
                || !matches!(bounded_administration, Ok(true))
            {
                log::warn!("[shutdown] Desktop retirement unconfirmed");
                #[cfg(windows)]
                observation.phase(2);
                #[cfg(any(windows, target_os = "macos"))]
                show_shutdown_status(&app, ShutdownStatus::Incomplete);
            }

            let (runtime, administration) = tokio::join!(
                async {
                    if runtime == HeadlessRetirement::Complete {
                        runtime
                    } else {
                        quit.wait_for_completion().await
                    }
                },
                async {
                    match bounded_administration {
                        Ok(confirmed) => confirmed,
                        Err(_) => administration.await,
                    }
                }
            );

            if runtime == HeadlessRetirement::Complete && administration {
                log::info!("[shutdown] Desktop retirement confirmed");
                #[cfg(windows)]
                {
                    if let Err(error) = integration.publish_retirement() {
                        observation.phase(3);
                        log::error!("[shutdown] retirement publication failed: {error}");
                        exit_ready.store(true, Ordering::Release);
                        app.exit(1);
                        return;
                    }
                    observation.phase(4);
                }
                exit_ready.store(true, Ordering::Release);
                app.exit(code.unwrap_or(0));
            } else {
                log::error!("[shutdown] Desktop retirement failed");
                #[cfg(windows)]
                observation.phase(3);
                #[cfg(any(windows, target_os = "macos"))]
                show_shutdown_status(&app, ShutdownStatus::Failed);
            }
        });
    };
    #[cfg(windows)]
    {
        #[cfg(test)]
        tests::native_child_stage("event-loop-entry");
        let native_code = app.run_return(callback);
        #[cfg(test)]
        tests::native_child_stage("event-loop-returned");
        if let Some(guard) = frontend_outer.lock().take() {
            if frontend_quarantine.load(Ordering::Acquire) {
                std::mem::forget(guard);
            } else {
                if let Err(error) = runtime.block_on(guard.finish()) {
                    if setup_failure.lock().is_none() {
                        return Err(error.into());
                    }
                    log::error!("[shutdown] Frontend custody retained: {error}");
                }
            }
        }
        if let Some(error) = setup_failure.lock().take() {
            return Err(Box::new(error));
        }
        if role == ApplicationRole::Integration && native_code != 0 {
            return Err(format!("Integration native event loop failed ({native_code})").into());
        }
    }
    #[cfg(not(windows))]
    app.run(callback);
    Ok(())
}

#[cfg(all(test, windows))]
mod windows_native_timeout;

#[cfg(test)]
mod tests {
    use super::*;
    use audio::codec::decode_ogg_opus_pcm16_mono_48khz;
    use std::io::Cursor;

    // Hold across each native scenario so the two parents cannot start WebViews concurrently.
    #[cfg(windows)]
    static NATIVE_SCENARIO: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[cfg(windows)]
    pub(super) fn native_child_stage(stage: &str) {
        if std::env::var_os("KIKI_TEST_READY_FAILURE").is_none() && lifecycle_scenario().is_none() {
            return;
        }
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let elapsed = START.get_or_init(std::time::Instant::now).elapsed();
        eprintln!(
            "[native-test] stage={stage} elapsed_ms={} thread={:x}",
            elapsed.as_millis(),
            // SAFETY: returns the current thread ID without accessing other threads.
            unsafe { windows::Win32::System::Threading::GetCurrentThreadId() }
        );
    }

    #[cfg(windows)]
    struct NativeTestChild {
        process: std::process::Child,
        output: std::path::PathBuf,
        started: std::time::Instant,
    }

    #[cfg(windows)]
    impl NativeTestChild {
        fn spawn(command: &mut std::process::Command, output: std::path::PathBuf) -> Self {
            let file = std::fs::File::create(&output).unwrap();
            // No pipe can fill while the parent polls or remain open in a
            // WebView descendant after the owned child exits.
            command.stdout(file.try_clone().unwrap()).stderr(file);
            let started = std::time::Instant::now();
            Self {
                process: command.spawn().unwrap(),
                output,
                started,
            }
        }

        fn diagnostics(&self) -> String {
            use std::io::{Read, Seek, SeekFrom};
            const LIMIT: u64 = 16 * 1024;
            let mut file = std::fs::File::open(&self.output).unwrap();
            let offset = file.metadata().unwrap().len().saturating_sub(LIMIT);
            file.seek(SeekFrom::Start(offset)).unwrap();
            let mut bytes = Vec::new();
            file.take(LIMIT).read_to_end(&mut bytes).unwrap();
            format!(
                "pid={} elapsed_ms={} truncated={}\n{}",
                self.process.id(),
                self.started.elapsed().as_millis(),
                offset != 0,
                String::from_utf8_lossy(&bytes)
            )
        }

        fn output_contains(&self, text: &str) -> bool {
            use std::io::Read;
            let needle = text.as_bytes();
            if needle.is_empty() {
                return true;
            }
            let mut file = std::fs::File::open(&self.output).unwrap();
            let mut chunk = [0; 4096];
            let mut window = Vec::with_capacity(chunk.len() + needle.len());
            loop {
                let count = file.read(&mut chunk).unwrap();
                if count == 0 {
                    return false;
                }
                window.extend_from_slice(&chunk[..count]);
                if window.windows(needle.len()).any(|part| part == needle) {
                    return true;
                }
                // Preserve matches that straddle reads, without retaining the
                // complete output or restricting assertions to the display tail.
                let consumed = window.len().saturating_sub(needle.len() - 1);
                window.drain(..consumed);
            }
        }

        fn terminate_after_startup_timeout(
            &mut self,
            root: &std::path::Path,
        ) -> std::io::Result<()> {
            let profile = root.join("webview");
            eprintln!(
                "[native-timeout] startup deadline reached pid={} elapsed_ms={}",
                self.process.id(),
                self.started.elapsed().as_millis()
            );
            let diagnostics = self.diagnostics();
            let build_thread = diagnostics.lines().rev().find_map(|line| {
                let (_, thread) = line
                    .strip_prefix("[native-test] stage=webview-build-call ")?
                    .rsplit_once(" thread=")?;
                u32::from_str_radix(thread, 16).ok()
            });
            let snapshot = super::windows_native_timeout::before_terminate(
                &mut self.process,
                &profile,
                build_thread,
            );
            self.terminate()?;
            if let Some(snapshot) = snapshot {
                super::windows_native_timeout::after_terminate(
                    self.process.id(),
                    &profile,
                    &snapshot,
                );
            }
            Ok(())
        }

        fn terminate(&mut self) -> std::io::Result<()> {
            if self.process.try_wait()?.is_none() {
                self.process.kill()?;
            }
            self.process.wait()?;
            Ok(())
        }
    }

    #[cfg(windows)]
    impl Drop for NativeTestChild {
        fn drop(&mut self) {
            if let Err(error) = self.terminate() {
                // Do not wait indefinitely after a failed termination request,
                // or panic a second time while containing a parent failure.
                eprintln!(
                    "native child {} containment failed: {error}",
                    self.process.id()
                );
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn native_output_fixture_child() {
        use std::io::Write;
        use std::os::windows::io::AsHandle;
        match std::env::var("KIKI_TEST_NATIVE_OUTPUT").as_deref() {
            Ok("flood") => {
                // Account for libtest's stdout header in the shared file so the
                // only retirement receipt really straddles a 4096-byte read.
                let prefix = std::fs::File::from(
                    std::io::stderr().as_handle().try_clone_to_owned().unwrap(),
                )
                .metadata()
                .map(|metadata| metadata.len() % 4096)
                .unwrap_or(0) as usize;
                let padding = (4096 + 4090 - prefix) % 4096;
                std::io::stderr().write_all(&vec![b'x'; padding]).unwrap();
                eprintln!("[shutdown] Desktop retirement confirmed");
                std::io::stderr().write_all(&[b'x'; 128 * 1024]).unwrap();
                eprintln!("\n[native-test] stage=output-complete");
            }
            Ok("stdout-flood") => std::io::stdout().write_all(&[b'x'; 128 * 1024]).unwrap(),
            Ok("stall") => {
                eprintln!("[native-test] stage=controlled-stall");
                loop {
                    std::thread::park();
                }
            }
            _ => {}
        }
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn native_child_output_is_bounded_and_early_drop_reaps() {
        use std::os::windows::io::{AsHandle, AsRawHandle};
        use windows::Win32::{
            Foundation::{HANDLE, WAIT_OBJECT_0},
            System::Threading::WaitForSingleObject,
        };
        let temp = tempfile::tempdir().unwrap();
        for mode in ["flood", "stall"] {
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "tests::native_output_fixture_child",
                    "--nocapture",
                ])
                .env("KIKI_TEST_NATIVE_OUTPUT", mode);
            let mut child = NativeTestChild::spawn(&mut command, temp.path().join(mode));
            let handle = child.process.as_handle().try_clone_to_owned().unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let diagnostics = child.diagnostics();
                if mode == "stall" && diagnostics.contains("stage=controlled-stall") {
                    assert!(child.process.try_wait().unwrap().is_none());
                    assert!(diagnostics.contains("truncated=false"));
                    break;
                }
                if let Some(status) = child.process.try_wait().unwrap() {
                    assert_eq!(mode, "flood", "{diagnostics}");
                    assert!(status.success(), "{diagnostics}");
                    let diagnostics = child.diagnostics();
                    assert!(diagnostics.contains("stage=output-complete"));
                    assert!(diagnostics.contains("truncated=true"));
                    assert!(diagnostics.len() < 17 * 1024);
                    assert!(!diagnostics.contains("[shutdown] Desktop retirement confirmed"));
                    assert!(child.output_contains("[shutdown] Desktop retirement confirmed"));
                    let output = std::fs::read_to_string(&child.output).unwrap();
                    assert_eq!(
                        output
                            .find("[shutdown] Desktop retirement confirmed")
                            .unwrap()
                            % 4096,
                        4090
                    );
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "{mode}: {diagnostics}"
                );
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            // Simulate the parent returning early while its owned child is
            // stalled. Keep a handle to prove Drop actually ended that process.
            drop(child);
            // SAFETY: handle owns a live reference to this exact child process.
            assert_eq!(
                unsafe { WaitForSingleObject(HANDLE(handle.as_raw_handle()), 0) },
                WAIT_OBJECT_0
            );
        }
    }

    #[cfg(windows)]
    pub(crate) fn configure_native_child_webviews(config: &mut tauri::utils::config::Config) {
        for window in &mut config.app.windows {
            // These children exercise native lifecycle, not CDP. The ordinary
            // debug port must not become another shared process resource.
            window.additional_browser_args = None;
        }
    }

    #[cfg(windows)]
    #[test]
    fn native_child_webviews_disable_shared_cdp_port() {
        for role in [ApplicationRole::Frontend, ApplicationRole::Integration] {
            let mut context = desktop_context(role);
            configure_native_child_webviews(context.config_mut());
            for window in &context.config().app.windows {
                assert!(window.additional_browser_args.is_none());
            }
        }
    }
    #[cfg(windows)]
    pub(super) use lifecycle::{
        controlled_administration, lifecycle_scenario, record_lifecycle_exit_request,
        start_lifecycle_driver, LifecycleScenario,
    };

    #[cfg(windows)]
    mod lifecycle {
        use super::*;
        use std::net::{SocketAddr, TcpListener};
        use tokio::sync::oneshot;

        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum LifecycleScenario {
            IncompleteThenComplete,
            FailedCleanup,
            TrayUnavailable,
            SessionEnd,
        }

        pub(crate) fn lifecycle_scenario() -> Option<LifecycleScenario> {
            match std::env::var("KIKI_TEST_LIFECYCLE_SCENARIO").ok()?.as_str() {
                "incomplete" => Some(LifecycleScenario::IncompleteThenComplete),
                "failed" => Some(LifecycleScenario::FailedCleanup),
                "tray" => Some(LifecycleScenario::TrayUnavailable),
                "session-end" => Some(LifecycleScenario::SessionEnd),
                _ => panic!("unknown Windows lifecycle test scenario"),
            }
        }

        struct LifecycleProbe {
            scenario: LifecycleScenario,
            requests: AtomicU64,
            continuations: AtomicU64,
            address: Option<SocketAddr>,
            fixture: Mutex<Option<(TcpListener, oneshot::Receiver<bool>)>>,
            release: Mutex<Option<oneshot::Sender<bool>>>,
            quarantine: Mutex<Option<TcpListener>>,
        }

        // Only the test build adds a controlled resource after real administration
        // retirement. The normal continuation owns this same future through its
        // unchanged bounded observation and final completion.
        pub(crate) async fn controlled_administration(
            app: &AppHandle,
            administration: impl std::future::Future<Output = bool>,
        ) -> bool {
            let actual = administration.await;
            let Some(probe) = app.try_state::<Arc<LifecycleProbe>>() else {
                return actual;
            };
            if probe.scenario == LifecycleScenario::TrayUnavailable {
                return actual;
            }
            probe.continuations.fetch_add(1, Ordering::AcqRel);
            let (resource, release) = probe.fixture.lock().take().expect("one retained fixture");
            if release.await.unwrap_or(false) {
                drop(resource);
                assert!(TcpListener::bind(probe.address.unwrap()).is_ok());
                eprintln!("[lifecycle-test] controlled resource retirement confirmed");
                actual
            } else {
                *probe.quarantine.lock() = Some(resource);
                eprintln!("[lifecycle-test] controlled resource retained after failure");
                false
            }
        }

        pub(crate) fn record_lifecycle_exit_request(app: &AppHandle) {
            if let Some(probe) = app.try_state::<Arc<LifecycleProbe>>() {
                probe.requests.fetch_add(1, Ordering::AcqRel);
            }
        }

        async fn on_main_thread<T: Send + 'static>(
            app: &AppHandle,
            action: impl FnOnce(&AppHandle) -> T + Send + 'static,
        ) -> T {
            let (reply, result) = oneshot::channel();
            let target = app.clone();
            app.run_on_main_thread(move || {
                let _ = reply.send(action(&target));
            })
            .unwrap();
            result.await.unwrap()
        }

        #[derive(Debug)]
        struct NativeStatus {
            visible: bool,
            title: String,
            fallback_menu: bool,
            tray: bool,
        }

        async fn native_status(app: &AppHandle) -> NativeStatus {
            on_main_thread(app, |app| {
                let window = app.get_webview_window("main").unwrap();
                let fallback_menu =
                    app.menu()
                        .and_then(|menu| menu.items().ok())
                        .is_some_and(|items| {
                            items.into_iter().any(|item| match item {
                                tauri::menu::MenuItemKind::Submenu(menu) => {
                                    ["show", "hide", "quit"]
                                        .into_iter()
                                        .all(|id| menu.get(id).is_some())
                                }
                                _ => false,
                            })
                        });
                // A hidden service desktop masks IsWindowVisible even after a successful Show.
                // On an interactive desktop keep checking the effective visibility.
                let shown = {
                    use windows::Win32::{
                        Foundation::HWND,
                        UI::WindowsAndMessaging::{
                            GetDesktopWindow, GetWindowLongW, IsWindowVisible, GWL_STYLE,
                            WS_VISIBLE,
                        },
                    };
                    let hwnd = HWND(window.hwnd().unwrap().0);
                    // SAFETY: these read-only queries use the current desktop and our live window.
                    unsafe {
                        if IsWindowVisible(GetDesktopWindow()).as_bool() {
                            window.is_visible().unwrap()
                        } else {
                            GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_VISIBLE.0 != 0
                        }
                    }
                };
                NativeStatus {
                    visible: shown,
                    title: window.title().unwrap(),
                    fallback_menu,
                    tray: app.tray_by_id("tray").is_some(),
                }
            })
            .await
        }

        async fn wait_for_status(app: &AppHandle, expected: ShutdownStatus) {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    let status = native_status(app).await;
                    if status.title.contains(expected.label()) {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("missing user-facing shutdown status: {expected:?}"));
        }

        async fn repeat_quit(app: &AppHandle, probe: &LifecycleProbe, requests: u64) {
            app.exit(0);
            tokio::time::timeout(std::time::Duration::from_secs(1), async {
                while probe.requests.load(Ordering::Acquire) < requests {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("repeated ExitRequested was not delivered");
            assert_eq!(probe.continuations.load(Ordering::Acquire), 1);
            assert_eq!(
                TcpListener::bind(probe.address.unwrap())
                    .unwrap_err()
                    .kind(),
                std::io::ErrorKind::AddrInUse
            );
        }

        pub(crate) fn start_lifecycle_driver(
            app: AppHandle,
            ready: &std::path::Path,
        ) -> std::io::Result<()> {
            let Some(scenario) = lifecycle_scenario() else {
                return Ok(());
            };
            let (fixture, release, address) = if scenario == LifecycleScenario::TrayUnavailable {
                (None, None, None)
            } else {
                let resource = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
                let address = resource.local_addr()?;
                let (release, receiver) = oneshot::channel();
                (Some((resource, receiver)), Some(release), Some(address))
            };
            let probe = Arc::new(LifecycleProbe {
                scenario,
                requests: AtomicU64::new(0),
                continuations: AtomicU64::new(0),
                address,
                fixture: Mutex::new(fixture),
                release: Mutex::new(release),
                quarantine: Mutex::new(None),
            });
            assert!(app.manage(probe.clone()));
            // Separate bounded native construction from the lifecycle scenario,
            // which deliberately includes the production five-second observation.
            native_child_stage("lifecycle-ready");
            std::fs::write(ready, b"ready")?;
            tauri::async_runtime::spawn(async move {
                if scenario == LifecycleScenario::SessionEnd {
                    tokio::time::timeout(std::time::Duration::from_secs(3), async {
                        while probe.continuations.load(Ordering::Acquire) == 0 {
                            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                        }
                    })
                    .await
                    .expect("parent Quit did not reach owned retirement");
                    assert!(probe.fixture.lock().is_none());
                    assert!(TcpListener::bind(probe.address.unwrap()).is_err());
                    on_main_thread(&app, |_| {
                        use windows::Win32::{
                            Foundation::{BOOL, HWND, LPARAM, WPARAM},
                            System::Threading::GetCurrentThreadId,
                            UI::WindowsAndMessaging::{EnumThreadWindows, GetClassNameW, GetWindowThreadProcessId, PostMessageW, WM_ENDSESSION},
                        };
                        unsafe extern "system" fn collect_target(window: HWND, context: LPARAM) -> BOOL {
                            let mut class = [0; 64];
                            // SAFETY: enumeration supplied a window and writable buffer.
                            let length = unsafe { GetClassNameW(window, &mut class) };
                            if length > 0 && String::from_utf16_lossy(&class[..length as usize]) == "Tao Thread Event Target" {
                                // SAFETY: the caller retains this Vec for the synchronous enumeration.
                                unsafe { &mut *(context.0 as *mut Vec<HWND>) }.push(window);
                            }
                            BOOL(1)
                        }
                        // SAFETY: reading this thread's own identity has no preconditions.
                        let thread = unsafe { GetCurrentThreadId() };
                        let mut targets = Vec::<HWND>::new();
                        // SAFETY: enumerate ONLY this child's current UI thread;
                        // context remains exclusively borrowed until it returns.
                        assert!(unsafe { EnumThreadWindows(thread, Some(collect_target), LPARAM((&mut targets as *mut Vec<HWND>) as isize)) }.as_bool());
                        assert_eq!(targets.len(), 1, "one owned Tao event target required");
                        let handle = targets[0];
                        let mut pid = 0;
                        // SAFETY: selected live window and writable process-id output.
                        assert_eq!(unsafe { GetWindowThreadProcessId(handle, Some(&mut pid)) }, thread);
                        assert_eq!(pid, std::process::id());
                        eprintln!("[lifecycle-test] session end before confirmed retirement; owned event target verified");
                        // SAFETY: post ONLY to the identity-checked private child
                        // event target, never broadcast or request OS shutdown.
                        unsafe { PostMessageW(handle, WM_ENDSESSION, WPARAM(1), LPARAM(0)) }
                            .unwrap();
                    })
                    .await;
                    return;
                }
                let status = native_status(&app).await;
                assert!(status.fallback_menu, "fallback menu missing: {status:?}");
                if scenario == LifecycleScenario::TrayUnavailable {
                    assert!(status.visible && !status.tray, "tray fallback: {status:?}");
                    eprintln!(
                        "[lifecycle-test] injected tray failure revealed fallback menu/window"
                    );
                    app.exit(0);
                    return;
                }
                on_main_thread(&app, |app| {
                    assert!(commands::process::set_main_visibility(app, false));
                })
                .await;
                assert!(!native_status(&app).await.visible);
                app.exit(0);
                wait_for_status(&app, ShutdownStatus::Incomplete).await;
                assert!(
                    probe.fixture.lock().is_none(),
                    "continuation must own fixture"
                );
                repeat_quit(&app, &probe, 2).await;
                eprintln!(
                    "[lifecycle-test] hidden incomplete status retained one continuation/resource"
                );
                probe
                    .release
                    .lock()
                    .take()
                    .unwrap()
                    .send(scenario == LifecycleScenario::IncompleteThenComplete)
                    .unwrap();
                if scenario == LifecycleScenario::FailedCleanup {
                    wait_for_status(&app, ShutdownStatus::Failed).await;
                    repeat_quit(&app, &probe, 3).await;
                    assert!(probe.quarantine.lock().is_some());
                    eprintln!("[lifecycle-test] failed status retained custody; test-only process containment follows");
                    // Explicit test teardown of an injected terminal failure is
                    // containment, not successful product Quit.
                    std::process::exit(0);
                }
            });
            Ok(())
        }

        #[test]
        fn actual_lifecycle_fault_child() {
            if lifecycle_scenario().is_none() {
                return;
            }
            match run_product() {
                Ok(()) => std::process::exit(0),
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(1);
                }
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn actual_lifecycle_faults_retain_custody() {
            use kiki_runtime::application::identity::{
                run_stopped_identity_action, IdentityAction,
            };
            for scenario in ["session-end", "incomplete", "failed", "tray"] {
                let _scenario_guard = NATIVE_SCENARIO.lock().await;
                let temp = tempfile::tempdir_in(std::env::var_os("APPDATA").unwrap()).unwrap();
                let root = temp.path().join("Kiki");
                let paths = kiki_core::paths::AppPaths {
                    config: root.join("config"),
                    logs: root.join("logs"),
                    dcs_backups: root.join("backups"),
                    dcs_patcher: root.join("patcher"),
                    runtime: root.join("runtime"),
                    sessions: root.join("sessions"),
                    mode: kiki_core::paths::AppMode::Custom(root.clone()),
                    root: root.clone(),
                };
                run_stopped_identity_action(&paths, IdentityAction::InitializeLegacy).unwrap();
                let listeners: Vec<_> = (0..3)
                    .map(|_| TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap())
                    .collect();
                let ports: Vec<_> = listeners
                    .iter()
                    .map(|listener| listener.local_addr().unwrap().port())
                    .collect();
                let mut command = std::process::Command::new(std::env::current_exe().unwrap());
                command.env_clear();
                for name in [
                    "SystemRoot",
                    "SystemDrive",
                    "WINDIR",
                    "PATH",
                    "PATHEXT",
                    "TEMP",
                    "TMP",
                    "USERPROFILE",
                    "APPDATA",
                    "LOCALAPPDATA",
                ] {
                    if let Some(value) = std::env::var_os(name) {
                        command.env(name, value);
                    }
                }
                command
                    .current_dir(temp.path())
                    .args([
                        "--exact",
                        "tests::lifecycle::actual_lifecycle_fault_child",
                        "--nocapture",
                    ])
                    .env("KIKI_TEST_LIFECYCLE_SCENARIO", scenario)
                    .env("KIKI_DATA_DIR", &root)
                    .env("CORE_BIND_ADDR", "127.0.0.1")
                    .env("CORE_WS_PORT", ports[0].to_string())
                    .env("CORE_HTTP_PORT", ports[1].to_string())
                    .env("CORE_AUDIO_WS_PORT", ports[2].to_string())
                    .env("RUST_LOG", "info");
                drop(listeners);
                let mut child = NativeTestChild::spawn(&mut command, temp.path().join("child.log"));
                let ready = root.join("lifecycle-ready");
                let budget = std::time::Duration::from_secs(12);
                let startup_deadline = std::time::Instant::now() + budget;
                let mut lifecycle_deadline = None;
                let mut waiting_quit = None;
                let status = loop {
                    if let Some(status) = child.process.try_wait().unwrap() {
                        break Some(status);
                    }
                    let now = std::time::Instant::now();
                    if now >= lifecycle_deadline.unwrap_or(startup_deadline) {
                        if lifecycle_deadline.is_none() {
                            child
                                .terminate_after_startup_timeout(&root)
                                .expect("contain lifecycle child");
                        } else {
                            child.terminate().expect("contain lifecycle child");
                        }
                        break None;
                    }
                    if lifecycle_deadline.is_none() && ready.is_file() {
                        lifecycle_deadline = Some(now + budget);
                        if scenario == "session-end" {
                            waiting_quit =
                                Some(crate::integration_cli::quit_wait_for_test(&paths).await);
                        }
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                };
                let diagnostics = child.diagnostics();
                eprintln!("{scenario}: {diagnostics}");
                assert_eq!(
                    status.and_then(|status| status.code()),
                    Some(0),
                    "{scenario}, lifecycle_ready={}: {diagnostics}",
                    ready.is_file(),
                );
                assert!(ready.is_file(), "native driver did not become ready");
                assert!(
                    !temp.path().join("%SystemDrive%").exists(),
                    "{scenario}: native child created an unexpanded Windows cache path"
                );
                assert!(
                    root.join("webview").is_dir(),
                    "private WebView profile missing"
                );
                let expected = match scenario {
                    "incomplete" => "controlled resource retirement confirmed",
                    "failed" => {
                        "failed status retained custody; test-only process containment follows"
                    }
                    "tray" => "injected tray failure revealed fallback menu/window",
                    "session-end" => "session end before confirmed retirement",
                    _ => unreachable!(),
                };
                assert!(diagnostics.contains(expected), "{scenario}: {diagnostics}");
                if scenario == "session-end" {
                    assert!(!child.output_contains("[shutdown] Desktop retirement confirmed"));
                    let result = waiting_quit.expect("parent exercised waiting Quit");
                    assert!(
                        matches!(result, Err((6, ref text)) if text == "Integration exited without confirmed cleanup."),
                        "{result:?}"
                    );
                } else if scenario != "failed" {
                    assert!(
                        diagnostics.contains("[shutdown] Desktop retirement confirmed"),
                        "{scenario}: {diagnostics}"
                    );
                }
            }
        }
    }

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

    #[cfg(windows)]
    #[test]
    fn actual_setup_failure_child() {
        if std::env::var_os("KIKI_TEST_READY_FAILURE").is_none() {
            return;
        }
        match run_product() {
            Ok(()) => std::process::exit(0),
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn actual_setup_failures_exit_and_rebind() {
        use kiki_runtime::application::frontend_activation::{
            claim_or_notify, FrontendActivationAdmission,
        };
        use kiki_runtime::application::identity::{run_stopped_identity_action, IdentityAction};
        let temp = tempfile::tempdir_in(std::env::var_os("APPDATA").unwrap()).unwrap();
        let root = temp.path().join("Kiki");
        let paths = kiki_core::paths::AppPaths {
            config: root.join("config"),
            logs: root.join("logs"),
            dcs_backups: root.join("backups"),
            dcs_patcher: root.join("patcher"),
            runtime: root.join("runtime"),
            sessions: root.join("sessions"),
            mode: kiki_core::paths::AppMode::Custom(root.clone()),
            root: root.clone(),
        };
        for stage in ["frontend", "integration"] {
            let _scenario_guard = NATIVE_SCENARIO.lock().await;
            if stage == "integration" {
                run_stopped_identity_action(&paths, IdentityAction::InitializeLegacy).unwrap();
            }
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "tests::actual_setup_failure_child",
                    "--nocapture",
                ])
                .env("KIKI_TEST_READY_FAILURE", stage)
                .env("KIKI_TEST_BLOCK_RUNTIME", "1")
                .env("KIKI_DATA_DIR", &root)
                .env_remove("WEBVIEW2_USER_DATA_FOLDER");
            let mut child =
                NativeTestChild::spawn(&mut command, temp.path().join(format!("{stage}.log")));
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(12);
            let status = loop {
                if let Some(status) = child.process.try_wait().unwrap() {
                    break status;
                }
                if std::time::Instant::now() >= deadline {
                    child
                        .terminate_after_startup_timeout(&root)
                        .expect("contain setup-failure child");
                    panic!(
                        "{stage}: setup failure did not exit: {}",
                        child.diagnostics()
                    );
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            };
            let error = child.diagnostics();
            eprintln!("{stage}: {error}");
            assert_eq!(status.code(), Some(1), "{stage}: {error}");
            assert!(
                error.contains(if stage == "frontend" {
                    "injected pre-window failure"
                } else {
                    "injected partial Integration failure"
                }),
                "unexpected failure: {error}"
            );
            if stage == "integration" {
                assert!(
                    root.join("webview").is_dir(),
                    "private WebView profile missing"
                );
            }
            if stage == "frontend" {
                let FrontendActivationAdmission::Primary(guard) = claim_or_notify().await else {
                    panic!("Frontend custody not rebound")
                };
                guard.finish().await.unwrap();
            } else {
                let IntegrationAdmission::Primary(host) =
                    IntegrationHost::admit(&paths, || Box::pin(async { false }))
                        .await
                        .unwrap()
                else {
                    panic!("Integration custody not rebound")
                };
                assert!(host.retire().await);
            }
        }
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn product_admission_preserves_all_temporary_settings_capabilities() {
        use kiki_core::paths::{AppMode, AppPaths};
        use kiki_runtime::application::identity::{run_stopped_identity_action, IdentityAction};
        use kiki_runtime::application::settings_session::{
            SettingsAction, SettingsChoiceCategory, SettingsOutcome, TemporarySettingsKind,
        };
        let temp = tempfile::tempdir_in(std::env::var_os("APPDATA").unwrap()).unwrap();
        let root = temp.path().join("Kiki");
        let paths = AppPaths {
            config: root.join("config"),
            logs: root.join("logs"),
            dcs_backups: root.join("backups"),
            dcs_patcher: root.join("patcher"),
            runtime: root.join("runtime"),
            sessions: root.join("sessions"),
            mode: AppMode::Custom(root.clone()),
            root,
        };
        run_stopped_identity_action(&paths, IdentityAction::InitializeLegacy).unwrap();
        let IntegrationAdmission::Primary(host) =
            admit_product_integration(&paths, || Box::pin(async { false }))
                .await
                .unwrap()
        else {
            panic!("expected primary Integration")
        };
        let session = host.open_settings_view(1).unwrap();
        let outcome = host
            .settings_request(
                uuid::Uuid::parse_str(&session.session_id).unwrap(),
                SettingsAction::Choices {
                    category: SettingsChoiceCategory::Capabilities,
                },
            )
            .await
            .unwrap();
        assert!(host.retire().await);
        let SettingsOutcome::Choices(choices) = outcome else {
            panic!("expected production capabilities")
        };
        for kind in [
            TemporarySettingsKind::CaptureTest,
            TemporarySettingsKind::BindingListen,
            TemporarySettingsKind::SamplePlayback,
            TemporarySettingsKind::VrPreview,
        ] {
            assert!(choices.supported_kinds.contains(&kind), "missing {kind:?}");
        }
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn failed_partial_integration_setup_fences_and_rebinds() {
        use kiki_core::paths::{AppMode, AppPaths};
        use kiki_runtime::application::identity::{run_stopped_identity_action, IdentityAction};
        let temp = tempfile::tempdir_in(std::env::var_os("APPDATA").unwrap()).unwrap();
        let root = temp.path().join("Kiki");
        let paths = AppPaths {
            config: root.join("config"),
            logs: root.join("logs"),
            dcs_backups: root.join("backups"),
            dcs_patcher: root.join("patcher"),
            runtime: root.join("runtime"),
            sessions: root.join("sessions"),
            mode: AppMode::Custom(root.clone()),
            root,
        };
        run_stopped_identity_action(&paths, IdentityAction::InitializeLegacy).unwrap();
        let IntegrationAdmission::Primary(host) =
            IntegrationHost::admit(&paths, || Box::pin(async { false }))
                .await
                .unwrap()
        else {
            panic!("expected primary")
        };
        let result =
            fence_failed_setup(Err::<(), _>("partial setup failed"), || drop(host.retire()));
        assert!(result.is_err());
        assert!(!host.allows_settings());
        assert!(host.retire().await);
        drop(host);
        let IntegrationAdmission::Primary(rebound) =
            IntegrationHost::admit(&paths, || Box::pin(async { false }))
                .await
                .unwrap()
        else {
            panic!("expected rebind")
        };
        assert!(rebound.retire().await);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn frontend_quit_retries_only_after_restoring_fenced_custody() {
        let custody = Mutex::new(Some(std::cell::Cell::new(false)));
        let started = AtomicBool::new(false);

        let first = retire_frontend_for_exit(&custody, &started, |guard| {
            guard.set(true);
            assert!(custody.lock().is_none());
            assert!(retire_frontend_for_exit(&custody, &started, |_| {
                panic!("duplicate request entered while cleanup was active");
            })
            .is_none());
            false
        });
        assert!(first.is_none());
        assert!(custody.lock().as_ref().unwrap().get());
        assert!(!started.load(Ordering::Acquire));

        let finished = retire_frontend_for_exit(&custody, &started, |guard| {
            assert!(guard.get());
            true
        });
        assert!(finished.unwrap().get());
        assert!(custody.lock().is_none());
        assert!(started.load(Ordering::Acquire));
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

    #[cfg(not(dev))]
    #[test]
    fn embedded_scripts_match_current_frontend_bundle() {
        let context = desktop_context(ApplicationRole::Integration);
        let dist = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../desktop/dist");
        let index = context
            .assets()
            .get(&"/index.html".into())
            .expect("embedded index must decode");
        let index = std::str::from_utf8(&index).expect("embedded index must be UTF-8");
        let mut scripts = 0;
        for script in index.split("<script").skip(1) {
            let attributes = script.split('>').next().unwrap();
            if let Some((_, source)) = attributes.split_once("src=\"") {
                let source = source.split('"').next().unwrap();
                let embedded = context
                    .assets()
                    .get(&source.into())
                    .unwrap_or_else(|| panic!("index script {source} must exist and decode"));
                let expected = std::fs::read(dist.join(source.trim_start_matches('/')))
                    .expect("current frontend script must exist");
                assert!(embedded.as_ref() == expected, "stale script {source}");
                scripts += 1;
            }
        }
        assert!(scripts > 0, "production index must reference JavaScript");
        // Cover newly added lazy chunks as well as the index entry point.
        for entry in std::fs::read_dir(dist.join("assets")).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|extension| extension == "js") {
                let key = format!("/assets/{}", path.file_name().unwrap().to_str().unwrap());
                let embedded = context
                    .assets()
                    .get(&key.as_str().into())
                    .unwrap_or_else(|| panic!("script {key} must exist and decode"));
                assert!(
                    embedded.as_ref() == std::fs::read(&path).unwrap(),
                    "stale {key}"
                );
            }
        }
    }

    #[cfg(all(debug_assertions, windows))]
    #[test]
    fn debug_context_configures_webview2_remote_debugging_programmatically() {
        let context = desktop_context(ApplicationRole::Integration);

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

    #[cfg(all(debug_assertions, windows))]
    struct ProfileTestBuffer {
        units: Vec<u16>,
        drops: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[cfg(all(debug_assertions, windows))]
    impl Drop for ProfileTestBuffer {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[cfg(all(debug_assertions, windows))]
    fn profile_test_observation(
        expected: &std::path::Path,
        units: Vec<u16>,
        succeeded: bool,
        null: bool,
    ) -> NativeProfileAdmission {
        let drops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        // SAFETY: The owned fixture is NUL-terminated or contains MAX readable units.
        let result = unsafe {
            native_profile_admission_with(Some(expected), |raw| {
                let mut allocation = ProfileTestBuffer {
                    units,
                    drops: drops.clone(),
                };
                *raw = windows_core::PWSTR(if null {
                    std::ptr::null_mut()
                } else {
                    allocation.units.as_mut_ptr()
                });
                (succeeded, allocation)
            })
        };
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        result
    }

    #[cfg(all(debug_assertions, windows))]
    #[test]
    fn native_profile_expected_requires_the_paired_bounded_absolute_input() {
        use std::os::windows::ffi::OsStringExt;
        use tauri::utils::config::{AppDirectoriesOverride, AppDirectoryOverrides};
        let expected = std::path::PathBuf::from(r"C:\private\profile");
        let mut config = tauri::utils::config::Config::default();
        config.app.app_directories_override =
            Some(AppDirectoriesOverride::Directories(AppDirectoryOverrides {
                local_data: Some(expected.clone()),
                ..Default::default()
            }));
        assert_eq!(
            expected_native_profile(&config, Some(expected.clone().into_os_string())),
            Some(expected)
        );
        for input in [
            None,
            Some("relative".into()),
            Some(r"C:\different\profile".into()),
        ] {
            assert_eq!(expected_native_profile(&config, input), None);
        }
        config.app.app_directories_override =
            Some(AppDirectoriesOverride::Directories(AppDirectoryOverrides {
                local_data: Some(r"C:\private\profile".into()),
                data: Some(r"C:\other".into()),
                ..Default::default()
            }));
        assert!(expected_native_profile(&config, Some(r"C:\private\profile".into())).is_none());
        for invalid in [
            std::path::PathBuf::from("relative"),
            std::path::PathBuf::from(std::ffi::OsString::from_wide(&[67, 58, 92, 0, 88])),
        ] {
            config.app.app_directories_override =
                Some(AppDirectoriesOverride::Directories(AppDirectoryOverrides {
                    local_data: Some(invalid.clone()),
                    ..Default::default()
                }));
            assert!(expected_native_profile(&config, Some(invalid.into_os_string())).is_none());
        }
        config.app.app_directories_override =
            Some(AppDirectoriesOverride::Root(r"C:\private\profile".into()));
        assert!(expected_native_profile(&config, Some(r"C:\private\profile".into())).is_none());
        config.app.app_directories_override = None;
        assert!(expected_native_profile(&config, Some(r"C:\private\profile".into())).is_none());
        let oversized =
            std::path::PathBuf::from(format!("C:\\{}", "x".repeat(PROFILE_PATH_MAX_UTF16)));
        config.app.app_directories_override =
            Some(AppDirectoriesOverride::Directories(AppDirectoryOverrides {
                local_data: Some(oversized.clone()),
                ..Default::default()
            }));
        assert!(expected_native_profile(&config, Some(oversized.into_os_string())).is_none());
    }

    #[cfg(all(debug_assertions, windows))]
    #[test]
    fn native_profile_getter_results_keep_the_owner_on_all_returns() {
        let expected = std::path::Path::new(r"C:\private\profile");
        for (actual, result) in [
            (r"C:\private\profile", NativeProfileAdmission::Match),
            (r"C:\private\other", NativeProfileAdmission::Mismatch),
            (r"C:\private\PROFILE", NativeProfileAdmission::Mismatch),
            (r"\\?\C:\private\profile", NativeProfileAdmission::Mismatch),
            ("relative", NativeProfileAdmission::Unknown),
            ("", NativeProfileAdmission::Unknown),
        ] {
            let units = actual.encode_utf16().chain(Some(0)).collect();
            assert_eq!(
                profile_test_observation(expected, units, true, false),
                result
            );
        }
        let units = r"C:\private\profile"
            .encode_utf16()
            .chain(Some(0))
            .collect::<Vec<_>>();
        // Includes an allocated, nonnull output with HRESULT failure.
        assert_eq!(
            profile_test_observation(expected, units.clone(), false, false),
            NativeProfileAdmission::Unknown
        );
        assert_eq!(
            profile_test_observation(expected, units, true, true),
            NativeProfileAdmission::Unknown
        );
        // SAFETY: Missing/invalid expected input returns without invoking the getter.
        unsafe {
            assert_eq!(
                native_profile_admission_with::<()>(None, |_| panic!("must not query")),
                NativeProfileAdmission::Unknown
            );
            assert_eq!(
                native_profile_admission_with::<()>(
                    Some(std::path::Path::new("relative")),
                    |_| panic!("must not query")
                ),
                NativeProfileAdmission::Unknown
            );
        }
    }

    #[cfg(all(debug_assertions, windows))]
    #[test]
    fn native_profile_path_read_is_bounded_and_preserves_native_utf16() {
        use std::os::windows::ffi::OsStringExt;
        let mut units = "C:\\".encode_utf16().collect::<Vec<_>>();
        units.resize(PROFILE_PATH_MAX_UTF16 - 1, b'x' as u16);
        let expected = std::path::PathBuf::from(std::ffi::OsString::from_wide(&units));
        units.push(0);
        assert_eq!(
            profile_test_observation(&expected, units, true, false),
            NativeProfileAdmission::Match
        );
        assert_eq!(
            profile_test_observation(
                &expected,
                vec![b'x' as u16; PROFILE_PATH_MAX_UTF16],
                true,
                false
            ),
            NativeProfileAdmission::Unknown
        );
        let mut over = vec![b'x' as u16; PROFILE_PATH_MAX_UTF16];
        over.push(0);
        assert_eq!(
            profile_test_observation(&expected, over, true, false),
            NativeProfileAdmission::Unknown
        );
        let mut native = "C:\\private\\".encode_utf16().collect::<Vec<_>>();
        native.push(0xd800);
        let expected = std::path::PathBuf::from(std::ffi::OsString::from_wide(&native));
        native.push(0);
        assert_eq!(
            profile_test_observation(&expected, native.clone(), true, false),
            NativeProfileAdmission::Match
        );
        let changed_unit = native.len() - 2;
        native[changed_unit] = 0xd801;
        assert_eq!(
            profile_test_observation(&expected, native, true, false),
            NativeProfileAdmission::Mismatch
        );
    }

    #[cfg(all(debug_assertions, windows))]
    #[test]
    fn native_profile_receipt_is_bounded_and_observer_failure_stays_unknown() {
        let records = std::sync::Mutex::new(Vec::new());
        for admission in [
            NativeProfileAdmission::Match,
            NativeProfileAdmission::Mismatch,
            NativeProfileAdmission::Unknown,
        ] {
            emit_native_profile_receipt(
                Some(u16::MAX),
                || admission,
                |record| {
                    assert!(record.len() <= 256);
                    assert!(record.is_ascii());
                    assert!(!record.contains('\n'));
                    records.lock().unwrap().push(record.to_owned());
                },
            );
        }
        let drops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        emit_native_profile_receipt(
            None,
            || {
                let _allocation = ProfileTestBuffer {
                    units: vec![0],
                    drops: drops.clone(),
                };
                panic!("getter unavailable");
            },
            |record| records.lock().unwrap().push(record.to_owned()),
        );
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        let records = records.lock().unwrap();
        assert_eq!(records.len(), 4);
        assert!(records[0].ends_with("admission=match"));
        assert!(records[1].ends_with("admission=mismatch"));
        assert!(records[2].ends_with("admission=unknown"));
        assert!(records[3].ends_with("configured_api_cdp=unknown admission=unknown"));
        emit_native_profile_receipt(
            None,
            || NativeProfileAdmission::Unknown,
            |_| panic!("logger unavailable"),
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
