use std::net::SocketAddr;
use std::sync::Arc;

use tokio::net::UdpSocket;
use tokio::sync::{broadcast, RwLock};

use crate::api::StreamBroadcaster;
use crate::core::world_model::WorldModel;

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
            println!("[UDP] Failed to bind: {}. DCS-BIOS telemetry disabled.", e);
            return;
        }
    };

    let multicast_addr: std::net::Ipv4Addr = DCS_BIOS_MULTICAST.parse().unwrap();
    if let Err(e) = socket.join_multicast_v4(multicast_addr, std::net::Ipv4Addr::UNSPECIFIED) {
        println!("[UDP] Failed to join multicast: {}. Continuing anyway.", e);
    }

    println!(
        "[UDP] Listening for DCS-BIOS on {}:{}",
        DCS_BIOS_MULTICAST, DCS_BIOS_PORT
    );

    let mut buf = [0u8; 4096];
    let mut packet_count: u64 = 0;

    loop {
        tokio::select! {
            result = socket.recv_from(&mut buf) => {
                match result {
                    Ok((len, _)) => {
                        let mut rt = runtime.write().await;
                        rt.process_telemetry(&buf[..len]);
                        let runtime_snapshot = rt.get_snapshot().clone();
                        let telemetry = rt.ingest.current_telemetry();
                        drop(rt);
                        let mut model = world_model.write().await;
                         model.update_from_telemetry(&telemetry);
                        stream_broadcaster.ingest_dcs_bios_packet(&buf[..len], &model);
                        stream_broadcaster.emit_telemetry(&model);
                        stream_broadcaster.emit_status(&model);
                        packet_count += 1;

                        if packet_count.is_multiple_of(1000) {
                            let rt = runtime.read().await;
                            let snapshot = rt.get_snapshot();
                            let ias_str = snapshot
                                .kinematics
                                .ias_kts
                                .map(|ias| format!("{:.0}", ias))
                                .unwrap_or_else(|| "N/A".to_string());
                            println!(
                                "[UDP] {} packets | Phase: {:?} | IAS: {} kts",
                                packet_count,
                                runtime_snapshot.phase,
                                ias_str
                            );
                        }
                    }
                    Err(e) => {
                        println!("[UDP] Receive error: {}", e);
                    }
                }
            }
            _ = shutdown.recv() => {
                println!("[UDP] Shutting down listener.");
                break;
            }
        }
    }
}
