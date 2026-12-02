//! Windows Integration menu and read-only managed voice attachment.

pub(super) mod native;
mod tcp_owner;
pub(super) mod wire;

use crate::{
    integration_protected_rio::LaunchTarget,
    local_rio_service::{self, StartError},
};
use kiki_runtime::supervisor::{LocalRioPortConflict, ProcessManager};
use native::{timed, Connection, IO_TIMEOUT};
use parking_lot::Mutex;
use std::{
    io,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
use tauri::{AppHandle, Manager};
use tokio::sync::oneshot;
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, HWND},
        UI::WindowsAndMessaging::{
            MessageBoxW, IDYES, MB_DEFBUTTON2, MB_ICONERROR, MB_ICONINFORMATION, MB_OK,
            MB_SETFOREGROUND, MB_YESNO, MESSAGEBOX_STYLE,
        },
    },
};

pub(super) const START: &str = "start-local-rio";
pub(super) const STOP: &str = "stop-local-rio";

pub(super) async fn connect_voice() -> io::Result<(tokio::net::TcpStream, String)> {
    connect_voice_with(Connection::open).await
}

async fn connect_voice_with(
    open: impl FnOnce() -> io::Result<Connection>,
) -> io::Result<(tokio::net::TcpStream, String)> {
    // The voice runtime retries. Preserve a busy open as evidence of a pipe
    // so a later missing pipe cannot select legacy voice for this generation.
    let mut connection = open().map_err(|error| {
        if error.raw_os_error() == Some(ERROR_FILE_NOT_FOUND.0 as i32) {
            io::Error::new(io::ErrorKind::NotFound, "No managed Rio management pipe")
        } else {
            io::Error::other(error)
        }
    })?;
    let (ready, _) = timed(IO_TIMEOUT, wire::inspect(&mut connection.stream))
        .await
        .map_err(io::Error::other)?;
    let ready = ready.ok_or_else(|| io::Error::other("Managed Rio is not ready"))?;
    let address = ready
        .address
        .parse::<std::net::SocketAddr>()
        .map_err(io::Error::other)?;
    let stream = timed(IO_TIMEOUT, tokio::net::TcpStream::connect(address))
        .await
        .map_err(io::Error::other)?;
    connection
        .process
        .verify_voice_stream(&stream, address)
        .map_err(io::Error::other)?;
    Ok((stream, ready.instance))
}

#[derive(Clone, Default)]
pub(super) struct MenuControl(Arc<MenuState>);

#[derive(Default)]
struct MenuState {
    busy: AtomicBool,
    closing: Mutex<bool>,
    target: Option<LaunchTarget>,
}

struct PendingAction(Arc<MenuState>);

impl Drop for PendingAction {
    fn drop(&mut self) {
        self.0.busy.store(false, Ordering::Release);
    }
}

impl MenuControl {
    pub(super) fn new(target: Option<&LaunchTarget>) -> Self {
        Self(Arc::new(MenuState {
            target: target.cloned(),
            ..MenuState::default()
        }))
    }

    pub(super) fn retire(&self) {
        *self.0.closing.lock() = true;
    }

    fn retiring(&self) -> bool {
        *self.0.closing.lock()
    }
}

pub(super) fn dispatch(app: &AppHandle, id: &str) {
    let Some(control) = app
        .try_state::<MenuControl>()
        .map(|state| state.inner().clone())
    else {
        return;
    };
    if control.retiring() || control.0.busy.swap(true, Ordering::AcqRel) {
        return;
    }
    let app = app.clone();
    let start = id == START;
    let action = PendingAction(Arc::clone(&control.0));
    tauri::async_runtime::spawn(async move {
        let _action = action;
        let result = if start {
            local_rio_service::ensure_running(
                control.0.target.as_ref(),
                &control.0.closing,
                |address| {
                    let wiring = app
                        .try_state::<crate::DesktopRuntime>()
                        .and_then(|runtime| runtime.application.wiring());
                    ProcessManager::local_rio_port_conflict(
                        wiring
                            .as_ref()
                            .map(|wiring| wiring.process_manager.as_ref()),
                        address,
                    )
                },
            )
            .await
            .map_err(start_error_message)
            .map(|ready| {
                Some(format!(
                    "Local Rio is ready.\n\nInstance: {}\nAddress: {}",
                    ready.instance, ready.address
                ))
            })
        } else {
            stop_service(&app, &control).await
        };
        if !control.retiring() {
            match result {
                Ok(Some(text)) => {
                    let _ = show(&app, &control, text, MB_OK | MB_ICONINFORMATION).await;
                }
                Ok(None) => {}
                Err(error) => {
                    let _ = show(&app, &control, error.to_string(), MB_OK | MB_ICONERROR).await;
                }
            }
        }
    });
}

