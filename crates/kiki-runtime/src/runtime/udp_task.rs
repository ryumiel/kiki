use std::net::SocketAddr;
use std::sync::Arc;

use log::{debug, error, info};

use tokio::net::UdpSocket;
use tokio::sync::{broadcast, RwLock};

use kiki_api::world_model::WorldModel;
use kiki_api::StreamBroadcaster;

use super::{CoreRuntime, DCS_BIOS_MULTICAST, DCS_BIOS_PORT};

pub async fn run_udp_listener(
    runtime: Arc<RwLock<CoreRuntime>>,
    world_model: Arc<RwLock<WorldModel>>,
    stream_broadcaster: Arc<StreamBroadcaster>,
    mut shutdown: broadcast::Receiver<()>,
) {
    let bind_addr: SocketAddr = format!("0.0.0.0:{}", DCS_BIOS_PORT).parse().unwrap();

    let socket = match UdpSocket::bind(bind_addr).await {
        Ok(s) => s,
        Err(e) => {
            error!("Failed to bind: {}. DCS-BIOS telemetry disabled.", e);
            return;
        }
    };

    let multicast_addr: std::net::Ipv4Addr = DCS_BIOS_MULTICAST.parse().unwrap();
    if let Err(e) = kiki_dcs::dcs_bios::join_multicast_on_all_tokio(&socket, multicast_addr) {
        error!("Failed to join multicast on any interface: {e}. DCS-BIOS telemetry disabled.");
        return;
    }

    info!(
        "Listening for DCS-BIOS on {}:{}",
        DCS_BIOS_MULTICAST, DCS_BIOS_PORT
    );

    let mut buf = [0u8; 4096];
    let mut packet_count: u64 = 0;
    let mut bios_binding = None;

    let mut freshness_tick = tokio::time::interval(std::time::Duration::from_millis(250));
    loop {
        tokio::select! {
            result = socket.recv_from(&mut buf) => {
                match result {
                    Ok((len, _)) => {
                        let (binding, bound_path) = {
                            let model = world_model.read().await;
                            (model.context.lifecycle.binding(), model.producer_context_enabled)
                        };
                        let mut rt = runtime.write().await;
                        if bios_binding.as_ref() != Some(&binding) {
                            // Existing receipt invalidation rejects partial/cached
                            // pre-fence observations before collecting this sample.
                            rt.ingest.invalidate_receipts();
                            bios_binding = Some(binding.clone());
                        }
                        let (bios_map, gauges) = rt.process_telemetry_with_gauges(&buf[..len]);
                        let should_eval = rt.should_evaluate_rules();
                        drop(rt);

                        let mut model = world_model.write().await;
                        if bound_path {
                            if !model.update_from_bound_reconstructed_telemetry(&binding, &bios_map, gauges) { continue; }
                        } else if model.producer_context_enabled {
                            // A bridge established authority during reconstruction.
                            continue;
                        } else { model.update_from_reconstructed_telemetry(&bios_map, gauges); }
                        stream_broadcaster.ingest_dcs_bios_packet(&buf[..len], &model);
                        stream_broadcaster.emit_telemetry(&model);
                        stream_broadcaster.emit_status(&model);

                        packet_count += 1;
                        if packet_count.is_multiple_of(1000) {
                            debug!(
                                "{} packets | Phase: {:?}",
                                packet_count,
                                model.snapshot_v2.derived.phase,
                            );
                        }
                        drop(model);

                        if should_eval {
                            let snapshot = {
                                let model = world_model.read().await;
                                model.get_snapshot_v2().clone()
                            };
                            let mut rt = runtime.write().await;
                            rt.evaluate_rules(&snapshot);
                        }
                    }
                    Err(e) => {
                        error!("Receive error: {}", e);
                    }
                }
            }
            _ = freshness_tick.tick() => {
                let mut model = world_model.write().await;
                if model.expire_gauges() {
                    stream_broadcaster.emit_telemetry(&model);
                    stream_broadcaster.emit_status(&model);
                }
            }
            _ = shutdown.recv() => {
                info!("Shutting down listener.");
                break;
            }
        }
    }
}
