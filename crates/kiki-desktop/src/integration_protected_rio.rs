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

pub(super) fn launch_target(args: &[OsString]) -> io::Result<Option<SocketAddr>> {
    if !args.first().is_some_and(|arg| arg == "--protected-rio") {
        return Ok(None);
    }
    if let [_, endpoint] = args {
        if let Some(address) = endpoint
            .to_str()
            .filter(|endpoint| endpoint.starts_with("tls+v3://"))
            .and_then(Endpoint::protected_address)
        {
            return Ok(Some(address));
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "--protected-rio requires a tls+v3:// address with a numeric host and nonzero port",
    ))
}

pub(super) fn connector(app: &tauri::AppHandle, address: SocketAddr) -> ProtectedRioConnector {
    let folder = desktop_rio_profile::folder(app).ok();
    Arc::new(move |admission| {
        let folder = folder.clone();
        Box::pin(async move {
            let folder = folder.ok_or(ProtectedRioConnectError::ProfileUnavailable)?;
            let authenticated = desktop_rio_profile::connect_integration(folder, address, admission)
            .await
            .map_err(|error| ProtectedRioConnectError::Transport(io::Error::other(error)))?
            .map_err(connect_error)?;
            IntegrationRioTls::from_authenticated(authenticated)
                .map(|stream| Box::new(stream) as ProtectedRioStream)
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
    prefix: Cursor<Vec<u8>>,
    alpn: ProtectedRioAlpn,
    shared_contract: Option<SharedServerContract>,
}

impl IntegrationRioTls {
    pub(super) fn from_authenticated(
        authenticated: AuthenticatedStream,
    ) -> io::Result<Self> {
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
            prefix: Cursor::new(prefix),
            alpn,
            shared_contract,
        })
    }
}

impl ProtectedRioIo for IntegrationRioTls {
    fn alpn(&self) -> ProtectedRioAlpn {
        self.alpn
    }

    fn validate_shared_server_frame(&self, frame: &serde_json::Value) -> io::Result<()> {
        self.shared_contract
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Shared Rio was not negotiated"))?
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

    fn try_flush_tls(&mut self) -> io::Result<()> {
        let socket = self.socket.as_ref().ok_or(io::ErrorKind::NotConnected)?;
        self.tls.writer().flush()?;
        if self.tls.wants_write() && self.tls.write_tls(&mut WriteSocket(socket))? == 0 {
            return Err(io::ErrorKind::WriteZero.into());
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
            Some("127.0.0.1:7202".parse().unwrap()),
        );
        assert_eq!(
            launch_target(&["--protected-rio".into(), "tls+v3://192.0.2.1:7202".into()]).unwrap(),
            Some("192.0.2.1:7202".parse().unwrap()),
        );
    }
}
