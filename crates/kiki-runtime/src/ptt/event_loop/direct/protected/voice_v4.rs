//! Upgrade a verified Integration stream in place. Keep the peer's existing
//! lease, launch and desktop write permits: tungstenite may stage bytes while
//! reading (e.g. Pong), but only a permitted flush submits them to the socket.
use super::*;
use crate::protected_rio_transport::VerifiedCoreRelay;
use crate::runtime::rio_v3_attachment::{decode_pcm, encode_pcm};
use kiki_desktop_contracts::rio_voice_pcm::MAX_FRAME_BYTES;
use kiki_desktop_contracts::rio_voice_v4::{self as wire, Payload};
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::sync::Arc;
use std::task::Waker;
use std::time::Duration;
use tokio_tungstenite::tungstenite::{
    client::client_with_config,
    protocol::{frame::coding::CloseCode, CloseFrame, WebSocketConfig},
    Error, HandshakeError, Message, WebSocket,
};

#[cfg(test)]
mod tests;

// The route owner supplies the verified socket and keeps its process handle.
// An explicit dial is the only route allowed to create a new socket here.
enum Route {
    Loopback(SocketAddr),
    Managed(super::super::ManagedRioConnector),
    Supervised(TcpStream, RioLaunchRetirement, String),
    Protected(SocketAddr, ProtectedRioStream),
}

impl Route {
    async fn upgrade(
        self,
        admission: Arc<DesktopAdmission>,
    ) -> io::Result<(PeerSocket, Option<String>)> {
        let (stream, instance, launch) = match self {
            Self::Loopback(address) => {
                wire::resource(address, false)?;
                (TcpStream::connect(address).await?, None, None)
            }
            Self::Managed(connect) => {
                let (socket, instance) = connect().await?;
                (socket, Some(instance), None)
            }
            Self::Supervised(socket, launch, instance) => (socket, Some(instance), Some(launch)),
            Self::Protected(address, stream) => {
                let voice = Voice::upgrade(stream, address, true, admission).await?;
                let mut framed = ProtectedFramed::new(Box::new(voice));
                framed.websocket = true;
                return Ok((PeerSocket::Protected(Box::new(framed)), None));
            }
        };
        let address = stream.peer_addr()?;
        let transport: ProtectedRioStream = match &launch {
            Some(launch) if launch.uses_shared_relay() => Box::new(SupervisedSharedStream {
                socket: Some(stream),
                launch: launch.clone(),
                submitted: 0,
                pending: Vec::new(),
                contract: supervised_shared_contract()?,
            }),
            _ => Box::new(Loopback {
                stream: Some(stream),
                launch: launch.clone(),
                pending: Vec::new(),
                submitted: 0,
            }),
        };
        let voice = Voice::upgrade(transport, address, false, admission).await?;
        let mut framed = ProtectedFramed::new(Box::new(voice));
        framed.websocket = true;
        framed.launch = launch;
        Ok((PeerSocket::Protected(Box::new(framed)), instance))
    }

    async fn attach(
        self,
        admission: Arc<DesktopAdmission>,
        sink: Arc<dyn crate::runtime::AudioPlaybackSink>,
        generation: u64,
        source: Option<super::super::CoreRelaySource>,
    ) -> io::Result<super::super::Peer> {
        use super::super::Peer;
        let deadline = match self {
            Self::Loopback(_) => Duration::from_secs(1),
            Self::Managed(_) | Self::Supervised(..) | Self::Protected(..) => Duration::from_secs(6),
        };
        tokio::time::timeout(deadline, async {
            let (mut socket, instance) = self.upgrade(admission.clone()).await?;
            if socket.retirement().is_some_and(|r| r.uses_shared_relay()) && source.is_none() {
                return Err(io::Error::other("supervised Rio requires local Core"));
            }
            if let (Some(framed), Some(source)) = (socket.protected(), source) {
                framed.bind_local_core(source);
            }
            let peer = Peer::negotiate(
                socket,
                instance,
                Some(admission.clone()),
                sink,
                generation,
                #[cfg(test)]
                &mut super::super::HandshakeStage::HelloWrite,
            )
            .await?;
            admission
                .publish(|| peer)
                .ok_or_else(|| io::ErrorKind::NotConnected.into())
        })
        .await?
    }
}

