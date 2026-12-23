//! WebSocket counterpart for Integration lifecycle and real Rio process tests.
use super::*;
use futures_util::{SinkExt, StreamExt};
use kiki_desktop_contracts::rio_voice_pcm::{Frame, Kind};
use std::io;
use tokio::net::TcpStream;
use tokio_tungstenite::{tungstenite::Message, WebSocketStream};

pub(crate) struct VoicePeer {
    ws: WebSocketStream<TcpStream>,
    retirement: Option<crate::supervisor::RioLaunchRetirement>,
}

impl VoicePeer {
    pub(crate) async fn connect(addr: std::net::SocketAddr) -> io::Result<Self> {
        Self::client(TcpStream::connect(addr).await?).await
    }
    pub(crate) async fn client(stream: TcpStream) -> io::Result<Self> {
        let url = format!("ws://{}/voice", stream.peer_addr()?);
        let (ws, _) = tokio_tungstenite::client_async(url, stream)
            .await
            .map_err(io::Error::other)?;
        Ok(Self {
            ws,
            retirement: None,
        })
    }
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) async fn accept(stream: TcpStream) -> io::Result<Self> {
        let ws = tokio_tungstenite::accept_async(stream)
            .await
            .map_err(io::Error::other)?;
        Ok(Self {
            ws,
            retirement: None,
        })
    }
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) async fn owned(
        stream: TcpStream,
        launch: crate::supervisor::RioLaunchRetirement,
    ) -> io::Result<Self> {
        let mut peer = Self::client(stream).await?;
        peer.retirement = Some(launch);
        Ok(peer)
    }
    pub(crate) async fn send(&mut self, value: &Value) -> io::Result<()> {
        let message = if value["type"] == "output_audio" {
            let frame = Frame {
                kind: Kind::Output,
                operation_id: value["operation_id"].as_str().unwrap().into(),
                stream_id: value["output_id"].as_u64().unwrap() as u32,
                start_sample: value["start_sample"].as_u64().unwrap() as u32,
                samples: decode_pcm(&value["samples"]).unwrap(),
            };
            Message::Binary(frame.encode().unwrap())
        } else if value["type"] == "input_audio" {
            let frame = Frame {
                kind: Kind::Input,
                operation_id: value["operation_id"].as_str().unwrap().into(),
                stream_id: value["utterance_id"].as_u64().unwrap() as u32,
                start_sample: value["start_sample"].as_u64().unwrap() as u32,
                samples: decode_pcm(&value["samples"]).unwrap(),
            };
            Message::Binary(frame.encode().unwrap())
        } else {
            Message::Text(value.to_string())
        };
        tokio::select! {
            biased;
            error = retired_socket(self.retirement.clone()) => Err(error),
            result = self.ws.send(message) => result.map_err(io::Error::other),
        }
    }
    pub(crate) async fn read(&mut self) -> io::Result<Value> {
        let msg = tokio::select! {
            biased;
            error = retired_socket(self.retirement.clone()) => return Err(error),
            result = self.ws.next() => result,
        };
        match msg.transpose().map_err(io::Error::other)? {
            Some(Message::Text(raw)) => serde_json::from_str(&raw).map_err(io::Error::other),
            Some(Message::Binary(raw)) => {
                let f = Frame::decode(&raw).unwrap();
                let mut value = json!({"operation_id":f.operation_id,"start_sample":f.start_sample,"samples":f.samples});
                let (kind, id) = match f.kind {
                    Kind::Input => ("input_audio", "utterance_id"),
                    Kind::Output => ("output_audio", "output_id"),
                };
                value["type"] = json!(kind);
                value[id] = json!(f.stream_id);
                Ok(value)
            }
            _ => Err(io::ErrorKind::UnexpectedEof.into()),
        }
    }
    pub(super) async fn flush(
        &mut self,
        attachment: &mut Attachment,
        _: &dyn super::super::AudioPlaybackSink,
    ) -> io::Result<()> {
        while let Some(message) = attachment.pop_outgoing() {
            self.send(&message).await?;
        }
        Ok(())
    }
    pub(super) async fn read_owned(
        &mut self,
        attachment: &mut Attachment,
        sink: &dyn super::super::AudioPlaybackSink,
    ) -> io::Result<Value> {
        let message = self.read().await?;
        attachment
            .receive(sink, attachment.generation, &message)
            .map_err(io::Error::other)?;
        Ok(message)
    }
}
