//! Native worker transport. Upgrade only the socket returned by the selected
//! connector. In particular, wss uses the already pinned and paired TLS stream.
use super::*;
use kiki_desktop_contracts::rio_voice_pcm::MAX_FRAME_BYTES;
use kiki_desktop_contracts::rio_voice_v4::{self as wire, Payload};
use std::io;
#[cfg(not(target_os = "ios"))]
use tokio_tungstenite::tungstenite;
use tungstenite::{
    client::client_with_config,
    protocol::{frame::coding::CloseCode, CloseFrame, WebSocketConfig},
    Error, HandshakeError, Message, WebSocket,
};

#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests;

pub(crate) struct Voice<S = ClientStream> {
    socket: WebSocket<S>,
    flushing: bool,
    closing: Option<Closing>,
}

struct Closing {
    deadline: Instant,
    flushed: bool,
    terminal: io::ErrorKind,
    remaining: usize,
}

impl Closing {
    fn new(rejection: Option<CloseCode>) -> Self {
        Self {
            deadline: Instant::now() + Duration::from_millis(150),
            flushed: false,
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

fn failure(error: Error) -> io::Error {
    match error {
        Error::Io(e) => e,
        _ => io::ErrorKind::InvalidData.into(),
    }
}

impl Voice {
    pub(super) fn transport(&self) -> &ClientStream {
        self.socket.get_ref()
    }

    fn upgrade(stream: ClientStream, stopped: &AtomicBool, deadline: Instant) -> io::Result<Self> {
        let (peer, protected) = match &stream {
            ClientStream::Tcp(tcp) => (tcp.peer_addr()?, false),
            #[cfg(any(windows, target_os = "macos"))]
            ClientStream::OwnedGeneral(tcp, _) => (tcp.peer_addr()?, false),
            #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
            ClientStream::Protected(tls) => (tls.peer_addr()?, true),
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        };
        let url = wire::resource(peer, protected)?;
        let config = WebSocketConfig {
            max_message_size: Some(wire::LIMIT),
            max_frame_size: Some(wire::LIMIT),
            write_buffer_size: 0,
            max_write_buffer_size: wire::LIMIT + 512,
            ..Default::default()
        };
        let check = || {
            if stopped.load(Ordering::Acquire) || Instant::now() >= deadline {
                Err(io::Error::from(io::ErrorKind::TimedOut))
            } else {
                Ok(())
            }
        };
        check()?;
        let mut handshake = client_with_config(url, stream, Some(config));
        let (socket, response) = loop {
            check()?;
            match handshake {
                Ok(result) => break result,
                Err(HandshakeError::Failure(error)) => return Err(failure(error)),
                Err(HandshakeError::Interrupted(mid)) => {
                    thread::sleep(Duration::from_millis(1));
                    check()?;
                    handshake = mid.handshake();
                }
            }
        };
        if response.headers().contains_key("sec-websocket-extensions")
            || response.headers().contains_key("sec-websocket-protocol")
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Self {
            socket,
            flushing: false,
            closing: None,
        })
    }

    pub(super) fn write_entry(&mut self, entry: &[u8]) -> io::Result<usize> {
        if self.closing.is_some() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        // tungstenite owns the message after WouldBlock. Keep the worker's
        // entry marked started until flush succeeds so cleanup cannot drop
        // or resubmit a partially written request.
        if self.flushing {
            self.socket.flush().map_err(failure)?;
            self.flushing = false;
            return Ok(entry.len());
        }
        let value = serde_json::from_slice(entry)?;
        let message =
            match wire::outgoing(value, self.transport().shared_conversation(), |encoded| {
                let bytes = STANDARD.decode(encoded).ok()?;
                let (samples, rest) = bytes.as_chunks::<2>();
                rest.is_empty()
                    .then(|| samples.iter().copied().map(i16::from_le_bytes).collect())
            })? {
                Payload::Text(text) => Message::Text(text),
                Payload::Binary(bytes) => Message::Binary(bytes),
            };
        match self.socket.send(message).map_err(failure) {
            Ok(()) => Ok(entry.len()),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                self.flushing = true;
                Ok(entry.len() - 1)
            }
            Err(error) => Err(error),
        }
    }
}

impl<S: Read + Write> Voice<S> {
    fn reject(&mut self, code: CloseCode) -> io::Error {
        let closing = self.closing.insert(Closing::new(Some(code)));
        if let Err(error) = self.socket.close(Some(CloseFrame {
            code,
            reason: "".into(),
        })) {
            // WouldBlock retains the queued Close. The next read retries
            // only flush, just as it does for the automatic peer echo.
            return failure(error);
        }
        closing.flushed = true;
        self.finish_close()
    }

