use std::io;
use std::pin::Pin;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::task::{Context, Poll};

use futures_util::{SinkExt, StreamExt};
use log::{error, info, warn};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::{broadcast, mpsc, RwLock};
use tokio_tungstenite::tungstenite::Message;

use kiki_api::world_model::WorldModel;
use kiki_core::config_registry::NetworkConfig;
use kiki_core::contracts::{OverlayPayload, CONTRACT_VERSION};
use kiki_dcs::transport::RioEnvelope;

use super::dcs_attachment::DcsAttachmentGrant;
use super::ws_capability_stream::spawn_capability_stream_task;
use super::ws_inbound::{
    classify_inbound_text, handle_inbound_envelope, invalid_inbound_branch_label,
    is_inbound_text_oversized, should_log_count, DisconnectReason, DispatchOutcome,
    InboundCounters, InboundDispatchCtx, InboundTextClassification, MAX_INBOUND_TEXT_BYTES,
};
use super::{CoreRuntime, TranscriptEvent};

/// Tungstenite can flush application output from its read or close paths.
/// Fence the TCP transport itself so all of those paths share admission.
pub(super) struct CoreControlStream {
    stream: TcpStream,
    scope: tokio::sync::watch::Receiver<Option<Arc<DcsAttachmentGrant>>>,
}

impl CoreControlStream {
    pub(super) fn new(
        stream: TcpStream,
        scope: tokio::sync::watch::Receiver<Option<Arc<DcsAttachmentGrant>>>,
    ) -> Self {
        Self { stream, scope }
    }
    fn scoped_write<T>(
        &mut self,
        write: impl FnOnce(Pin<&mut TcpStream>) -> Poll<io::Result<T>>,
    ) -> Poll<io::Result<T>> {
        let grant = self.scope.borrow().clone();
        let stream = Pin::new(&mut self.stream);
        match grant {
            Some(grant) => grant
                .poll_active(|| write(stream))
                .map(|result| result.unwrap_or_else(|| Err(io::ErrorKind::NotConnected.into()))),
            None => write(stream),
        }
    }
}

impl AsyncRead for CoreControlStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buffer)
    }
}

impl AsyncWrite for CoreControlStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.scoped_write(|stream| stream.poll_write(cx, buffer))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.scoped_write(|stream| stream.poll_flush(cx))
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.scoped_write(|stream| stream.poll_shutdown(cx))
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffers: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        self.scoped_write(|stream| stream.poll_write_vectored(cx, buffers))
    }
}

/// Aggregates authenticated Rio handlers without letting one socket clear another.
/// The mutex serializes count and published-flag updates; no lock spans an await.
pub(super) struct RioConnections {
    count: Mutex<usize>,
    connected: Arc<AtomicBool>,
}

impl RioConnections {
    pub(super) fn new(connected: Arc<AtomicBool>) -> Self {
        Self {
            count: Mutex::new(0),
            connected,
        }
    }

    pub(super) fn acquire(self: &Arc<Self>) -> RioConnectionLease {
        let mut count = self.count.lock().unwrap_or_else(|e| e.into_inner());
        *count += 1;
        self.connected.store(true, Ordering::SeqCst);
        RioConnectionLease(self.clone())
    }
}

pub(super) struct RioConnectionLease(Arc<RioConnections>);

impl Drop for RioConnectionLease {
    fn drop(&mut self) {
        let mut count = self.0.count.lock().unwrap_or_else(|e| e.into_inner());
        *count -= 1;
        self.0.connected.store(*count != 0, Ordering::SeqCst);
    }
}

pub(super) struct WsConnectionDeps {
    pub(super) runtime: Arc<RwLock<CoreRuntime>>,
    pub(super) world_model: Arc<RwLock<WorldModel>>,
    pub(super) shutdown: broadcast::Receiver<()>,
    pub(super) overlay_rx: broadcast::Receiver<OverlayPayload>,
    pub(super) transcript_tx: broadcast::Sender<TranscriptEvent>,
    pub(super) rio_status_tx: broadcast::Sender<String>,
    pub(super) rio_connections: Arc<RioConnections>,
    pub(super) expected_token: Option<Arc<str>>,
    /// Test-only fault: close response egress, then either exit the writer or
    /// retain it to exercise read-loop handling of a failed response channel.
    #[cfg(test)]
    pub(super) response_failure:
        Option<tokio::sync::oneshot::Receiver<(tokio::sync::oneshot::Sender<()>, bool)>>,
    pub(super) audio_ws_bound: Arc<AtomicBool>,
    /// Resolved network config snapshot — source of truth for the handshake
    /// `audio_ws_port` and `capability_stream_v1` fields emitted to Rio.
    pub(super) network: Arc<NetworkConfig>,
}

fn log_invalid_inbound_text(classification: &InboundTextClassification, text: &str) {
    let preview = sanitize_log_preview(&text.chars().take(200).collect::<String>());

    match invalid_inbound_branch_label(classification) {
        Some("invalid_json") => {
            warn!("Invalid JSON envelope | raw: {}", preview);
        }
        Some("invalid_envelope") => {
            warn!("Invalid envelope schema/type | raw: {}", preview);
        }
        _ => {
            warn!("Failed to deserialize envelope | raw: {}", preview);
        }
    }
}

fn sanitize_log_preview(value: &str) -> String {
    let mut sanitized = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\n' => sanitized.push_str("\\n"),
            '\r' => sanitized.push_str("\\r"),
            '\t' => sanitized.push_str("\\t"),
            control if control.is_control() => sanitized.push('?'),
            normal => sanitized.push(normal),
        }
    }
    sanitized
}

/// Serialize a `RioEnvelope::Shutdown { reason }` and enqueue it on the
/// response channel so the write task flushes it through the socket before
/// the graceful WebSocket Close frame. Callers `break` immediately after.
///
/// Invariant: every `break` in `handle_rio_connection`'s read loop that
/// represents a Core-initiated disconnect (a rejection) must call this
/// helper first, so Rio receives a structured reason instead of an opaque
/// code-1006 abnormal closure. Graceful/consented terminations (remote
/// Close, shutdown signal, read error on a dead socket) are intentionally
/// excluded — there is nothing for Rio to classify and on a failed socket
/// the enqueue is moot.
///
/// Uses `try_send` rather than `send().await` so the read loop cannot
/// block on a full channel if the capability stream task has filled the
/// buffer. If enqueue fails, the caller falls through to the graceful
/// close without the envelope — the write task's `None` branch still
/// emits an explicit Close frame, so Rio sees a graceful close without
/// the reason string (strictly better than stalling the teardown under
/// backpressure).
fn enqueue_shutdown_envelope(response_tx: &mpsc::Sender<String>, reason: DisconnectReason) {
    let shutdown = RioEnvelope::Shutdown {
        reason: reason.as_wire_str().to_string(),
    };
    match serde_json::to_string(&shutdown) {
        Ok(json) => {
            if let Err(err) = response_tx.try_send(json) {
                warn!(
                    "Failed to enqueue shutdown envelope ({}): {} — closing without shutdown envelope",
                    reason.as_wire_str(),
                    err
                );
            }
        }
        Err(error) => {
            error!(
                "Failed to serialize shutdown envelope ({}): {}",
                reason.as_wire_str(),
                error
            );
        }
    }
}

#[cfg(test)]
fn invalid_branch_marker(classification: &InboundTextClassification) -> Option<&'static str> {
    invalid_inbound_branch_label(classification)
}

pub(super) async fn handle_rio_connection(stream: TcpStream, deps: WsConnectionDeps) {
    handle_rio_connection_inner(
        stream,
        deps,
        #[cfg(test)]
        None,
    )
    .await;
}

