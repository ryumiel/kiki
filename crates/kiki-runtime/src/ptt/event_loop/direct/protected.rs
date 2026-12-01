use std::{
    collections::HashSet,
    future::poll_fn,
    io,
    pin::Pin,
    task::{Context, Poll},
};

use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncRead, BufReader, ReadBuf};

use crate::audio::DesktopAdmission;
use crate::protected_rio_transport::{
    FrameStep, ProtectedRioAlpn, ProtectedRioFrame, ProtectedRioStream,
};
use crate::runtime::rio_v3_attachment::Framed;

/// Shared hello permits unknown feature IDs. Integration advertises no
/// switches, so every valid response has an empty usable intersection.
pub(super) fn strip_shared_hello_features(reply: &mut Value) -> io::Result<()> {
    let Some(offer) = reply
        .as_object_mut()
        .and_then(|fields| fields.remove("optional_features"))
    else {
        return Ok(());
    };
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid shared Rio optional features",
        )
    };
    let features = offer
        .as_array()
        .filter(|features| features.len() <= 32)
        .ok_or_else(invalid)?;
    let mut unique = HashSet::with_capacity(features.len());
    for feature in features {
        let feature = feature.as_str().ok_or_else(invalid)?;
        let mut bytes = feature.bytes();
        let alphanumeric = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
        if feature.len() > 64
            || !bytes.next().is_some_and(alphanumeric)
            || !bytes.all(|byte| alphanumeric(byte) || b"._/-".contains(&byte))
            || !unique.insert(feature)
        {
            return Err(invalid());
        }
    }
    Ok(())
}

pub(super) enum PeerSocket {
    Tcp(Framed),
    Protected(ProtectedFramed),
}

impl PeerSocket {
    pub(super) fn retirement(&self) -> Option<crate::supervisor::RioLaunchRetirement> {
        match self {
            Self::Tcp(socket) => socket.retirement(),
            Self::Protected(_) => None,
        }
    }

    pub(super) fn is_retired(&self) -> bool {
        matches!(self, Self::Tcp(socket) if socket.is_retired())
    }

    pub(super) fn try_write_tcp(&self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(socket) => socket.try_write(bytes),
            Self::Protected(_) => Err(io::Error::other("protected Rio needs TLS submission")),
        }
    }

    pub(super) async fn writable(&mut self) -> io::Result<()> {
        match self {
            Self::Tcp(socket) => socket.writable().await,
            Self::Protected(socket) => {
                poll_fn(|cx| socket.reader.get_mut().0.poll_write_ready(cx)).await
            }
        }
    }

    pub(super) async fn read(&mut self) -> io::Result<Value> {
        match self {
            Self::Tcp(socket) => socket.read().await,
            Self::Protected(socket) => poll_fn(|cx| socket.poll_read(cx)).await,
        }
    }

    pub(super) async fn read_or_write_ready(&mut self) -> io::Result<Option<Value>> {
        match self {
            Self::Tcp(socket) => socket.read_or_write_ready().await,
            Self::Protected(socket) => {
                poll_fn(|cx| {
                    if let Poll::Ready(result) = socket.poll_read(cx) {
                        return Poll::Ready(result.map(Some));
                    }
                    socket
                        .reader
                        .get_ref()
                        .0
                        .poll_write_ready(cx)
                        .map_ok(|()| None)
                })
                .await
            }
        }
    }

    pub(super) async fn send_handshake(
        &mut self,
        value: &Value,
        admission: Option<&DesktopAdmission>,
    ) -> io::Result<()> {
        let socket = match self {
            Self::Tcp(socket) => return socket.send(value).await,
            Self::Protected(socket) => socket,
        };
        let admission = admission.ok_or_else(|| io::Error::other("missing desktop admission"))?;
        let mut frame = ProtectedRioFrame::new(Framed::encode_line(value)?);
        loop {
            let step = admission
                .publish(|| socket.try_step(&mut frame))
                .ok_or_else(|| io::Error::other("desktop audio retired"))??;
            match step {
                FrameStep::Submitted => return Ok(()),
                FrameStep::Progress => {}
                FrameStep::WaitForSocket => {
                    poll_fn(|cx| socket.reader.get_mut().0.poll_write_ready(cx)).await?;
                }
            }
        }
    }

    pub(super) fn protected(&mut self) -> Option<&mut ProtectedFramed> {
        match self {
            Self::Tcp(_) => None,
            Self::Protected(socket) => Some(socket),
        }
    }
}

struct PlainReader(ProtectedRioStream);

impl AsyncRead for PlainReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        dst: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.0.poll_read_plain(cx, dst)
    }
}

pub(super) struct ProtectedFramed {
    reader: BufReader<PlainReader>,
    incoming: Vec<u8>,
    shared: Option<SharedCatchup>,
}

impl ProtectedFramed {
    pub(super) fn new(stream: ProtectedRioStream) -> Self {
        let shared =
            (stream.alpn() == ProtectedRioAlpn::SharedConversation).then(SharedCatchup::default);
        Self {
            reader: BufReader::new(PlainReader(stream)),
            incoming: Vec::new(),
            shared,
        }
    }

    pub(super) fn shared(&self) -> bool {
        self.shared.is_some()
    }

    pub(super) fn waiting_for_catchup(&self) -> bool {
        self.shared.as_ref().is_some_and(|shared| !shared.ready)
    }