    // tungstenite rejects an excessive length at the header. Its payload
    // can still be in flight: closing on the first WouldBlock races a TCP
    // reset on Windows. Give the peer a bounded opportunity to read Close
    // and hang up. Never dispatch a byte or block the worker during teardown.
    fn finish_close(&mut self) -> io::Error {
        let closing = self.closing.as_mut().expect("closing socket");
        if Instant::now() >= closing.deadline {
            return io::ErrorKind::TimedOut.into();
        }
        if !closing.flushed {
            if let Err(error) = self.socket.flush() {
                return failure(error);
            }
            closing.flushed = true;
        }
        let mut bytes = [0; 8192];
        while closing.remaining > 0 && Instant::now() < closing.deadline {
            let n = bytes.len().min(closing.remaining);
            match self.socket.get_mut().read(&mut bytes[..n]) {
                Ok(0) => break,
                Ok(count) => closing.remaining -= count,
                Err(error) => return error,
            }
        }
        closing.terminal.into()
    }
}

impl Voice {
    fn read_entry(&mut self, decoder: &Decoder) -> io::Result<Option<Value>> {
        if self.closing.is_some() {
            return Err(self.finish_close());
        }
        match self.socket.read() {
            Ok(Message::Text(text)) => wire::control(&text, self.transport().shared_conversation())
                .ok()
                .filter(|value| decoder.accepts_control(value))
                .map(Some)
                .ok_or_else(|| self.reject(CloseCode::Protocol)),
            Ok(Message::Binary(bytes)) if bytes.len() > MAX_FRAME_BYTES => {
                Err(self.reject(CloseCode::Size))
            }
            Ok(Message::Binary(bytes)) => {
                let frame = wire::output(&bytes).map_err(|_| self.reject(CloseCode::Protocol))?;
                let pcm: Vec<_> = frame
                    .samples
                    .into_iter()
                    .flat_map(i16::to_le_bytes)
                    .collect();
                Ok(Some(
                    json!({"type":"output_audio","operation_id":frame.operation_id,
                    "output_id":frame.stream_id,"start_sample":frame.start_sample,
                    "pcm_base64":STANDARD.encode(pcm)}),
                ))
            }
            Ok(Message::Ping(_) | Message::Pong(_)) => Ok(None),
            Ok(Message::Close(_)) => {
                self.closing = Some(Closing::new(None));
                Err(self.finish_close())
            }
            Err(Error::Utf8) => Err(self.reject(CloseCode::Invalid)),
            Err(Error::Capacity(_)) => Err(self.reject(CloseCode::Size)),
            Err(Error::Protocol(_)) => Err(self.reject(CloseCode::Protocol)),
            Err(error) => Err(failure(error)),
            _ => Err(io::ErrorKind::UnexpectedEof.into()),
        }
    }
}

impl Worker {
    fn attach_voice_v4(&mut self, stream: ClientStream, deadline: Instant) -> io::Result<()> {
        if !self.endpoint.is_v3() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let voice = Voice::upgrade(stream, &self.stopped, deadline)?;
        self.attach_socket(ClientStream::Voice(Box::new(voice)));
        Ok(())
    }

    pub(super) fn read_voice_v4(&mut self) {
        for _ in 0..64 {
            let (Some(ClientStream::Voice(ws)), Some(decoder)) = (&mut self.socket, &self.decoder)
            else {
                return;
            };
            match ws.read_entry(decoder) {
                Ok(Some(value)) => {
                    #[cfg(any(windows, target_os = "macos"))]
                    if self.owned_general_retired() {
                        self.disconnect("General Rio has stopped");
                        return;
                    }
                    self.last_received = Instant::now();
                    self.receive(value);
                }
                Ok(None) => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return,
                Err(_) => {
                    self.disconnect("Rio Voice WebSocket closed or invalid");
                    return;
                }
            }
        }
    }
}
