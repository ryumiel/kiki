mod audio;
mod audio_status;
mod bootstrap;
#[cfg(test)]
mod bootstrap_file;
mod bridge;
mod client;
#[cfg(any(windows, target_os = "macos", target_os = "ios"))]
pub use client::{
    BaseDefinition, BaseDefinitionIdentity, BaseDefinitionObservation, BaseDefinitionOperation,
    BaseDefinitionStatusTool,
};
#[cfg(any(windows, target_os = "macos", target_os = "ios"))]
pub use client::{
    ClientActivityInvocation, ClientActivityModule, ClientActivityOperation, ClientState,
};

#[cfg(any(windows, target_os = "macos", target_os = "ios"))]
pub use client::{
    PrivateTaskDispatch, PrivateTaskOperation, PrivateTaskOwner, PrivateTaskReply, PrivateTaskStatus,
};

mod client_state;
#[cfg(any(windows, target_os = "macos"))]
mod client_transport;
mod commands;
#[cfg(any(windows, target_os = "macos"))]
mod desktop_rio_profile;
mod env_config;
mod error;
mod events;
mod frontend_lifecycle;
mod frontend_preferences;
#[cfg(any(windows, target_os = "macos"))]
mod frontend_rio;
#[cfg(any(windows, target_os = "macos"))]
mod host_rio_memory;
#[cfg(any(windows, target_os = "macos"))]
mod host_rio_pairing;
#[cfg(windows)]
mod integration_cli;
mod integration_lifecycle;
#[cfg(any(windows, target_os = "macos"))]
mod integration_protected_rio;
#[cfg(windows)]
mod integration_rio;
#[cfg(any(windows, target_os = "macos"))]
#[path = "local_rio_service/listener.rs"]
mod local_rio_listener;
#[cfg(windows)]
mod local_rio_service;
#[cfg(target_os = "macos")]
mod macos_quit;
#[cfg(target_os = "macos")]
#[path = "frontend_rio/managed_darwin.rs"]
mod managed_darwin;
#[cfg(target_os = "macos")]
#[path = "integration_rio/wire.rs"]
mod managed_rio_wire;
#[cfg(any(windows, target_os = "macos", test))]
mod media_policy;
#[cfg(any(windows, target_os = "macos", test))]
mod native_client;
#[cfg(any(windows, target_os = "macos", test))]
mod native_media;
#[cfg(any(windows, target_os = "macos"))]
mod protected_rio;
#[cfg(any(windows, target_os = "macos"))]
mod rio_discovery;
#[cfg(not(any(windows, target_os = "macos", test)))]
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
#[cfg(windows)]
mod windows_startup_diagnostics;
mod wiring;

#[cfg(all(debug_assertions, windows))]
use windows_startup_diagnostics::{
    configure_debug_webviews, log_native_startup_receipt, schedule_native_profile_receipt,
    NativeStartupStage,
};
#[cfg(windows)]
use windows_startup_diagnostics::{show_startup_error_if_unattended, ReadyStartupError};

use audio::{AudioCapture, AudioMixer};
use bootstrap::{ApplicationRole, BootstrapState, DeploymentMode};
use bridge::stream::BridgeClient;
use frontend_lifecycle::FrontendLifecycle;
use integration_lifecycle::IntegrationLifecycle;
use kiki_runtime::application::{integration::IntegrationHost, DesktopApplication};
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
use tauri::{AppHandle, Manager, RunEvent};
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
        #[cfg(any(windows, target_os = "macos"))]
        integration_protected_rio::RESTART => integration_protected_rio::control_from_menu(app, false),
        integration_protected_rio::SELECT_VOICE => integration_protected_rio::control_from_menu(app, true),
        #[cfg(any(windows, target_os = "macos"))]
        id @ (integration_protected_rio::TRAINING_START | integration_protected_rio::TRAINING_END) =>
            integration_protected_rio::training_from_menu(app, id == integration_protected_rio::TRAINING_START),
        #[cfg(windows)]
        id @ (integration_rio::START | integration_rio::STOP) => integration_rio::dispatch(app, id),
        _ => {}
    }
}

