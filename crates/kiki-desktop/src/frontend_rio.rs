//! Frontend's private menu for the service on this computer.
mod cli;
mod dialog;

use crate::client::ClientState;
use std::{
    io,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
use tauri::{
    menu::{Menu, SubmenuBuilder},
    AppHandle, Manager,
};
#[cfg(windows)]
use tokio::sync::oneshot;

const START: &str = "frontend-start-local-rio";
const STOP: &str = "frontend-stop-local-rio";

struct LocalMenu {
    local_endpoint: String,
    retiring: AtomicBool,
    busy: AtomicBool,
}

impl LocalMenu {
    fn active(&self, app: &AppHandle) -> bool {
        !self.retiring.load(Ordering::Acquire)
            && app
                .try_state::<ClientState>()
                .is_some_and(|state| state.snapshot().endpoint == self.local_endpoint)
    }
}

struct Pending(Arc<LocalMenu>);

impl Drop for Pending {
    fn drop(&mut self) {
        self.0.busy.store(false, Ordering::Release);
    }
}

pub(super) fn install(app: &AppHandle, default_endpoint: &Path) -> tauri::Result<()> {
    let control = Arc::new(LocalMenu {
        local_endpoint: default_endpoint.display().to_string(),
        retiring: AtomicBool::new(false),
        busy: AtomicBool::new(false),
    });
    // Windows Frontend does not yet publish a configured v3 destination.
    if cfg!(windows) && std::env::var_os("KIKI_RIO_CLIENT_ENDPOINT").is_some() {
        return Ok(());
    }
    if !control.active(app) {
        return Ok(());
    }
    let local = SubmenuBuilder::new(app, "Local Rio")
        .text(START, "Start or reuse local Rio")
        .text(STOP, "Stop local Rio…")
        .build()?;
    let menu = match app.menu() {
        Some(menu) => menu,
        None => Menu::new(app)?,
    };
    menu.append(&local)?;
    app.set_menu(menu)?;
    app.manage(control);
    app.on_menu_event(|app, event| dispatch(app, event.id.as_ref()));
    Ok(())
}

pub(super) fn retire(app: &AppHandle) {
    if let Some(control) = app.try_state::<Arc<LocalMenu>>() {
        control.retiring.store(true, Ordering::Release);
    }
}

pub(super) fn dispatch(app: &AppHandle, id: &str) {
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
    let pending = Pending(Arc::clone(&control));
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _pending = pending;
        let result = manage(&app, &control, start).await;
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

async fn manage(
    app: &AppHandle,
    control: &Arc<LocalMenu>,
    start: bool,
) -> io::Result<Option<String>> {
    let binary = cli::binary_from(&std::env::current_exe()?)?;
    if !control.active(app) {
        return Ok(None);
    }
    if start {
        let ready = cli::start(&binary).await?;
        return Ok(Some(format!(
            "Local Rio is ready.\n\nInstance: {}\nAddress: {}",
            ready.instance, ready.address
        )));
    }

    let preview = cli::StopPreview::open(&binary).await?;
    if !prompt(app, control, preview.text.clone(), true).await? || !control.active(app) {
        return Ok(None);
    }
    preview.confirm().await?;
    Ok(Some("The selected local Rio instance stopped.".into()))
}

#[cfg(windows)]
async fn prompt(
    app: &AppHandle,
    control: &Arc<LocalMenu>,
    text: String,
    confirm: bool,
) -> io::Result<bool> {
    let (sender, receiver) = oneshot::channel();
    let target = app.clone();
    let control = Arc::clone(control);
    app.run_on_main_thread(move || {
        if !control.active(&target) || sender.is_closed() {
            let _ = sender.send(Ok(false));
            return;
        }
        let _ = sender.send(dialog::show(&target, &text, confirm));
    })
    .map_err(io::Error::other)?;
    receiver.await.map_err(io::Error::other)?
}

#[cfg(target_os = "macos")]
async fn prompt(
    app: &AppHandle,
    control: &Arc<LocalMenu>,
    text: String,
    confirm: bool,
) -> io::Result<bool> {
    let target = app.clone();
    let control = Arc::clone(control);
    // CoreFoundation's system alert waits synchronously on its calling thread.
    // Keep Frontend's event loop available to process quit and target changes.
    tokio::task::spawn_blocking(move || {
        if !control.active(&target) {
            return Ok(false);
        }
        dialog::show(&text, confirm)
    })
    .await
    .map_err(io::Error::other)?
}