fn start_error_message(error: StartError) -> io::Error {
    let (address, cause) = match error {
        StartError::PortConflict { address, cause } => (address, cause),
        StartError::Other(error) => return error,
    };
    let cause = match cause {
        LocalRioPortConflict::CoreAudio => "Integration's Core audio WebSocket",
        LocalRioPortConflict::AddressInUse => "another local listener",
    };
    io::Error::new(
        io::ErrorKind::AddrInUse,
        format!(
            "Local Rio could not start at {address}. The address is already used by {cause}. \
             Choose an unused port in --protected-rio, quit and reopen Integration with that \
             address, then retry Start."
        ),
    )
}

async fn stop_service(app: &AppHandle, control: &MenuControl) -> io::Result<Option<String>> {
    let preview = local_rio_service::preview_stop(control.0.target.as_ref()).await?;
    if !show(
        app,
        control,
        stop_text(preview.ready()),
        MB_YESNO | MB_DEFBUTTON2 | MB_ICONINFORMATION,
    )
    .await?
        || control.retiring()
    {
        return Ok(None);
    }
    preview.confirm().await?;
    Ok(Some("The selected local Rio instance stopped.".into()))
}

fn stop_text(ready: &wire::Ready) -> String {
    let clients = if ready.clients.is_empty() {
        "Connected clients: none".to_owned()
    } else {
        let rows = ready
            .clients
            .iter()
            .map(|client| {
                format!(
                    "{} ({})",
                    display_text(&client.label),
                    display_text(&client.id)
                )
            })
            .collect::<Vec<_>>();
        format!("Connected clients:\n{}", rows.join("\n"))
    };
    format!(
        "{}\n\n{}\n\nInstance: {}\n\nStop this Rio instance?",
        ready.impact, clients, ready.instance
    )
}

fn display_text(value: &str) -> String {
    // Keep labels inside their roster line, including when a peer sends control characters.
    value
        .chars()
        .map(|character| {
            if character.is_control() {
                '�'
            } else {
                character
            }
        })
        .collect()
}

pub(super) async fn restart_notice(app: &AppHandle, message: String) {
    if let Some(control) = app
        .try_state::<MenuControl>()
        .map(|state| state.inner().clone())
    {
        let _ = show(app, &control, message, MB_OK | MB_ICONERROR).await;
    }
}

async fn show(
    app: &AppHandle,
    control: &MenuControl,
    text: String,
    style: MESSAGEBOX_STYLE,
) -> io::Result<bool> {
    let target = app.clone();
    let control = control.clone();
    let (result, receipt) = oneshot::channel();
    app.run_on_main_thread(move || {
        if control.retiring() || result.is_closed() {
            return;
        }
        let Some(parent) = target
            .get_webview_window("main")
            .and_then(|window| window.hwnd().ok())
        else {
            let _ = result.send(Err(io::Error::other("Integration window is unavailable")));
            return;
        };
        let text: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        // SAFETY: this runs on the owning UI thread with an existing HWND, and
        // the NUL-terminated text outlives the synchronous dialog.
        let chosen = unsafe {
            MessageBoxW(
                HWND(parent.0),
                PCWSTR(text.as_ptr()),
                w!("Local Rio service"),
                style | MB_SETFOREGROUND,
            )
        };
        let _ = result.send(if chosen.0 == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(chosen == IDYES)
        });
    })
    .map_err(io::Error::other)?;
    receipt.await.map_err(io::Error::other)?
}

#[cfg(test)]
mod tests;