struct Loopback {
    stream: Option<TcpStream>,
    launch: Option<RioLaunchRetirement>,
    pending: Vec<u8>,
    submitted: u64,
}

impl Loopback {
    fn active<T>(&self, f: impl FnOnce(&TcpStream) -> io::Result<T>) -> io::Result<T> {
        let socket = self.stream.as_ref().ok_or(io::ErrorKind::NotConnected)?;
        match &self.launch {
            Some(launch) => launch.while_active(|| f(socket)),
            None => f(socket),
        }
    }
}

impl ProtectedRioIo for Loopback {
    fn alpn(&self) -> ProtectedRioAlpn {
        ProtectedRioAlpn::VoiceV3
    }
    fn validate_shared_server_frame(&self, _: &Value) -> io::Result<()> {
        Err(io::ErrorKind::InvalidData.into())
    }
    fn poll_read_plain(
        &mut self,
        cx: &mut Context<'_>,
        dst: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        loop {
            std::task::ready!(self.active(|s| Ok(s.poll_read_ready(cx)))?)?;
            match self.active(|s| s.try_read(dst.initialize_unfilled())) {
                Ok(n) => {
                    dst.advance(n);
                    return Poll::Ready(Ok(()));
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Poll::Ready(Err(e)),
            }
        }
    }
    fn poll_write_ready(&self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.active(|s| Ok(s.poll_write_ready(cx)))?
    }
    fn try_queue_plain(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.pending.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn submitted_bytes(&self) -> u64 {
        self.submitted
    }
    fn try_flush_tls(&mut self) -> io::Result<()> {
        let n = self.active(|s| s.try_write(&self.pending))?;
        if n == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        self.submitted += n as u64;
        self.pending.drain(..n);
        if self.pending.is_empty() {
            Ok(())
        } else {
            Err(io::ErrorKind::WouldBlock.into())
        }
    }
    fn abort(&mut self) {
        self.stream.take();
    }
}

struct Plain {
    stream: ProtectedRioStream,
    reader: Waker,
    staged: Vec<u8>,
    writing: Option<ProtectedRioFrame>,
}

impl Read for Plain {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let mut dst = ReadBuf::new(bytes);
        match self
            .stream
            .poll_read_plain(&mut Context::from_waker(&self.reader), &mut dst)
        {
            Poll::Pending => Err(io::ErrorKind::WouldBlock.into()),
            Poll::Ready(result) => result.map(|()| dst.filled().len()),
        }
    }
}

impl Write for Plain {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.staged.len() + bytes.len() > wire::LIMIT + 1024 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.staged.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Plain {
    fn step(&mut self) -> io::Result<FrameStep> {
        if self.writing.is_none() {
            if self.staged.is_empty() {
                return Ok(FrameStep::Submitted);
            }
            self.writing = Some(ProtectedRioFrame::new(std::mem::take(&mut self.staged)));
        }
        let step = self
            .writing
            .as_mut()
            .unwrap()
            .try_step(self.stream.as_mut())?;
        if matches!(step, FrameStep::Submitted) {
            self.writing = None;
            if !self.staged.is_empty() {
                return Ok(FrameStep::Progress);
            }
        }
        Ok(step)
    }

