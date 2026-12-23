//! Client side of the existing protected pairing entry to the Rio v4 stream.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rustls::{
    client::{danger, Resumption},
    crypto::{self, WebPkiSupportedAlgorithms},
    pki_types::{CertificateDer, ServerName, UnixTime},
    server::ParsedCertificate,
    CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme,
    StreamOwned,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, BufRead, BufReader, ErrorKind, Read, Write},
    net::{Shutdown, SocketAddr, TcpStream},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

#[path = "short_enrollment.rs"]
pub(super) mod short_enrollment;

#[cfg(any(windows, target_os = "macos"))]
use crate::{
    desktop_rio_profile::CredentialSubmission,
    integration_protected_rio::{ReadSocket, WriteSocket},
};

const ALPN: &[u8] = b"kiki-rio-pair/1";
const SHARED_ALPN: &[u8] = b"kiki-rio-pair/1+conversation/1";
const DEVICE_ALPN: &[u8] = b"kiki-rio-pair/2";
const DEVICE_SHARED_ALPN: &[u8] = b"kiki-rio-pair/2+conversation/1";
const FRAME_LIMIT: usize = 4_096;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
pub(super) const INSTALLATION_MARKER: &str = "rio-installation-id";

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub(crate) enum PairingError {
    #[error("Rio identity changed. Check the address and pair again only if the new identity is expected.")]
    IdentityChanged,
    #[error("Rio rejected the pairing code. Request a fresh code from Rio.")]
    CodeRejected,
    #[error("Update the Rio host, then request a new eight-character pairing code.")]
    RioUpdateRequired,
    #[error("Rio rejected this installation. Pair again if its pairing was revoked.")]
    CredentialRejected,
    #[error("This Rio pairing needs a fresh code. Request a code from Rio and pair this installation again.")]
    ReenrollmentRequired,
    #[error("Protected Rio unavailable. Check the host, Local Network permission and protected LAN setting.")]
    Unavailable,
    #[error("The Rio pairing profile is unavailable on this installation.")]
    Storage,
}

#[cfg(test)]
pub(super) struct Invitation {
    pub(super) pin: [u8; 32],
    sequence: u64,
    secret: [u8; 16],
}

#[cfg(test)]
impl Drop for Invitation {
    fn drop(&mut self) {
        self.secret.zeroize();
    }
}

