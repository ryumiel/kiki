use std::net::SocketAddr;
use std::sync::Arc;

use log::{debug, error, info};

use tokio::net::UdpSocket;
use tokio::sync::{broadcast, RwLock};

use kiki_api::world_model::{observations::ObservationTime, WorldModel};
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

    {
        let mut rt = runtime.write().await;
        rt.ingest.restart_receiver();
        rt.last_telemetry_at = None;
    }
    let receiver = uuid::Uuid::new_v4().to_string();
    world_model
        .write()
        .await
        .bios_receiver_ready(&receiver, ObservationTime::now());
    // One read must preserve the complete UDP payload, including records after
    // the first 4 KiB in a large datagram.
    let mut buf = vec![0u8; 65535];
    let mut packet_count: u64 = 0;
    let mut bios_binding: Option<kiki_core::mission_context::Binding> = None;

    let mut freshness_tick = tokio::time::interval(std::time::Duration::from_millis(250));
    loop {
        tokio::select! {
            result = socket.recv_from(&mut buf) => {
                match result {
                    Ok((len, _)) => {
                        let received_at = ObservationTime::now();
                        let (binding, bound_path) = {
                            let model = world_model.read().await;
                            (model.context.lifecycle.binding(), model.producer_context_enabled)
                        };
                        let mut rt = runtime.write().await;
                        if bios_binding.as_ref() != Some(&binding) {
                            // Existing receipt invalidation rejects partial/cached
                            // pre-fence observations before collecting this sample.
                            if bios_binding.as_ref().is_some_and(|prior| prior.mission_id == binding.mission_id) {
                                rt.ingest.expire_projection();
                            } else {
                                rt.ingest.invalidate_receipts();
                            }
                            bios_binding = Some(binding.clone());
                        }
                        let completed = rt.ingest_telemetry_records(&buf[..len]);
                        let receipts = rt.ingest.bios_receipts();
                        let bios_map = rt.ingest.extract_bios_map();
                        let gauges = rt.ingest.reconstructed_gauges();
                        let should_eval = completed > 0 && rt.should_evaluate_rules();
                        drop(rt);

                        let mut model = world_model.write().await;
                        model.observe_bios_records(&receiver, &binding, receipts, completed, received_at);
                        if model.context.lifecycle.binding() != binding { continue; }
                        if (bound_path && !model.context.player_available()) || bound_path != model.producer_context_enabled {
                            continue;
                        }
                        model.project_bios_memory(&bios_map, gauges);
                        // The subscription parser also consumes partial records.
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
                model.bios_receiver_ready(&receiver, ObservationTime::now());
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
    let stopped_at = ObservationTime::now();
    {
        let mut model = world_model.write().await;
        model.bios_receiver_stopped(&receiver, stopped_at);
        model.expire_gauges();
        stream_broadcaster.emit_status(&model);
    }
    let mut rt = runtime.write().await;
    rt.ingest.invalidate_receipts();
    rt.last_telemetry_at = None;
}