type BuildContext = fn() -> tauri::Context<tauri::Wry>;

fn desktop_context(
    role: ApplicationRole,
    build_context: BuildContext,
) -> tauri::Context<tauri::Wry> {
    let mut context = build_context();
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

#[derive(Default)]
struct ShutdownState {
    started: Arc<AtomicBool>,
    exit_ready: Arc<AtomicBool>,
}

fn close_rio_client(app: &AppHandle) {
    if let Some(client) = app.try_state::<client::ClientState>() {
        #[cfg(not(any(windows, target_os = "macos")))]
        client.end();
        client.close_for_restart();
    }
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

/// Runs the desktop application selected by the packaged executable target.
pub fn run_desktop_with_context(
    target: &str,
    build_context: BuildContext,
) -> std::process::ExitCode {
    let role = ApplicationRole::from_target(target);
    #[cfg(windows)]
    if let Some(code) = integration_cli::run_if_requested(role) {
        return std::process::ExitCode::from(code);
    }
    let result = match role {
        Some(role) => run_product(role, build_context),
        None => Err("unknown desktop application role".into()),
    };
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Kiki startup refused: {error}");
            #[cfg(windows)]
            show_startup_error_if_unattended(error.as_ref());
            std::process::ExitCode::FAILURE
        }
    }
}

