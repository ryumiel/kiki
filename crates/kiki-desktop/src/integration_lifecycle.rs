//! Integration admission, runtime resources and confirmed retirement.

#[cfg(target_os = "linux")]
use super::platform;
#[cfg(all(test, windows))]
use super::tests as app_tests;
use super::{close_rio_client, commands, wiring, DesktopRuntime, PreviewProcess, ShutdownState};
#[cfg(windows)]
use super::{integration_cli, integration_rio};
#[cfg(any(windows, target_os = "macos"))]
use super::{show_shutdown_status, ShutdownStatus};
use kiki_core::paths::AppPaths;
use kiki_runtime::application::{
    integration::{IntegrationAdmission, IntegrationHost},
    HeadlessRetirement,
};
use parking_lot::Mutex;
use std::sync::{atomic::Ordering, Arc};
use tauri::{
    menu::{MenuBuilder, MenuItemBuilder},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager,
};
use tokio::sync::watch;

#[derive(Clone)]
pub(super) struct IntegrationLifecycle {
    host: Arc<IntegrationHost>,
    #[cfg(windows)]
    observation: Arc<integration_cli::ExitObservation>,
}

impl IntegrationLifecycle {
    pub(super) fn admit(
        runtime: &tokio::runtime::Runtime,
        paths: &AppPaths,
        show_receiver: watch::Receiver<Option<AppHandle>>,
    ) -> Result<Option<Self>, Box<dyn std::error::Error>> {
        #[cfg(windows)]
        let observation = Arc::new(integration_cli::ExitObservation::default());
        #[cfg(windows)]
        let controls = integration_cli::dispatcher(show_receiver.clone(), observation.clone());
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
        let admission = runtime.block_on(admit_product_integration(paths, show_request));
        match admission? {
            IntegrationAdmission::ActivatedExisting => Ok(None),
            IntegrationAdmission::Primary(host) => {
                #[cfg(windows)]
                host.set_lifecycle_dispatcher(controls);
                Ok(Some(Self {
                    host: Arc::new(host),
                    #[cfg(windows)]
                    observation,
                }))
            }
        }
    }

    pub(super) fn setup(
        &self,
        app: &tauri::App,
        show: &watch::Sender<Option<AppHandle>>,
        #[cfg(any(windows, target_os = "macos"))] protected_rio: Option<
            &crate::integration_protected_rio::LaunchTarget,
        >,
        #[cfg(windows)] setup_stage: &mut &'static str,
        #[cfg(all(test, windows))] paths: &AppPaths,
    ) -> Result<(), Box<dyn std::error::Error>> {
        #[cfg(windows)]
        {
            *setup_stage = "Runtime";
        }
        #[cfg(any(windows, target_os = "macos"))]
        if protected_rio.is_some() {
            app.manage(crate::client_transport::VoiceInbox::default());
        }
        let application = wiring::start_application(
            app.handle(),
            &self.host,
            #[cfg(any(windows, target_os = "macos"))]
            protected_rio.map(|target| target.address),
        )?;
        app.manage(self.host.clone());
        show.send_replace(Some(app.handle().clone()));
        app.manage(DesktopRuntime {
            application,
            commands: Mutex::new(None),
        });
        app.manage(PreviewProcess(Mutex::new(None)));
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(target) = protected_rio {
            let folder = crate::desktop_rio_profile::folder(app.handle())
                .map_err(|error| std::io::Error::other(error.to_string()))?;
            let (client, losses) = crate::client::ClientState::training_observer(
                target.address, folder, app.state::<crate::client_transport::VoiceInbox>().inner().clone(),
            )?;
            app.manage(client);
            super::integration_protected_rio::observe_training_loss(app.handle(), losses);
        }
        #[cfg(windows)]
        app.manage(integration_rio::MenuControl::new(protected_rio));
        #[cfg(all(test, windows))]
        if std::env::var_os("KIKI_TEST_READY_FAILURE").as_deref()
            == Some(std::ffi::OsStr::new("integration"))
        {
            app_tests::native_child_stage("integration-failure-injected");
            return Err(std::io::Error::other("injected partial Integration failure").into());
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
                        log::warn!("Tray setup failed: {e}, falling back to visible window");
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
            *setup_stage = "Window menu";
            setup_integration_menu(app.handle())?;
            *setup_stage = "Tray";
            if let Err(error) = setup_tray(app.handle()) {
                log::warn!("Tray unavailable: {error}; using the Integration window menu");
                if !commands::process::show_main_window(app.handle()) {
                    return Err(error.into());
                }
            }
        }
        #[cfg(target_os = "macos")]
        {
            if protected_rio.is_some() {
                let rio = tauri::menu::SubmenuBuilder::new(app, "Rio")
                    .text(
                        super::integration_protected_rio::RESTART,
                        "Restart conversation",
                    )
                    .text(super::integration_protected_rio::SELECT_VOICE, "Use voice here");
                let rio = if app.try_state::<crate::client::ClientState>().is_some() {
                    rio.text(super::integration_protected_rio::TRAINING_START, "Start Flight Training")
                        .text(super::integration_protected_rio::TRAINING_END, "End Flight Training")
                } else { rio };
                let rio = rio.build()?;
                if let Some(menu) = app.menu() {
                    menu.append(&rio)?;
                } else {
                    app.set_menu(MenuBuilder::new(app).item(&rio).build()?)?;
                }
            }
            commands::process::show_main_window(app.handle());
        }
        #[cfg(all(test, windows))]
        app_tests::start_lifecycle_driver(
            app.handle().clone(),
            &paths.root.join("lifecycle-ready"),
        )?;
        Ok(())
    }