async fn handle_rio_connection_inner(
    stream: TcpStream,
    deps: WsConnectionDeps,
    #[cfg(test)] auth_timer_started: Option<tokio::sync::oneshot::Sender<tokio::time::Instant>>,
) {
    let WsConnectionDeps {
        runtime,
        world_model,
        mut shutdown,
        mut overlay_rx,
        transcript_tx,
        rio_status_tx,
        rio_connections,
        expected_token,
        #[cfg(test)]
        response_failure,
        audio_ws_bound,
        network,
    } = deps;

    let control_socket = stream.local_addr().ok().zip(stream.peer_addr().ok());
    let (write_dcs_scope, dcs_scope) = tokio::sync::watch::channel(None::<Arc<DcsAttachmentGrant>>);
    let stream = CoreControlStream::new(stream, dcs_scope.clone());
    let upgrade = tokio::select! {
        biased;
        _ = shutdown.recv() => return,
        result = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            tokio_tungstenite::accept_async(stream),
        ) => result,
    };
    let ws_stream = match upgrade {
        Ok(Ok(ws)) => ws,
        Ok(Err(error)) => {
            error!("Control WS handshake failed: {error}");
            return;
        }
        Err(_) => {
            warn!("Control WS handshake timed out");
            return;
        }
    };

    let (mut write, mut read) = ws_stream.split();

    let handshake = RioEnvelope::Handshake {
        version: CONTRACT_VERSION.to_string(),
        role: "core".to_string(),
        capability_stream_v1: Some(network.capability_stream_enabled),
        auth_token: None, // Server MUST NOT include auth_token (client-to-server only)
        audio_ws_port: if audio_ws_bound.load(Ordering::SeqCst) {
            Some(network.audio_ws_port)
        } else {
            None
        },
    };
    let handshake_json = serde_json::to_string(&handshake).unwrap();
    tokio::select! {
        biased;
        _ = shutdown.recv() => return,
        result = write.send(Message::Text(handshake_json)) => {
            if result.is_err() {
                return;
            }
        }
    }

    let (response_tx, mut response_rx) = mpsc::channel::<String>(64);
    let (capability_request_tx, capability_request_rx) = mpsc::channel::<String>(8);
    let capability_peer_supported = Arc::new(AtomicBool::new(false));

    let mut write_task = tokio::spawn(async move {
        let mut dcs_scope = dcs_scope;
        #[cfg(test)]
        if let Some(failure) = response_failure {
            if let Ok((ack, exit_writer)) = failure.await {
                response_rx.close();
                let _ = ack.send(());
                if exit_writer {
                    return;
                }
                std::future::pending::<()>().await;
            }
        }
        loop {
            let scope = dcs_scope.borrow().clone();
            tokio::select! {
                biased;
                _ = async {
                    if let Some(grant) = scope.as_ref() {
                        grant.retired().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => break,
                Ok(()) = dcs_scope.changed() => {},
                msg = response_rx.recv() => {
                    match msg {
                        Some(msg) => {
                            let grant = dcs_scope.borrow().clone();
                            let send = tokio::time::timeout(std::time::Duration::from_secs(2), write.send(Message::Text(msg)));
                            let sent = if let Some(grant) = grant {
                                tokio::select! {
                                    biased;
                                    _ = grant.retired() => break,
                                    result = send => result,
                                }
                            } else {
                                send.await
                            };
                            if !matches!(sent, Ok(Ok(()))) {
                                break;
                            }
                        }
                        // Channel closed: the read loop has finished and wants the
                        // socket to go away. Send an explicit WebSocket Close frame
                        // and flush BEFORE dropping the sink. Without the explicit
                        // `.close().await` below, tokio-tungstenite's SplitSink drop
                        // does not emit a Close frame and the peer sees code 1006
                        // (abnormal closure) instead of whatever shutdown envelope
                        // the read loop just enqueued.
                        None => {
                            let _ = write.send(Message::Close(None)).await;
                            let _ = write.close().await;
                            break;
                        }
                    }
                }
                Ok(overlay_payload) = overlay_rx.recv() => {
                    if dcs_scope.borrow().is_some() {
                        continue;
                    }
                    let envelope = RioEnvelope::Overlay { payload: overlay_payload };
                    if let Ok(json) = serde_json::to_string(&envelope) {
                        if !matches!(tokio::time::timeout(std::time::Duration::from_secs(2), write.send(Message::Text(json))).await, Ok(Ok(()))) {
                            break;
                        }
                    }
                }
                else => break,
            }
        }
    });

    let capability_task = spawn_capability_stream_task(
        runtime.clone(),
        world_model.clone(),
        response_tx.clone(),
        capability_request_rx,
        capability_peer_supported.clone(),
        network.capability_stream_enabled,
    );

    let rio_connected = Arc::new(AtomicBool::new(false));
    let mut rio_lease = None;
    let mut inbound_counters = InboundCounters::default();
    let mut authenticated = expected_token.is_none(); // pre-authenticated if no token configured
    let mut dcs_attachment = None;
    let mut binary_warned = false;
    let auth_deadline = tokio::time::sleep(std::time::Duration::from_secs(5));
    #[cfg(test)]
    if let Some(started) = auth_timer_started {
        let _ = started.send(auth_deadline.deadline());
    }
    tokio::pin!(auth_deadline);
    let mut writer_finished = false;
    loop {
        tokio::select! {
            result = &mut write_task => {
                if let Err(error) = result {
                    error!("Writer task failed: {}", error);
                }
                writer_finished = true;
                break;
            }
            _ = &mut auth_deadline, if !authenticated => { break; }
            msg = read.next() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        if is_inbound_text_oversized(text.len()) {
                            warn!(
                                "Closing connection: inbound text frame too large ({} bytes > {} bytes)",
                                text.len(),
                                MAX_INBOUND_TEXT_BYTES
                            );
                            rio_connected.store(false, Ordering::SeqCst);
                            enqueue_shutdown_envelope(&response_tx, DisconnectReason::InvalidFrame);
                            break;
                        }

                        let classification = classify_inbound_text(&text);
                        match classification {
                            InboundTextClassification::Envelope(envelope) => {
                                let was_scoped = dcs_attachment.is_some();
                                let mut dispatch_ctx = InboundDispatchCtx {
                                    runtime: &runtime,
                                    world_model: &world_model,
                                    response_tx: &response_tx,
                                    capability_request_tx: &capability_request_tx,
                                    transcript_tx: &transcript_tx,
                                    rio_status_tx: &rio_status_tx,
                                    rio_connected: &rio_connected,
                                    capability_peer_supported: &capability_peer_supported,
                                    counters: &mut inbound_counters,
                                    expected_token: &expected_token,
                                    authenticated,
                                    dcs_attachment: dcs_attachment.take(),
                                    control_socket,
                                };

                                let outcome =
                                    handle_inbound_envelope(&mut dispatch_ctx, envelope).await;
                                if rio_lease.is_none() && rio_connected.load(Ordering::SeqCst) {
                                    rio_lease = Some(rio_connections.acquire());
                                }
                                match outcome {
                                    DispatchOutcome::Disconnect { reason } => {
                                        enqueue_shutdown_envelope(&response_tx, reason);
                                        break;
                                    }
                                    DispatchOutcome::Close => break,
                                    DispatchOutcome::Continue => {}
                                }
                                // Persist authenticated state across messages
                                authenticated = dispatch_ctx.authenticated;
                                if !was_scoped && dispatch_ctx.dcs_attachment.is_some() {
                                    write_dcs_scope.send_replace(dispatch_ctx.dcs_attachment.clone());
                                }
                                dcs_attachment = dispatch_ctx.dcs_attachment;
                            }
                            InboundTextClassification::UnknownType { envelope_type } => {
                                if !authenticated && expected_token.is_some() {
                                    warn!("Disconnecting unauthenticated client: unknown envelope type '{}'", envelope_type);
                                    enqueue_shutdown_envelope(
                                        &response_tx,
                                        DisconnectReason::InvalidFrame,
                                    );
                                    break;
                                }
                                inbound_counters.unknown_envelope_count =
                                    inbound_counters.unknown_envelope_count.saturating_add(1);
                                if should_log_count(inbound_counters.unknown_envelope_count) {
                                    warn!(
                                        "Ignoring unknown envelope type '{}' (count: {})",
                                        envelope_type,
                                        inbound_counters.unknown_envelope_count
                                    );
                                }
                            }
                            InboundTextClassification::InvalidJson
                            | InboundTextClassification::InvalidEnvelope => {
                                if !authenticated && expected_token.is_some() {
                                    // Log the specific cause (invalid_json vs
                                    // invalid_envelope) before disconnecting so
                                    // operators can distinguish the two on the
                                    // pre-auth path — the consolidated
                                    // `invalid_frame` wire reason intentionally
                                    // erases that distinction over the wire.
                                    log_invalid_inbound_text(&classification, &text);
                                    warn!("Disconnecting unauthenticated client: invalid frame");
                                    enqueue_shutdown_envelope(
                                        &response_tx,
                                        DisconnectReason::InvalidFrame,
                                    );
                                    break;
                                }
                                log_invalid_inbound_text(&classification, &text);
                            }
                        }
                    }
                    Some(Ok(Message::Binary(_))) => {
                        if !authenticated {
                            warn!("Rejecting binary frame before handshake authentication");
                            rio_connected.store(false, Ordering::SeqCst);
                            enqueue_shutdown_envelope(&response_tx, DisconnectReason::InvalidFrame);
                            break;
                        }
                        if !binary_warned {
                            if audio_ws_bound.load(Ordering::SeqCst) {
                                warn!(
                                    "Binary frame on control port; use dedicated audio port :{}",
                                    network.audio_ws_port
                                );
                            } else {
                                warn!(
                                    "Binary frame on control port; dedicated audio WS is not bound — check audio listener startup and drop binary traffic from this socket"
                                );
                            }
                            binary_warned = true;
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        info!("Client disconnected.");
                        rio_connected.store(false, Ordering::SeqCst);
                        break;
                    }
                    Some(Err(e)) => {
                        error!("Read error: {}", e);
                        rio_connected.store(false, Ordering::SeqCst);
                        break;
                    }
                    _ => {}
                }
            }
            _ = shutdown.recv() => {
                info!("Connection shutdown.");
                rio_connected.store(false, Ordering::SeqCst);
                break;
            }
        }
    }

    // Release only this authenticated socket's ownership, on every exit.
    drop(rio_lease);
    drop(response_tx);
    drop(capability_request_tx);
    capability_task.abort();
    if let Err(error) = capability_task.await {
        if !error.is_cancelled() {
            error!("Capability task join error: {}", error);
        }
    }
    if !writer_finished
        && tokio::time::timeout(std::time::Duration::from_secs(2), &mut write_task)
            .await
            .is_err()
    {
        write_task.abort();
        let _ = write_task.await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{FutureExt, SinkExt, StreamExt};
    use kiki_api::world_model::CommsState;
    use kiki_core::contracts::{OverlayPayload, ToolRequest, ToolResponse};
    use tokio::net::TcpListener;
    use tokio::time::{timeout, Duration};
    use tokio_tungstenite::{connect_async, tungstenite::Message};

    /// Private subprocess peer for Rio E2E. No installed network endpoint is used.
    #[tokio::test]
    async fn rio_e2e_fixture_peer() {
        use std::io::Write;
        let peer = std::env::var("KIKI_RIO_E2E_PEER").as_deref() == Ok("1");
        let token = if peer {
            std::env::var("KIKI_RIO_E2E_TOKEN").expect("fixture token required")
        } else {
            "fixture-self-test".into()
        };
        assert!(!token.is_empty());
        let data = tempfile::tempdir().unwrap();
        let (command_tx, _command_rx) = mpsc::channel(32);
        let (overlay_tx, _) = broadcast::channel(256);
        let runtime = Arc::new(RwLock::new(CoreRuntime::new(
            command_tx,
            false,
            overlay_tx.clone(),
            Some(data.path().into()),
            None,
            None,
        )));
        let world_model = Arc::new(RwLock::new(WorldModel::default()));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (shutdown, _) = broadcast::channel(8);
        let (transcript_tx, _) = broadcast::channel(8);
        let (rio_status_tx, _) = broadcast::channel(8);
        let connections = Arc::new(RioConnections::new(Arc::new(AtomicBool::new(false))));
        let network = Arc::new(NetworkConfig {
            ws_port: address.port(),
            http_port: 0,
            audio_ws_port: 0,
            ..NetworkConfig::default()
        });
        if peer {
            println!(
                "KIKI_RIO_E2E_READY {}",
                serde_json::json!({"url": format!("ws://{address}")})
            );
            std::io::stdout().flush().unwrap();
        }
        let stop = async {
            if peer {
                tokio::task::spawn_blocking(|| {
                    let mut line = String::new();
                    std::io::stdin().read_line(&mut line).unwrap();
                })
                .await
                .unwrap();
            }
        };
        tokio::pin!(stop);
        let mut tasks = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                _ = &mut stop => break,
                accepted = listener.accept() => {
                    let (stream, _) = accepted.unwrap();
                    tasks.spawn(handle_rio_connection(stream, WsConnectionDeps {
                        runtime: runtime.clone(), world_model: world_model.clone(),
                        shutdown: shutdown.subscribe(), overlay_rx: overlay_tx.subscribe(),
                        transcript_tx: transcript_tx.clone(), rio_status_tx: rio_status_tx.clone(),
                        rio_connections: connections.clone(), expected_token: Some(Arc::from(token.as_str())),
                        response_failure: None, audio_ws_bound: Arc::new(AtomicBool::new(false)),
                        network: network.clone(),
                    }));
                }
            }
        }
        drop(listener);
        let _ = shutdown.send(());
        if timeout(Duration::from_secs(3), async {
            while let Some(result) = tasks.join_next().await {
                result.unwrap();
            }
        })
        .await
        .is_err()
        {
            tasks.abort_all();
            while tasks.join_next().await.is_some() {}
            panic!("fixture connections did not shut down");
        }
    }

    fn test_runtime_and_world_model() -> (Arc<RwLock<CoreRuntime>>, Arc<RwLock<WorldModel>>) {
        let (command_tx, _command_rx) = mpsc::channel(8);
        let (overlay_tx, _overlay_rx) = broadcast::channel(256);
        let runtime = Arc::new(RwLock::new(CoreRuntime::new(
            command_tx, false, overlay_tx, None, None, None,
        )));
        let world_model = Arc::new(RwLock::new(WorldModel::default()));
        (runtime, world_model)
    }

    async fn connect_with_server(
        runtime: Arc<RwLock<CoreRuntime>>,
        world_model: Arc<RwLock<WorldModel>>,
        shutdown_rx: broadcast::Receiver<()>,
        overlay_rx: broadcast::Receiver<OverlayPayload>,
        transcript_tx: broadcast::Sender<TranscriptEvent>,
        rio_status_tx: broadcast::Sender<String>,
        rio_connected: Arc<AtomicBool>,
    ) -> (
        tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            handle_rio_connection(
                stream,
                WsConnectionDeps {
                    runtime,
                    world_model,
                    shutdown: shutdown_rx,
                    overlay_rx,
                    transcript_tx,
                    rio_status_tx,
                    rio_connections: Arc::new(RioConnections::new(rio_connected)),
                    expected_token: None,
                    audio_ws_bound: Arc::new(AtomicBool::new(false)),
                    #[cfg(test)]
                    response_failure: None,
                    network: Arc::new(NetworkConfig::default()),
                },
            )
            .await;
        });

        let (client, _) = connect_async(format!("ws://{}", addr)).await.unwrap();
        (client, server_task)
    }

    #[tokio::test]
    async fn concurrent_handlers_preserve_authenticated_rio_liveness() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let flag = Arc::new(AtomicBool::new(false));
        let connections = Arc::new(RioConnections::new(flag.clone()));
        let (shutdown_tx, _) = broadcast::channel(8);
        let (overlay_tx, _) = broadcast::channel(8);
        let (transcript_tx, _) = broadcast::channel(8);
        let (status_tx, _) = broadcast::channel(8);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server_connections = connections.clone();
        let (timer_started, auth_deadline) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let mut timer_started = Some(timer_started);
            let mut tasks = Vec::new();
            for index in 0..3 {
                let (stream, _) = listener.accept().await.unwrap();
                let deps = WsConnectionDeps {
                    runtime: runtime.clone(),
                    world_model: world_model.clone(),
                    shutdown: shutdown_tx.subscribe(),
                    overlay_rx: overlay_tx.subscribe(),
                    transcript_tx: transcript_tx.clone(),
                    rio_status_tx: status_tx.clone(),
                    rio_connections: server_connections.clone(),
                    expected_token: Some(Arc::from("fixture-token")),
                    audio_ws_bound: Arc::new(AtomicBool::new(false)),
                    response_failure: None,
                    network: Arc::new(NetworkConfig::default()),
                };
                let started = if index == 1 {
                    timer_started.take()
                } else {
                    None
                };
                tasks.push(tokio::spawn(handle_rio_connection_inner(
                    stream, deps, started,
                )));
            }
            for task in tasks {
                task.await.unwrap();
            }
        });
        let connect = || connect_async(format!("ws://{}", address));
        let handshake = serde_json::to_string(&RioEnvelope::Handshake {
            version: CONTRACT_VERSION.to_string(),
            role: "rio".to_string(),
            capability_stream_v1: Some(false),
            auth_token: Some("fixture-token".to_string()),
            audio_ws_port: None,
        })
        .unwrap();
        let (mut first, _) = connect().await.unwrap();
        first.next().await.unwrap().unwrap();
        first.send(Message::Text(handshake.clone())).await.unwrap();
        wait_for_rio_connected(&flag).await;
        let (mut unauthenticated, _) = connect().await.unwrap();
        unauthenticated.next().await.unwrap().unwrap();
        let deadline = timeout(Duration::from_secs(2), auth_deadline)
            .await
            .expect("auth timer must start")
            .unwrap();
        // Pause only after the real socket is ready. Resume before awaiting I/O
        // so Tokio's idle-time auto-advance cannot race the network.
        tokio::time::pause();
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(remaining > Duration::from_secs(1));
        tokio::time::advance(remaining - Duration::from_secs(1)).await;
        assert!(unauthenticated.next().now_or_never().is_none());
        tokio::time::advance(Duration::from_secs(1)).await;
        tokio::time::resume();
        let ended = timeout(Duration::from_secs(2), unauthenticated.next())
            .await
            .expect("unauthenticated socket must close after its deadline");
        assert!(
            matches!(
                ended,
                None | Some(Ok(Message::Close(_))) | Some(Err(
                    tokio_tungstenite::tungstenite::Error::Protocol(
                        tokio_tungstenite::tungstenite::error::ProtocolError::ResetWithoutClosingHandshake
                    )
                ))
            ),
            "expected unauthenticated socket closure, got {ended:?}"
        );
        assert!(
            flag.load(Ordering::SeqCst),
            "unauthenticated timeout cleared Rio"
        );
        let (mut replacement, _) = connect().await.unwrap();
        replacement.next().await.unwrap().unwrap();
        replacement.send(Message::Text(handshake)).await.unwrap();
        timeout(Duration::from_secs(1), async {
            while *connections.count.lock().unwrap() != 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        first.close(None).await.unwrap();
        timeout(Duration::from_secs(1), async {
            while *connections.count.lock().unwrap() != 1 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(
            flag.load(Ordering::SeqCst),
            "old socket cleared replacement Rio"
        );
        replacement.close(None).await.unwrap();
        timeout(Duration::from_secs(3), server)
            .await
            .unwrap()
            .unwrap();
        assert!(!flag.load(Ordering::SeqCst));
    }

    async fn complete_rio_handshake(
        client: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<TcpStream>,
        >,
    ) {
        let _core_handshake = timeout(Duration::from_secs(2), client.next())
            .await
            .expect("timed out waiting for core handshake")
            .expect("core handshake stream ended")
            .expect("core handshake message error");

        let handshake = RioEnvelope::Handshake {
            version: CONTRACT_VERSION.to_string(),
            role: "rio".to_string(),
            capability_stream_v1: Some(true),
            auth_token: None,
            audio_ws_port: None,
        };

        let handshake_json = serde_json::to_string(&handshake).unwrap();
        client
            .send(Message::Text(handshake_json))
            .await
            .expect("failed to send agent handshake");
    }

    async fn wait_for_rio_connected(rio_connected: &Arc<AtomicBool>) {
        timeout(Duration::from_secs(1), async {
            while !rio_connected.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("rio_connected was not set true in time");
    }

    #[tokio::test]
    async fn failed_response_egress_clears_authenticated_connection_state() {
        response_egress_failure(false).await;
    }

    #[tokio::test]
    async fn writer_exit_releases_passive_peer_lease_and_connection_permit() {
        response_egress_failure(true).await;
    }

    async fn response_egress_failure(exit_writer: bool) {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (_shutdown_tx, shutdown) = broadcast::channel(8);
        let (_overlay_tx, overlay_rx) = broadcast::channel(8);
        let (transcript_tx, _) = broadcast::channel(8);
        let (rio_status_tx, _) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(false));
        let flag = rio_connected.clone();
        let (fault_tx, fault_rx) = tokio::sync::oneshot::channel();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let permits = Arc::new(tokio::sync::Semaphore::new(1));
        let server_permits = permits.clone();
        let server = tokio::spawn(async move {
            let _permit = server_permits.acquire().await.unwrap();
            let (stream, _) = listener.accept().await.unwrap();
            handle_rio_connection(
                stream,
                WsConnectionDeps {
                    runtime,
                    world_model,
                    shutdown,
                    overlay_rx,
                    transcript_tx,
                    rio_status_tx,
                    rio_connections: Arc::new(RioConnections::new(flag)),
                    expected_token: Some(Arc::from("egress-test-token")),
                    audio_ws_bound: Arc::new(AtomicBool::new(false)),
                    response_failure: Some(fault_rx),
                    network: Arc::new(NetworkConfig::default()),
                },
            )
            .await;
        });
        let (mut client, _) = connect_async(format!("ws://{addr}")).await.unwrap();
        timeout(Duration::from_secs(1), client.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        client
            .send(Message::Text(
                serde_json::json!({
                    "type": "handshake", "role": "rio", "version": CONTRACT_VERSION,
                    "auth_token": "egress-test-token"
                })
                .to_string(),
            ))
            .await
            .unwrap();
        wait_for_rio_connected(&rio_connected).await;
        let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
        fault_tx.send((ack_tx, exit_writer)).unwrap();
        timeout(Duration::from_secs(1), ack_rx)
            .await
            .unwrap()
            .unwrap();
        if !exit_writer {
            client
                .send(Message::Text(
                    serde_json::json!({
                        "type": "tool_request", "payload": {
                            "version": CONTRACT_VERSION, "intent": "COMMS.TANKER_REQUEST_REFUEL",
                            "payload": {"input": "radio", "recipient": "Texaco"},
                            "context_id": "egress-regression",
                    "trace_id": "egress-failure", "timestamp": "2026-09-08T00:00:00Z"
                        }
                    })
                    .to_string(),
                ))
                .await
                .unwrap();
        }
        timeout(Duration::from_secs(1), async {
            while rio_connected.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("egress closure must clear authenticated liveness");
        timeout(Duration::from_secs(3), server)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(permits.available_permits(), 1);
        while let Some(Ok(message)) = timeout(Duration::from_secs(1), client.next())
            .await
            .unwrap()
        {
            if let Message::Text(text) = message {
                assert_ne!(
                    serde_json::from_str::<serde_json::Value>(&text).unwrap()["type"],
                    "shutdown"
                );
            }
        }
    }

    #[tokio::test]
    async fn oversized_text_frame_disconnects_connection() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (shutdown_tx, shutdown_rx) = broadcast::channel(8);
        let (overlay_tx, overlay_rx) = broadcast::channel(8);
        let (transcript_tx, _transcript_rx) = broadcast::channel(8);
        let (rio_status_tx, _rio_status_rx) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(false));

        let (mut client, server_task) = connect_with_server(
            runtime,
            world_model,
            shutdown_rx,
            overlay_rx,
            transcript_tx,
            rio_status_tx,
            rio_connected.clone(),
        )
        .await;

        complete_rio_handshake(&mut client).await;
        wait_for_rio_connected(&rio_connected).await;

        client
            .send(Message::Text(
                "a".repeat(MAX_INBOUND_TEXT_BYTES.saturating_add(1)),
            ))
            .await
            .expect("failed to send oversized text frame");

        // Pin the post-auth oversized → invalid_frame envelope path. The
        // pre-auth counterpart
        // `oversized_text_frame_preauth_sends_invalid_frame_shutdown` covers
        // the pre-handshake case; this ensures the same invariant holds once
        // the client has authenticated.
        //
        // Oversized frames leave unread bytes in the server's receive
        // buffer, which on Windows triggers a TCP RST during teardown; see
        // `expect_shutdown_then_close` docs for the full rationale.
        let reason = expect_shutdown_then_close(&mut client, true).await;
        assert_eq!(reason, "invalid_frame");

        timeout(Duration::from_secs(2), server_task)
            .await
            .expect("connection task should terminate after oversized frame")
            .expect("connection task join failed");

        assert!(!rio_connected.load(Ordering::SeqCst));
        let _ = shutdown_tx.send(());
        let _ = overlay_tx.send(OverlayPayload::Subtitle {
            version: CONTRACT_VERSION.to_string(),
            text: "noop".to_string(),
            severity: None,
            trace_id: None,
        });
    }

    #[tokio::test]
    async fn shutdown_signal_completes_connection_teardown() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (shutdown_tx, shutdown_rx) = broadcast::channel(8);
        let (overlay_tx, overlay_rx) = broadcast::channel(512);
        let (transcript_tx, _transcript_rx) = broadcast::channel(8);
        let (rio_status_tx, _rio_status_rx) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(false));

        let (mut client, server_task) = connect_with_server(
            runtime,
            world_model,
            shutdown_rx,
            overlay_rx,
            transcript_tx,
            rio_status_tx,
            rio_connected.clone(),
        )
        .await;

        complete_rio_handshake(&mut client).await;
        wait_for_rio_connected(&rio_connected).await;

        for index in 0..256 {
            let _ = overlay_tx.send(OverlayPayload::Subtitle {
                version: CONTRACT_VERSION.to_string(),
                text: format!("flood-{index}"),
                severity: None,
                trace_id: None,
            });
        }

        let capability_request = RioEnvelope::CapabilityRequest {
            reason: "session_start".to_string(),
        };
        client
            .send(Message::Text(
                serde_json::to_string(&capability_request).unwrap(),
            ))
            .await
            .expect("failed to send capability_request");

        let _ = shutdown_tx.send(());

        timeout(Duration::from_secs(2), server_task)
            .await
            .expect("connection task should terminate on shutdown")
            .expect("connection task join failed");

        assert!(!rio_connected.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn shutdown_during_connection_startup_does_not_hang() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (shutdown_tx, shutdown_rx) = broadcast::channel(8);
        let (_overlay_tx, overlay_rx) = broadcast::channel(8);
        let (transcript_tx, _transcript_rx) = broadcast::channel(8);
        let (rio_status_tx, _rio_status_rx) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(false));

        let (mut client, server_task) = connect_with_server(
            runtime,
            world_model,
            shutdown_rx,
            overlay_rx,
            transcript_tx,
            rio_status_tx,
            rio_connected.clone(),
        )
        .await;

        let _core_handshake = timeout(Duration::from_secs(2), client.next())
            .await
            .expect("timed out waiting for core handshake")
            .expect("core handshake stream ended")
            .expect("core handshake message error");

        let _ = shutdown_tx.send(());

        timeout(Duration::from_secs(2), server_task)
            .await
            .expect("connection task should terminate during startup-time shutdown")
            .expect("connection task join failed");

        assert!(!rio_connected.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn concurrent_tool_request_and_transcript_do_not_deadlock() {
        let (runtime, world_model) = test_runtime_and_world_model();
        {
            let mut wm = world_model.write().await;
            wm.comms = Some(CommsState::default());
        }

        let (_shutdown_tx, shutdown_rx) = broadcast::channel(8);
        let (_overlay_tx, overlay_rx) = broadcast::channel(8);
        let (transcript_tx, mut transcript_rx) = broadcast::channel(8);
        let (rio_status_tx, _rio_status_rx) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(false));

        let (mut client, server_task) = connect_with_server(
            runtime,
            world_model,
            shutdown_rx,
            overlay_rx,
            transcript_tx,
            rio_status_tx,
            rio_connected,
        )
        .await;

        complete_rio_handshake(&mut client).await;

        let (write, mut read) = client.split();
        let writer = Arc::new(tokio::sync::Mutex::new(write));

        let tool_request = RioEnvelope::ToolRequest {
            payload: ToolRequest {
                expected_context: None,
                version: CONTRACT_VERSION.to_string(),
                intent: "COMMS.TEST".to_string(),
                payload: None,
                context_id: "ctx-deadlock".to_string(),
                trace_id: Some("trace-deadlock".to_string()),
                timestamp: None,
            },
        };
        let transcript = RioEnvelope::Transcript {
            text: Some("marshal, 10 miles".to_string()),
            speaker: Some("Marshal".to_string()),
            is_final: Some(true),
        };

        let writer_for_tool = writer.clone();
        let send_tool = tokio::spawn(async move {
            let mut guard = writer_for_tool.lock().await;
            guard
                .send(Message::Text(serde_json::to_string(&tool_request).unwrap()))
                .await
                .expect("tool request send failed");
        });

        let writer_for_transcript = writer.clone();
        let send_transcript = tokio::spawn(async move {
            let mut guard = writer_for_transcript.lock().await;
            guard
                .send(Message::Text(serde_json::to_string(&transcript).unwrap()))
                .await
                .expect("transcript send failed");
        });

        let _ = tokio::join!(send_tool, send_transcript);

        let mut saw_tool_response = false;
        for _ in 0..6 {
            let message = timeout(Duration::from_secs(1), read.next())
                .await
                .expect("timed out waiting for ws response")
                .expect("ws stream ended unexpectedly")
                .expect("ws read error");

            if let Message::Text(text) = message {
                if text.contains("\"type\":\"tool_response\"") {
                    saw_tool_response = true;
                    break;
                }
            }
        }

        assert!(
            saw_tool_response,
            "expected a tool_response after mixed traffic"
        );

        let transcript_event = timeout(Duration::from_secs(1), transcript_rx.recv())
            .await
            .expect("timed out waiting for transcript event")
            .expect("transcript event channel closed");
        assert_eq!(transcript_event.text, "marshal, 10 miles");

        drop(writer);
        drop(read);

        timeout(Duration::from_secs(2), server_task)
            .await
            .expect("connection task should terminate when client closes")
            .expect("connection task join failed");
    }

    #[tokio::test]
    async fn handshake_includes_audio_ws_port_when_bound() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (shutdown_tx, shutdown_rx) = broadcast::channel(8);
        let (_overlay_tx, overlay_rx) = broadcast::channel(8);
        let (transcript_tx, _transcript_rx) = broadcast::channel(8);
        let (rio_status_tx, _rio_status_rx) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(false));
        let audio_ws_bound = Arc::new(AtomicBool::new(true));

        // Pin a non-default audio port AND capability-stream flag so the test
        // proves the threaded `NetworkConfig` value is what drives the
        // handshake — not the stale per-call env reads this PR replaced. If a
        // future regression silently falls back to `NetworkConfig::default()`
        // (audio_ws_port=7202, capability_stream_enabled=false), these
        // assertions catch it.
        let pinned_audio_port: u16 = 54321;
        let network = Arc::new(NetworkConfig {
            audio_ws_port: pinned_audio_port,
            capability_stream_enabled: true,
            ..NetworkConfig::default()
        });

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            handle_rio_connection(
                stream,
                WsConnectionDeps {
                    runtime,
                    world_model,
                    shutdown: shutdown_rx,
                    overlay_rx,
                    transcript_tx,
                    rio_status_tx,
                    rio_connections: Arc::new(RioConnections::new(rio_connected)),
                    expected_token: None,
                    audio_ws_bound,
                    response_failure: None,
                    network,
                },
            )
            .await;
        });

        let (mut client, _) = connect_async(format!("ws://{}", addr)).await.unwrap();

        let core_handshake = timeout(Duration::from_secs(2), client.next())
            .await
            .expect("timed out")
            .expect("stream ended")
            .expect("message error");

        if let Message::Text(text) = core_handshake {
            let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(parsed["type"], "handshake");
            assert_eq!(
                parsed["audio_ws_port"].as_u64(),
                Some(u64::from(pinned_audio_port)),
                "handshake must advertise the port from the threaded NetworkConfig, not a stale default"
            );
            assert_eq!(
                parsed["capability_stream_v1"].as_bool(),
                Some(true),
                "handshake must advertise the capability flag from the threaded NetworkConfig"
            );
        } else {
            panic!("expected text handshake message");
        }

        drop(client);
        let _ = shutdown_tx.send(());
        let _ = timeout(Duration::from_secs(2), server_task).await;
    }

    #[tokio::test]
    async fn handshake_omits_audio_ws_port_when_unbound() {
        // Symmetric counterpart to `handshake_includes_audio_ws_port_when_bound`.
        // When the dedicated audio WS listener fails to bind, the advertised
        // `audio_ws_port` must be absent from the handshake so Rio does not
        // try to connect to a port nothing is listening on. `capability_stream_v1`
        // is orthogonal and still driven by the threaded NetworkConfig.
        let (runtime, world_model) = test_runtime_and_world_model();
        let (shutdown_tx, shutdown_rx) = broadcast::channel(8);
        let (_overlay_tx, overlay_rx) = broadcast::channel(8);
        let (transcript_tx, _transcript_rx) = broadcast::channel(8);
        let (rio_status_tx, _rio_status_rx) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(false));
        let audio_ws_bound = Arc::new(AtomicBool::new(false));

        let network = Arc::new(NetworkConfig {
            audio_ws_port: 54321,
            capability_stream_enabled: true,
            ..NetworkConfig::default()
        });

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            handle_rio_connection(
                stream,
                WsConnectionDeps {
                    runtime,
                    world_model,
                    shutdown: shutdown_rx,
                    overlay_rx,
                    transcript_tx,
                    rio_status_tx,
                    rio_connections: Arc::new(RioConnections::new(rio_connected)),
                    expected_token: None,
                    audio_ws_bound,
                    response_failure: None,
                    network,
                },
            )
            .await;
        });

        let (mut client, _) = connect_async(format!("ws://{}", addr)).await.unwrap();

        let core_handshake = timeout(Duration::from_secs(2), client.next())
            .await
            .expect("timed out")
            .expect("stream ended")
            .expect("message error");

        if let Message::Text(text) = core_handshake {
            let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(parsed["type"], "handshake");
            // `RioEnvelope::Handshake` uses `skip_serializing_if =
            // "Option::is_none"`, so the stronger contract is that the
            // field is absent from the JSON object entirely — not merely
            // present with a null value. `Value::get` returns `None` only
            // on absence, so this distinguishes the two cases.
            let obj = parsed
                .as_object()
                .expect("handshake frame must be a JSON object");
            assert!(
                !obj.contains_key("audio_ws_port"),
                "handshake must omit the audio_ws_port key entirely when audio_ws_bound is false (found {:?})",
                obj.get("audio_ws_port"),
            );
            assert_eq!(
                parsed["capability_stream_v1"].as_bool(),
                Some(true),
                "capability_stream_v1 is orthogonal to audio binding and must still reflect the threaded NetworkConfig"
            );
        } else {
            panic!("expected text handshake message");
        }

        drop(client);
        let _ = shutdown_tx.send(());
        let _ = timeout(Duration::from_secs(2), server_task).await;
    }

    #[test]
    fn invalid_json_and_invalid_envelope_take_distinct_runtime_branches() {
        let invalid_json = classify_inbound_text(r#"{"type":"handshake""#);
        let invalid_envelope = classify_inbound_text(r#"{"type":"handshake","version":123}"#);

        assert_eq!(invalid_branch_marker(&invalid_json), Some("invalid_json"));
        assert_eq!(
            invalid_branch_marker(&invalid_envelope),
            Some("invalid_envelope")
        );
        assert_ne!(
            invalid_branch_marker(&invalid_json),
            invalid_branch_marker(&invalid_envelope)
        );
    }

    /// Connect to a test server with a configured auth token. Used by the
    /// shutdown-envelope integration tests below. The args mirror
    /// `connect_with_server` plus an `expected_token`; splitting into a
    /// builder would obscure the parallel between the two helpers.
    /// `stall_handshake` is a fixture-only fault for proving setup cleanup.
    #[allow(clippy::too_many_arguments)]
    async fn connect_with_token_server(
        runtime: Arc<RwLock<CoreRuntime>>,
        world_model: Arc<RwLock<WorldModel>>,
        shutdown_rx: broadcast::Receiver<()>,
        overlay_rx: broadcast::Receiver<OverlayPayload>,
        transcript_tx: broadcast::Sender<TranscriptEvent>,
        rio_status_tx: broadcast::Sender<String>,
        rio_connected: Arc<AtomicBool>,
        expected_token: Arc<str>,
        stall_handshake: bool,
    ) -> (
        tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = timeout(Duration::from_secs(2), TcpListener::bind("127.0.0.1:0"))
            .await
            .expect("timed out binding authenticated fixture listener")
            .expect("failed to bind authenticated fixture listener");
        let addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            if stall_handshake {
                std::future::pending::<()>().await;
            }
            handle_rio_connection(
                stream,
                WsConnectionDeps {
                    runtime,
                    world_model,
                    shutdown: shutdown_rx,
                    overlay_rx,
                    transcript_tx,
                    rio_status_tx,
                    rio_connections: Arc::new(RioConnections::new(rio_connected)),
                    expected_token: Some(expected_token),
                    audio_ws_bound: Arc::new(AtomicBool::new(false)),
                    #[cfg(test)]
                    response_failure: None,
                    network: Arc::new(NetworkConfig::default()),
                },
            )
            .await;
        });

        let client = match timeout(
            Duration::from_secs(2),
            connect_async(format!("ws://{}", addr)),
        )
        .await
        {
            Ok(Ok((client, _))) => client,
            Ok(Err(error)) => {
                server_task.abort();
                let _ = server_task.await;
                panic!("fixture client connection failed: {error}");
            }
            Err(_) => {
                server_task.abort();
                let _ = server_task.await;
                panic!("fixture client connection timed out");
            }
        };
        (client, server_task)
    }

    async fn next_tool_response(
        client: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<TcpStream>,
        >,
        request: ToolRequest,
    ) -> ToolResponse {
        let trace_id = request
            .trace_id
            .clone()
            .expect("fixture requests need a trace ID");
        match timeout(
            Duration::from_secs(2),
            client.send(Message::Text(
                serde_json::to_string(&RioEnvelope::ToolRequest { payload: request })
                    .expect("tool request envelope must serialize"),
            )),
        )
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(error)) => panic!("failed to send tool request: {error}"),
            Err(_) => panic!("timed out sending tool request"),
        }

        for _ in 0..8 {
            let message = timeout(Duration::from_secs(2), client.next())
                .await
                .expect("timed out waiting for Core response")
                .expect("Core closed the IPC stream")
                .expect("Core IPC message failed");
            let Message::Text(text) = message else {
                continue;
            };
            if let Ok(RioEnvelope::ToolResponse { payload }) = serde_json::from_str(&text) {
                if payload.trace_id.as_deref() == Some(trace_id.as_str()) {
                    return payload;
                }
            }
        }

        panic!("Core did not return the matching tool response");
    }

    #[tokio::test]
    async fn token_fixture_connection_timeout_aborts_and_joins_owned_handler_task() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let runtime_observer = runtime.clone();
        let world_model_observer = world_model.clone();
        let (_shutdown_tx, shutdown_rx) = broadcast::channel(8);
        let (_overlay_tx, overlay_rx) = broadcast::channel(8);
        let (transcript_tx, _transcript_rx) = broadcast::channel(8);
        let (rio_status_tx, _rio_status_rx) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(false));

        let failure = std::panic::AssertUnwindSafe(connect_with_token_server(
            runtime,
            world_model,
            shutdown_rx,
            overlay_rx,
            transcript_tx,
            rio_status_tx,
            rio_connected,
            Arc::from("timeout-fixture-token"),
            true,
        ))
        .catch_unwind()
        .await
        .expect_err("stalled fixture handshake must time out");

        let panic_message = failure
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| failure.downcast_ref::<&str>().copied())
            .expect("fixture timeout must panic with a string message");
        assert_eq!(
            panic_message, "fixture client connection timed out",
            "fixture timeout panicked for an unexpected reason"
        );
        assert_eq!(
            Arc::strong_count(&runtime_observer),
            1,
            "handler must release CoreRuntime after setup timeout"
        );
        assert_eq!(
            Arc::strong_count(&world_model_observer),
            1,
            "handler must release WorldModel after setup timeout"
        );
    }

    #[tokio::test]
    async fn authenticated_loopback_connection_proves_checklist_lifecycle_and_strict_payloads() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (shutdown_tx, shutdown_rx) = broadcast::channel(8);
        let (_overlay_tx, overlay_rx) = broadcast::channel(8);
        let (transcript_tx, _transcript_rx) = broadcast::channel(8);
        let (rio_status_tx, _rio_status_rx) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(false));
        let expected_token: Arc<str> = Arc::from("lifecycle-fixture-token");

        let (client, mut server_task) = connect_with_token_server(
            runtime,
            world_model,
            shutdown_rx,
            overlay_rx,
            transcript_tx,
            rio_status_tx,
            rio_connected.clone(),
            expected_token,
            false,
        )
        .await;

        // Run assertions in a child task so a panic still drops the client before
        // the outer test signals shutdown and joins the handler task.
        let assertion_connection_flag = rio_connected.clone();
        let mut assertions = tokio::spawn(async move {
            let mut client = client;
            let core_handshake = timeout(Duration::from_secs(2), client.next())
                .await
                .expect("timed out waiting for Core handshake")
                .expect("Core closed before handshake")
                .expect("Core handshake read failed");
            let Message::Text(core_handshake) = core_handshake else {
                panic!("Core handshake must be a text envelope");
            };
            assert!(matches!(
                serde_json::from_str::<RioEnvelope>(&core_handshake)
                    .expect("Core handshake must deserialize"),
                RioEnvelope::Handshake {
                    version,
                    role,
                    auth_token: None,
                    ..
                } if version == CONTRACT_VERSION && role == "core"
            ));

            let rio_handshake = RioEnvelope::Handshake {
                version: CONTRACT_VERSION.to_string(),
                role: "rio".to_string(),
                capability_stream_v1: Some(true),
                auth_token: Some("lifecycle-fixture-token".to_string()),
                audio_ws_port: None,
            };
            match timeout(
                Duration::from_secs(2),
                client.send(Message::Text(
                    serde_json::to_string(&rio_handshake).expect("Rio handshake must serialize"),
                )),
            )
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(error)) => panic!("failed to authenticate fixture connection: {error}"),
                Err(_) => panic!("timed out authenticating fixture connection"),
            }
            wait_for_rio_connected(&assertion_connection_flag).await;

            let request = |trace_id: &str, payload: serde_json::Value| ToolRequest {
                expected_context: None,
                version: CONTRACT_VERSION.to_string(),
                intent: "CHK.LANDING".to_string(),
                payload: Some(payload),
                context_id: "ctx-checklist-lifecycle".to_string(),
                trace_id: Some(trace_id.to_string()),
                timestamp: None,
            };

            for (trace_id, payload) in [
                ("checklist-array", serde_json::json!(["start"])),
                (
                    "checklist-object-action",
                    serde_json::json!({ "action": { "start": null } }),
                ),
                (
                    "checklist-extra-field",
                    serde_json::json!({ "action": "start", "unexpected": true }),
                ),
            ] {
                let response = next_tool_response(&mut client, request(trace_id, payload)).await;
                assert_eq!(response.version, CONTRACT_VERSION);
                assert_eq!(response.trace_id.as_deref(), Some(trace_id));
                assert!(!response.executed, "invalid payload {trace_id} executed");
                assert_eq!(response.blocked_reason.as_deref(), Some("WRONG_INPUT"));
            }

            let started = next_tool_response(
                &mut client,
                request("checklist-start", serde_json::json!({ "action": "start" })),
            )
            .await;
            assert_eq!(started.version, CONTRACT_VERSION);
            assert_eq!(started.trace_id.as_deref(), Some("checklist-start"));
            assert!(started.executed);
            assert!(started
                .suggestions
                .as_ref()
                .is_some_and(|suggestions| suggestions
                    .contains(&"CHK.LANDING is active: Fuel state — CHECK.".to_string())));

            let duplicate_start = next_tool_response(
                &mut client,
                request(
                    "checklist-duplicate-start",
                    serde_json::json!({ "action": "start" }),
                ),
            )
            .await;
            assert_eq!(duplicate_start.version, CONTRACT_VERSION);
            assert_eq!(
                duplicate_start.trace_id.as_deref(),
                Some("checklist-duplicate-start")
            );
            assert!(!duplicate_start.executed);
            assert_eq!(
                duplicate_start.blocked_reason.as_deref(),
                Some("WRONG_INPUT")
            );
            assert!(duplicate_start
                .suggestions
                .as_ref()
                .is_some_and(|suggestions| suggestions
                    .contains(&"CHK.LANDING is active: Fuel state — CHECK.".to_string())));

            let advanced = next_tool_response(
                &mut client,
                request(
                    "checklist-advance",
                    serde_json::json!({ "action": "advance" }),
                ),
            )
            .await;
            assert_eq!(advanced.version, CONTRACT_VERSION);
            assert_eq!(advanced.trace_id.as_deref(), Some("checklist-advance"));
            assert!(advanced.executed);
            assert!(advanced
                .suggestions
                .as_ref()
                .is_some_and(|suggestions| suggestions
                    .contains(&"CHK.LANDING is active: Hook — DOWN.".to_string())));

            let aborted = next_tool_response(
                &mut client,
                request("checklist-abort", serde_json::json!({ "action": "abort" })),
            )
            .await;
            assert_eq!(aborted.version, CONTRACT_VERSION);
            assert_eq!(aborted.trace_id.as_deref(), Some("checklist-abort"));
            assert!(aborted.executed);
            assert!(aborted
                .suggestions
                .as_ref()
                .is_some_and(|suggestions| suggestions
                    .contains(&"CHK.LANDING is aborted: Hook — DOWN.".to_string())));

            let terminal_advance = next_tool_response(
                &mut client,
                request(
                    "checklist-terminal-advance",
                    serde_json::json!({ "action": "advance" }),
                ),
            )
            .await;
            assert_eq!(terminal_advance.version, CONTRACT_VERSION);
            assert_eq!(
                terminal_advance.trace_id.as_deref(),
                Some("checklist-terminal-advance")
            );
            assert!(!terminal_advance.executed);
            assert_eq!(
                terminal_advance.blocked_reason.as_deref(),
                Some("WRONG_INPUT")
            );
            assert!(terminal_advance
                .suggestions
                .as_ref()
                .is_some_and(|suggestions| suggestions
                    .contains(&"CHK.LANDING is aborted: Hook — DOWN.".to_string())));

            match timeout(Duration::from_secs(2), client.close(None)).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => panic!("failed to close fixture client: {error}"),
                Err(_) => panic!("timed out closing fixture client"),
            }
        });

        let assertion_result = timeout(Duration::from_secs(15), &mut assertions).await;
        if assertion_result.is_err() {
            assertions.abort();
            let _ = assertions.await;
        }
        let _ = shutdown_tx.send(());
        let server_result = timeout(Duration::from_secs(2), &mut server_task).await;
        if server_result.is_err() {
            server_task.abort();
            let _ = server_task.await;
        }
        match server_result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => panic!("connection task join failed: {error}"),
            Err(_) => panic!("connection task should stop during fixture cleanup"),
        }
        match assertion_result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => panic!("lifecycle fixture assertions panicked: {error}"),
            Err(_) => panic!("lifecycle fixture assertions timed out"),
        }
        assert!(!rio_connected.load(Ordering::SeqCst));
    }

    /// Helper: drain messages from `client` until a Text frame containing a
    /// shutdown envelope is found, then assert the *next* frame is a Close
    /// — or, when `allow_os_reset` is true, tolerate a post-envelope OS
    /// `Io(ConnectionReset)` in lieu of the Close frame (see the
    /// `allow_os_reset` paragraph below for when and why).  This is the
    /// flush-ordering correctness check — it fails if the write task drops
    /// the sink before the Close frame is flushed, which was the single
    /// most likely silent-failure mode flagged during architectural review.
    /// Returns the parsed shutdown envelope's `reason` field.
    ///
    /// `allow_os_reset` must be true only for callers that send oversized
    /// frames — those leave unread bytes in the server's receive buffer,
    /// which on Windows causes the OS-level TCP teardown to send RST before
    /// the client can read the Close frame.  For every other caller (auth
    /// failure, version mismatch, pre-handshake message, invalid JSON,
    /// invalid envelope schema, unauthenticated binary frame) the OS
    /// gracefully closes the socket and the Close frame is expected to
    /// arrive cleanly.
    async fn expect_shutdown_then_close(
        client: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<TcpStream>,
        >,
        allow_os_reset: bool,
    ) -> String {
        let mut shutdown_reason: Option<String> = None;
        for _ in 0..8 {
            let msg = timeout(Duration::from_secs(2), client.next())
                .await
                .expect("timed out waiting for shutdown or close frame");
            match msg {
                Some(Ok(Message::Text(text))) => {
                    let parsed: serde_json::Value =
                        serde_json::from_str(&text).expect("shutdown frame must be valid JSON");
                    if parsed.get("type").and_then(|v| v.as_str()) == Some("shutdown") {
                        shutdown_reason = Some(
                            parsed
                                .get("reason")
                                .and_then(|v| v.as_str())
                                .expect("shutdown envelope must include reason field")
                                .to_string(),
                        );
                        break;
                    }
                    // Skip any in-flight tool_response/health_ack/etc.
                }
                Some(Ok(Message::Close(_))) => {
                    panic!(
                        "received Close frame before shutdown envelope — \
                         write_task drop-race: the envelope did not flush"
                    );
                }
                Some(Ok(_)) => {}
                Some(Err(e)) => panic!("read error while waiting for shutdown: {e}"),
                None => panic!("stream ended before shutdown envelope"),
            }
        }
        let reason = shutdown_reason.expect("no shutdown envelope observed");

        // Next frame after the shutdown envelope MUST be an explicit Close
        // frame — NOT end-of-stream. This is the assertion that guards the
        // write_task drop-race: if a regression re-introduces the bug where
        // the sink is dropped without an explicit `Message::Close(None) +
        // write.close().await`, the client sees EOF (None) instead of a
        // Close frame, which tokio-tungstenite surfaces on the wire as code
        // 1006 and Rio would classify as transient — the exact failure
        // mode this test exists to catch. Accepting `None` here would let
        // that regression pass silently.
        let msg = timeout(Duration::from_secs(2), client.next())
            .await
            .expect("timed out waiting for close frame after shutdown");
        match msg {
            Some(Ok(Message::Close(_))) => {}
            Some(Ok(other)) => {
                panic!("expected Close after shutdown envelope, got {other:?}")
            }
            Some(Err(e)) => {
                // When `allow_os_reset` is set (oversized-frame tests only),
                // accept an OS-level TCP reset as equivalent to a clean
                // close.  Rationale: the oversized frame leaves unread
                // bytes in the server's receive buffer, and on Windows that
                // causes the kernel to send RST instead of FIN when the
                // socket is closed — tungstenite surfaces this as
                // `Io(ConnectionReset)` (WSAECONNRESET, os error 10054).
                // By the time this arm runs, the shutdown envelope has
                // already been received, proving the server successfully
                // sent that envelope via `write.send(Message::Text(..)).await`;
                // the subsequent Close frame (sent from the `write_task`
                // `None` branch via `write.send(Message::Close(None)).await`
                // followed by `write.close().await`) may have lost the race
                // with an OS-level RST.  Every other caller keeps the strict
                // assertion so real regressions (missing Close frame on
                // non-oversized paths) still fail.
                //
                // We deliberately do NOT accept
                // Protocol(ResetWithoutClosingHandshake) here: that is how
                // tungstenite surfaces "stream ended before a Close frame
                // arrived", which is the exact write_task regression this
                // assertion guards.
                let is_os_reset = matches!(
                    &e,
                    tokio_tungstenite::tungstenite::Error::Io(io_err)
                        if io_err.kind() == std::io::ErrorKind::ConnectionReset
                );
                if !(allow_os_reset && is_os_reset) {
                    panic!("read error waiting for close: {e}");
                }
            }
            None => panic!(
                "stream ended without an explicit Close frame — write_task \
                 dropped the sink without calling write.close().await. This \
                 is the exact regression the shutdown-envelope PR guards \
                 against. See ws_connection.rs write_task None branch."
            ),
        }
        reason
    }

    #[tokio::test]
    async fn auth_failure_sends_shutdown_envelope_then_close_frame() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (shutdown_tx, shutdown_rx) = broadcast::channel(8);
        let (_overlay_tx, overlay_rx) = broadcast::channel(8);
        let (transcript_tx, _transcript_rx) = broadcast::channel(8);
        let (rio_status_tx, _rio_status_rx) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(false));
        let expected_token: Arc<str> = Arc::from("correct-secret");

        let (mut client, server_task) = connect_with_token_server(
            runtime,
            world_model,
            shutdown_rx,
            overlay_rx,
            transcript_tx,
            rio_status_tx,
            rio_connected.clone(),
            expected_token,
            false,
        )
        .await;

        // Drain the Core-origin handshake before sending our bad handshake.
        let _core_handshake = timeout(Duration::from_secs(2), client.next())
            .await
            .expect("timed out waiting for core handshake")
            .expect("core handshake stream ended")
            .expect("core handshake message error");

        let bad_handshake = RioEnvelope::Handshake {
            version: CONTRACT_VERSION.to_string(),
            role: "rio".to_string(),
            capability_stream_v1: Some(true),
            auth_token: Some("wrong-secret".to_string()),
            audio_ws_port: None,
        };
        client
            .send(Message::Text(
                serde_json::to_string(&bad_handshake).unwrap(),
            ))
            .await
            .expect("failed to send bad handshake");

        let reason = expect_shutdown_then_close(&mut client, false).await;
        assert_eq!(reason, "auth_failed");

        timeout(Duration::from_secs(2), server_task)
            .await
            .expect("connection task should terminate after auth failure")
            .expect("connection task join failed");
        assert!(!rio_connected.load(Ordering::SeqCst));
        let _ = shutdown_tx.send(());
    }

    #[tokio::test]
    async fn version_mismatch_sends_shutdown_envelope_then_close_frame() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (shutdown_tx, shutdown_rx) = broadcast::channel(8);
        let (_overlay_tx, overlay_rx) = broadcast::channel(8);
        let (transcript_tx, _transcript_rx) = broadcast::channel(8);
        let (rio_status_tx, _rio_status_rx) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(false));

        let (mut client, server_task) = connect_with_server(
            runtime,
            world_model,
            shutdown_rx,
            overlay_rx,
            transcript_tx,
            rio_status_tx,
            rio_connected.clone(),
        )
        .await;

        let _core_handshake = timeout(Duration::from_secs(2), client.next())
            .await
            .expect("timed out waiting for core handshake")
            .expect("core handshake stream ended")
            .expect("core handshake message error");

        let stale_handshake = RioEnvelope::Handshake {
            version: "99.99.99".to_string(),
            role: "rio".to_string(),
            capability_stream_v1: Some(true),
            auth_token: None,
            audio_ws_port: None,
        };
        client
            .send(Message::Text(
                serde_json::to_string(&stale_handshake).unwrap(),
            ))
            .await
            .expect("failed to send stale handshake");

        let reason = expect_shutdown_then_close(&mut client, false).await;
        assert_eq!(reason, "version_mismatch");

        timeout(Duration::from_secs(2), server_task)
            .await
            .expect("connection task should terminate after version mismatch")
            .expect("connection task join failed");
        assert!(!rio_connected.load(Ordering::SeqCst));
        let _ = shutdown_tx.send(());
    }

    #[tokio::test]
    async fn pre_handshake_message_sends_shutdown_envelope_then_close_frame() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (shutdown_tx, shutdown_rx) = broadcast::channel(8);
        let (_overlay_tx, overlay_rx) = broadcast::channel(8);
        let (transcript_tx, _transcript_rx) = broadcast::channel(8);
        let (rio_status_tx, _rio_status_rx) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(false));
        let expected_token: Arc<str> = Arc::from("any-secret");

        let (mut client, server_task) = connect_with_token_server(
            runtime,
            world_model,
            shutdown_rx,
            overlay_rx,
            transcript_tx,
            rio_status_tx,
            rio_connected.clone(),
            expected_token,
            false,
        )
        .await;

        let _core_handshake = timeout(Duration::from_secs(2), client.next())
            .await
            .expect("timed out waiting for core handshake")
            .expect("core handshake stream ended")
            .expect("core handshake message error");

        // Send a non-handshake envelope before authenticating. Covers the
        // `!ctx.authenticated && !matches!(envelope, Handshake { .. })` guard
        // in handle_inbound_envelope.
        let premature = RioEnvelope::Health {
            timestamp: "pre-auth".to_string(),
        };
        client
            .send(Message::Text(serde_json::to_string(&premature).unwrap()))
            .await
            .expect("failed to send premature health envelope");

        let reason = expect_shutdown_then_close(&mut client, false).await;
        assert_eq!(reason, "pre_handshake_message");

        timeout(Duration::from_secs(2), server_task)
            .await
            .expect("connection task should terminate after pre-handshake envelope")
            .expect("connection task join failed");
        let _ = shutdown_tx.send(());
    }

    /// Assert that sending `bad_frame` on a **pre-auth** Rio connection causes
    /// the Core to emit a `RioEnvelope::Shutdown { reason: "invalid_frame" }`
    /// envelope followed by a graceful Close frame (or, when
    /// `allow_os_reset` is true, a tolerated OS-level `Io(ConnectionReset)`
    /// in lieu of the Close — applicable only to oversized-frame callers),
    /// and the server task to terminate cleanly. Used by the regression
    /// tests below to prove the disconnect-envelope invariant for issue
    /// #99: every break in the read loop that rejects a malformed frame
    /// must also enqueue a shutdown envelope so Rio can classify it as
    /// fatal.
    ///
    /// `allow_os_reset` is forwarded to `expect_shutdown_then_close`; pass
    /// true only for oversized-frame callers (see that helper's docs).
    async fn assert_invalid_frame_disconnect(bad_frame: Message, allow_os_reset: bool) {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (shutdown_tx, shutdown_rx) = broadcast::channel(8);
        let (_overlay_tx, overlay_rx) = broadcast::channel(8);
        let (transcript_tx, _transcript_rx) = broadcast::channel(8);
        let (rio_status_tx, _rio_status_rx) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(false));
        let expected_token: Arc<str> = Arc::from("any-secret");

        let (mut client, server_task) = connect_with_token_server(
            runtime,
            world_model,
            shutdown_rx,
            overlay_rx,
            transcript_tx,
            rio_status_tx,
            rio_connected.clone(),
            expected_token,
            false,
        )
        .await;

        // Drain the Core-origin handshake before sending the bad frame so
        // the expect_shutdown_then_close helper does not consume it by
        // mistake.
        let _core_handshake = timeout(Duration::from_secs(2), client.next())
            .await
            .expect("timed out waiting for core handshake")
            .expect("core handshake stream ended")
            .expect("core handshake message error");

        client
            .send(bad_frame)
            .await
            .expect("failed to send bad pre-auth frame");

        let reason = expect_shutdown_then_close(&mut client, allow_os_reset).await;
        assert_eq!(reason, "invalid_frame");

        timeout(Duration::from_secs(2), server_task)
            .await
            .expect("connection task should terminate after invalid frame")
            .expect("connection task join failed");
        assert!(!rio_connected.load(Ordering::SeqCst));
        let _ = shutdown_tx.send(());
    }

    #[tokio::test]
    async fn oversized_text_frame_preauth_sends_invalid_frame_shutdown() {
        let oversized = "a".repeat(MAX_INBOUND_TEXT_BYTES.saturating_add(1));
        // Oversized path: allow OS-level TCP reset on Windows teardown.
        assert_invalid_frame_disconnect(Message::Text(oversized), true).await;
    }

    #[tokio::test]
    async fn unknown_envelope_type_preauth_sends_invalid_frame_shutdown() {
        // Pass JSON validation and the `type` extraction but miss the
        // KNOWN_ENVELOPE_TYPES table — routes through
        // `InboundTextClassification::UnknownType`.
        let garbage = r#"{"type":"definitely_not_a_real_envelope","data":1}"#.to_string();
        assert_invalid_frame_disconnect(Message::Text(garbage), false).await;
    }

    #[tokio::test]
    async fn invalid_json_preauth_sends_invalid_frame_shutdown() {
        // Unterminated object — fails `serde_json::from_str` in
        // `classify_inbound_text`, routes through `InvalidJson`.
        let bad_json = r#"{"type":"handshake""#.to_string();
        assert_invalid_frame_disconnect(Message::Text(bad_json), false).await;
    }

    #[tokio::test]
    async fn invalid_envelope_schema_preauth_sends_invalid_frame_shutdown() {
        // Known `type` with schema-invalid payload (numeric version) —
        // routes through `InvalidEnvelope`. Matches the classification
        // proven distinct from InvalidJson by
        // `invalid_json_and_invalid_envelope_take_distinct_runtime_branches`.
        let bad_schema = r#"{"type":"handshake","version":123}"#.to_string();
        assert_invalid_frame_disconnect(Message::Text(bad_schema), false).await;
    }

    #[tokio::test]
    async fn unauthenticated_binary_frame_sends_invalid_frame_shutdown() {
        // Binary frames are legitimate on the dedicated audio port only;
        // on the control port pre-auth they are always rejected.
        let binary = vec![0x01, 0x02, 0x03, 0x04];
        assert_invalid_frame_disconnect(Message::Binary(binary), false).await;
    }
}