#[cfg(test)]
impl Invitation {
    pub(super) fn decode(code: &str) -> Result<Self, PairingError> {
        let encoded = code
            .strip_prefix("kiki1.")
            .ok_or(PairingError::CodeRejected)?;
        if encoded.len() != 75 {
            return Err(PairingError::CodeRejected);
        }
        let decoded = Zeroizing::new(
            URL_SAFE_NO_PAD
                .decode(encoded)
                .map_err(|_| PairingError::CodeRejected)?,
        );
        let decoded: &[u8; 56] = decoded
            .as_slice()
            .try_into()
            .map_err(|_| PairingError::CodeRejected)?;
        let sequence = u64::from_be_bytes(decoded[..8].try_into().unwrap());
        if sequence == 0 {
            return Err(PairingError::CodeRejected);
        }
        Ok(Self {
            sequence,
            pin: decoded[8..40].try_into().unwrap(),
            secret: decoded[40..].try_into().unwrap(),
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct InstallationPairing {
    pub(super) pin: [u8; 32],
    pub(super) installation: [u8; 16],
    pub(super) credential: [u8; 32],
    pub(super) address: String,
}

impl Drop for InstallationPairing {
    fn drop(&mut self) {
        self.credential.zeroize();
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SavedPairings {
    pub(super) active: Option<InstallationPairing>,
    pub(super) staged: Option<InstallationPairing>,
}

impl SavedPairings {
    pub(super) fn pair_from_code(
        &mut self,
        address: SocketAddr,
        code: &str,
        device: &str,
        app: &'static str,
        load_device_id: impl Fn() -> Result<[u8; 16], PairingError>,
        persist: impl FnMut(&Self) -> Result<(), PairingError>,
    ) -> Result<(), PairingError> {
        short_enrollment::enroll(self, address, code, device, app, load_device_id, persist)
    }

    pub(super) fn recovering(&self, address: &str) -> bool {
        self.staged
            .as_ref()
            .is_some_and(|pending| self.active.is_none() || pending.address == address)
    }

    // Only explicit pairing that authenticated the active identity can retire a
    // different stage at this address. Ordinary reconnect still uses its pin.
    fn reselect_active(&mut self, address: String) {
        if let Some(active) = self.active.as_mut() {
            if self
                .staged
                .as_ref()
                .is_some_and(|pending| pending.address == address && pending.pin != active.pin)
            {
                self.staged = None;
            }
            active.address = address;
        }
    }

    #[cfg(all(test, any(windows, target_os = "macos", target_os = "ios")))]
    pub(super) fn pair_explicitly(
        &mut self,
        address: SocketAddr,
        invitation: &Invitation,
        device: &str,
        load_device_id: impl Fn() -> Result<[u8; 16], PairingError>,
        persist: impl FnMut(&Self) -> Result<(), PairingError>,
    ) -> Result<(), PairingError> {
        self.pair_for_app(
            address,
            invitation,
            device,
            "Kiki Frontend",
            load_device_id,
            persist,
        )
    }

    #[cfg(all(test, any(windows, target_os = "macos", target_os = "ios")))]
    pub(super) fn pair_for_app(
        &mut self,
        address: SocketAddr,
        invitation: &Invitation,
        device: &str,
        app: &'static str,
        load_device_id: impl Fn() -> Result<[u8; 16], PairingError>,
        mut persist: impl FnMut(&Self) -> Result<(), PairingError>,
    ) -> Result<(), PairingError> {
        if self.resume_pairing(address, invitation.pin, &load_device_id, &mut persist)? {
            return Ok(());
        }
        self.staged = Some(InstallationPairing {
            pin: invitation.pin,
            installation: random()?,
            credential: random()?,
            address: address.to_string(),
        });
        let candidate = self.staged.as_ref().ok_or(PairingError::Storage)?;
        let result = enroll(
            address,
            candidate,
            invitation,
            device,
            app,
            load_device_id,
            || persist(self),
        );
        self.finish_pairing(result, persist)
    }

    fn resume_pairing(
        &mut self,
        address: SocketAddr,
        pin: [u8; 32],
        load_device_id: &impl Fn() -> Result<[u8; 16], PairingError>,
        persist: &mut impl FnMut(&Self) -> Result<(), PairingError>,
    ) -> Result<bool, PairingError> {
        if let Some(staged) = self.staged.as_ref().filter(|staged| staged.pin == pin) {
            match reconnect(address, staged, load_device_id) {
                Ok(stream) => {
                    drop(stream);
                    let mut confirmed = self.staged.take().ok_or(PairingError::Storage)?;
                    confirmed.address = address.to_string();
                    self.active = Some(confirmed);
                    persist(self)?;
                    return Ok(true);
                }
                Err(PairingError::CredentialRejected | PairingError::ReenrollmentRequired) => {
                    self.staged = None;
                    persist(self)?;
                }
                Err(error) => return Err(error),
            }
        } else if let Some(active) = self.active.as_ref().filter(|active| active.pin == pin) {
            match reconnect(address, active, load_device_id) {
                Ok(stream) => {
                    drop(stream);
                    self.reselect_active(address.to_string());
                    persist(self)?;
                    return Ok(true);
                }
                Err(PairingError::CredentialRejected | PairingError::ReenrollmentRequired) => {}
                Err(error) => return Err(error),
            }
        }

        Ok(false)
    }

    fn finish_pairing(
        &mut self,
        result: Result<(), PairingError>,
        mut persist: impl FnMut(&Self) -> Result<(), PairingError>,
    ) -> Result<(), PairingError> {
        match result {
            Ok(()) => {
                self.active = self.staged.take();
                persist(self)
            }
            Err(PairingError::CodeRejected) => {
                self.staged = None;
                persist(self)?;
                result
            }
            Err(error) => Err(error),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Exchange {
    Enroll,
    Reconnect,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Ok,
    Rejected,
    Unavailable,
    #[serde(rename = "reenrollment_required")]
    ReenrollmentRequired,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    #[serde(rename = "type")]
    exchange: Exchange,
    status: Status,
}

/// The caller owns profile staging and promotion. A successful reconnect
/// exposes the same, buffered TLS stream directly to the v4 worker.
pub(super) fn reconnect(
    address: SocketAddr,
    pairing: &InstallationPairing,
    load_device_id: impl FnOnce() -> Result<[u8; 16], PairingError>,
) -> Result<AuthenticatedStream, PairingError> {
    let mut stream = connect_pinned(address, pairing.pin, true)?;
    let device_id = negotiated_device_id(&stream, load_device_id)?;
    exchange(
        &mut stream,
        Exchange::Reconnect,
        pairing,
        device_id,
        #[cfg(test)]
        None,
    )?;
    let socket = &mut stream.get_mut().sock;
    socket.deadline = None;
    socket
        .tcp
        .set_read_timeout(None)
        .map_err(|_| PairingError::Unavailable)?;
    socket
        .tcp
        .set_write_timeout(None)
        .map_err(|_| PairingError::Unavailable)?;
    socket
        .tcp
        .set_nonblocking(true)
        .map_err(|_| PairingError::Unavailable)?;
    Ok(AuthenticatedStream(Some(stream)))
}

#[cfg(any(windows, target_os = "macos"))]
pub(super) fn reconnect_integration(
    address: SocketAddr,
    pairing: &InstallationPairing,
    load_device_id: impl FnOnce() -> Result<[u8; 16], PairingError>,
    submission: &CredentialSubmission<'_>,
) -> Result<AuthenticatedStream, PairingError> {
    let pinned = connect_pinned(address, pairing.pin, true)?;
    let device_id = negotiated_device_id(&pinned, load_device_id)?;
    let frame = encode_request(
        Exchange::Reconnect,
        pairing,
        device_id,
        #[cfg(test)]
        None,
    )?;
    if !submission.begin_exchange() {
        return Err(PairingError::Unavailable);
    }
    exchange_integration(pinned, &frame, device_id.is_some(), submission)
}

#[cfg(any(windows, target_os = "macos"))]
fn exchange_integration(
    pinned: PairStream,
    frame: &[u8],
    device_aware: bool,
    submission: &CredentialSubmission<'_>,
) -> Result<AuthenticatedStream, PairingError> {
    let (mut tls, DeadlineSocket { tcp, deadline }) = pinned.into_inner().into_parts();
    let deadline = deadline.ok_or(PairingError::Unavailable)?;
    tcp.set_nonblocking(true)
        .map_err(|_| PairingError::Unavailable)?;
    tokio::runtime::Handle::current().block_on(async {
        let socket = tokio::net::TcpStream::from_std(tcp).map_err(|_| PairingError::Unavailable)?;
        let live = async {
            tls.writer()
                .write_all(frame)
                .map_err(|_| PairingError::Unavailable)?;
            flush_credentials(&mut tls, &socket, submission)
                .await
                .map_err(|_| PairingError::Unavailable)?;
            let line = read_credential_reply(&mut tls, &socket)
                .await
                .map_err(|_| PairingError::Unavailable)?;
            parse_response(&line, Exchange::Reconnect, device_aware)
        };
        tokio::select! {
            biased;
            _ = submission.retired() => return Err(PairingError::Unavailable),
            result = tokio::time::timeout_at(deadline.into(), live) => {
                result.map_err(|_| PairingError::Unavailable)??;
            }
        }
        if !submission.is_live() {
            return Err(PairingError::Unavailable);
        }
        let tcp = socket.into_std().map_err(|_| PairingError::Unavailable)?;
        tcp.set_read_timeout(None)
            .map_err(|_| PairingError::Unavailable)?;
        tcp.set_write_timeout(None)
            .map_err(|_| PairingError::Unavailable)?;
        Ok(AuthenticatedStream(Some(BufReader::with_capacity(
            FRAME_LIMIT,
            StreamOwned::new(
                tls,
                DeadlineSocket {
                    tcp,
                    deadline: None,
                },
            ),
        ))))
    })
}

#[cfg(any(windows, target_os = "macos"))]
async fn flush_credentials(
    tls: &mut ClientConnection,
    socket: &tokio::net::TcpStream,
    submission: &CredentialSubmission<'_>,
) -> io::Result<()> {
    while tls.wants_write() {
        socket.writable().await?;
        match submission.submit(|| tls.write_tls(&mut WriteSocket(socket))) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(any(windows, target_os = "macos"))]
async fn read_credential_reply(
    tls: &mut ClientConnection,
    socket: &tokio::net::TcpStream,
) -> io::Result<Vec<u8>> {
    let mut line = Vec::new();
    loop {
        let mut reader = tls.reader();
        match reader.fill_buf() {
            Ok([]) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(bytes) => {
                let newline = bytes.iter().position(|byte| *byte == b'\n');
                let count = newline.map_or(bytes.len(), |position| position + 1);
                if line.len() + count > FRAME_LIMIT {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                line.extend_from_slice(&bytes[..count]);
                reader.consume(count);
                // Keep any v4 plaintext after the reply in this rustls session.
                if newline.is_some() {
                    return Ok(line);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                socket.readable().await?;
                match tls.read_tls(&mut ReadSocket(socket)) {
                    Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                    Ok(_) => {
                        tls.process_new_packets().map_err(io::Error::other)?;
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    Err(error) => return Err(error),
                }
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
pub(super) fn enroll(
    address: SocketAddr,
    pairing: &InstallationPairing,
    invitation: &Invitation,
    device: &str,
    app: &'static str,
    load_device_id: impl FnOnce() -> Result<[u8; 16], PairingError>,
    stage: impl FnOnce() -> Result<(), PairingError>,
) -> Result<(), PairingError> {
    let mut stream = connect_pinned(address, invitation.pin, false)?;
    let device_id = negotiated_device_id(&stream, load_device_id)?;
    stage()?;
    exchange(
        &mut stream,
        Exchange::Enroll,
        pairing,
        device_id,
        Some((invitation, device, app)),
    )
}

fn negotiated_device_id(
    stream: &PairStream,
    load: impl FnOnce() -> Result<[u8; 16], PairingError>,
) -> Result<Option<[u8; 16]>, PairingError> {
    // Older Rio versions need only the saved installation credential.
    matches!(
        stream.get_ref().conn.alpn_protocol(),
        Some(DEVICE_ALPN | DEVICE_SHARED_ALPN)
    )
    .then(load)
    .transpose()
}

#[derive(Serialize)]
struct Request<'a> {
    #[serde(rename = "type")]
    exchange: Exchange,
    installation: &'a str,
    credential: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    deviceid: Option<String>,
    #[cfg(test)]
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    enrollment: Option<Enrollment<'a>>,
}

#[cfg(test)]
#[derive(Serialize)]
struct Enrollment<'a> {
    sequence: String,
    secret: &'a str,
    device: &'a str,
    app: &'static str,
}

fn exchange(
    stream: &mut PairStream,
    operation: Exchange,
    pairing: &InstallationPairing,
    device_id: Option<[u8; 16]>,
    #[cfg(test)] enrollment: Option<(&Invitation, &str, &'static str)>,
) -> Result<(), PairingError> {
    let frame = encode_request(
        operation,
        pairing,
        device_id,
        #[cfg(test)]
        enrollment,
    )?;
    let tls = stream.get_mut();
    tls.write_all(&frame)
        .and_then(|()| tls.flush())
        .map_err(|_| PairingError::Unavailable)?;
    let mut line = Vec::new();
    stream
        .take(FRAME_LIMIT as u64)
        .read_until(b'\n', &mut line)
        .map_err(|_| PairingError::Unavailable)?;
    parse_response(&line, operation, device_id.is_some())
}

fn encode_request(
    operation: Exchange,
    pairing: &InstallationPairing,
    device_id: Option<[u8; 16]>,
    #[cfg(test)] enrollment: Option<(&Invitation, &str, &'static str)>,
) -> Result<Zeroizing<Vec<u8>>, PairingError> {
    let installation = Zeroizing::new(URL_SAFE_NO_PAD.encode(pairing.installation));
    let credential = Zeroizing::new(URL_SAFE_NO_PAD.encode(pairing.credential));
    #[cfg(test)]
    let secret =
        enrollment.map(|(invite, _, _)| Zeroizing::new(URL_SAFE_NO_PAD.encode(invite.secret)));
    let request = Request {
        exchange: operation,
        installation: &installation,
        credential: &credential,
        deviceid: device_id.map(|id| URL_SAFE_NO_PAD.encode(id)),
        #[cfg(test)]
        enrollment: enrollment
            .zip(secret.as_deref())
            .map(|((invite, device, app), secret)| Enrollment {
                sequence: invite.sequence.to_string(),
                secret,
                device,
                app,
            }),
    };
    let mut frame =
        Zeroizing::new(serde_json::to_vec(&request).map_err(|_| PairingError::Unavailable)?);
    if frame.len() >= FRAME_LIMIT {
        return Err(PairingError::Unavailable);
    }
    frame.push(b'\n');
    Ok(frame)
}

fn parse_response(
    line: &[u8],
    operation: Exchange,
    device_aware: bool,
) -> Result<(), PairingError> {
    if line.last() != Some(&b'\n')
        || line
            .iter()
            .copied()
            .find(|byte| !byte.is_ascii_whitespace())
            != Some(b'{')
    {
        return Err(PairingError::Unavailable);
    }
    let response: Response = serde_json::from_slice(line).map_err(|_| PairingError::Unavailable)?;
    if response.exchange != operation {
        return Err(PairingError::Unavailable);
    }
    match response.status {
        Status::Ok => Ok(()),
        Status::Unavailable => Err(PairingError::Unavailable),
        Status::Rejected if operation == Exchange::Enroll => Err(PairingError::CodeRejected),
        Status::Rejected => Err(PairingError::CredentialRejected),
        Status::ReenrollmentRequired if device_aware && operation == Exchange::Reconnect => {
            Err(PairingError::ReenrollmentRequired)
        }
        Status::ReenrollmentRequired => Err(PairingError::Unavailable),
    }
}

type PairStream = BufReader<StreamOwned<ClientConnection, DeadlineSocket>>;

fn connect_pinned(
    address: SocketAddr,
    pin: [u8; 32],
    shared: bool,
) -> Result<PairStream, PairingError> {
    let supported = if shared {
        vec![DEVICE_SHARED_ALPN, DEVICE_ALPN, SHARED_ALPN, ALPN]
    } else {
        vec![DEVICE_ALPN, ALPN]
    };
    connect_tls(address, Some(pin), &supported)
}

fn connect_tls(
    address: SocketAddr,
    pin: Option<[u8; 32]>,
    protocols: &[&[u8]],
) -> Result<PairStream, PairingError> {
    let provider = crypto::ring::default_provider();
    let verifier = ProtectedTlsCertificate {
        pin,
        signatures: provider.signature_verification_algorithms,
    };
    let mut config = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| PairingError::Unavailable)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    config.alpn_protocols = protocols.iter().map(|protocol| protocol.to_vec()).collect();
    config.resumption = Resumption::disabled();
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    let tcp = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT)
        .map_err(|_| PairingError::Unavailable)?;
    tcp.set_nodelay(true)
        .map_err(|_| PairingError::Unavailable)?;
    let mut socket = DeadlineSocket {
        tcp,
        deadline: Some(deadline),
    };
    let mut tls = ClientConnection::new(Arc::new(config), ServerName::from(address.ip()))
        .map_err(|_| PairingError::Unavailable)?;
    tls.complete_io(&mut socket).map_err(|error| {
        if matches!(
            error
                .get_ref()
                .and_then(|inner| inner.downcast_ref::<rustls::Error>()),
            Some(rustls::Error::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure
            ))
        ) {
            PairingError::IdentityChanged
        } else {
            PairingError::Unavailable
        }
    })?;
    let supported = tls
        .alpn_protocol()
        .is_some_and(|alpn| protocols.contains(&alpn));
    if tls.is_handshaking() || !supported {
        return Err(PairingError::Unavailable);
    }
    Ok(BufReader::with_capacity(
        FRAME_LIMIT,
        StreamOwned::new(tls, socket),
    ))
}

#[derive(Debug)]
struct ProtectedTlsCertificate {
    pin: Option<[u8; 32]>,
    signatures: WebPkiSupportedAlgorithms,
}

impl danger::ServerCertVerifier for ProtectedTlsCertificate {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<danger::ServerCertVerified, rustls::Error> {
        let cert = ParsedCertificate::try_from(end_entity)?;
        if self.pin.is_some_and(|pin| {
            Sha256::digest(cert.subject_public_key_info().as_ref()).as_slice() != pin
        }) {
            return Err(CertificateError::ApplicationVerificationFailure.into());
        }
        Ok(danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _signature: &DigitallySignedStruct,
    ) -> Result<danger::HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General(
            "Protected Rio requires TLS 1.3".into(),
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<danger::HandshakeSignatureValid, rustls::Error> {
        crypto::verify_tls13_signature(message, cert, signature, &self.signatures)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.signatures.supported_schemes()
    }
}

struct DeadlineSocket {
    tcp: TcpStream,
    deadline: Option<Instant>,
}

fn remaining(deadline: Instant) -> io::Result<Duration> {
    let duration = deadline.saturating_duration_since(Instant::now());
    if duration.is_zero() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(duration)
}

impl Read for DeadlineSocket {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(deadline) = self.deadline {
            self.tcp.set_read_timeout(Some(remaining(deadline)?))?;
        }
        self.tcp.read(buf)
    }
}

impl Write for DeadlineSocket {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if let Some(deadline) = self.deadline {
            self.tcp.set_write_timeout(Some(remaining(deadline)?))?;
        }
        self.tcp.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

pub(crate) struct AuthenticatedStream(Option<PairStream>);

impl AuthenticatedStream {
    #[cfg(all(test, target_os = "macos"))]
    pub(super) fn set_fixture_timeout(&self, timeout: Duration) -> io::Result<()> {
        let socket = &self.stream().get_ref().sock.tcp;
        socket.set_nonblocking(false)?;
        socket.set_read_timeout(Some(timeout))?;
        socket.set_write_timeout(Some(timeout))
    }
    pub(super) fn peer_addr(&self) -> io::Result<std::net::SocketAddr> {
        self.stream().get_ref().sock.tcp.peer_addr()
    }
    fn stream(&self) -> &PairStream {
        self.0.as_ref().expect("authenticated Rio stream owns TLS")
    }

    fn stream_mut(&mut self) -> &mut PairStream {
        self.0.as_mut().expect("authenticated Rio stream owns TLS")
    }

    /// Use the authenticated peer key, never an endpoint label or a mutable profile.
    fn peer_key_digest(&self) -> Option<sha2::digest::Output<Sha256>> {
        let peer = self.stream().get_ref().conn.peer_certificates()?.first()?;
        let cert = ParsedCertificate::try_from(peer).ok()?;
        Some(Sha256::digest(cert.subject_public_key_info().as_ref()))
    }

    pub(super) fn settings_identity(&self) -> Option<String> {
        Some(format!("{:x}", self.peer_key_digest()?))
    }

    pub(super) fn shared_conversation(&self) -> bool {
        matches!(
            self.stream().get_ref().conn.alpn_protocol(),
            Some(SHARED_ALPN | DEVICE_SHARED_ALPN)
        )
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(super) fn into_integration_parts(mut self) -> (ClientConnection, TcpStream, Vec<u8>) {
        let stream = self.0.take().expect("authenticated Rio stream owns TLS");
        let ahead = stream.buffer().to_vec();
        let (tls, socket) = stream.into_inner().into_parts();
        (tls, socket.tcp, ahead)
    }
}

impl Read for AuthenticatedStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.stream_mut().read(buf)
    }
}

impl Write for AuthenticatedStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream_mut().get_mut().write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream_mut().get_mut().flush()
    }
}

impl Drop for AuthenticatedStream {
    fn drop(&mut self) {
        if let Some(stream) = &self.0 {
            let _ = stream.get_ref().sock.tcp.shutdown(Shutdown::Both);
        }
    }
}

pub(super) fn random<const N: usize>() -> Result<[u8; N], PairingError> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| PairingError::Storage)?;
    Ok(bytes)
}

pub(super) fn account(folder: &Path, create: bool) -> Result<[u8; 22], PairingError> {
    let marker = folder.join(INSTALLATION_MARKER);
    let bytes = match fs::read(&marker) {
        Ok(bytes) => bytes,
        Err(error) if create && error.kind() == ErrorKind::NotFound => {
            let generated = URL_SAFE_NO_PAD.encode(random::<16>()?);
            let pending = marker.with_extension("pending");
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&pending)
                .map_err(|_| PairingError::Storage)?;
            file.write_all(generated.as_bytes())
                .and_then(|()| file.sync_all())
                .and_then(|()| fs::rename(&pending, &marker))
                .map_err(|_| PairingError::Storage)?;
            return generated
                .into_bytes()
                .try_into()
                .map_err(|_| PairingError::Storage);
        }
        Err(_) => return Err(PairingError::Storage),
    };
    if !URL_SAFE_NO_PAD
        .decode(&bytes)
        .is_ok_and(|decoded| decoded.len() == 16)
    {
        return Err(PairingError::Storage);
    }
    bytes.try_into().map_err(|_| PairingError::Storage)
}

#[cfg(all(test, any(windows, target_os = "macos")))]
pub(crate) mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD;
    use rustls::{pki_types::PrivatePkcs8KeyDer, ServerConfig, ServerConnection};
    use std::{net::TcpListener, thread};

    fn fixture() -> (Arc<ServerConfig>, [u8; 32]) {
        // Go x509 self-signed Ed25519 certificate matching the host's key type
        // and extensions. The public, fixed fixture seed has no production use.
        let cert = CertificateDer::from(
            STANDARD
                .decode(concat!(
            "MIHVMIGIoAMCAQICAQEwBQYDK2VwMAAwHhcNMjMxMTE0MjIxMzIwWhcNMzkwOTE4MjMwNjQwWjAAMCow",
            "BQYDK2VwAyEAKeWDOpFaZCmk46eUhHXDOO9Dbrgr6JyS8FlwRAPbnVWjJzAlMA4GA1UdDwEB/wQEAwIH",
            "gDATBgNVHSUEDDAKBggrBgEFBQcDATAFBgMrZXADQQA7s5KrWNLxtGp8XLtq/IbyDTnulni1EjCXPZWt",
            "s/fBeEH86qsaqWHwnv1i11ugOqLPosvFK0dnKHFh61S/+ocP",
        ))
                .unwrap(),
        );
        let pin = Sha256::digest(
            ParsedCertificate::try_from(&cert)
                .unwrap()
                .subject_public_key_info()
                .as_ref(),
        )
        .into();
        let mut pkcs8: Vec<u8> = vec![
            0x30, 0x2e, 0x02, 0x01, 0, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
            0x20,
        ];
        pkcs8.extend([0xa5; 32]);
        let key = PrivatePkcs8KeyDer::from(pkcs8).into();
        let mut config =
            ServerConfig::builder_with_provider(Arc::new(crypto::ring::default_provider()))
                .with_protocol_versions(&[&rustls::version::TLS13])
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![cert], key)
                .unwrap();
        config.alpn_protocols = vec![ALPN.to_vec()];
        (Arc::new(config), pin)
    }

    fn peer(
        config: Arc<ServerConfig>,
        exchange: Option<&'static str>,
    ) -> (SocketAddr, thread::JoinHandle<Option<serde_json::Value>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let join = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(CONNECT_TIMEOUT)).unwrap();
            socket.set_write_timeout(Some(CONNECT_TIMEOUT)).unwrap();
            let mut stream = BufReader::new(StreamOwned::new(
                ServerConnection::new(config).unwrap(),
                socket,
            ));
            let mut line = Vec::new();
            let received = stream.read_until(b'\n', &mut line);
            let Some(expected) = exchange else {
                assert!(received.is_err() || received.unwrap() == 0);
                assert!(
                    line.is_empty(),
                    "failed TLS must disclose no application bytes"
                );
                return None;
            };
            assert!(received.unwrap() > 0);
            let request: serde_json::Value = serde_json::from_slice(&line).unwrap();
            assert_eq!(request["type"], expected);
            let reply = format!("{{\"type\":\"{expected}\",\"status\":\"ok\"}}\n");
            if expected == "reconnect" {
                let tls = stream.get_mut();
                tls.write_all(format!("{reply}{{\"type\":\"heartbeat\"}}\n").as_bytes())
                    .unwrap();
                tls.flush().unwrap();
                line.clear();
                stream.read_until(b'\n', &mut line).unwrap();
                assert_eq!(line, b"GET /voice HTTP/1.1\r\n");
            } else {
                stream.get_mut().write_all(reply.as_bytes()).unwrap();
                stream.get_mut().flush().unwrap();
            }
            Some(request)
        });
        (address, join)
    }

    fn pairing(pin: [u8; 32]) -> InstallationPairing {
        InstallationPairing {
            pin,
            installation: [1; 16],
            credential: [2; 32],
            address: "127.0.0.1:1".into(),
        }
    }

    fn unavailable_device_id() -> Result<[u8; 16], PairingError> {
        Err(PairingError::Storage)
    }

    pub(crate) fn voice_v4_pair(
        shared: bool,
        serve: impl FnOnce(StreamOwned<ServerConnection, std::net::TcpStream>) + Send + 'static,
    ) -> (SocketAddr, AuthenticatedStream, thread::JoinHandle<()>) {
        let (mut config, pin) = fixture();
        if shared {
            Arc::make_mut(&mut config)
                .alpn_protocols
                .insert(0, SHARED_ALPN.to_vec());
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let join = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(CONNECT_TIMEOUT)).unwrap();
            let mut tls = BufReader::new(StreamOwned::new(
                ServerConnection::new(config).unwrap(),
                socket,
            ));
            let mut line = String::new();
            tls.read_line(&mut line).unwrap();
            let value: serde_json::Value = serde_json::from_str(&line).unwrap();
            assert_eq!(value["type"], "reconnect");
            assert_eq!(value["installation"], URL_SAFE_NO_PAD.encode([1; 16]));
            assert_eq!(value["credential"], URL_SAFE_NO_PAD.encode([2; 32]));
            tls.get_mut()
                .write_all(b"{\"type\":\"reconnect\",\"status\":\"ok\"}\n")
                .unwrap();
            tls.get_mut().flush().unwrap();
            assert!(tls.buffer().is_empty());
            serve(tls.into_inner());
        });
        let stream = reconnect(address, &pairing(pin), unavailable_device_id).unwrap();
        (address, stream, join)
    }

    fn pairing_script(
        config: Arc<ServerConfig>,
        replies: &[(&'static str, &'static str)],
    ) -> (SocketAddr, thread::JoinHandle<Vec<serde_json::Value>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let replies = replies.to_vec();
        let join = thread::spawn(move || {
            replies
                .into_iter()
                .map(|(kind, status)| {
                    let deadline = Instant::now() + CONNECT_TIMEOUT;
                    let socket = loop {
                        match listener.accept() {
                            Ok((socket, _)) => break socket,
                            Err(error)
                                if error.kind() == ErrorKind::WouldBlock
                                    && Instant::now() < deadline =>
                            {
                                thread::sleep(Duration::from_millis(1))
                            }
                            Err(error) => panic!("missing fixture {kind}: {error}"),
                        }
                    };
                    socket.set_nonblocking(false).unwrap();
                    socket.set_read_timeout(Some(CONNECT_TIMEOUT)).unwrap();
                    socket.set_write_timeout(Some(CONNECT_TIMEOUT)).unwrap();
                    let mut stream = BufReader::new(StreamOwned::new(
                        ServerConnection::new(config.clone()).unwrap(),
                        socket,
                    ));
                    let mut frame = Vec::new();
                    stream.read_until(b'\n', &mut frame).unwrap();
                    let request: serde_json::Value = serde_json::from_slice(&frame).unwrap();
                    assert_eq!(request["type"], kind);
                    let reply = format!("{{\"type\":\"{kind}\",\"status\":\"{status}\"}}\n");
                    stream.get_mut().write_all(reply.as_bytes()).unwrap();
                    stream.get_mut().flush().unwrap();
                    request
                })
                .collect()
        });
        (address, join)
    }

    #[test]
    fn reconnect_keeps_the_pin_across_addresses_and_hands_off_the_same_stream() {
        let (config, pin) = fixture();
        let mut shared_config = (*config).clone();
        shared_config.alpn_protocols.insert(0, SHARED_ALPN.to_vec());
        let profile = pairing(pin);
        let legacy = peer(config, Some("reconnect"));
        let shared = peer(Arc::new(shared_config), Some("reconnect"));
        assert_ne!(legacy.0, shared.0);
        for ((address, join), expected_shared) in [(legacy, false), (shared, true)] {
            let mut stream = reconnect(address, &profile, unavailable_device_id).unwrap();
            assert_eq!(stream.shared_conversation(), expected_shared);
            stream.write_all(b"GET /voice HTTP/1.1\r\n").unwrap();
            stream.flush().unwrap();
            let mut line = Vec::new();
            let deadline = Instant::now() + CONNECT_TIMEOUT;
            let mut reader = BufReader::new(&mut stream);
            loop {
                match reader.read_until(b'\n', &mut line) {
                    Ok(_) => break,
                    Err(error)
                        if error.kind() == io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(1));
                    }
                    Err(error) => panic!("buffered data unavailable: {error}"),
                }
            }
            assert_eq!(line, b"{\"type\":\"heartbeat\"}\n");
            let request = join.join().unwrap().unwrap();
            assert_eq!(
                request["installation"],
                URL_SAFE_NO_PAD.encode(profile.installation)
            );
            assert_eq!(
                request["credential"],
                URL_SAFE_NO_PAD.encode(profile.credential)
            );
            assert!(request.get("deviceid").is_none());
        }
    }

    #[tokio::test]
    async fn integration_adapter_preserves_negotiated_shared_tls_and_saved_reconnect() {
        use kiki_runtime::protected_rio_transport::{ProtectedRioAlpn, ProtectedRioIo};
        use std::{
            future::poll_fn,
            sync::atomic::{AtomicUsize, Ordering},
        };
        use tokio::io::ReadBuf;

        let (config, pin) = fixture();
        let storage = tempfile::tempdir().unwrap();
        let pairing_file = storage.path().join("pairing-fixture.json");
        let device_file = storage.path().join("device-fixture");
        let device_id = [53; 16];
        std::fs::write(
            &pairing_file,
            serde_json::to_vec(&SavedPairings {
                active: Some(pairing(pin)),
                staged: None,
            })
            .unwrap(),
        )
        .unwrap();
        std::fs::write(&device_file, device_id).unwrap();

        for (protocol, loads_device_id) in [(SHARED_ALPN, false), (DEVICE_SHARED_ALPN, true)] {
            let mut server_config = (*config).clone();
            server_config.alpn_protocols = vec![protocol.to_vec()];
            let (address, server) = peer(Arc::new(server_config), Some("reconnect"));
            let pairing_file = pairing_file.clone();
            let device_file = device_file.clone();
            let (authenticated, loads) = tokio::task::spawn_blocking(move || {
                let saved: SavedPairings =
                    serde_json::from_slice(&std::fs::read(pairing_file).unwrap()).unwrap();
                let loads = AtomicUsize::new(0);
                let load = || {
                    loads.fetch_add(1, Ordering::Relaxed);
                    if !loads_device_id {
                        return Err(PairingError::Storage);
                    }
                    std::fs::read(&device_file)
                        .map_err(|_| PairingError::Storage)?
                        .try_into()
                        .map_err(|_| PairingError::Storage)
                };
                #[cfg(windows)]
                let authenticated = {
                    use kiki_runtime::protected_rio_transport::protected_rio_connect_admission_fixture;
                    let (admission, _close) = protected_rio_connect_admission_fixture();
                    CredentialSubmission::fixture(&admission, |submission| {
                        reconnect_integration(address, saved.active.as_ref().unwrap(), load, submission)
                    })
                };
                #[cfg(not(windows))]
                let authenticated = reconnect(address, saved.active.as_ref().unwrap(), load);
                (authenticated.unwrap(), loads.load(Ordering::Relaxed))
            })
            .await
            .unwrap();
            assert_eq!(loads, usize::from(loads_device_id));
            assert_eq!(
                authenticated.stream().get_ref().conn.alpn_protocol(),
                Some(protocol)
            );
            let mut stream =
                crate::integration_protected_rio::IntegrationRioTls::from_authenticated(
                    authenticated,
                )
                .unwrap();
            assert_eq!(stream.alpn(), ProtectedRioAlpn::SharedConversation);
            let upgrade = b"GET /voice HTTP/1.1\r\n";
            assert_eq!(stream.try_queue_plain(upgrade).unwrap(), upgrade.len());
            let mut bytes = [0_u8; 64];
            let mut read = ReadBuf::new(&mut bytes);
            poll_fn(|cx| stream.poll_read_plain(cx, &mut read))
                .await
                .unwrap();
            assert_eq!(read.filled(), b"{\"type\":\"heartbeat\"}\n");

            tokio::time::timeout(CONNECT_TIMEOUT, async {
                loop {
                    poll_fn(|cx| stream.poll_write_ready(cx)).await.unwrap();
                    match stream.try_flush_tls() {
                        Ok(()) => break,
                        Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                        Err(error) => panic!("TLS flush failed: {error}"),
                    }
                }
            })
            .await
            .unwrap();
            let request = server.join().unwrap().unwrap();
            assert_eq!(request["installation"], URL_SAFE_NO_PAD.encode([1; 16]));
            assert_eq!(request["credential"], URL_SAFE_NO_PAD.encode([2; 32]));
            if loads_device_id {
                assert_eq!(request["deviceid"], URL_SAFE_NO_PAD.encode(device_id));
            } else {
                assert!(request.get("deviceid").is_none());
            }
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn protected_rio_dial_checks_shared_envelopes_with_the_desktop_contract() {
        use crate::integration_protected_rio::IntegrationRioTls;
        use kiki_runtime::{
            protected_rio_transport::{
                ProtectedRioConnectError, ProtectedRioConnector, ProtectedRioStream,
            },
            ptt::event_loop::protected_rio_dial_fixture,
        };
        use serde_json::{json, Value};

        const ID: &str = "0123456789abcdef0123456789abcdef";
        let (config, pin) = fixture();
        let ready = json!({"type":"conversation_ready","conversation_id":ID,"seq":"2"});
        let mut extra_ready = ready.clone();
        extra_ready["unexpected"] = json!(true);
        let history = json!({"type":"conversation_history","conversation_id":ID,"seq":"1",
            "event":{"type":"state","state":{"operation_id":null,"activity":null}}});
        let mut missing_history_state = history.clone();
        missing_history_state["event"]
            .as_object_mut()
            .unwrap()
            .remove("state");
        let snapshot = json!({"type":"conversation_snapshot","conversation_id":ID,"seq":"2",
            "state":{"operation_id":null,"activity":null},"history_truncated":false});
        let mut missing_snapshot_flag = snapshot.clone();
        missing_snapshot_flag
            .as_object_mut()
            .unwrap()
            .remove("history_truncated");
        let bad_live = json!({"type":"conversation_event","conversation_id":ID,"seq":"3",
            "event":{"type":"state"}});
        let cases = [
            (
                "valid history and ready",
                vec![snapshot.clone(), history, ready.clone()],
                1,
                true,
                false,
            ),
            (
                "valid observer whose media grant is denied",
                vec![snapshot.clone(), ready.clone()],
                1,
                true,
                true,
            ),
            (
                "extra ready field",
                vec![snapshot.clone(), extra_ready, ready.clone()],
                0,
                false,
                false,
            ),
            (
                "missing history payload",
                vec![snapshot.clone(), missing_history_state, ready.clone()],
                0,
                false,
                false,
            ),
            (
                "missing snapshot flag",
                vec![missing_snapshot_flag, ready.clone()],
                0,
                false,
                false,
            ),
            (
                "malformed live event after ready",
                vec![snapshot, ready, bad_live],
                1,
                false,
                false,
            ),
        ];

        for protocol in [SHARED_ALPN, DEVICE_SHARED_ALPN] {
            let device_aware = protocol == DEVICE_SHARED_ALPN;
            let mut config = (*config).clone();
            config.alpn_protocols = vec![protocol.to_vec()];
            let config = Arc::new(config);
            for (case, catchup, expected_ready, accepted, observer) in cases.clone() {
                let listener = TcpListener::bind("127.0.0.1:0").unwrap();
                let address = listener.local_addr().unwrap();
                let config = config.clone();
                let server = thread::spawn(move || {
                    let (tcp, _) = listener.accept().unwrap();
                    tcp.set_read_timeout(Some(CONNECT_TIMEOUT)).unwrap();
                    tcp.set_write_timeout(Some(CONNECT_TIMEOUT)).unwrap();
                    let mut stream = BufReader::new(StreamOwned::new(
                        ServerConnection::new(config).unwrap(),
                        tcp,
                    ));
                    let mut line = String::new();
                    stream.read_line(&mut line).unwrap();
                    let credential: Value = serde_json::from_str(&line).unwrap();
                    assert_eq!(credential["type"], "reconnect");
                    if device_aware {
                        assert_eq!(credential["deviceid"], URL_SAFE_NO_PAD.encode([53; 16]));
                    } else {
                        assert!(credential.get("deviceid").is_none());
                    }
                    stream
                        .get_mut()
                        .write_all(b"{\"type\":\"reconnect\",\"status\":\"ok\"}\n")
                        .unwrap();
                    stream.get_mut().flush().unwrap();
                    use tokio_tungstenite::tungstenite;
                    let mut ws = tungstenite::accept(stream.into_inner()).unwrap();
                    let hello: Value =
                        serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
                    assert_eq!(hello["type"], "hello");
                    assert_eq!(hello["version"], 4);
                    let media_reply = if observer {
                        json!({"type":"reply","request_id":2,"result":"not_ready",
                            "operation_id":null,"reason":"media_not_ready"})
                    } else {
                        json!({"type":"reply","request_id":2,"result":"ok",
                            "operation_id":null,"reason":"media_updated"})
                    };
                    let frames = [
                    json!({"type":"hello_reply","request_id":1,"version":4,"result":"ok",
                        "mode":"general","reason":"version_accepted"}),
                    json!({"type":"status","provider":"ready","core":"not_applicable","operation_id":null,
                        "input_active":false,"output_active":false,"reason":"connected","mode":"general"}),
                ].into_iter().chain(catchup).chain([media_reply]);
                    for frame in frames {
                        ws.write(tungstenite::Message::Text(frame.to_string()))
                            .unwrap();
                    }
                    ws.flush().unwrap();
                    let mut media_ready = 0;
                    loop {
                        match ws.read() {
                            Ok(tungstenite::Message::Close(_))
                            | Err(tungstenite::Error::Protocol(
                                tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
                            )) => break,
                            Ok(message) => {
                                let frame: Value =
                                    serde_json::from_str(message.to_text().unwrap()).unwrap();
                                assert_eq!(frame["type"], "media_ready");
                                media_ready += 1;
                            }
                            Err(tungstenite::Error::Io(error))
                                if matches!(
                                    error.kind(),
                                    ErrorKind::UnexpectedEof
                                        | ErrorKind::ConnectionReset
                                        | ErrorKind::ConnectionAborted
                                ) =>
                            {
                                break
                            }
                            Err(error) => panic!("{case}: expected TLS connection close: {error}"),
                        }
                    }
                    media_ready
                });
                let connect: ProtectedRioConnector = Arc::new(move |admission| {
                    Box::pin(async move {
                        let authenticated = tokio::task::spawn_blocking(move || {
                            CredentialSubmission::fixture(&admission, |submission| {
                                reconnect_integration(
                                    address,
                                    &pairing(pin),
                                    || {
                                        assert!(device_aware);
                                        Ok([53; 16])
                                    },
                                    submission,
                                )
                            })
                        })
                        .await
                        .map_err(|error| {
                            ProtectedRioConnectError::Transport(io::Error::other(error))
                        })?
                        .map_err(|error| {
                            ProtectedRioConnectError::Transport(io::Error::other(error))
                        })?;
                        IntegrationRioTls::from_authenticated(authenticated)
                            .map(|socket| Box::new(socket) as ProtectedRioStream)
                            .map_err(ProtectedRioConnectError::Transport)
                    })
                });
                let dial = protected_rio_dial_fixture(connect).await;
                assert_eq!(dial.is_ok(), accepted, "{case}: {dial:?}");
                if !accepted {
                    assert_eq!(
                        dial.unwrap_err(),
                        io::Error::from(ErrorKind::InvalidData).to_string(),
                        "{case}"
                    );
                }
                assert_eq!(server.join().unwrap(), expected_ready, "{case}");
            }
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn protected_rio_dial_preserves_device_reenrollment_advice() {
        use crate::integration_protected_rio::{connect_error, IntegrationRioTls};
        use kiki_runtime::{
            protected_rio_transport::{
                ProtectedRioConnectError, ProtectedRioConnector, ProtectedRioStream,
            },
            ptt::event_loop::protected_rio_dial_fixture,
        };

        let (config, pin) = fixture();
        let mut config = (*config).clone();
        config.alpn_protocols = vec![DEVICE_SHARED_ALPN.to_vec()];
        let (address, server) =
            pairing_script(Arc::new(config), &[("reconnect", "reenrollment_required")]);
        let connect: ProtectedRioConnector = Arc::new(move |admission| {
            Box::pin(async move {
                let authenticated = tokio::task::spawn_blocking(move || {
                    CredentialSubmission::fixture(&admission, |submission| {
                        reconnect_integration(address, &pairing(pin), || Ok([53; 16]), submission)
                    })
                })
                .await
                .map_err(|error| ProtectedRioConnectError::Transport(io::Error::other(error)))?
                .map_err(connect_error)?;
                IntegrationRioTls::from_authenticated(authenticated)
                    .map(|socket| Box::new(socket) as ProtectedRioStream)
                    .map_err(ProtectedRioConnectError::Transport)
            })
        });
        let diagnostic = protected_rio_dial_fixture(connect).await.unwrap_err();
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0]["credential"], URL_SAFE_NO_PAD.encode([2; 32]));
        assert_eq!(requests[0]["deviceid"], URL_SAFE_NO_PAD.encode([53; 16]));
        assert_eq!(diagnostic, PairingError::ReenrollmentRequired.to_string());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn shared_reconnect_retirement_blocks_credentials_for_legacy_and_device_alpn() {
        use kiki_runtime::protected_rio_transport::protected_rio_connect_admission_fixture;

        let (config, pin) = fixture();
        for (protocol, loads_id) in [(SHARED_ALPN, false), (DEVICE_SHARED_ALPN, true)] {
            let mut config = (*config).clone();
            config.alpn_protocols = vec![protocol.to_vec()];
            let (address, server) = peer(Arc::new(config), None);
            tokio::task::spawn_blocking(move || {
                let (admission, close) = protected_rio_connect_admission_fixture();
                let mut close = Some(close);
                let mut loads = 0;
                if !loads_id {
                    close.take().unwrap()();
                }
                CredentialSubmission::fixture(&admission, |submission| {
                    assert!(matches!(
                        reconnect_integration(
                            address,
                            &pairing(pin),
                            || {
                                loads += 1;
                                close.take().expect("legacy mode does not load an ID")();
                                Ok([53; 16])
                            },
                            submission,
                        ),
                        Err(PairingError::Unavailable)
                    ));
                });
                assert_eq!(loads, usize::from(loads_id));
            })
            .await
            .unwrap();
            assert!(server.join().unwrap().is_none());
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn generation_close_blocks_credential_submission_before_and_during_flush() {
        use kiki_runtime::protected_rio_transport::protected_rio_connect_admission_fixture;
        use tokio::sync::oneshot;

        struct OneByteSocket<'a>(WriteSocket<'a>);
        impl Write for OneByteSocket<'_> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.write(&bytes[..bytes.len().min(1)])
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        enum CloseAt {
            BeforeAdmission,
            BeforeFirstWrite,
            AfterPartialWrite,
        }
        let (config, pin) = fixture();
        let mut config = (*config).clone();
        config.alpn_protocols = vec![DEVICE_SHARED_ALPN.to_vec()];
        let config = Arc::new(config);
        for phase in [
            CloseAt::BeforeAdmission,
            CloseAt::BeforeFirstWrite,
            CloseAt::AfterPartialWrite,
        ] {
            let (address, server) = peer(config.clone(), None);
            let (admission, close) = protected_rio_connect_admission_fixture();
            let (reached, wait_for_barrier) = oneshot::channel();
            let (release, wait_for_close) = oneshot::channel();
            let worker = tokio::task::spawn_blocking(move || {
                let pinned = connect_pinned(address, pin, true).unwrap();
                CredentialSubmission::fixture(&admission, |submission| {
                    if matches!(phase, CloseAt::BeforeAdmission) {
                        reached.send(()).unwrap();
                        wait_for_close.blocking_recv().unwrap();
                        assert!(!submission.begin_exchange());
                        return;
                    }
                    assert!(submission.begin_exchange());
                    let (mut tls, socket) = pinned.into_inner().into_parts();
                    let frame =
                        encode_request(Exchange::Reconnect, &pairing(pin), Some([53; 16]), None)
                            .unwrap();
                    tls.writer().write_all(&frame).unwrap();
                    socket.tcp.set_nonblocking(true).unwrap();
                    tokio::runtime::Handle::current().block_on(async {
                        let socket = tokio::net::TcpStream::from_std(socket.tcp).unwrap();
                        if matches!(phase, CloseAt::AfterPartialWrite) {
                            socket.writable().await.unwrap();
                            let first = submission
                                .submit(|| tls.write_tls(&mut OneByteSocket(WriteSocket(&socket))))
                                .unwrap();
                            assert_eq!(first, 1);
                            assert!(tls.wants_write());
                        }
                        reached.send(()).unwrap();
                        wait_for_close.await.unwrap();
                        let error = flush_credentials(&mut tls, &socket, submission)
                            .await
                            .unwrap_err();
                        assert_eq!(error.kind(), io::ErrorKind::NotConnected);
                        assert!(
                            tls.wants_write(),
                            "retired ciphertext must remain unsubmitted"
                        );
                    });
                });
            });
            tokio::time::timeout(CONNECT_TIMEOUT, wait_for_barrier)
                .await
                .unwrap()
                .unwrap();
            close();
            release.send(()).unwrap();
            worker.await.unwrap();
            assert!(server.join().unwrap().is_none());
        }
    }

    #[test]
    fn changed_pin_discloses_no_credential_and_unexpected_alpn_fails_closed() {
        let (mut config, pin) = fixture();
        let (address, join) = peer(config.clone(), None);
        let mut known_host = pairing([0; 32]);
        known_host.address = address.to_string();
        assert!(matches!(
            reconnect(address, &known_host, unavailable_device_id),
            Err(PairingError::IdentityChanged)
        ));
        join.join().unwrap();
        Arc::get_mut(&mut config).unwrap().alpn_protocols.clear();
        let (address, join) = peer(config, None);
        assert!(matches!(
            reconnect(address, &pairing(pin), unavailable_device_id),
            Err(PairingError::Unavailable)
        ));
        join.join().unwrap();
    }

    #[test]
    fn enrollment_stages_before_redemption_and_validates_the_code() {
        let (config, pin) = fixture();
        let mut raw = [3; 56];
        raw[..8].copy_from_slice(&12u64.to_be_bytes());
        raw[8..40].copy_from_slice(&pin);
        let code = format!("kiki1.{}", URL_SAFE_NO_PAD.encode(raw));
        let invite = Invitation::decode(&code).unwrap();
        assert!(Invitation::decode(&format!("{code}=")).is_err());
        let (address, join) = peer(config.clone(), None);
        assert_eq!(
            enroll(
                address,
                &pairing(pin),
                &invite,
                "iPhone",
                "Kiki Frontend",
                unavailable_device_id,
                || Err(PairingError::Storage)
            ),
            Err(PairingError::Storage)
        );
        join.join().unwrap();
        let (address, join) = peer(config, Some("enroll"));
        enroll(
            address,
            &pairing(pin),
            &invite,
            "iPhone",
            "Kiki Frontend",
            unavailable_device_id,
            || Ok(()),
        )
        .unwrap();
        let request = join.join().unwrap().unwrap();
        assert_eq!(request["sequence"], "12");
        assert_eq!(request["secret"], URL_SAFE_NO_PAD.encode([3; 16]));
        assert_eq!(request["device"], "iPhone");
        assert_eq!(request["app"], "Kiki Frontend");
        assert!(request.get("deviceid").is_none());
    }

    #[test]
    fn malformed_pair_responses_fail_closed() {
        for frame in [
            b"[\"reconnect\",\"ok\"]\n".as_slice(),
            b"{\"type\":\"reconnect\",\"status\":\"ok\",\"status\":\"ok\"}\n",
            b"{\"type\":\"reconnect\",\"status\":\"ok\",\"extra\":0}\n",
            b"{\"type\":\"enroll\",\"status\":\"ok\"}\n",
            b"{\"type\":\"reconnect\",\"status\":\"ok\"}",
        ] {
            assert_eq!(
                parse_response(frame, Exchange::Reconnect, true),
                Err(PairingError::Unavailable)
            );
        }
    }

    #[test]
    fn device_aware_reconnect_sends_the_id_and_reports_a_legacy_enrollment() {
        let (mut config, pin) = fixture();
        Arc::get_mut(&mut config).unwrap().alpn_protocols =
            vec![DEVICE_SHARED_ALPN.to_vec(), ALPN.to_vec()];
        let (address, server) = pairing_script(config, &[("reconnect", "reenrollment_required")]);
        assert!(matches!(
            reconnect(address, &pairing(pin), || Ok([5; 16])),
            Err(PairingError::ReenrollmentRequired)
        ));
        let requests = server.join().unwrap();
        assert_eq!(requests[0]["deviceid"], URL_SAFE_NO_PAD.encode([5; 16]));
        let frame = b"{\"type\":\"reconnect\",\"status\":\"reenrollment_required\"}\n";
        assert_eq!(
            parse_response(frame, Exchange::Reconnect, false),
            Err(PairingError::Unavailable)
        );
    }

    #[test]
    fn explicit_device_enrollment_replaces_a_legacy_credential() {
        let (mut config, pin) = fixture();
        Arc::get_mut(&mut config).unwrap().alpn_protocols = vec![DEVICE_ALPN.to_vec()];
        let (address, server) = pairing_script(
            config,
            &[("reconnect", "reenrollment_required"), ("enroll", "ok")],
        );
        let mut saved = SavedPairings {
            active: Some(pairing(pin)),
            staged: None,
        };
        let old_id = saved.active.as_ref().unwrap().installation;
        let mut staged = false;
        let invitation = Invitation {
            pin,
            sequence: 1,
            secret: [3; 16],
        };
        saved
            .pair_explicitly(
                address,
                &invitation,
                "iPhone",
                || Ok([5; 16]),
                |current| {
                    if !staged {
                        assert!(current.staged.is_some());
                        assert_eq!(current.active.as_ref().unwrap().installation, old_id);
                        staged = true;
                    }
                    Ok(())
                },
            )
            .unwrap();
        let requests = server.join().unwrap();
        assert_eq!(requests[0]["deviceid"], URL_SAFE_NO_PAD.encode([5; 16]));
        assert_eq!(requests[1]["deviceid"], requests[0]["deviceid"]);
        assert_ne!(requests[1]["installation"], requests[0]["installation"]);
        assert_ne!(requests[1]["credential"], requests[0]["credential"]);
        assert!(saved.staged.is_none());
        assert_ne!(saved.active.unwrap().installation, old_id);
    }

    #[test]
    fn device_aware_storage_failure_sends_no_pairing_frame_and_persists_nothing() {
        let (mut config, pin) = fixture();
        Arc::get_mut(&mut config).unwrap().alpn_protocols = vec![
            DEVICE_SHARED_ALPN.to_vec(),
            DEVICE_ALPN.to_vec(),
            ALPN.to_vec(),
        ];
        let installation = pairing(pin);
        let (address, join) = peer(config.clone(), None);
        assert!(matches!(
            reconnect(address, &installation, unavailable_device_id),
            Err(PairingError::Storage)
        ));
        join.join().unwrap();

        let (address, join) = peer(config, None);
        let invitation = Invitation {
            pin,
            sequence: 1,
            secret: [3; 16],
        };
        assert_eq!(
            enroll(
                address,
                &installation,
                &invitation,
                "iPhone",
                "Kiki Frontend",
                unavailable_device_id,
                || panic!("failed routing storage must not stage a new credential"),
            ),
            Err(PairingError::Storage)
        );
        join.join().unwrap();
    }

    #[test]
    fn a_new_installation_gets_a_distinct_keychain_account() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        assert!(account(first.path(), false).is_err());
        let installed = account(first.path(), true).unwrap();
        assert_eq!(account(first.path(), false).unwrap(), installed);
        assert_eq!(account(first.path(), true).unwrap(), installed);
        assert_ne!(account(second.path(), true).unwrap(), installed);
    }

    #[test]
    fn reselecting_the_authenticated_active_identity_retires_only_the_conflicting_stage() {
        let original = "127.0.0.1:7202";
        let other = "127.0.0.1:7203";
        for staged_address in [original, other] {
            let mut stale = pairing([2; 32]);
            stale.address = staged_address.into();
            let mut saved = SavedPairings {
                active: Some(pairing([1; 32])),
                staged: Some(stale),
            };
            assert!(saved.recovering(staged_address));
            // A successful reconnect in the fresh-code flow authenticates the old pin.
            saved.reselect_active(original.into());
            let saved: SavedPairings =
                serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
            assert!(!saved.recovering(original));
            let active = saved.active.as_ref().unwrap();
            assert_eq!(active.pin, [1; 32]);
            assert_eq!(active.address, original);
            assert_eq!(saved.staged.is_some(), staged_address == other);
        }
    }

    #[test]
    fn explicit_pair_recovers_a_moved_stage_or_redeems_only_after_definitive_rejection() {
        let (config, pin) = fixture();
        let invite = Invitation {
            pin,
            sequence: 12,
            secret: [3; 16],
        };
        let old_address = "127.0.0.1:1";
        for (reconnect_status, enrollment_status, expected_result) in [
            ("ok", None, Ok(())),
            ("rejected", Some("ok"), Ok(())),
            (
                "rejected",
                Some("rejected"),
                Err(PairingError::CodeRejected),
            ),
            ("unavailable", None, Err(PairingError::Unavailable)),
        ] {
            let mut replies = vec![("reconnect", reconnect_status)];
            if let Some(status) = enrollment_status {
                replies.push(("enroll", status));
            }
            let (address, peer) = pairing_script(config.clone(), &replies);
            let mut saved = SavedPairings {
                active: Some(pairing([0; 32])),
                staged: Some(pairing(pin)),
            };
            assert!(
                !saved.recovering(&address.to_string()),
                "ordinary Connect must still select the active pin"
            );
            let mut writes = Vec::new();
            let result = saved.pair_explicitly(
                address,
                &invite,
                "iPhone",
                || Ok([5; 16]),
                |profile| {
                    writes.push((
                        profile.active.as_ref().unwrap().pin,
                        profile.staged.as_ref().map(|stage| stage.pin),
                    ));
                    Ok(())
                },
            );
            assert_eq!(result, expected_result);
            let requests = peer.join().unwrap();
            assert_eq!(requests[0]["installation"], URL_SAFE_NO_PAD.encode([1; 16]));
            assert_eq!(requests[0]["credential"], URL_SAFE_NO_PAD.encode([2; 32]));
            assert!(requests[0].get("secret").is_none());
            let active = saved.active.as_ref().unwrap();
            if let Some(status) = enrollment_status {
                let enrolled = &requests[1];
                assert_eq!(enrolled["sequence"], "12");
                assert_eq!(enrolled["secret"], URL_SAFE_NO_PAD.encode([3; 16]));
                assert_ne!(enrolled["credential"], requests[0]["credential"]);
                assert_eq!(writes[..2], [([0; 32], None), ([0; 32], Some(pin))]);
                assert!(saved.staged.is_none());
                if status == "ok" {
                    assert_eq!(writes[2], (pin, None));
                    assert_eq!(active.address, address.to_string());
                    assert_eq!(
                        enrolled["credential"],
                        URL_SAFE_NO_PAD.encode(active.credential)
                    );
                } else {
                    assert_eq!(writes[2], ([0; 32], None));
                    assert_eq!(active.address, old_address);
                }
            } else if reconnect_status == "ok" {
                assert_eq!(writes, [(pin, None)]);
                assert!(saved.staged.is_none());
                assert_eq!(active.address, address.to_string());
                assert_eq!(active.credential, [2; 32]);
            } else {
                assert!(writes.is_empty());
                assert_eq!(active.pin, [0; 32]);
                assert_eq!(saved.staged.as_ref().unwrap().address, old_address);
            }
        }
    }

    #[test]
    fn moved_stage_keeps_its_pin_when_the_new_address_has_a_different_host() {
        let (config, _) = fixture();
        let (address, peer) = peer(config, None);
        let pin = [5; 32];
        let invite = Invitation {
            pin,
            sequence: 12,
            secret: [3; 16],
        };
        let mut saved = SavedPairings {
            active: Some(pairing([0; 32])),
            staged: Some(pairing(pin)),
        };
        assert_eq!(
            saved.pair_explicitly(
                address,
                &invite,
                "iPhone",
                || Ok([5; 16]),
                |_| panic!("pin mismatch must preserve the profile")
            ),
            Err(PairingError::IdentityChanged)
        );
        assert!(peer.join().unwrap().is_none());
        assert_eq!(saved.active.as_ref().unwrap().pin, [0; 32]);
        assert_eq!(saved.staged.as_ref().unwrap().pin, pin);
    }
}
