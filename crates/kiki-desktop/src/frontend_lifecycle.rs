//! Frontend admission, native activation custody and local retirement.

#[cfg(any(windows, target_os = "macos"))]
use super::close_rio_client;
use super::{client, commands, frontend_preferences};
#[cfg(any(windows, target_os = "macos"))]
use super::{client_state, frontend_rio, ShutdownState};
#[cfg(windows)]
use super::{show_shutdown_status, ShutdownStatus};
use kiki_core::paths::AppPaths;
use kiki_runtime::application::frontend_activation::{
    claim_or_notify, recover_stale, FrontendActivationAdmission, FrontendInstanceGuard,
};
#[cfg(any(windows, target_os = "macos"))]
use parking_lot::Mutex;
use std::ffi::OsString;
use std::path::PathBuf;
#[cfg(any(windows, target_os = "macos"))]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
#[cfg(any(windows, target_os = "macos"))]
use tauri::AppHandle;
use tauri::Manager;

#[derive(Clone)]
pub(super) struct FrontendLifecycle {
    #[cfg(any(windows, target_os = "macos"))]
    activation: Arc<Mutex<Option<FrontendInstanceGuard>>>,
    #[cfg(not(any(windows, target_os = "macos")))]
    _activation: Arc<FrontendInstanceGuard>,
    #[cfg(windows)]
    quarantine: Arc<AtomicBool>,
}

impl FrontendLifecycle {
    pub(super) fn admit(
        runtime: &tokio::runtime::Runtime,
        args: &[OsString],
    ) -> Result<Option<Self>, Box<dyn std::error::Error>> {
        if args == ["--recover-stale-activation"] {
            runtime.block_on(recover_stale())?;
            return Ok(None);
        }
        match runtime.block_on(claim_or_notify()) {
            FrontendActivationAdmission::Primary(guard) => Ok(Some(Self {
                #[cfg(any(windows, target_os = "macos"))]
                activation: Arc::new(Mutex::new(Some(guard))),
                #[cfg(not(any(windows, target_os = "macos")))]
                _activation: Arc::new(guard),
                #[cfg(windows)]
                quarantine: Arc::new(AtomicBool::new(false)),
            })),
            FrontendActivationAdmission::ActivatedExisting => Ok(None),
            FrontendActivationAdmission::Unproven(error) => Err(error.into()),
        }
    }

