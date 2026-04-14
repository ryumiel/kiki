use log::{error, info, warn};
use std::net::SocketAddr;
use std::sync::{atomic::AtomicBool, Arc};

use tokio::net::TcpListener;
use tokio::sync::{broadcast, RwLock};

use kiki_api::world_model::WorldModel;
use kiki_core::config_registry::NetworkConfig;
use kiki_core::contracts::OverlayPayload;

use super::ws_connection::{handle_rio_connection, WsConnectionDeps};
use super::{CoreRuntime, TranscriptEvent};

// Each argument is a distinct channel/handle with a different type; grouping
// them into a struct would require exposing internal types across module
// boundaries. The argument count is stable and all callers are in this crate.
#[allow(clippy::too_many_arguments)]
pub async fn run_ws_server(
    runtime: Arc<RwLock<CoreRuntime>>,
    world_model: Arc<RwLock<WorldModel>>,
    mut shutdown: broadcast::Receiver<()>,
    overlay_tx: broadcast::Sender<OverlayPayload>,
    transcript_tx: broadcast::Sender<TranscriptEvent>,
    rio_status_tx: broadcast::Sender<String>,
    rio_connected: Arc<AtomicBool>,
    expected_token: Option<Arc<str>>,
    audio_ws_bound: Arc<AtomicBool>,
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

    info!("Server listening on ws://{}", addr);

    loop {
        tokio::select! {
            result = listener.accept() => {
                match result {
                    Ok((stream, peer)) => {
                        info!("Client connected from {}", peer);
                        tokio::spawn(handle_rio_connection(stream, WsConnectionDeps {
                            runtime: runtime.clone(),
                            world_model: world_model.clone(),
                            shutdown: shutdown.resubscribe(),
                            overlay_rx: overlay_tx.subscribe(),
                            transcript_tx: transcript_tx.clone(),
                            rio_status_tx: rio_status_tx.clone(),
                            rio_connected: rio_connected.clone(),
                            expected_token: expected_token.clone(),
                            audio_ws_bound: audio_ws_bound.clone(),
                            network: network.clone(),
                        }));
                    }
                    Err(e) => {
                        error!("Accept error: {}", e);
                    }
                }
            }
            _ = shutdown.recv() => {
                info!("Shutting down server.");
                break;
            }
        }
    }
}
