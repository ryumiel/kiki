use log::{error, info, warn};
use std::net::SocketAddr;
use std::sync::{atomic::AtomicBool, Arc};

use tokio::net::TcpListener;
use tokio::sync::{broadcast, oneshot, RwLock};

use kiki_api::world_model::WorldModel;
use kiki_core::config_registry::NetworkConfig;
use kiki_core::contracts::OverlayPayload;

use super::dcs_attachment::OwnedDcsEvent;
use super::ws_connection::{handle_rio_connection, RioConnections, WsConnectionDeps};
use super::{CoreRuntime, TranscriptEvent};

// Each argument is a distinct channel/handle with a different type; grouping
// them into a struct would require exposing internal types across module
// boundaries. The argument count is stable and all callers are in this crate.
#[allow(clippy::too_many_arguments)]
pub async fn run_ws_server(
    runtime: Arc<RwLock<CoreRuntime>>,
    world_model: Arc<RwLock<WorldModel>>,
    shutdown: broadcast::Receiver<()>,
    overlay_tx: broadcast::Sender<OverlayPayload>,
    transcript_tx: broadcast::Sender<TranscriptEvent>,
    rio_status_tx: broadcast::Sender<String>,
    rio_connected: Arc<AtomicBool>,
    expected_token: Option<Arc<str>>,
    audio_ws_bound: Arc<AtomicBool>,
    // Signalled by the audio WS task after its bind attempt resolves
    // (success or failure). We block the accept loop on this so the very
    // first Rio handshake observes a settled `audio_ws_bound` — otherwise
    // a client connecting during startup could see `false` purely because
    // the audio task had not finished binding yet, and Rio does not retry
    // audio when the handshake omits `audio_ws_port`.
    audio_bind_resolved: oneshot::Receiver<()>,
    network: Arc<NetworkConfig>,
) {
    let addr: SocketAddr = match format!("{}:{}", network.bind_host, network.ws_port).parse() {
        Ok(a) => a,
        Err(e) => {
            error!(
                "Invalid control WS address '{}:{}': {}. Agent IPC disabled.",
                network.bind_host, network.ws_port, e
            );
            return;
        }
    };

    if !addr.ip().is_loopback() {
        warn!(
            "Binding to non-loopback address {}. The server will be accessible from the network.",
            addr
        );
    }

    let listener = match TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            error!("Failed to bind: {}. Agent IPC disabled.", e);
            return;
        }
    };

    serve_ws_listener(
        listener,
        runtime,
        world_model,
        shutdown,
        overlay_tx,
        transcript_tx,
        rio_status_tx,
        rio_connected,
        expected_token,
        audio_ws_bound,
        audio_bind_resolved,
        network,
    )
    .await;
}

/// Serve the listener owned by the composition without releasing its port.
#[allow(clippy::too_many_arguments)]
pub(super) async fn serve_ws_listener(
    listener: TcpListener,
    runtime: Arc<RwLock<CoreRuntime>>,
    world_model: Arc<RwLock<WorldModel>>,
    mut shutdown: broadcast::Receiver<()>,
    overlay_tx: broadcast::Sender<OverlayPayload>,
    transcript_tx: broadcast::Sender<TranscriptEvent>,
    rio_status_tx: broadcast::Sender<String>,
    rio_connected: Arc<AtomicBool>,
    expected_token: Option<Arc<str>>,
    audio_ws_bound: Arc<AtomicBool>,
    audio_bind_resolved: oneshot::Receiver<()>,
    network: Arc<NetworkConfig>,
) {
    let addr = listener.local_addr().ok();
    let (dcs_events, mut owned_dcs_events) = tokio::sync::mpsc::channel(64);
    runtime
        .read()
        .await
        .dcs_attachments
        .set_event_sink(dcs_events);
    // Startup barrier: wait for the audio WS task to have resolved its
    // bind attempt before we accept any clients. `Err` means the sender
    // was dropped without signalling (audio task panicked or was aborted
    // during startup); fall through to accepting with `audio_ws_bound`
    // at whatever state the store reached, logging so the operator sees
    // that the coordination broke rather than silently serving a
    // possibly-stale flag.
    if audio_bind_resolved.await.is_err() {
        warn!(
            "Audio WS startup barrier closed before signalling; handshakes may reflect an incomplete audio bind state"
        );
    }

    info!("Control WS server listening on {:?}", addr);

    // Simulation admits one control peer, preventing competing Rio owners.
    // Pending unauthenticated connections have a bounded lifetime below.
    let simulation = runtime.read().await.simulation.is_some();
    let rio_connections = Arc::new(RioConnections::new(rio_connected));
    let permits = Arc::new(tokio::sync::Semaphore::new(if simulation { 1 } else { 64 }));
    let mut connections = tokio::task::JoinSet::new();
    loop {
        let connection_shutdown = shutdown.resubscribe();
        tokio::select! {
            biased;
            _ = shutdown.recv() => break,
            Some(result) = connections.join_next() => {
                if let Err(error) = result {
                    log::warn!("Control WS connection task failed: {error}");
                }
            }
            Some(event) = owned_dcs_events.recv() => {
                match event {
                    OwnedDcsEvent::Ready(grant) => {
                        if let Ok(lease) = grant.admit(|| rio_connections.acquire()) {
                            connections.spawn(async move {
                                let _lease = lease;
                                let mut shutdown = connection_shutdown;
                                tokio::select! {
                                    _ = grant.retired() => {},
                                    _ = shutdown.recv() => {},
                                }
                            });
                        }
                    }
                    OwnedDcsEvent::Transcript { grant, text, speaker, is_final } => {
                        let mut world = world_model.write().await;
                        let _ = grant.admit(|| {
                            super::ws_inbound::publish_rio_transcript(
                                &mut world, &transcript_tx, text, Some(speaker), Some(is_final),
                            );
                        });
                    }
                }
            }
            result = listener.accept() => {
                match result {
                    Ok((stream, peer)) => {
                        info!("Client connected from {}", peer);
                        let Ok(permit) = permits.clone().try_acquire_owned() else { drop(stream); continue; };
                        let deps = WsConnectionDeps {
                            runtime: runtime.clone(),
                            world_model: world_model.clone(),
                            shutdown: connection_shutdown,
                            overlay_rx: overlay_tx.subscribe(),
                            transcript_tx: transcript_tx.clone(),
                            rio_status_tx: rio_status_tx.clone(),
                            rio_connections: rio_connections.clone(),
                            expected_token: expected_token.clone(),
                            audio_ws_bound: audio_ws_bound.clone(),
                            #[cfg(test)]
                            response_failure: None,
                            network: network.clone(),
                        };
                        connections.spawn(async move {
                            let _permit = permit;
                            handle_rio_connection(stream, deps).await;
                        });
                    }
                    Err(e) => {
                        error!("Accept error: {}", e);
                    }
                }
            }
        }
    }
    info!("Shutting down Control WS server.");
    drop(listener);
    while let Some(result) = connections.join_next().await {
        if let Err(error) = result {
            log::warn!("Control WS connection task failed: {error}");
        }
    }
}