    /// Handles shared envelopes before passing ordinary v3 voice frames to Attachment.
    pub(super) fn accept_shared(&mut self, message: &Value) -> io::Result<bool> {
        let Some(shared) = &mut self.shared else {
            return Ok(false);
        };
        match message["type"].as_str() {
            Some("status") => {
                shared.status_seen = true;
                Ok(false)
            }
            Some(
                "conversation_snapshot"
                | "conversation_history"
                | "conversation_ready"
                | "conversation_event",
            ) => {
                self.reader
                    .get_ref()
                    .0
                    .validate_shared_server_frame(message)?;
                shared.accept(message)?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    fn poll_read(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<Value>> {
        loop {
            let reader = Pin::new(&mut self.reader);
            let available = std::task::ready!(reader.poll_fill_buf(cx))?;
            if available.is_empty() {
                return Poll::Ready(Err(io::ErrorKind::UnexpectedEof.into()));
            }
            let newline = available.iter().position(|byte| *byte == b'\n');
            let count = newline.map_or(available.len(), |index| index + 1);
            if self.incoming.len() + count > 65_536 {
                return Poll::Ready(Err(io::Error::other("line too large")));
            }
            self.incoming.extend_from_slice(&available[..count]);
            Pin::new(&mut self.reader).consume(count);
            if newline.is_some() {
                let result = serde_json::from_slice(&self.incoming).map_err(io::Error::other);
                self.incoming.clear();
                return Poll::Ready(result);
            }
        }
    }

    pub(super) fn try_step(&mut self, frame: &mut ProtectedRioFrame) -> io::Result<FrameStep> {
        frame.try_step(self.reader.get_mut().0.as_mut())
    }

    pub(super) fn retire(&mut self, frame: ProtectedRioFrame) -> bool {
        frame.retire(self.reader.get_mut().0.as_mut())
    }

    pub(super) fn abort(&mut self) {
        self.reader.get_mut().0.abort();
    }
}

impl Drop for ProtectedFramed {
    fn drop(&mut self) {
        self.abort();
    }
}

#[derive(Default)]
struct SharedCatchup {
    status_seen: bool,
    conversation: Option<String>,
    cutoff: u64,
    last: Option<u64>,
    ready: bool,
}

impl SharedCatchup {
    fn accept(&mut self, message: &Value) -> io::Result<()> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid shared Rio sequence");
        let conversation = message["conversation_id"].as_str();
        let seq = message["seq"]
            .as_str()
            .and_then(|seq| seq.parse::<u64>().ok());
        let (Some(conversation), Some(seq)) = (conversation, seq) else {
            return Err(invalid());
        };
        if !self.status_seen {
            return Err(invalid());
        }
        let same = self.conversation.as_deref() == Some(conversation);
        let event = message["event"]["type"].as_str();
        let normal_event = matches!(event, Some("state" | "transcript" | "outcome"));
        let restart = event == Some("restarted");
        match message["type"].as_str() {
            Some("conversation_snapshot") if self.conversation.is_none() => {
                self.conversation = Some(conversation.into());
                self.cutoff = seq;
                return Ok(());
            }
            Some("conversation_history")
                if !self.ready
                    && same
                    && normal_event
                    && seq <= self.cutoff
                    && self.last.is_none_or(|last| last < seq) => {}
            Some("conversation_ready") if !self.ready && same && seq == self.cutoff => {
                self.ready = true;
            }
            Some("conversation_event")
                if self.ready
                    && same != restart
                    && (normal_event || restart)
                    && self.last.and_then(|last| last.checked_add(1)) == Some(seq) =>
            {
                if restart {
                    self.conversation = Some(conversation.into());
                }
            }
            _ => return Err(invalid()),
        }
        self.last = Some(seq);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn protected_rio_shared_history_requires_catchup_before_live_events() {
        const CONVERSATION: &str = "0123456789abcdef0123456789abcdef";
        const NEXT: &str = "11111111111111111111111111111111";
        let message = |kind, conversation, sequence, event| {
            json!({
                "type": kind, "conversation_id": conversation, "seq": sequence,
                "event": {"type": event}
            })
        };
        let mut catchup = SharedCatchup::default();
        let snapshot = json!({
            "type":"conversation_snapshot", "conversation_id":CONVERSATION, "seq":"3",
            "state":{"operation_id":null,"activity":null}, "history_truncated":false
        });
        assert!(catchup.accept(&snapshot).is_err());
        catchup.status_seen = true;
        catchup.accept(&snapshot).unwrap();
        let history = message("conversation_history", CONVERSATION, "2", "transcript");
        catchup.accept(&history).unwrap();
        assert!(catchup.accept(&history).is_err());
        let live = message("conversation_event", CONVERSATION, "4", "state");
        assert!(catchup.accept(&live).is_err());
        catchup
            .accept(&message("conversation_ready", CONVERSATION, "3", ""))
            .unwrap();
        catchup.accept(&live).unwrap();
        assert!(catchup.accept(&live).is_err());
        catchup
            .accept(&message("conversation_event", NEXT, "5", "restarted"))
            .unwrap();
        assert!(catchup
            .accept(&message("conversation_event", CONVERSATION, "6", "state"))
            .is_err());
        catchup
            .accept(&message("conversation_event", NEXT, "6", "state"))
            .unwrap();
    }
}
