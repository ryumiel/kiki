use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use futures_util::StreamExt;
use log::{error, info, warn};
use std::net::SocketAddr;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, RwLock};
use tokio_tungstenite::tungstenite::Message;

use kiki_core::contracts::CONTRACT_VERSION;

use super::ws_connection::handle_inbound_binary;
use super::CoreRuntime;

pub async fn run_audio_ws_server(
    runtime: Arc<RwLock<CoreRuntime>>,
    mut shutdown: broadcast::Receiver<()>,
    rio_audio_connected: Arc<AtomicBool>,
    rio_connected: Arc<AtomicBool>,
    expected_token: Option<Arc<str>>,
) {
    let bind_host = std::env::var("CORE_BIND_ADDR").unwrap_or_else(|_| "127.0.0.1".into());
    let addr: SocketAddr = format!("{}:{}", bind_host, super::ws_audio_port())
        .parse()
        .unwrap();

    let listener = match TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            error!(
                "Failed to bind audio WS: {}. Dedicated audio IPC disabled.",
                e
            );
            return;
        }
    };

    info!("Audio WS server listening on ws://{}", addr);

    loop {
        tokio::select! {
            result = listener.accept() => {
                match result {
                    Ok((stream, peer)) => {
                        info!("Audio client connected from {}", peer);
                        let rt = runtime.clone();
                        let audio_flag = rio_audio_connected.clone();
                        let control_flag = rio_connected.clone();
                        let token = expected_token.clone();
                        let conn_shutdown = shutdown.resubscribe();
                        tokio::spawn(async move {
                            handle_audio_connection(
                                stream,
                                rt,
                                audio_flag,
                                control_flag,
                                token,
                                conn_shutdown,
                            )
                            .await;
                        });
                    }
                    Err(e) => {
                        error!("Audio WS accept error: {}", e);
                    }
                }
            }
            _ = shutdown.recv() => {
                info!("Shutting down audio WS server.");
                break;
            }
        }
    }
}

async fn handle_audio_connection(
    stream: tokio::net::TcpStream,
    runtime: Arc<RwLock<CoreRuntime>>,
    rio_audio_connected: Arc<AtomicBool>,
    rio_connected: Arc<AtomicBool>,
    expected_token: Option<Arc<str>>,
    mut shutdown: broadcast::Receiver<()>,
) {
    if !rio_connected.load(Ordering::SeqCst) {
        warn!("Rejecting audio connection: control channel not connected");
        return;
    }

    let ws_stream = match tokio_tungstenite::accept_async(stream).await {
        Ok(ws) => ws,
        Err(e) => {
            error!("Audio WS handshake failed: {}", e);
            return;
        }
    };

    let (_write, mut read) = ws_stream.split();

    // Wait for the audio handshake message
    let authenticated = tokio::select! {
        msg = read.next() => {
            match msg {
                Some(Ok(Message::Text(text))) => {
                    match validate_audio_handshake(&text, &expected_token) {
                        Ok(()) => true,
                        Err(reason) => {
                            warn!("Audio handshake rejected: {}", reason);
                            false
                        }
                    }
                }
                Some(Ok(_)) => {
                    warn!("Expected text handshake on audio WS, got non-text frame");
                    false
                }
                Some(Err(e)) => {
                    error!("Audio WS read error during handshake: {}", e);
                    false
                }
                None => {
                    info!("Audio client disconnected before handshake");
                    false
                }
            }
        }
        _ = shutdown.recv() => {
            info!("Audio WS shutdown during handshake");
            return;
        }
    };

    if !authenticated {
        return;
    }

    rio_audio_connected.store(true, Ordering::SeqCst);
    info!("Audio client authenticated (role: rio_audio)");

    // Audio-only read loop: only binary frames are accepted
    loop {
        tokio::select! {
            msg = read.next() => {
                match msg {
                    Some(Ok(Message::Binary(data))) => {
                        handle_inbound_binary(&runtime, &data).await;
                    }
                    Some(Ok(Message::Text(_))) => {
                        warn!("Rejecting text frame on audio-only connection");
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        info!("Audio client disconnected.");
                        rio_audio_connected.store(false, Ordering::SeqCst);
                        break;
                    }
                    Some(Err(e)) => {
                        error!("Audio WS read error: {}", e);
                        rio_audio_connected.store(false, Ordering::SeqCst);
                        break;
                    }
                    _ => {}
                }
            }
            _ = shutdown.recv() => {
                info!("Audio connection shutdown.");
                rio_audio_connected.store(false, Ordering::SeqCst);
                break;
            }
        }
    }
}

fn validate_audio_handshake(
    text: &str,
    expected_token: &Option<Arc<str>>,
) -> Result<(), &'static str> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|_| "invalid JSON")?;

    let msg_type = value
        .get("type")
        .and_then(|v| v.as_str())
        .ok_or("missing type field")?;

    if msg_type != "handshake" {
        return Err("expected handshake message");
    }

    let version = value
        .get("version")
        .and_then(|v| v.as_str())
        .ok_or("missing version field")?;

    if version != CONTRACT_VERSION {
        return Err("version mismatch");
    }

    let role = value
        .get("role")
        .and_then(|v| v.as_str())
        .ok_or("missing role field")?;

    if role != "rio_audio" {
        return Err("expected role rio_audio");
    }

    if let Some(expected) = expected_token.as_ref() {
        let provided = value
            .get("auth_token")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if !kiki_core::ipc_token::verify_token(expected, provided) {
            return Err("invalid auth token");
        }
    }

    Ok(())
}
