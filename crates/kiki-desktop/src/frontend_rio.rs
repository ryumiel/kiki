//! Frontend's menu for local service management and remote detach.
mod cli;
mod dialog;
mod foreground;

use crate::client::{ClientState, ManagedRecovery, SelectedAttachment};
use crate::client_transport::{MANAGED_LABEL, OWNED_GENERAL_LABEL};
use kiki_desktop_contracts::rio_voice::RioProvider;
use std::{
    io,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
use tauri::menu::{MenuItem, Submenu};
use tauri::{
    menu::{Menu, SubmenuBuilder},
    AppHandle, Manager,
};
#[cfg(windows)]
use tokio::sync::oneshot;

const START: &str = "frontend-start-local-rio";
const STOP: &str = "frontend-stop-local-rio";
const DISCONNECT: &str = "frontend-disconnect-rio";
const GENERAL_OPENAI: &str = "frontend-run-general-openai";
const GENERAL_GROK: &str = "frontend-run-general-grok";
const GENERAL_RECOVER: &str = "frontend-recover-general-rio";
const GENERAL_STOP: &str = "frontend-stop-general-rio";
#[cfg(windows)]
const CONNECT: &str = "frontend-connect-managed-rio";

enum GeneralAction {
    Run(RioProvider),
    Recover,
    Stop,
}

#[cfg(target_os = "macos")]
pub(super) async fn restart_notice(_app: &AppHandle, message: String) {
    let _ = tauri::async_runtime::spawn_blocking(move || dialog::show(&message, false)).await;
}

struct LocalMenu {
    local_endpoint: String,
    retiring: AtomicBool,
    busy: AtomicBool,
    menu: Submenu<tauri::Wry>,
}

impl LocalMenu {
    fn active(&self, app: &AppHandle) -> bool {
        app.try_state::<ClientState>()
            .is_some_and(|state| self.active_for(&state.snapshot().endpoint))
    }

    fn active_for(&self, endpoint: &str) -> bool {
        !self.retiring.load(Ordering::Acquire)
            && (endpoint == self.local_endpoint || endpoint == MANAGED_LABEL)
    }
}

struct Pending(Arc<LocalMenu>);

impl Drop for Pending {
    fn drop(&mut self) {
        self.0.busy.store(false, Ordering::Release);
    }
}

pub(super) fn install(app: &AppHandle, default_endpoint: &Path) -> tauri::Result<()> {
    let local = SubmenuBuilder::new(app, "Local Rio").build()?;
    let general = SubmenuBuilder::new(app, "Run General Rio")
        .text(GENERAL_OPENAI, "OpenAI")
        .text(GENERAL_GROK, "Grok")
        .separator()
        .text(GENERAL_RECOVER, "Recover General Rio")
        .text(GENERAL_STOP, "Stop General Rio")
        .build()?;
    let control = Arc::new(LocalMenu {
        local_endpoint: default_endpoint.display().to_string(),
        retiring: AtomicBool::new(false),
        busy: AtomicBool::new(false),
        menu: local.clone(),
    });
    refresh_menu(app, &control)?;
    let menu = match app.menu() {
        Some(menu) => menu,
        None => Menu::new(app)?,
    };
    menu.append(&local)?;
    menu.append(&general)?;
    app.set_menu(menu)?;
    app.manage(control);
    app.manage(foreground::GeneralRio::default());
    app.on_menu_event(|app, event| dispatch(app, event.id.as_ref()));
    Ok(())
}

fn refresh_menu(app: &AppHandle, control: &LocalMenu) -> tauri::Result<()> {
    if control.retiring.load(Ordering::Acquire) {
        return Ok(());
    }
    let menu = &control.menu;
    while menu.remove_at(0)?.is_some() {}
    if control.active(app) {
        menu.set_text("Local Rio")?;
        let start = MenuItem::with_id(app, START, "Start or reuse local Rio", true, None::<&str>)?;
        let stop = MenuItem::with_id(app, STOP, "Stop local Rio…", true, None::<&str>)?;
        let disconnect = MenuItem::with_id(app, DISCONNECT, "Disconnect", true, None::<&str>)?;
        menu.append_items(&[&start, &stop, &disconnect])?;
        #[cfg(windows)]
        {
            let connect = MenuItem::with_id(app, CONNECT, "Connect / Recover", true, None::<&str>)?;
            menu.append(&connect)?;
        }
        Ok(())
    } else {
        menu.set_text("Rio")?;
        let disconnect = MenuItem::with_id(app, DISCONNECT, "Disconnect", true, None::<&str>)?;
        menu.append(&disconnect)
    }
}

pub(super) fn schedule_menu_refresh(app: &AppHandle) {
    let target = app.clone();
    if let Err(error) = app.run_on_main_thread(move || {
        if let Some(control) = target.try_state::<Arc<LocalMenu>>() {
            if let Err(error) = refresh_menu(&target, &control) {
                log::warn!("Rio menu refresh failed: {error}");
            }
        }
    }) {
        log::warn!("Rio menu refresh could not run: {error}");
    }
}

pub(super) fn retire(app: &AppHandle) {
    if let Some(control) = app.try_state::<Arc<LocalMenu>>() {
        control.retiring.store(true, Ordering::Release);
    }
    if let Some(general) = app.try_state::<foreground::GeneralRio>() {
        general.seal();
    }
}

pub(super) fn finish_owned_service(app: &AppHandle) -> bool {
    if let Some(general) = app.try_state::<foreground::GeneralRio>() {
        if let Err(error) = general.retire() {
            log::error!("[shutdown] General Rio retirement unconfirmed: {error}");
            return false;
        }
    }
    true
}

pub(super) fn dispatch(app: &AppHandle, id: &str) {
    match id {
        GENERAL_OPENAI => return dispatch_general(app, GeneralAction::Run(RioProvider::OpenAi)),
        GENERAL_GROK => return dispatch_general(app, GeneralAction::Run(RioProvider::Grok)),
        GENERAL_RECOVER => return dispatch_general(app, GeneralAction::Recover),
        GENERAL_STOP => return dispatch_general(app, GeneralAction::Stop),
        _ => {}
    }
    #[cfg(windows)]
    if id == CONNECT {
        if let Some(control) = app.try_state::<Arc<LocalMenu>>() {
            let recovery = app.state::<ClientState>().managed_recovery();
            if control.active_for(&recovery.endpoint) {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(error) = crate::client::connect_target(
                        MANAGED_LABEL.into(),
                        app,
                        Some(recovery),
                        None,
                    )
                    .await
                    {
                        log::warn!("Local Rio connect failed: {error:?}");
                    }
                });
            }
        }
        return;
    }
    if id == DISCONNECT {
        disconnect(app);
        return;
    }
    let start = match id {
        START => true,
        STOP => false,
        _ => return,
    };
    let Some(control) = app
        .try_state::<Arc<LocalMenu>>()
        .map(|state| Arc::clone(state.inner()))
    else {
        return;
    };
    if !control.active(app) || control.busy.swap(true, Ordering::AcqRel) {
        return;
    }
    let selected = if start {
        None
    } else {
        app.state::<ClientState>().selected_attachment()
    };
    let pending = Pending(Arc::clone(&control));
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _pending = pending;
        let result = manage(&app, &control, start, selected.as_ref()).await;
        if !control.active(&app) {
            return;
        }
        let notice = match result {
            Ok(Some(notice)) => notice,
            Ok(None) => return,
            Err(error) => error.to_string(),
        };
        if let Err(error) = prompt(&app, &control, notice, false).await {
            log::warn!("Local Rio notice was unavailable: {error}");
        }
    });
}

