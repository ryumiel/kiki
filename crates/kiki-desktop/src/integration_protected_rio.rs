//! Nonblocking I/O for the Integration pairing stream after authentication.

use std::{
    ffi::OsString,
    io::{self, Cursor, IoSlice, Read, Write},
    net::SocketAddr,
    sync::Arc,
    task::{Context, Poll},
};

use kiki_runtime::protected_rio_transport::{
    ProtectedRioAlpn, ProtectedRioConnectError, ProtectedRioConnector, ProtectedRioIo,
    ProtectedRioStream,
};
use rustls::ClientConnection;
use tokio::{io::ReadBuf, net::TcpStream};

use crate::{
    client_transport::Endpoint,
    desktop_rio_profile,
    native_client::SharedServerContract,
    protected_rio::{AuthenticatedStream, PairingError},
};

pub(super) const RESTART: &str = "integration-restart-rio-conversation";
pub(super) const SELECT_VOICE: &str = "integration-select-rio-voice";
pub(super) const TRAINING_START: &str = "integration-start-client-training";
pub(super) const TRAINING_END: &str = "integration-end-client-training";

pub(super) fn training_from_menu(app: &tauri::AppHandle, start: bool) {
    use crate::client::{ClientActivityOperation, ClientState};
    use tauri::Manager;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(client) = app.try_state::<ClientState>() else { return; };
        let owner = client.training_owner();
        let expected_revision = client.snapshot().shared_activity.as_ref()
            .map(|view| view.activity_revision.to_string());
        let (available, operation) = if start {
            (owner.ready, ClientActivityOperation::TrainingStart { expected_revision: expected_revision.clone() })
        } else {
            (owner.active, ClientActivityOperation::TrainingEnd { expected_revision: expected_revision.clone() })
        };
        if !available || expected_revision.is_none() {
            let message = "The connected Rio has no available client-owned Training activity".to_owned();
            #[cfg(windows)]
            super::integration_rio::restart_notice(&app, message).await;
            #[cfg(target_os = "macos")]
            super::frontend_rio::restart_notice(&app, message).await;
            return;
        }
        let result = client.client_module_activity(operation).await;
        if let Err(error) = result {
            #[cfg(windows)]
            super::integration_rio::restart_notice(&app, error.to_string()).await;
            #[cfg(target_os = "macos")]
            super::frontend_rio::restart_notice(&app, error.to_string()).await;
        }
    });
}

pub(super) fn observe_training_loss(app: &tauri::AppHandle, mut losses: tokio::sync::watch::Receiver<u64>) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        while losses.changed().await.is_ok() {
            let message = "Training became unavailable. Start a new drill from the Integration menu.".to_owned();
            #[cfg(windows)]
            super::integration_rio::restart_notice(&app, message).await;
            #[cfg(target_os = "macos")]
            super::frontend_rio::restart_notice(&app, message).await;
        }
    });
}

pub(super) fn control_from_menu(app: &tauri::AppHandle, select_voice: bool) {
    use tauri::Manager;
    let Some(control) =
        app.try_state::<kiki_runtime::protected_rio_transport::ConversationRestart>()
    else {
        return;
    };
    if select_voice {
        finish_control(app, control.select_voice());
    } else {
        finish_control(app, control.restart_conversation());
    }
}

fn finish_control(
    app: &tauri::AppHandle,
    requested: io::Result<impl std::future::Future<Output = io::Result<()>> + Send + 'static>,
) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let outcome = match requested {
            Ok(reply) => reply.await,
            Err(error) => Err(error),
        };
        if let Err(error) = outcome {
            #[cfg(windows)]
            super::integration_rio::restart_notice(&app, error.to_string()).await;
            #[cfg(target_os = "macos")]
            super::frontend_rio::restart_notice(&app, error.to_string()).await;
        }
    });
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LaunchTarget {
    pub(super) address: SocketAddr,
    pub(super) local_profile: Option<String>,
}

pub(super) fn launch_target(args: &[OsString]) -> io::Result<Option<LaunchTarget>> {
    if !args.first().is_some_and(|arg| arg == "--protected-rio") {
        if args.iter().any(|arg| arg == "--local-rio-profile") {
            return Err(invalid_launch_target());
        }
        return Ok(None);
    }
    let Some(address) = args
        .get(1)
        .and_then(|endpoint| endpoint.to_str())
        .filter(|endpoint| endpoint.starts_with("tls+v3://"))
        .and_then(Endpoint::protected_address)
    else {
        return Err(invalid_launch_target());
    };
    let local_profile = match &args[2..] {
        [] => None,
        [flag, profile] if flag == "--local-rio-profile" && address.ip().is_loopback() => Some(
            profile
                .to_str()
                .filter(|name| valid_local_profile(name))
                .ok_or_else(invalid_launch_target)?
                .to_owned(),
        ),
        _ => return Err(invalid_launch_target()),
    };
    Ok(Some(LaunchTarget {
        address,
        local_profile,
    }))
}