fn run_product(
    role: ApplicationRole,
    build_context: BuildContext,
) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(all(test, windows))]
    tests::native_child_stage("child-entry");
    #[cfg(all(test, windows))]
    let role = match std::env::var_os("KIKI_TEST_READY_FAILURE").as_deref() {
        Some(stage) if stage == "integration" => ApplicationRole::Integration,
        Some(stage) if stage == "frontend" => ApplicationRole::Frontend,
        _ if tests::lifecycle_scenario().is_some() => ApplicationRole::Integration,
        _ => role,
    };
    // Complete synchronous launch admission before entering the runtime for Tauri setup.
    #[cfg(not(all(test, windows)))]
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    #[cfg(all(test, windows))]
    let args: Vec<std::ffi::OsString> = Vec::new();
    #[cfg(any(windows, target_os = "macos"))]
    let protected_rio = if role == ApplicationRole::Integration {
        integration_protected_rio::launch_target(&args)?
    } else {
        None
    };
    #[cfg(windows)]
    if !args.is_empty()
        && protected_rio.is_none()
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
    let result = run_product_with_runtime(
        &runtime,
        role,
        args,
        build_context,
        #[cfg(any(windows, target_os = "macos"))]
        protected_rio,
    );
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
    build_context: BuildContext,
    #[cfg(any(windows, target_os = "macos"))] protected_rio: Option<
        integration_protected_rio::LaunchTarget,
    >,
) -> Result<(), Box<dyn std::error::Error>> {
    let frontend = if role == ApplicationRole::Frontend {
        let Some(frontend) = FrontendLifecycle::admit(runtime, &args)? else {
            return Ok(());
        };
        Some(frontend)
    } else {
        None
    };
    let paths = kiki_core::paths::AppPaths::resolve()?;
    let (show, show_receiver) = tokio::sync::watch::channel(None::<tauri::AppHandle>);
    let integration = if role == ApplicationRole::Integration {
        let Some(integration) = IntegrationLifecycle::admit(runtime, &paths, show_receiver)? else {
            return Ok(());
        };
        Some(integration)
    } else {
        None
    };
    kiki_runtime::logging::init_logging();
    // Only the admitted primary owns the optional worker for the app lifetime.
    #[cfg(windows)]
    let _spatial = integration
        .as_ref()
        .and_then(|_| kiki_runtime::spatial::start());
    let integration_setup = integration.clone();
    let _runtime_context = runtime.enter();
    let bootstrap = BootstrapState::fixed(role, &paths)?;
    let client_endpoint = client::endpoint(&paths.root);
    let frontend_setup = frontend.clone();
    #[cfg(windows)]
    let setup_failure = Arc::new(Mutex::new(None::<ReadyStartupError>));
    #[cfg(windows)]
    let setup_failure_callback = setup_failure.clone();
    #[cfg(windows)]
    let setup_failure_exit = setup_failure.clone();
    #[cfg(windows)]
    let mut context = desktop_context(role, build_context);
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
                frontend_close
                    .as_ref()
                    .expect("admitted Frontend")
                    .close_window(window);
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
                if let Some(frontend) = &frontend_setup {
                    return frontend.setup(
                        app,
                        paths,
                        client_endpoint,
                        #[cfg(windows)]
                        &mut setup_stage,
                    );
                }
                integration_setup
                    .as_ref()
                    .expect("admitted Integration")
                    .setup(
                        app,
                        &show,
                        #[cfg(any(windows, target_os = "macos"))]
                        protected_rio.as_ref(),
                        #[cfg(windows)]
                        &mut setup_stage,
                        #[cfg(all(test, windows))]
                        &paths,
                    )
            })();
            #[cfg(not(windows))]
            {
                setup_result
            }
            #[cfg(windows)]
            {
                let setup_result = fence_failed_setup(setup_result, || {
                    show.send_replace(None);
                    if let Some(integration) = &integration_setup {
                        integration.fence_failed_setup();
                    }
                    if let Some(frontend) = &frontend_setup {
                        frontend.fence_failed_setup(app);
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
                client::client_command_confirmation_default,
                client::subscribe_native_state,
                client::read_native_state,
                client::unsubscribe_native_state,
                audio_status::get_audio_status,
                client::client_connect,
                client::client_start,
                client::client_owned_effect,
                client::client_end,
                client::client_restart_conversation,
                client::client_select_voice,
                client::client_activity,
                client::client_markdown_inspector,
                client::get_integration_activity,
                client::client_character,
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
                settings::settings_action,
                settings::get_settings,
                settings::configuration_read,
                settings::general_settings_target,
                settings::general_settings_request,
                settings::conversation_prompt_settings,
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
            #[cfg(any(windows, target_os = "macos"))]
            let pairing_handler: fn(tauri::ipc::Invoke) -> bool = tauri::generate_handler![
                host_rio_pairing::host_rio_pair_code,
                host_rio_pairing::host_rio_pair_list,
                host_rio_memory::host_rio_memory_startup,
                host_rio_pairing::host_rio_pair_revoke,
                desktop_rio_profile::desktop_pair_protected_rio,
                rio_discovery::discover_rio_hosts,
                desktop_rio_profile::desktop_reconnect_protected_rio,
            ];
            move |invoke: tauri::ipc::Invoke| {
                let mode = invoke
                    .message
                    .webview()
                    .app_handle()
                    .state::<BootstrapState>()
                    .mode();
                let command = invoke.message.command();
                #[cfg(any(windows, target_os = "macos"))]
                if matches!(
                    command,
                    "host_rio_pair_code"
                        | "host_rio_pair_list"
                        | "host_rio_memory_startup"
                        | "host_rio_pair_revoke"
                        | "desktop_pair_protected_rio"
                        | "discover_rio_hosts"
                        | "desktop_reconnect_protected_rio"
                ) {
                    if mode == Some(role.mode())
                        && invoke.message.webview_ref().label() == "main"
                        && invoke
                            .message
                            .webview_ref()
                            .try_state::<client_state::DocumentGate>()
                            .is_some_and(|gate| gate.settings_epoch().is_ok())
                        && !invoke
                            .message
                            .webview_ref()
                            .try_state::<Arc<IntegrationHost>>()
                            .is_some_and(|host| !host.allows_settings())
                    {
                        return pairing_handler(invoke);
                    }
                    invoke.resolver.reject(error::DesktopCommandError::state(
                        error::DesktopErrorCode::CommandUnavailable,
                        "Local Rio pairing controls are unavailable in this view.",
                    ));
                    return true;
                }
                let client_only = matches!(
                    command,
                    "get_client_snapshot"
                        | "client_markdown_inspector"
                        | "client_command_confirmation_default"
                        | "subscribe_native_state"
                        | "read_native_state"
                        | "unsubscribe_native_state"
                        | "get_audio_status"
                        | "client_connect"
                        | "client_start"
                        | "client_owned_effect"
                        | "client_end"
                        | "client_restart_conversation"
                        | "client_select_voice"
                        | "client_activity"
                        | "client_character"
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
                let outside_voice_window = cfg!(windows)
                    && matches!(
                        command,
                        "client_owned_effect" | "client_start" | "client_ptt"
                    )
                    && invoke.message.webview_ref().label() != "main";
                let integration_activity = command == "get_integration_activity"
                    || (command == "client_activity" && mode == Some(DeploymentMode::LocalRuntime));
                let denied = if integration_activity {
                    !integration_activity_allowed(role, mode, invoke.message.webview_ref().label())
                } else {
                    outside_voice_window
                        || (mode == Some(DeploymentMode::LocalRuntime) && client_only)
                        || (mode != Some(DeploymentMode::LocalRuntime)
                            && !client::command_allowed(
                                command,
                                mode == Some(DeploymentMode::RioClient),
                                role,
                            ))
                };
                let administration_lost = (!client_only || integration_activity)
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
            let context = desktop_context(role, build_context);
            #[cfg(all(debug_assertions, windows))]
            log_native_startup_receipt(NativeStartupStage::Preconstruction, context.config());
            context
        });
    #[cfg(windows)]
    let app = match app {
        Ok(app) => app,
        Err(error) => {
            if let Some(frontend) = &frontend {
                frontend.abandon_build(runtime);
            }
            if let Some(integration) = integration {
                integration.abandon_build(runtime);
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

    let shutdown = ShutdownState::default();
    #[cfg(windows)]
    let frontend_exit = frontend.clone();
    #[cfg(target_os = "macos")]
    let frontend_exit = frontend;
    let callback = move |app_handle: &tauri::AppHandle, event| {
        if matches!(event, RunEvent::Exit) && !shutdown.started.swap(true, Ordering::AcqRel) {
            close_rio_client(app_handle);
        }
        let RunEvent::ExitRequested { api, code, .. } = event else {
            return;
        };
        #[cfg(all(test, windows))]
        tests::record_lifecycle_exit_request(app_handle);
        #[cfg(windows)]
        let startup_failed = setup_failure_exit.lock().is_some();
        if shutdown.exit_ready.load(Ordering::Acquire) {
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
            #[cfg(any(windows, target_os = "macos"))]
            if let Some(frontend) = &frontend_exit {
                api.prevent_exit();
                frontend.request_exit(
                    app_handle,
                    code,
                    #[cfg(windows)]
                    startup_failed,
                    &shutdown,
                );
                return;
            }
            #[cfg(windows)]
            if let Some(integration) = &integration {
                api.prevent_exit();
                integration.request_early_exit(app_handle, code, startup_failed, &shutdown);
                return;
            }
            if !shutdown.started.swap(true, Ordering::AcqRel) {
                close_rio_client(app_handle);
            }
            return;
        };
        api.prevent_exit();
        integration
            .as_ref()
            .expect("admitted Integration")
            .request_exit(
                app_handle,
                &state,
                code,
                #[cfg(windows)]
                startup_failed,
                &shutdown,
            );
    };
    #[cfg(windows)]
    {
        #[cfg(test)]
        tests::native_child_stage("event-loop-entry");
        let native_code = app.run_return(callback);
        #[cfg(test)]
        tests::native_child_stage("event-loop-returned");
        if let Some(frontend) = &frontend {
            frontend.finish_event_loop(runtime, || setup_failure.lock().is_some())?;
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

fn integration_activity_allowed(role: ApplicationRole, mode: Option<DeploymentMode>, window: &str) -> bool {
    cfg!(any(windows, target_os = "macos"))
        && role == ApplicationRole::Integration
        && mode == Some(DeploymentMode::LocalRuntime)
        && window == "main"
}

#[cfg(all(test, windows))]
mod windows_native_timeout;

// Keep the crate-root test names used by the Windows child processes.
#[cfg(test)]
#[path = "desktop_app/tests.rs"]
mod tests;