fn dispatch_general(app: &AppHandle, action: GeneralAction) {
    let Some(control) = app
        .try_state::<Arc<LocalMenu>>()
        .map(|state| Arc::clone(state.inner()))
    else {
        return;
    };
    if control.retiring.load(Ordering::Acquire) || control.busy.swap(true, Ordering::AcqRel) {
        return;
    }
    let pending = Pending(control.clone());
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _pending = pending;
        let result = match action {
            GeneralAction::Run(provider) => start_general(&app, provider).await,
            GeneralAction::Recover => recover_general(app.clone()).await,
            GeneralAction::Stop => stop_general(&app, true).await,
        };
        if let Err(error) = result {
            if let Err(notice) = show_prompt(&app, &control, error.to_string(), false, false).await
            {
                log::warn!("General Rio notice was unavailable: {notice}");
            }
        }
    });
}

async fn recover_general(app: AppHandle) -> io::Result<()> {
    let target = app.clone();
    let recovery = tauri::async_runtime::spawn_blocking(move || {
        prepare_general_recovery(&target.state::<ClientState>())
    })
    .await
    .map_err(io::Error::other)??;
    let Some(recovery) = recovery else {
        return Ok(());
    };
    let connection = app.state::<foreground::GeneralRio>().recover().await?;
    crate::client::connect_owned_general(app, recovery, connection)
        .await
        .map_err(|error| io::Error::other(error.message))?;
    Ok(())
}