    #[cfg(windows)]
    pub(super) fn fence_failed_setup(&self) {
        drop(self.host.retire());
    }

    #[cfg(windows)]
    pub(super) fn abandon_build(self, runtime: &tokio::runtime::Runtime) {
        if !matches!(
            runtime.block_on(tokio::time::timeout(
                std::time::Duration::from_secs(5),
                self.host.retire()
            )),
            Ok(true)
        ) {
            std::mem::forget(self.host);
        }
    }

    #[cfg(windows)]
    pub(super) fn request_early_exit(
        &self,
        app_handle: &AppHandle,
        code: Option<i32>,
        startup_failed: bool,
        shutdown: &ShutdownState,
    ) {
        let shutdown_started = &shutdown.started;
        let exit_ready = &shutdown.exit_ready;
        if shutdown_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let host = self.host.clone();
        let app = app_handle.clone();
        let exit_ready = exit_ready.clone();
        let observation = self.observation.clone();
        observation.phase(1);
        tauri::async_runtime::spawn(async move {
            if matches!(
                tokio::time::timeout(std::time::Duration::from_secs(5), host.retire()).await,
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
                log::error!(
                    "[shutdown] Integration startup rollback unconfirmed; retaining custody"
                );
                std::mem::forget(host);
                exit_ready.store(true, Ordering::Release);
                app.exit(1);
            }
        });
    }