pub(super) fn valid_local_profile(name: &str) -> bool {
    (1..=48).contains(&name.len())
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn invalid_launch_target() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "--protected-rio requires a numeric tls+v3:// address and nonzero port. --local-rio-profile requires a loopback address and valid host profile name.",
    )
}

pub(super) fn connector(app: &tauri::AppHandle, address: SocketAddr) -> ProtectedRioConnector {
    use tauri::Manager;
    let inbox = app.try_state::<crate::client_transport::VoiceInbox>().map(|s| s.inner().clone());
    let folder = desktop_rio_profile::folder(app).ok();
    profile_connector(folder, address, inbox)
}

pub(super) fn profile_connector(
    folder: Option<std::path::PathBuf>,
    address: SocketAddr,
    inbox: Option<crate::client_transport::VoiceInbox>,
) -> ProtectedRioConnector {
    Arc::new(move |admission| {
        let folder = folder.clone();
        let inbox = inbox.clone();
        Box::pin(async move {
            let folder = folder.ok_or(ProtectedRioConnectError::ProfileUnavailable)?;
            let authenticated =
                desktop_rio_profile::connect_integration(folder, address, admission)
                    .await
                    .map_err(|error| ProtectedRioConnectError::Transport(io::Error::other(error)))?
                    .map_err(connect_error)?;
            IntegrationRioTls::paired(authenticated,inbox)
                .map_err(ProtectedRioConnectError::Transport)
        })
    })
}

pub(super) fn connect_error(error: PairingError) -> ProtectedRioConnectError {
    match error {
        PairingError::IdentityChanged => ProtectedRioConnectError::IdentityChanged,
        PairingError::ReenrollmentRequired => ProtectedRioConnectError::ReenrollmentRequired,
        PairingError::Storage => ProtectedRioConnectError::ProfileUnavailable,
        PairingError::Unavailable => ProtectedRioConnectError::Transport(io::Error::other(error)),
        _ => ProtectedRioConnectError::CredentialRejected,
    }
}

pub(super) struct IntegrationRioTls {
    socket: Option<TcpStream>,
    tls: ClientConnection,
    submitted: u64,
    settings_identity: Option<String>,
    prefix: Cursor<Vec<u8>>,
    alpn: ProtectedRioAlpn,
    shared_contract: Option<SharedServerContract>,
    feedback: Option<kiki_runtime::protected_rio_transport::FeedbackSink>,
}

impl IntegrationRioTls {
    pub(super) fn paired(
        authenticated: AuthenticatedStream,
        inbox: Option<crate::client_transport::VoiceInbox>,
    ) -> io::Result<ProtectedRioStream> {
        let feedback = authenticated.feedback_identity().zip(inbox).map(|(host, inbox)| inbox.sink(host));
        let mut stream = Self::from_authenticated(authenticated)?;
        stream.feedback = feedback;
        Ok(Box::new(stream))
    }

    pub(super) fn from_authenticated(authenticated: AuthenticatedStream) -> io::Result<Self> {
        let settings_identity = authenticated.settings_identity();
        let shared = authenticated.shared_conversation();
        let shared_contract = shared
            .then(SharedServerContract::load)
            .transpose()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let alpn = if shared {
            ProtectedRioAlpn::SharedConversation
        } else {
            ProtectedRioAlpn::VoiceV3
        };
        let (tls, socket, prefix) = authenticated.into_integration_parts();
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket: Some(TcpStream::from_std(socket)?),
            tls,
            submitted: 0,
            settings_identity,
            prefix: Cursor::new(prefix),
            alpn,
            shared_contract,
            feedback: None,
        })
    }
}

impl ProtectedRioIo for IntegrationRioTls {
    fn settings_identity(&self) -> Option<String> {
        self.settings_identity.clone()
    }

    fn feedback_sink(&self) -> Option<kiki_runtime::protected_rio_transport::FeedbackSink> {
        self.feedback.clone()
    }

    fn alpn(&self) -> ProtectedRioAlpn {
        self.alpn
    }

