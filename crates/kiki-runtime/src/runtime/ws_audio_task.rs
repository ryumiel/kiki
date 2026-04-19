use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use futures_util::{SinkExt, StreamExt};
use log::{error, info, warn};
use std::net::SocketAddr;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, oneshot, RwLock};
use tokio_tungstenite::tungstenite::Message;

use kiki_core::config_registry::NetworkConfig;
use kiki_core::contracts::CONTRACT_VERSION;

use super::ws_connection::handle_inbound_binary;
use super::CoreRuntime;

pub async fn run_audio_ws_server(
    runtime: Arc<RwLock<CoreRuntime>>,
    mut shutdown: broadcast::Receiver<()>,
    rio_audio_connected: Arc<AtomicBool>,
    expected_token: Option<Arc<str>>,
    audio_ws_bound: Arc<AtomicBool>,
    // Explicitly `send(())` after the bind attempt resolves — success or
    // failure — so the control WS's startup barrier observes `Ok(())` and
    // proceeds. The payload is unit because we only need the "resolved"
    // edge; `audio_ws_bound` already carries the result state.
    //
    // Note on drop semantics: if we returned without ever calling
    // `send(())` and let the sender drop, the receiver would resolve with
    // `Err(RecvError)`, NOT a successful signal. `run_ws_server` treats
    // that as a coordination failure and falls through with a `warn!`.
    // That is a safety net, not the happy path: we still signal
    // explicitly on every return below so the common case is `Ok(())`.
    bind_resolved: oneshot::Sender<()>,
    network: Arc<NetworkConfig>,
) {
    // `ScopeGuard`-style resolver: move the sender into an `Option` and
    // take it at each resolution point so `signal_resolved(...)` is
    // idempotent (subsequent calls no-op) and every early return is a
    // single-line reminder to signal the barrier before leaving.
    let mut bind_resolved = Some(bind_resolved);
    let signal_resolved = |tx: &mut Option<oneshot::Sender<()>>| {
        if let Some(sender) = tx.take() {
            // send() returns Err only if the receiver has already been
            // dropped; the control WS only drops it after clearing its
            // own startup barrier, so a failure here is harmless.
            let _ = sender.send(());
        }
    };

    let addr: SocketAddr = match format!("{}:{}", network.bind_host, network.audio_ws_port).parse()
    {
        Ok(a) => a,
        Err(e) => {
            error!(
                "Invalid audio WS address '{}:{}': {}. Dedicated audio IPC disabled.",
                network.bind_host, network.audio_ws_port, e
            );
            signal_resolved(&mut bind_resolved);
            return;
        }
    };

    if !addr.ip().is_loopback() {
        warn!(
            "Binding audio WS to non-loopback address {}. The server will be accessible from the network.",
            addr
        );
    }

    let listener = match TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            error!(
                "Failed to bind audio WS: {}. Dedicated audio IPC disabled.",
                e
            );
            signal_resolved(&mut bind_resolved);
            return;
        }
    };

    audio_ws_bound.store(true, Ordering::SeqCst);
    info!("Audio WS server listening on ws://{}", addr);
    signal_resolved(&mut bind_resolved);

    loop {
        tokio::select! {
            result = listener.accept() => {
                match result {
                    Ok((stream, peer)) => {
                        if rio_audio_connected.compare_exchange(
                            false, true, Ordering::SeqCst, Ordering::SeqCst
                        ).is_err() {
                            warn!("Rejecting audio client from {}: another audio connection is active", peer);
                            drop(stream);
                            continue;
                        }
                        info!("Audio client connected from {}", peer);
                        let rt = runtime.clone();
                        let audio_flag = rio_audio_connected.clone();
                        let token = expected_token.clone();
                        let conn_shutdown = shutdown.resubscribe();
                        tokio::spawn(async move {
                            handle_audio_connection(
                                stream,
                                rt,
                                audio_flag,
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

    audio_ws_bound.store(false, Ordering::SeqCst);
}

async fn handle_audio_connection(
    stream: tokio::net::TcpStream,
    runtime: Arc<RwLock<CoreRuntime>>,
    rio_audio_connected: Arc<AtomicBool>,
    expected_token: Option<Arc<str>>,
    mut shutdown: broadcast::Receiver<()>,
) {
    // Limit frame size to prevent memory exhaustion from oversized frames.
    // Audio frames are 6-byte header + PCM16 payload; 256 KiB covers ~5s at 24 kHz.
    let ws_config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig {
        max_message_size: Some(256 * 1024),
        max_frame_size: Some(256 * 1024),
        ..Default::default()
    };
    let ws_stream = match tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio_tungstenite::accept_async_with_config(stream, Some(ws_config)),
    )
    .await
    {
        Ok(Ok(ws)) => ws,
        Ok(Err(e)) => {
            error!("Audio WS handshake failed: {}", e);
            rio_audio_connected.store(false, Ordering::SeqCst);
            return;
        }
        Err(_) => {
            warn!("Audio WS upgrade timed out");
            rio_audio_connected.store(false, Ordering::SeqCst);
            return;
        }
    };

    let (mut write, mut read) = ws_stream.split();

    // Wait for the audio handshake message (5s timeout)
    let handshake_timeout = tokio::time::timeout(std::time::Duration::from_secs(5), read.next());
    let authenticated = tokio::select! {
        result = handshake_timeout => {
            let msg = match result {
                Ok(m) => m,
                Err(_) => {
                    warn!("Audio handshake timed out");
                    None
                }
            };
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
            rio_audio_connected.store(false, Ordering::SeqCst);
            // Graceful close before dropping the sink so the peer sees an
            // explicit Close frame rather than code 1006.
            let _ = write.send(Message::Close(None)).await;
            let _ = write.close().await;
            return;
        }
    };

    if !authenticated {
        rio_audio_connected.store(false, Ordering::SeqCst);
        // Audio WS does not carry an application-level shutdown envelope
        // (binary-only after handshake). Send an explicit Close frame so the
        // peer sees a graceful WebSocket closure instead of a raw TCP drop —
        // parallels the control-socket behavior in ws_connection.rs.
        let _ = write.send(Message::Close(None)).await;
        let _ = write.close().await;
        return;
    }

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
                        warn!("Closing audio connection: text frame on binary-only port");
                        rio_audio_connected.store(false, Ordering::SeqCst);
                        break;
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

const MAX_AUDIO_HANDSHAKE_BYTES: usize = 4096;

fn validate_audio_handshake(
    text: &str,
    expected_token: &Option<Arc<str>>,
) -> Result<(), &'static str> {
    if text.len() > MAX_AUDIO_HANDSHAKE_BYTES {
        return Err("handshake too large");
    }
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

#[cfg(test)]
mod tests {
    // `super::*;` already re-exports `CoreRuntime`, `CONTRACT_VERSION`,
    // `NetworkConfig`, the logging macros, and the atomic/sync types used
    // by the parent. Only pull in symbols that the parent does not.
    use super::*;
    use kiki_core::contracts::OverlayPayload;
    use tokio::sync::{mpsc, oneshot};

    #[tokio::test]
    async fn bind_resolved_signals_on_address_parse_failure() {
        // The startup-barrier contract: `run_audio_ws_server` must always
        // signal the `bind_resolved` oneshot before returning, including on
        // early returns like the address-parse failure path. Otherwise the
        // control WS task would block forever on its startup barrier and
        // no handshakes would be emitted.
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel::<OverlayPayload>(1);
        let runtime = Arc::new(RwLock::new(CoreRuntime::new(
            command_tx, false, overlay_tx, None, None, None,
        )));
        let (_sd_tx, shutdown) = broadcast::channel::<()>(1);
        let audio_ws_bound = Arc::new(AtomicBool::new(false));
        let (bind_resolved_tx, bind_resolved_rx) = oneshot::channel::<()>();

        // Craft a NetworkConfig with a bind host that will fail the
        // `SocketAddr::parse` downstream. `parse_bind_host` at the
        // registry layer normally filters these out, but constructing
        // `NetworkConfig` directly bypasses that guard and exercises the
        // defensive early-return branch.
        let network = Arc::new(NetworkConfig {
            bind_host: "not-a-valid-ip".to_string(),
            ..NetworkConfig::default()
        });

        run_audio_ws_server(
            runtime,
            shutdown,
            Arc::new(AtomicBool::new(false)),
            None,
            audio_ws_bound.clone(),
            bind_resolved_tx,
            network,
        )
        .await;

        assert!(
            !audio_ws_bound.load(Ordering::SeqCst),
            "audio_ws_bound must remain false when bind attempt fails",
        );
        assert!(
            bind_resolved_rx.await.is_ok(),
            "bind_resolved must fire even on the early-return parse-failure path",
        );
    }

    #[test]
    fn valid_handshake_accepted() {
        let handshake = format!(
            r#"{{"type":"handshake","version":"{}","role":"rio_audio"}}"#,
            CONTRACT_VERSION
        );
        assert!(validate_audio_handshake(&handshake, &None).is_ok());
    }

    #[test]
    fn wrong_role_rejected() {
        let handshake = format!(
            r#"{{"type":"handshake","version":"{}","role":"rio"}}"#,
            CONTRACT_VERSION
        );
        assert_eq!(
            validate_audio_handshake(&handshake, &None).unwrap_err(),
            "expected role rio_audio"
        );
    }

    #[test]
    fn version_mismatch_rejected() {
        let handshake = r#"{"type":"handshake","version":"99.99.99","role":"rio_audio"}"#;
        assert_eq!(
            validate_audio_handshake(handshake, &None).unwrap_err(),
            "version mismatch"
        );
    }

    #[test]
    fn missing_fields_rejected() {
        // Missing version
        let no_version = r#"{"type":"handshake","role":"rio_audio"}"#;
        assert_eq!(
            validate_audio_handshake(no_version, &None).unwrap_err(),
            "missing version field"
        );

        // Missing role
        let no_role = format!(r#"{{"type":"handshake","version":"{}"}}"#, CONTRACT_VERSION);
        assert_eq!(
            validate_audio_handshake(&no_role, &None).unwrap_err(),
            "missing role field"
        );

        // Missing type
        let no_type = format!(r#"{{"version":"{}","role":"rio_audio"}}"#, CONTRACT_VERSION);
        assert_eq!(
            validate_audio_handshake(&no_type, &None).unwrap_err(),
            "missing type field"
        );

        // Invalid JSON
        assert_eq!(
            validate_audio_handshake("not json", &None).unwrap_err(),
            "invalid JSON"
        );
    }

    #[test]
    fn invalid_token_rejected() {
        let token: Arc<str> = Arc::from("correct-secret");
        let handshake = format!(
            r#"{{"type":"handshake","version":"{}","role":"rio_audio","auth_token":"wrong-secret"}}"#,
            CONTRACT_VERSION
        );
        assert_eq!(
            validate_audio_handshake(&handshake, &Some(token)).unwrap_err(),
            "invalid auth token"
        );
    }

    #[test]
    fn correct_token_accepted() {
        let token: Arc<str> = Arc::from("correct-secret");
        let handshake = format!(
            r#"{{"type":"handshake","version":"{}","role":"rio_audio","auth_token":"correct-secret"}}"#,
            CONTRACT_VERSION
        );
        assert!(validate_audio_handshake(&handshake, &Some(token)).is_ok());
    }
}