    pub(super) fn request_exit(
        &self,
        app_handle: &AppHandle,
        state: &DesktopRuntime,
        code: Option<i32>,
        #[cfg(windows)] startup_failed: bool,
        shutdown: &ShutdownState,
    ) {
        let shutdown_started = &shutdown.started;
        let exit_ready = &shutdown.exit_ready;
        if shutdown_started.swap(true, Ordering::AcqRel) {
            return;
        }

        #[cfg(windows)]
        if let Some(rio) = app_handle.try_state::<integration_rio::MenuControl>() {
            rio.retire();
        }
        crate::settings::retire_active_view(app_handle);
        let mut quit = state.application.quit();
        state.commands.lock().take();
        close_rio_client(app_handle);
        let app = app_handle.clone();
        let exit_ready = exit_ready.clone();
        let integration = self.host.clone();
        #[cfg(windows)]
        let observation = self.observation.clone();
        #[cfg(windows)]
        observation.phase(1);
        #[cfg(windows)]
        if startup_failed {
            std::mem::forget(state.application.clone());
        }
        tauri::async_runtime::spawn(async move {
            let administration = integration.retire();
            #[cfg(all(test, windows))]
            let administration = app_tests::controlled_administration(&app, administration);
            let mut administration = std::pin::pin!(administration);
            let bounded_administration = observe_administration(administration.as_mut());
            #[cfg(all(test, windows))]
            let bounded_administration =
                app_tests::observe_lifecycle_administration(&app, bounded_administration);
            let (runtime, bounded_administration) =
                tokio::join!(quit.wait(), bounded_administration);
            #[cfg(windows)]
            if startup_failed {
                if runtime != HeadlessRetirement::Complete || bounded_administration != Some(true) {
                    std::mem::forget(integration.clone());
                }
                exit_ready.store(true, Ordering::Release);
                app.exit(1);
                return;
            }
            if runtime != HeadlessRetirement::Complete || bounded_administration != Some(true) {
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
                        Some(confirmed) => confirmed,
                        None => administration.await,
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
    }
}

fn observe_administration(
    administration: impl std::future::Future<Output = bool>,
) -> impl std::future::Future<Output = Option<bool>> {
    let observation = tokio::time::timeout(std::time::Duration::from_secs(5), administration);
    async { observation.await.ok() }
}

async fn admit_product_integration(
    paths: &kiki_core::paths::AppPaths,
    show: impl Fn() -> futures_util::future::BoxFuture<'static, bool> + Send + Sync + 'static,
) -> Result<IntegrationAdmission, Box<dyn std::error::Error>> {
    IntegrationHost::admit(paths, show).await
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
        .text(integration_rio::START, "Start or reuse local Rio")
        .text(integration_rio::STOP, "Stop local Rio…");
    let integration = if app
        .try_state::<kiki_runtime::protected_rio_transport::ConversationRestart>()
        .is_some()
    {
        integration.text(
            super::integration_protected_rio::RESTART,
            "Restart conversation",
        ).text(super::integration_protected_rio::SELECT_VOICE, "Use voice here")
    } else {
        integration
    };
    let integration = if app.try_state::<crate::client::ClientState>().is_some() {
        integration.text(super::integration_protected_rio::TRAINING_START, "Start Flight Training")
            .text(super::integration_protected_rio::TRAINING_END, "End Flight Training")
    } else { integration };
    let integration = integration.separator().text("quit", quit).build()?;
    let menu = MenuBuilder::new(app).item(&integration).build()?;
    app.set_menu(menu)?;
    Ok(())
}

// Linux and Windows use the builder's single menu-event handler for the tray;
// Windows also uses it for the independent native window menu.
#[allow(dead_code)]
fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    #[cfg(all(test, windows))]
    if app_tests::lifecycle_scenario() == Some(app_tests::LifecycleScenario::TrayUnavailable) {
        return Err(std::io::Error::other("injected tray construction failure").into());
    }
    #[cfg(windows)]
    let (show, hide, quit) = INTEGRATION_MENU_LABELS;
    #[cfg(not(windows))]
    let (show, hide, quit) = ("Show", "Hide", "Quit");
    let show_i = MenuItemBuilder::with_id("show", show).build(app)?;
    let hide_i = MenuItemBuilder::with_id("hide", hide).build(app)?;
    let quit_i = MenuItemBuilder::with_id("quit", quit).build(app)?;

    let menu = MenuBuilder::new(app).items(&[&show_i, &hide_i]);
    #[cfg(windows)]
    let menu = menu
        .separator()
        .text(integration_rio::START, "Start or reuse local Rio")
        .text(integration_rio::STOP, "Stop local Rio…");
    #[cfg(windows)]
    let menu = if app
        .try_state::<kiki_runtime::protected_rio_transport::ConversationRestart>()
        .is_some()
    {
        menu.text(
            super::integration_protected_rio::RESTART,
            "Restart conversation",
        ).text(super::integration_protected_rio::SELECT_VOICE, "Use voice here")
    } else {
        menu
    }
    .separator();
    let menu = menu.item(&quit_i).build()?;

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

#[cfg(all(test, windows))]
mod tests;