fn prepare_general_recovery(client: &ClientState) -> io::Result<Option<ManagedRecovery>> {
    let snapshot = client.snapshot();
    if snapshot.endpoint != OWNED_GENERAL_LABEL {
        return Err(io::Error::other("Select General Rio before recovering it"));
    }
    if snapshot.service_ready && snapshot.input_ready && snapshot.output_ready {
        return Ok(None);
    }
    // The child serves one attachment. Join the old worker before asking
    // the supervisor for a new socket to that same child.
    client
        .disconnect_owned_general()
        .map_err(|error| io::Error::other(error.message))?;
    let recovery = client.managed_recovery();
    if recovery.endpoint != OWNED_GENERAL_LABEL || !client.attachment_is_current(None) {
        return Err(io::Error::other("The selected Rio connection changed"));
    }
    Ok(Some(recovery))
}

async fn start_general(app: &AppHandle, provider: RioProvider) -> io::Result<()> {
    let recovery = app.state::<ClientState>().managed_recovery();
    let general = app.state::<foreground::GeneralRio>();
    let connection = general.start(provider).await?;
    if let Err(error) =
        crate::client::connect_owned_general(app.clone(), recovery, connection).await
    {
        let message = match stop_general(app, false).await {
            Ok(()) => error.message,
            Err(stop) => format!("{}\n\nGeneral Rio shutdown failed: {stop}", error.message),
        };
        return Err(io::Error::other(message));
    }
    Ok(())
}

async fn stop_general(app: &AppHandle, disconnect: bool) -> io::Result<()> {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let cleanup = if disconnect {
            app.state::<ClientState>()
                .disconnect_owned_general()
                .map_err(|error| io::Error::other(error.message))
        } else {
            Ok(())
        };
        app.state::<foreground::GeneralRio>().stop()?;
        cleanup
    })
    .await
    .map_err(io::Error::other)?
}

fn disconnect(app: &AppHandle) {
    let Some(control) = app
        .try_state::<Arc<LocalMenu>>()
        .map(|state| Arc::clone(state.inner()))
    else {
        return;
    };
    let Some(selected) = app.state::<ClientState>().selected_attachment() else {
        return;
    };
    if control.retiring.load(Ordering::Acquire) || control.busy.swap(true, Ordering::AcqRel) {
        return;
    }
    let pending = Pending(Arc::clone(&control));
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _pending = pending;
        if control.retiring.load(Ordering::Acquire) {
            return;
        }
        if let Err(error) = app.state::<ClientState>().disconnect(selected) {
            log::warn!("Rio disconnect failed: {error:?}");
        }
    });
}

