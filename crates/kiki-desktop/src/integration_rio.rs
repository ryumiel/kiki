//! Desktop-only controls for Rio's existing same-account management pipe.

pub(super) mod native;
mod tcp_owner;
pub(super) mod wire;

use crate::integration_protected_rio::LaunchTarget;
use kiki_runtime::supervisor::{LocalRioPortConflict, ProcessManager};
use native::Connection;
use std::{
    io,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager};
use tokio::{process::Command, sync::oneshot, time::timeout};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, HWND},
        System::Threading::CREATE_NO_WINDOW,
        UI::WindowsAndMessaging::{
            MessageBoxW, IDYES, MB_DEFBUTTON2, MB_ICONERROR, MB_ICONINFORMATION, MB_OK,
            MB_SETFOREGROUND, MB_YESNO, MESSAGEBOX_STYLE,
        },
    },
};

pub(super) const START: &str = "start-local-rio";
pub(super) const STOP: &str = "stop-local-rio";
const IO_TIMEOUT: Duration = Duration::from_secs(5);
const CONFIRMATION_TIMEOUT: Duration = Duration::from_secs(60);
const RETIREMENT_TIMEOUT: Duration = Duration::from_secs(10);
const START_TIMEOUT: Duration = Duration::from_secs(20);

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
    retiring: AtomicBool,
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
        self.0.retiring.store(true, Ordering::Release);
    }

    fn retiring(&self) -> bool {
        self.0.retiring.load(Ordering::Acquire)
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
            start_service(&control, |address| {
                let wiring = app
                    .try_state::<crate::DesktopRuntime>()
                    .and_then(|runtime| runtime.application.wiring());
                ProcessManager::local_rio_port_conflict(
                    wiring.as_ref().map(|wiring| wiring.process_manager.as_ref()),
                    address,
                )
            })
            .await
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

async fn start_service(
    control: &MenuControl,
    port_conflict: impl FnOnce(SocketAddr) -> Option<LocalRioPortConflict>,
) -> io::Result<wire::Ready> {
    let target = control.0.target.as_ref();
    let protected = target.map(local_target).transpose()?;
    match connect().await {
        Ok(mut connection) => {
            if let (Some(ready), _) = timed(
                IO_TIMEOUT,
                wire::inspect_managed(&mut connection.stream, protected.is_some()),
            )
            .await?
            {
                return selected_ready(ready, protected);
            }
            if protected.is_some() {
                return Err(io::Error::other("Local Rio is not ready"));
            }
        }
        Err(error) if error.raw_os_error() == Some(ERROR_FILE_NOT_FOUND.0 as i32) => {}
        Err(error) => return Err(error),
    }
    if control.retiring() {
        return Err(io::Error::other("Integration is closing"));
    }
    let mut command = start_command(&find_rio(&std::env::current_exe()?)?);
    if let Some((address, profile)) = protected {
        command.args(["-pairing-profile", profile, "-listen", &address.to_string()]);
    }
    if let Err(error) = launch(command).await {
        let Some((address, _)) = protected else {
            return Err(error);
        };
        // A concurrently started protected instance may have selected a
        // different provider. Reuse it only after checking its actual status.
        return match ready_service(protected).await {
            Ok(ready) => Ok(ready),
            Err(_) => Err(describe_start_failure(error, address, port_conflict(address))),
        };
    }
    ready_service(protected).await
}

fn describe_start_failure(
    error: io::Error,
    address: SocketAddr,
    conflict: Option<LocalRioPortConflict>,
) -> io::Error {
    let cause = match conflict {
        Some(LocalRioPortConflict::CoreAudio) => "Integration's Core audio WebSocket",
        Some(LocalRioPortConflict::AddressInUse) => "another local listener",
        None => return error,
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

async fn ready_service(protected: Option<(std::net::SocketAddr, &str)>) -> io::Result<wire::Ready> {
    let mut connection = connect().await?;
    let ready = timed(
        IO_TIMEOUT,
        wire::inspect_managed(&mut connection.stream, protected.is_some()),
    )
    .await?
    .0
    .ok_or_else(|| io::Error::other("Local Rio did not report readiness"))?;
    selected_ready(ready, protected)
}

fn local_target(target: &LaunchTarget) -> io::Result<(std::net::SocketAddr, &str)> {
    target
        .local_profile
        .as_deref()
        .map(|name| (target.address, name))
        .ok_or_else(|| {
            io::Error::other(
                "Select a protected loopback address and local Rio profile before managing it.",
            )
        })
}

fn selected_ready(
    ready: wire::Ready,
    protected: Option<(std::net::SocketAddr, &str)>,
) -> io::Result<wire::Ready> {
    if let Some((address, name)) = protected {
        if !ready.matches_protected_target(address, Some(name)) {
            return Err(io::Error::other(
                "Local Rio is running with a different protected profile or address.",
            ));
        }
    }
    Ok(ready)
}

fn find_rio(executable: &Path) -> io::Result<PathBuf> {
    let sibling = executable.with_file_name("kiki-rio.exe");
    if sibling.is_file() {
        return Ok(sibling);
    }
    // The Go readme's ordinary development build emits this binary. A retail
    // installation may instead supply the binary beside Integration.
    if let Some(root) = executable.ancestors().skip(1).find(|root| {
        root.join(".git").exists()
            && root.join("Cargo.toml").is_file()
            && root.join("kiki-rio").join("go.mod").is_file()
    }) {
        let candidate = root.join("kiki-rio").join("kiki-rio.exe");
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(io::Error::new(io::ErrorKind::NotFound,
        "Kiki Rio executable was not found. Build kiki-rio.exe in the project's kiki-rio folder or provide it beside Integration."))
}

async fn connect() -> io::Result<Connection> {
    timed(IO_TIMEOUT, async {
        loop {
            match Connection::open() {
                Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                result => return result,
            }
        }
    })
    .await
}

fn start_command(binary: &Path) -> Command {
    let mut command = Command::new(binary);
    command
        .args(["start", "-provider", "deterministic"])
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    command
}

async fn launch(mut command: Command) -> io::Result<()> {
    let status = timed(START_TIMEOUT, command.status()).await?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "Local Rio Start was not confirmed ({status})"
        )));
    }
    Ok(())
}