    pub(super) fn setup(
        &self,
        app: &mut tauri::App,
        paths: AppPaths,
        client_endpoint: PathBuf,
        #[cfg(windows)] setup_stage: &mut &'static str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let (preferences, initial) = frontend_preferences::FrontendPreferences::load(paths);
        #[cfg(any(windows, target_os = "macos"))]
        app.manage(client::ClientState::attached_with_preferences(
            client_endpoint.clone(),
            initial,
            preferences.prompt_source(),
        ));
        app.manage(preferences);
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = (initial.loaded, initial.input, initial.output);
            app.manage(client::ClientState::unavailable(
                client_endpoint.display().to_string(),
            ));
        }
        #[cfg(any(windows, target_os = "macos"))]
        frontend_rio::install(app.handle(), &client_endpoint)?;
        if app.get_webview_window("main").is_some()
            && !commands::process::show_main_window(app.handle())
        {
            return Err(std::io::Error::other("Frontend window could not be shown").into());
        }
        #[cfg(target_os = "macos")]
        if let Some(guard) = self.activation.lock().as_mut() {
            let handle = app.handle().clone();
            if !guard.set_show_dispatcher(move |request| {
                let app = handle.clone();
                let _ = handle.run_on_main_thread(move || {
                    request.run(|| commands::process::show_main_window(&app));
                });
            }) {
                return Err(std::io::Error::other("Frontend Show dispatch unavailable").into());
            }
        }
        #[cfg(windows)]
        {
            *setup_stage = "Show dispatcher";
        }
        #[cfg(windows)]
        if let Some(guard) = self.activation.lock().as_mut() {
            let handle = app.handle().clone();
            if !guard.set_show_dispatcher(move |request| {
                let target = handle.clone();
                handle
                    .run_on_main_thread(move || {
                        request.run(|| commands::process::show_main_window(&target))
                    })
                    .is_ok()
            }) {
                return Err(std::io::Error::other("Frontend Show dispatch unavailable").into());
            }
        }
        Ok(())
    }

    #[cfg(windows)]
    pub(super) fn fence_failed_setup(&self, app: &tauri::App) {
        if let Some(guard) = self.activation.lock().as_ref() {
            guard.fence();
        }
        if let Some(preferences) = app.try_state::<frontend_preferences::FrontendPreferences>() {
            preferences.fence_settings_for_quit();
        }
    }

    #[cfg(windows)]
    pub(super) fn close_window(&self, window: &tauri::Window) {
        frontend_rio::retire(window.app_handle());
        if let Some(guard) = self.activation.lock().as_ref() {
            guard.fence();
        }
        window
            .state::<frontend_preferences::FrontendPreferences>()
            .fence_settings_for_quit();
        window.state::<client_state::DocumentGate>().close();
        window.app_handle().exit(0);
    }

    #[cfg(windows)]
    pub(super) fn abandon_build(&self, runtime: &tokio::runtime::Runtime) {
        if let Some(guard) = self.activation.lock().take() {
            let _ = runtime.block_on(guard.finish());
        }
    }

    #[cfg(windows)]
    pub(super) fn finish_event_loop(
        &self,
        runtime: &tokio::runtime::Runtime,
        startup_failed: impl FnOnce() -> bool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(guard) = self.activation.lock().take() {
            if self.quarantine.load(Ordering::Acquire) {
                std::mem::forget(guard);
            } else {
                if let Err(error) = runtime.block_on(guard.finish()) {
                    if !startup_failed() {
                        return Err(error.into());
                    }
                    log::error!("[shutdown] Frontend custody retained: {error}");
                }
            }
        }
        Ok(())
    }

    #[cfg(windows)]
    pub(super) fn request_exit(
        &self,
        app_handle: &AppHandle,
        code: Option<i32>,
        startup_failed: bool,
        shutdown: &ShutdownState,
    ) {
        frontend_rio::retire(app_handle);
        let shutdown_started = &shutdown.started;
        let exit_ready = &shutdown.exit_ready;
        if shutdown_started.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Some(guard) = self.activation.lock().as_ref() {
            guard.fence();
        }
        if let Some(preferences) =
            app_handle.try_state::<frontend_preferences::FrontendPreferences>()
        {
            preferences.fence_settings_for_quit();
            let app = app_handle.clone();
            let exit_ready = exit_ready.clone();
            let shutdown_started = shutdown_started.clone();
            let quarantine = self.quarantine.clone();
            app.state::<client_state::DocumentGate>().close();
            tauri::async_runtime::spawn(async move {
                let target = app.clone();
                let voice_retired = tauri::async_runtime::spawn_blocking(move || {
                    close_rio_client(&target);
                    let general_retired = frontend_rio::finish_owned_service(&target);
                    let worker_retired = target
                        .try_state::<client::ClientState>()
                        .is_none_or(|voice| voice.cleanup_complete());
                    general_retired && worker_retired
                })
                .await
                .unwrap_or(false);
                let local = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    if let Some(client) = app.try_state::<client::ClientState>() {
                        client
                            .retire_stale(app.state::<client_state::DocumentGate>().inner())
                            .await;
                    }
                    app.state::<frontend_preferences::FrontendPreferences>()
                        .wait_for_observation_retirement()
                        .await
                })
                .await
                .unwrap_or(false);
                if local && voice_retired {
                    log::info!("[shutdown] Frontend observation retirement confirmed");
                    exit_ready.store(true, Ordering::Release);
                    app.exit(code.unwrap_or(0));
                } else if startup_failed {
                    quarantine.store(true, Ordering::Release);
                    exit_ready.store(true, Ordering::Release);
                    app.exit(1);
                } else {
                    log::error!("[shutdown] Frontend local retirement unconfirmed; retry Quit");
                    show_shutdown_status(&app, ShutdownStatus::Incomplete);
                    shutdown_started.store(false, Ordering::Release);
                }
            });
        } else {
            exit_ready.store(true, Ordering::Release);
            app_handle.exit(code.unwrap_or(1));
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn request_exit(
        &self,
        app_handle: &AppHandle,
        code: Option<i32>,
        shutdown: &ShutdownState,
    ) {
        frontend_rio::retire(app_handle);
        let shutdown_started = &shutdown.started;
        let exit_ready = &shutdown.exit_ready;
        let preferences = app_handle.state::<frontend_preferences::FrontendPreferences>();
        preferences.fence_settings_for_quit();
        if let Some(guard) = retire_frontend_for_exit(&self.activation, shutdown_started, |guard| {
            guard.fence();
            close_rio_client(app_handle);
            let general_retired = frontend_rio::finish_owned_service(app_handle);
            let complete =
                general_retired && app_handle.state::<client::ClientState>().cleanup_complete();
            if !complete {
                log::error!("[shutdown] Frontend native cleanup unconfirmed; retry Quit");
            }
            complete
        }) {
            let app = app_handle.clone();
            let exit_ready = exit_ready.clone();
            app.state::<client_state::DocumentGate>().close();
            tauri::async_runtime::spawn(async move {
                app.state::<client::ClientState>()
                    .retire_stale(app.state::<client_state::DocumentGate>().inner())
                    .await;
                match guard.finish().await {
                    Ok(()) => {
                        exit_ready.store(true, Ordering::Release);
                        app.exit(code.unwrap_or(0));
                    }
                    Err(error) => log::error!("[shutdown] {error}"),
                }
            });
        }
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

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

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
}