async fn manage(
    app: &AppHandle,
    control: &Arc<LocalMenu>,
    start: bool,
    selected: Option<&SelectedAttachment>,
) -> io::Result<Option<String>> {
    let binary = cli::binary_from(&std::env::current_exe()?)?;
    if !control.active(app) {
        return Ok(None);
    }
    if start {
        let ready = cli::start(&binary).await?;
        let frontend = app.state::<ClientState>();
        let recovery = frontend.managed_recovery();
        let state = frontend.snapshot();
        if !control.retiring.load(Ordering::Acquire)
            && state.endpoint == recovery.endpoint
            && should_recover_started_rio(&recovery.endpoint, state.service_ready)
        {
            crate::client::connect_target(
                MANAGED_LABEL.into(),
                app.clone(),
                Some(recovery),
                Some(ready.instance.clone()),
            )
            .await
            .map_err(|error| io::Error::other(error.message))?;
        }
        return Ok(Some(format!(
            "Local Rio is ready.\n\nInstance: {}\nAddress: {}",
            ready.instance, ready.address
        )));
    }

    let state = app.state::<ClientState>();
    if !state.attachment_is_current(selected) {
        return Ok(None);
    }
    let instance = selected.and_then(SelectedAttachment::managed_instance);
    if selected.is_some() && state.snapshot().endpoint == MANAGED_LABEL && instance.is_none() {
        return Err(io::Error::other(
            "The selected managed Rio is unverified. Connect / Recover before stopping it.",
        ));
    }
    let preview = cli::StopPreview::open_selected(&binary, instance.as_deref()).await?;
    if !state.attachment_is_current(selected)
        || !prompt(app, control, preview.text.clone(), true).await?
        || !control.active(app)
        || !state.attachment_is_current(selected)
    {
        return Ok(None);
    }
    preview.confirm().await?;
    Ok(Some("The selected local Rio instance stopped.".into()))
}

fn should_recover_started_rio(endpoint: &str, service_ready: bool) -> bool {
    endpoint == MANAGED_LABEL && !service_ready
}

async fn prompt(
    app: &AppHandle,
    control: &Arc<LocalMenu>,
    text: String,
    confirm: bool,
) -> io::Result<bool> {
    show_prompt(app, control, text, confirm, true).await
}

#[cfg(windows)]
async fn show_prompt(
    app: &AppHandle,
    control: &Arc<LocalMenu>,
    text: String,
    confirm: bool,
    managed_only: bool,
) -> io::Result<bool> {
    let (sender, receiver) = oneshot::channel();
    let target = app.clone();
    let control = Arc::clone(control);
    app.run_on_main_thread(move || {
        if control.retiring.load(Ordering::Acquire)
            || (managed_only && !control.active(&target))
            || sender.is_closed()
        {
            let _ = sender.send(Ok(false));
            return;
        }
        let _ = sender.send(dialog::show(&target, &text, confirm));
    })
    .map_err(io::Error::other)?;
    receiver.await.map_err(io::Error::other)?
}

#[cfg(target_os = "macos")]
async fn show_prompt(
    app: &AppHandle,
    control: &Arc<LocalMenu>,
    text: String,
    confirm: bool,
    managed_only: bool,
) -> io::Result<bool> {
    let target = app.clone();
    let control = Arc::clone(control);
    // CoreFoundation's system alert waits synchronously on its calling thread.
    // Keep Frontend's event loop available to process quit and target changes.
    tokio::task::spawn_blocking(move || {
        if control.retiring.load(Ordering::Acquire) || (managed_only && !control.active(&target)) {
            return Ok(false);
        }
        dialog::show(&text, confirm)
    })
    .await
    .map_err(io::Error::other)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starting_rio_leaves_legacy_attachments_alone() {
        assert!(!should_recover_started_rio("/legacy/rio.sock", true));
        assert!(!should_recover_started_rio("/legacy/rio.sock", false));
        assert!(!should_recover_started_rio(MANAGED_LABEL, true));
        assert!(should_recover_started_rio(MANAGED_LABEL, false));
    }
}
