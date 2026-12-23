//! Voice admission for the real Rio lifecycle and pairing verification workers.
use futures_util::{SinkExt, StreamExt};
use kiki_desktop_contracts::rio_voice_v4 as wire;
use std::{io, net::SocketAddr};
use tokio_tungstenite::{tungstenite::Message, WebSocketStream};

fn hello() -> Message {
    Message::Text(r#"{"type":"hello","request_id":1,"version":4}"#.into())
}

fn admitted(message: Message, shared: bool) -> io::Result<()> {
    let Message::Text(text) = message else {
        return Err(io::ErrorKind::InvalidData.into());
    };
    let reply = wire::control(&text, shared)?;
    if reply["type"] != "hello_reply"
        || reply["request_id"] != 1
        || reply["version"] != 4
        || reply["result"] != "ok"
        || reply["reason"] != "version_accepted"
    {
        return Err(io::Error::other("Fixture voice client was not admitted"));
    }
    Ok(())
}

pub(crate) async fn attach(
    address: SocketAddr,
) -> io::Result<WebSocketStream<tokio::net::TcpStream>> {
    let url = wire::resource(address, false)?;
    let stream = tokio::net::TcpStream::connect(address).await?;
    let (mut voice, _) = tokio_tungstenite::client_async(url, stream)
        .await
        .map_err(io::Error::other)?;
    voice.send(hello()).await.map_err(io::Error::other)?;
    let reply = voice
        .next()
        .await
        .ok_or(io::ErrorKind::UnexpectedEof)?
        .map_err(io::Error::other)?;
    admitted(reply, false)?;
    Ok(voice)
}

#[cfg(target_os = "macos")]
pub(crate) fn verify_pairing(stream: crate::protected_rio::AuthenticatedStream) -> io::Result<()> {
    let shared = stream.shared_conversation();
    let url = wire::resource(stream.peer_addr()?, true)?;
    stream.set_fixture_timeout(std::time::Duration::from_secs(5))?;
    let (mut voice, _) = tokio_tungstenite::tungstenite::client(url, stream)
        .map_err(|_| io::Error::other("Desktop fixture WebSocket upgrade failed"))?;
    voice.send(hello()).map_err(io::Error::other)?;
    admitted(voice.read().map_err(io::Error::other)?, shared)
}