struct StopPreview {
    connection: Connection,
    ready: wire::Ready,
    requested_at: Instant,
}

impl StopPreview {
    async fn open(target: Option<&LaunchTarget>) -> io::Result<Self> {
        let mut connection = connect().await?;
        let (ready, requested_at) =
            timed(IO_TIMEOUT, inspect_stop(&mut connection.stream, target)).await?;
        Ok(Self {
            connection,
            ready,
            requested_at,
        })
    }

    fn text(&self) -> String {
        let clients = if self.ready.clients.is_empty() {
            "Connected clients: none".to_owned()
        } else {
            let rows = self
                .ready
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
            self.ready.impact, clients, self.ready.instance
        )
    }

    async fn confirm(mut self) -> io::Result<()> {
        if self.requested_at.elapsed() >= CONFIRMATION_TIMEOUT {
            return Err(io::Error::other(
                "The Stop confirmation expired. Open a fresh preview.",
            ));
        }
        let result = timed(RETIREMENT_TIMEOUT, async {
            wire::retire(&mut self.connection.stream, &self.ready).await?;
            self.connection.process.wait_clean_exit().await
        })
        .await;
        result
            .map_err(|error| io::Error::other(format!("Local Rio Stop was not confirmed: {error}")))
    }
}

async fn stop_service(app: &AppHandle, control: &MenuControl) -> io::Result<Option<String>> {
    let preview = StopPreview::open(control.0.target.as_ref()).await?;
    if !show(
        app,
        control,
        preview.text(),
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

async fn inspect_stop<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    stream: &mut tokio::io::BufReader<S>,
    target: Option<&LaunchTarget>,
) -> io::Result<(wire::Ready, Instant)> {
    let (ready, requested_at) = wire::inspect_managed(stream, target.is_some()).await?;
    let ready =
        ready.ok_or_else(|| io::Error::other("Local Rio is not ready for a Stop preview"))?;
    if let Some(target) = target {
        if !target.address.ip().is_loopback()
            || !ready.matches_protected_target(target.address, target.local_profile.as_deref())
        {
            return Err(io::Error::other(
                "The selected protected Rio does not match the ready local instance.",
            ));
        }
    }
    Ok((ready, requested_at))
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

async fn timed<T>(
    duration: Duration,
    future: impl std::future::Future<Output = io::Result<T>>,
) -> io::Result<T> {
    timeout(duration, future)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Local Rio did not respond in time"))?
}

#[cfg(test)]
mod tests;
