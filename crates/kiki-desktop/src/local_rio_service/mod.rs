//! Host-local lifecycle operations for Windows Integration.

use crate::{
    integration_protected_rio::LaunchTarget,
    integration_rio::{
        native::{timed, Connection, IO_TIMEOUT},
        wire,
    },
};
use kiki_runtime::supervisor::LocalRioPortConflict;
use parking_lot::Mutex;
use std::{
    io,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::process::Command;
use windows::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY},
    System::Threading::CREATE_NO_WINDOW,
};

const CONFIRMATION_TIMEOUT: Duration = Duration::from_secs(60);
const RETIREMENT_TIMEOUT: Duration = Duration::from_secs(10);
const START_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug)]
pub(super) enum StartError {
    PortConflict {
        address: SocketAddr,
        cause: LocalRioPortConflict,
    },
    Other(io::Error),
}

impl From<io::Error> for StartError {
    fn from(error: io::Error) -> Self {
        Self::Other(error)
    }
}

pub(super) async fn ensure_running(
    target: Option<&LaunchTarget>,
    closing: &Mutex<bool>,
    port_conflict: impl FnOnce(SocketAddr) -> Option<LocalRioPortConflict>,
) -> Result<wire::Ready, StartError> {
    let protected = target.map(local_target).transpose()?;
    match connect().await {
        Ok(mut connection) => {
            if let (Some(ready), _) = timed(
                IO_TIMEOUT,
                wire::inspect_managed(&mut connection.stream, protected.is_some()),
            )
            .await?
            {
                return selected_ready(ready, protected).map_err(StartError::from);
            }
            if protected.is_some() {
                return Err(io::Error::other("Local Rio is not ready").into());
            }
        }
        Err(error) if error.raw_os_error() == Some(ERROR_FILE_NOT_FOUND.0 as i32) => {}
        Err(error) => return Err(error.into()),
    }
    let mut command = start_command(&find_rio(&std::env::current_exe()?)?);
    if let Some((address, profile)) = protected {
        command.args(["-pairing-profile", profile, "-listen", &address.to_string()]);
    }
    if let Err(error) = launch(command, closing).await {
        let Some(protected) = protected else {
            return Err(error.into());
        };
        return recover_failed_start(error, protected, inspect_ready(true).await, port_conflict);
    }
    selected_ready(inspect_ready(protected.is_some()).await?, protected).map_err(StartError::from)
}

fn recover_failed_start(
    error: io::Error,
    protected: (SocketAddr, &str),
    reinspection: io::Result<wire::Ready>,
    port_conflict: impl FnOnce(SocketAddr) -> Option<LocalRioPortConflict>,
) -> Result<wire::Ready, StartError> {
    let (address, _) = protected;
    // Another Rio can be Ready while this launch's requested port is still occupied.
    match reinspection.and_then(|ready| selected_ready(ready, Some(protected))) {
        Ok(ready) => Ok(ready),
        Err(_) => match port_conflict(address) {
            Some(cause) => Err(StartError::PortConflict { address, cause }),
            None => Err(error.into()),
        },
    }
}

async fn inspect_ready(allow_protected: bool) -> io::Result<wire::Ready> {
    let mut connection = connect().await?;
    timed(
        IO_TIMEOUT,
        wire::inspect_managed(&mut connection.stream, allow_protected),
    )
    .await?
    .0
    .ok_or_else(|| io::Error::other("Local Rio did not report readiness"))
}

fn local_target(target: &LaunchTarget) -> io::Result<(SocketAddr, &str)> {
    target
        .local_profile
        .as_deref()
        .filter(|_| target.address.ip().is_loopback())
        .map(|name| (target.address, name))
        .ok_or_else(|| {
            io::Error::other(
                "Select a protected loopback address and local Rio profile before managing it.",
            )
        })
}

fn selected_ready(
    ready: wire::Ready,
    protected: Option<(SocketAddr, &str)>,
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

async fn launch(mut command: Command, closing: &Mutex<bool>) -> io::Result<()> {
    let mut child = {
        // Serialize child creation with the menu's transition to closing.
        let closing = closing.lock();
        if *closing {
            return Err(io::Error::other("Integration is closing"));
        }
        command.spawn()?
    };
    let status = timed(START_TIMEOUT, child.wait()).await?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "Local Rio Start was not confirmed ({status})"
        )));
    }
    Ok(())
}

pub(super) struct StopPreview {
    connection: Connection,
    ready: wire::Ready,
    requested_at: Instant,
}

pub(super) async fn preview_stop(target: Option<&LaunchTarget>) -> io::Result<StopPreview> {
    let mut connection = connect().await?;
    let (ready, requested_at) =
        timed(IO_TIMEOUT, inspect_stop(&mut connection.stream, target)).await?;
    Ok(StopPreview {
        connection,
        ready,
        requested_at,
    })
}

impl StopPreview {
    pub(super) fn ready(&self) -> &wire::Ready {
        &self.ready
    }

    pub(super) async fn confirm(mut self) -> io::Result<()> {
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

#[cfg(test)]
mod tests;