    fn poll_submit(
        &mut self,
        cx: &mut Context<'_>,
        admission: &DesktopAdmission,
    ) -> Poll<io::Result<()>> {
        loop {
            match admission
                .publish(|| self.step())
                .ok_or(io::ErrorKind::NotConnected)??
            {
                FrameStep::Submitted => return Poll::Ready(Ok(())),
                FrameStep::Progress => {}
                FrameStep::WaitForSocket => std::task::ready!(self.stream.poll_write_ready(cx))?,
            }
        }
    }
}

impl Drop for Plain {
    fn drop(&mut self) {
        self.stream.abort();
    }
}

struct Voice {
    ws: WebSocket<Plain>,
    server: &'static jsonschema::JSONSchema,
    admission: Arc<DesktopAdmission>,
    incoming: io::Cursor<Vec<u8>>,
    user_write: bool,
    closing: Option<Closing>,
}

struct Closing {
    deadline: Pin<Box<tokio::time::Sleep>>,
    rejection: Option<CloseCode>,
    submitted: bool,
    terminal: io::ErrorKind,
    remaining: usize,
}

impl Closing {
    fn new(rejection: Option<CloseCode>) -> Self {
        Self {
            deadline: Box::pin(tokio::time::sleep(Duration::from_millis(150))),
            rejection,
            submitted: false,
            terminal: if rejection.is_some() {
                io::ErrorKind::InvalidData
            } else {
                io::ErrorKind::UnexpectedEof
            },
            remaining: if rejection == Some(CloseCode::Size) {
                2 * wire::LIMIT
            } else {
                0
            },
        }
    }
}

/// Compile the selected directional schema once, resolving every dependency
/// from the local contract registry. Never fetch a schema supplied by a peer.
fn server_contract(shared: bool) -> io::Result<&'static jsonschema::JSONSchema> {
    use std::sync::OnceLock;
    static SHARED: OnceLock<Option<jsonschema::JSONSchema>> = OnceLock::new();
    static PLAIN: OnceLock<Option<jsonschema::JSONSchema>> = OnceLock::new();
    const V3: &str = include_str!("../../../../../../../contracts/rio-voice-v3.schema.json");
    const V4: &str = include_str!("../../../../../../../contracts/rio-voice-v4.schema.json");
    const CONVERSATION: &str =
        include_str!("../../../../../../../contracts/rio-shared-conversation-v1.schema.json");
    const SHARED_V4: &str =
        include_str!("../../../../../../../contracts/rio-shared-conversation-voice-v4.schema.json");
    let cache = if shared { &SHARED } else { &PLAIN };
    cache.get_or_init(|| {
        let mut options = jsonschema::JSONSchema::options();
        for source in [V3, V4, CONVERSATION, SHARED_V4] {
            let document: Value = serde_json::from_str(source).ok()?;
            options.with_document(document["$id"].as_str()?.to_owned(), document);
        }
        let name = if shared { "rio-shared-conversation-voice-v4" } else { "rio-voice-v4" };
        let root = serde_json::json!({"$ref":format!("https://kiki.local/contracts/{name}.schema.json#/definitions/server")});
        options.should_validate_formats(true)
            .with_format("kiki-hex-id", |s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
            .with_format("kiki-safe-text", |s| s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.: /-".contains(&b)))
            .with_format("kiki-prompt-utf8", |s| s.len() <= 2048)
            .with_format("kiki-pcm-base64", |s| decode_pcm(s).is_some())
            .compile(&root).ok()
    }).as_ref().ok_or_else(|| io::Error::other("cannot load Voice v4 server contract"))
}

impl Voice {
    async fn upgrade(
        stream: ProtectedRioStream,
        address: SocketAddr,
        protected: bool,
        admission: Arc<DesktopAdmission>,
    ) -> io::Result<Self> {
        let url = wire::resource(address, protected)?;
        let server = server_contract(stream.alpn() == ProtectedRioAlpn::SharedConversation)?;
        let config = WebSocketConfig {
            max_message_size: Some(wire::LIMIT),
            max_frame_size: Some(wire::LIMIT),
            write_buffer_size: 0,
            max_write_buffer_size: wire::LIMIT + 512,
            ..Default::default()
        };
        let plain = Plain {
            stream,
            reader: Waker::noop().clone(),
            staged: Vec::new(),
            writing: None,
        };
        let mut handshake = client_with_config(url, plain, Some(config));
        loop {
            match handshake {
                Err(HandshakeError::Interrupted(mut mid)) => {
                    let io = mid.get_mut().get_mut();
                    poll_fn(|cx| {
                        io.reader.clone_from(cx.waker());
                        io.poll_submit(cx, &admission)
                    })
                    .await?;
                    let mut next = Some(mid);
                    handshake = poll_fn(|cx| {
                        let mut mid = next.take().unwrap();
                        mid.get_mut().get_mut().reader.clone_from(cx.waker());
                        match mid.handshake() {
                            Err(HandshakeError::Interrupted(mid))
                                if mid.get_ref().get_ref().staged.is_empty() =>
                            {
                                next = Some(mid);
                                Poll::Pending
                            }
                            result => Poll::Ready(result),
                        }
                    })
                    .await;
                }
                Err(HandshakeError::Failure(_)) => return Err(io::ErrorKind::InvalidData.into()),
                Ok((ws, response)) => {
                    if response.headers().contains_key("sec-websocket-extensions")
                        || response.headers().contains_key("sec-websocket-protocol")
                    {
                        return Err(io::ErrorKind::InvalidData.into());
                    }
                    return Ok(Self {
                        ws,
                        server,
                        admission,
                        incoming: io::Cursor::default(),
                        user_write: false,
                        closing: None,
                    });
                }
            }
        }
    }

    fn reject(&mut self, code: CloseCode) -> io::Error {
        self.closing = Some(Closing::new(Some(code)));
        io::ErrorKind::InvalidData.into()
    }

    fn poll_close(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        use std::future::Future;
        let closing = self.closing.as_mut().expect("closing socket");
        if closing.deadline.as_mut().poll(cx).is_ready() {
            let kind = if closing.submitted {
                closing.terminal
            } else {
                io::ErrorKind::TimedOut
            };
            return Poll::Ready(Err(kind.into()));
        }
        // A previously started frame still belongs to its original writer
        // and lease. Do not let the Close acquire its write permission.
        if self.user_write {
            self.ws.get_mut().reader.clone_from(cx.waker());
            return Poll::Pending;
        }
        // Plain only stages bytes. Enqueue the local rejection once, or
        // flush tungstenite's automatic reply, then submit under admission.
        if !closing.submitted {
            if let Some(code) = closing.rejection.take() {
                self.ws.close(Some(CloseFrame {
                    code,
                    reason: "".into(),
                }))
            } else {
                self.ws.flush()
            }
            .map_err(io::Error::other)?;
            std::task::ready!(self.ws.get_mut().poll_submit(cx, &self.admission))?;
            closing.submitted = true;
        }

        // An oversize header can leave a payload in flight. Avoid a Windows
        // reset erasing the Close, without extending the submission deadline.
        let mut bytes = [0; 8192];
        while closing.remaining > 0 && closing.deadline.as_mut().poll(cx).is_pending() {
            let n = bytes.len().min(closing.remaining);
            let mut dst = ReadBuf::new(&mut bytes[..n]);
            let result = std::task::ready!(self.ws.get_mut().stream.poll_read_plain(cx, &mut dst));
            if result.is_err() || dst.filled().is_empty() {
                break;
            }
            closing.remaining -= dst.filled().len();
        }
        Poll::Ready(Err(closing.terminal.into()))
    }

    fn next(&mut self) -> io::Result<Option<Value>> {
        match self.ws.read() {
            Ok(Message::Text(text)) => {
                wire::checked_control(&text, |value| self.server.is_valid(value))
                    .map(Some)
                    .map_err(|_| self.reject(CloseCode::Protocol))
            }
            Ok(Message::Binary(bytes)) if bytes.len() > MAX_FRAME_BYTES => {
                Err(self.reject(CloseCode::Size))
            }
            Ok(Message::Binary(bytes)) => {
                let frame = wire::output(&bytes).map_err(|_| self.reject(CloseCode::Protocol))?;
                Ok(Some(
                    serde_json::json!({"type":"output_audio","operation_id":frame.operation_id,
                    "output_id":frame.stream_id,"start_sample":frame.start_sample,
                    "pcm_base64":encode_pcm(&frame.samples)}),
                ))
            }
            Ok(Message::Ping(_) | Message::Pong(_)) => Ok(None),
            Ok(Message::Close(_)) => {
                self.closing = Some(Closing::new(None));
                Ok(None)
            }
            Err(Error::Io(error)) => Err(error),
            Err(Error::Utf8) => Err(self.reject(CloseCode::Invalid)),
            Err(Error::Capacity(_)) => Err(self.reject(CloseCode::Size)),
            _ => Err(self.reject(CloseCode::Protocol)),
        }
    }
}

impl ProtectedRioIo for Voice {
    fn alpn(&self) -> ProtectedRioAlpn {
        self.ws.get_ref().stream.alpn()
    }
    fn settings_identity(&self) -> Option<String> {
        self.ws.get_ref().stream.settings_identity()
    }
    fn device_clock(&self) -> Option<chrono::DateTime<chrono::FixedOffset>> {
        self.ws.get_ref().stream.device_clock()
    }
    fn take_verified_core_relay(&mut self) -> Option<VerifiedCoreRelay> {
        self.ws.get_mut().stream.take_verified_core_relay()
    }
    fn validate_shared_server_frame(&self, frame: &Value) -> io::Result<()> {
        self.ws.get_ref().stream.validate_shared_server_frame(frame)
    }
    fn poll_read_plain(
        &mut self,
        cx: &mut Context<'_>,
        dst: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        loop {
            if self.closing.is_some() {
                return self.poll_close(cx);
            }
            if !self.user_write {
                std::task::ready!(self.ws.get_mut().poll_submit(cx, &self.admission))?;
            }
            let count = self.incoming.read(dst.initialize_unfilled())?;
            if count != 0 {
                dst.advance(count);
                return Poll::Ready(Ok(()));
            }
            self.ws.get_mut().reader.clone_from(cx.waker());
            match self.next() {
                Ok(Some(value)) => {
                    // Keep the peer's internal queue format private to this adapter.
                    let mut entry = serde_json::to_vec(&value)?;
                    entry.push(b'\n');
                    self.incoming = io::Cursor::new(entry);
                }
                Ok(None) | Err(_) if self.closing.is_some() => continue,
                Ok(None) => {
                    self.ws.flush().map_err(io::Error::other)?;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Poll::Pending,
                Err(error) => return Poll::Ready(Err(error)),
            }
        }
    }
    fn poll_write_ready(&self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.closing.is_some() && !self.user_write {
            return Poll::Pending;
        }
        self.ws.get_ref().stream.poll_write_ready(cx)
    }
    fn try_queue_plain(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.closing.is_some() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let message = match wire::outgoing(
            serde_json::from_slice(bytes)?,
            self.alpn() == ProtectedRioAlpn::SharedConversation,
            decode_pcm,
        )? {
            Payload::Text(text) => Message::Text(text),
            Payload::Binary(data) => Message::Binary(data),
        };
        self.ws.send(message).map_err(io::Error::other)?;
        self.user_write = true;
        Ok(bytes.len())
    }
    fn submitted_bytes(&self) -> u64 {
        self.ws.get_ref().stream.submitted_bytes()
    }
    fn try_flush_tls(&mut self) -> io::Result<()> {
        if self.closing.is_some() && !self.user_write {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        match self.ws.get_mut().step()? {
            FrameStep::Submitted => {
                self.user_write = false;
                if self.closing.is_some() {
                    self.ws.get_ref().reader.wake_by_ref();
                }
                Ok(())
            }
            FrameStep::Progress | FrameStep::WaitForSocket => Err(io::ErrorKind::WouldBlock.into()),
        }
    }
    fn abort(&mut self) {
        self.ws.get_mut().stream.abort();
    }
}
