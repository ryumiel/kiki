use std::{
    ffi::c_void,
    io,
    os::windows::io::{AsRawHandle, OwnedHandle},
    process::Command,
    thread,
    time::Duration,
};

use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::windows::named_pipe::NamedPipeServer,
    runtime::Runtime,
    sync::oneshot,
};
use windows::Win32::Foundation::{HANDLE, WAIT_TIMEOUT};
use windows::Win32::System::Threading::WaitForSingleObject;

const CHANNEL_CONNECT_LIMIT: Duration = Duration::from_secs(30);

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetNamedPipeClientProcessId(pipe: *mut c_void, pid: *mut u32) -> i32;
}

pub(super) struct PendingOutput(Option<Output>);

struct Output {
    runtime: Runtime,
    logs: NamedPipeServer,
    status: NamedPipeServer,
}

impl PendingOutput {
    pub(super) fn bind(command: &mut Command) -> io::Result<Self> {
        let base = format!(r"\\.\pipe\kiki-rio-{}", uuid::Uuid::new_v4());
        let log_name = format!("{base}-log");
        let status_name = format!("{base}-status");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()?;
        let streams = {
            let _enter = runtime.enter();
            use crate::application::frontend_activation::create_private_stream;
            create_private_stream(&log_name)
                .and_then(|logs| Ok((logs, create_private_stream(&status_name)?)))
        };
        let (logs, status) = match streams {
            Ok(streams) => streams,
            Err(error) => {
                runtime.shutdown_background();
                return Err(error);
            }
        };
        command.env("KIKI_MANAGED_RIO_LOG_PIPE", log_name);
        command.env("KIKI_MANAGED_RIO_STATUS_PIPE", status_name);
        Ok(Self(Some(Output {
            runtime,
            logs,
            status,
        })))
    }

    pub(super) fn start(
        mut self,
        process: OwnedHandle,
        pid: u32,
        mut log: impl FnMut(Option<&str>) + Send + 'static,
        mut status: impl FnMut(Option<&str>) + Send + 'static,
    ) -> io::Result<oneshot::Sender<()>> {
        let (cancel, stop) = oneshot::channel();
        thread::Builder::new()
            .name("rio-managed-output".into())
            .spawn(move || {
                let Output {
                    runtime,
                    logs,
                    status: states,
                } = self.0.take().expect("pending managed output");
                runtime.block_on(async {
                    tokio::select! {
                        () = async {
                            tokio::join!(
                                read_channel(logs, &process, pid, "log", &mut log),
                                read_channel(states, &process, pid, "status", &mut status),
                            );
                        } => {},
                        _ = stop => {},
                    }
                });
            })?;
        Ok(cancel)
    }
}

impl Drop for PendingOutput {
    fn drop(&mut self) {
        if let Some(Output {
            runtime,
            logs,
            status,
        }) = self.0.take()
        {
            drop((logs, status));
            runtime.shutdown_background();
        }
    }
}

async fn read_channel(
    pipe: NamedPipeServer,
    process: &OwnedHandle,
    pid: u32,
    label: &str,
    on_line: &mut impl FnMut(Option<&str>),
) {
    if let Err(error) = read_authenticated(pipe, process, pid, on_line).await {
        log::warn!("[Supervisor] Rio {label} channel closed: {error}");
    }
    on_line(None);
}

async fn read_authenticated(
    mut pipe: NamedPipeServer,
    process: &OwnedHandle,
    pid: u32,
    on_line: &mut impl FnMut(Option<&str>),
) -> io::Result<()> {
    tokio::time::timeout(CHANNEL_CONNECT_LIMIT, pipe.connect()).await??;
    let mut peer = 0;
    // SAFETY: the connected pipe and retained process handles are live,
    // and peer is a writable DWORD output.
    let found = unsafe { GetNamedPipeClientProcessId(pipe.as_raw_handle(), &mut peer) };
    if found == 0 {
        return Err(io::Error::last_os_error());
    }
    // Checking that the retained process is still live rules out a recycled PID.
    if peer != pid
        || unsafe { WaitForSingleObject(HANDLE(process.as_raw_handle()), 0) } != WAIT_TIMEOUT
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "unexpected Rio pipe client",
        ));
    }
    pipe.write_all(&[1]).await?;
    let mut lines = BufReader::new(pipe).lines();
    while let Some(line) = lines.next_line().await? {
        on_line(Some(&line));
    }
    Ok(())
}

#[cfg(test)]
#[path = "windows_output/tests.rs"]
mod tests;