    fn validate_shared_server_frame(&self, frame: &serde_json::Value) -> io::Result<()> {
        self.shared_contract
            .as_ref()
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "Shared Rio was not negotiated")
            })?
            .validate(frame)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    fn poll_read_plain(
        &mut self,
        cx: &mut Context<'_>,
        dst: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let Some(socket) = &self.socket else {
            return Poll::Ready(Err(io::ErrorKind::NotConnected.into()));
        };
        if dst.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        let count = self.prefix.read(dst.initialize_unfilled())?;
        if count > 0 {
            dst.advance(count);
            return Poll::Ready(Ok(()));
        }

        // rustls StreamOwned may flush ciphertext from its Read implementation.
        // Drive only the TLS reader here and leave every socket write to the owner.
        for _ in 0..8 {
            match self.tls.reader().read(dst.initialize_unfilled()) {
                Ok(count) => {
                    dst.advance(count);
                    return Poll::Ready(Ok(()));
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Poll::Ready(Err(error)),
            }
            match self.tls.read_tls(&mut ReadSocket(socket)) {
                Ok(_) => {
                    self.tls
                        .process_new_packets()
                        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::task::ready!(socket.poll_read_ready(cx))?;
                }
                Err(error) => return Poll::Ready(Err(error)),
            }
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    }

    fn poll_write_ready(&self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match &self.socket {
            Some(socket) => socket.poll_write_ready(cx),
            None => Poll::Ready(Err(io::ErrorKind::NotConnected.into())),
        }
    }

    fn try_queue_plain(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.socket.is_none() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let count = self.tls.writer().write(bytes)?;
        if count == 0 && !bytes.is_empty() && self.tls.wants_write() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(count)
    }

    fn submitted_bytes(&self) -> u64 {
        self.submitted
    }

    fn try_flush_tls(&mut self) -> io::Result<()> {
        let socket = self.socket.as_ref().ok_or(io::ErrorKind::NotConnected)?;
        self.tls.writer().flush()?;
        if self.tls.wants_write() {
            let count = self.tls.write_tls(&mut WriteSocket(socket))?;
            if count == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            self.submitted = self.submitted.saturating_add(count as u64);
        }
        if self.tls.wants_write() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(())
    }

    fn abort(&mut self) {
        self.socket.take();
    }
}

pub(super) struct ReadSocket<'a>(pub(super) &'a TcpStream);

impl Read for ReadSocket<'_> {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        self.0.try_read(dst)
    }
}

pub(super) struct WriteSocket<'a>(pub(super) &'a TcpStream);

impl Write for WriteSocket<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.try_write(bytes)
    }

    fn write_vectored(&mut self, bytes: &[IoSlice<'_>]) -> io::Result<usize> {
        self.0.try_write_vectored(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integration_requires_an_explicit_valid_protected_launch_target() {
        assert_eq!(launch_target(&[]).unwrap(), None);
        assert!(launch_target(&["--protected-rio".into()]).is_err());
        assert!(launch_target(&["--protected-rio".into(), "127.0.0.1:7202".into()]).is_err());
        assert!(launch_target(&["--protected-rio".into(), "tls+v3://127.0.0.1:0".into()]).is_err());
        assert_eq!(
            launch_target(&["--protected-rio".into(), "tls+v3://127.0.0.1:7202".into()]).unwrap(),
            Some(LaunchTarget {
                address: "127.0.0.1:7202".parse().unwrap(),
                local_profile: None
            }),
        );
        assert_eq!(
            launch_target(&["--protected-rio".into(), "tls+v3://192.0.2.1:7202".into()]).unwrap(),
            Some(LaunchTarget {
                address: "192.0.2.1:7202".parse().unwrap(),
                local_profile: None
            }),
        );
    }

    #[test]
    fn local_profile_requires_an_explicit_protected_loopback() {
        let args = |address: &str, name: &str| {
            [
                "--protected-rio".into(),
                address.into(),
                "--local-rio-profile".into(),
                name.into(),
            ]
        };
        assert_eq!(
            launch_target(&args("tls+v3://[::1]:7202", "home-rio")).unwrap(),
            Some(LaunchTarget {
                address: "[::1]:7202".parse().unwrap(),
                local_profile: Some("home-rio".into())
            })
        );
        assert!(launch_target(&args("tls+v3://192.168.1.10:7202", "home-rio")).is_err());
        assert!(launch_target(&args("tls+v3://127.0.0.1:0", "home-rio")).is_err());
        assert!(launch_target(&args("tls+v3://127.0.0.1:7202", "-bad")).is_err());
        assert!(launch_target(&["--local-rio-profile".into(), "home-rio".into()]).is_err());
    }
}
