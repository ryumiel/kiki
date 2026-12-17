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
                        let (f14_values, updated_controls) = f14_bios_packet(&rt.ingest);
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
                        if completed > 0 {
                            model.observe_f14_bios(&f14_values, &updated_controls, received_at);
                            model.observe_note_bios();
                        }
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

fn f14_bios_packet(
    ingest: &kiki_dcs::ingest::IngestCoordinator,
) -> (
    std::collections::HashMap<String, kiki_core::context_v2::ControlValue>,
    Vec<String>,
) {
    (
        ingest.last_updated_f14_values(),
        ingest.last_updated_controls(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_core::f14_display::TidSample;
    use kiki_dcs::ingest::IngestCoordinator;
    use std::time::Duration;

    #[test]
    fn world_model_power_uses_only_complete_packets() {
        use kiki_dcs::dcs_bios::OutputDef;
        let json_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../third_party/dcs-bios/Scripts/DCS-BIOS/doc/json");
        let mut ingest = IngestCoordinator::for_aircraft("F-14B", &json_dir, None, None).unwrap();
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        world.producer_context_enabled = true;
        let binding = world.context.lifecycle.binding();
        world.bios_receiver_ready("receiver", ObservationTime::now());
        assert_eq!(world.dcs_samples().power.value, None);
        for enabled in [false, true, false] {
            for name in ["PLT_GUN_RATE_HIGH", "PLT_GUN_RATE_LOW"] {
                let OutputDef::Integer {
                    address, shift_by, ..
                } = ingest.controls()[name].outputs[0]
                else {
                    panic!("expected indicator")
                };
                let mut packet = vec![0x55; 4];
                packet.extend(address.to_le_bytes());
                packet.extend([2, 0]);
                packet.extend((u16::from(enabled) << shift_by).to_le_bytes());
                let at = ObservationTime::now();
                let n = ingest.process_dcs_bios_packet(&packet);
                let (values, updated) = f14_bios_packet(&ingest);
                world.observe_bios_records("receiver", &binding, ingest.bios_receipts(), n, at);
                world.observe_f14_bios(&values, &updated, at);
            }
            assert_eq!(world.dcs_samples().power.value, Some(enabled));
        }
        world.bios_receiver_stopped("receiver", ObservationTime::now());
        assert_eq!(world.dcs_samples().power.value, None);
    }

    #[test]
    fn packed_f14_bios_packet_qualifies_stable_waypoint_readout() {
        let json_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../third_party/dcs-bios/Scripts/DCS-BIOS/doc/json");
        let mut ingest = IngestCoordinator::for_aircraft("F-14B", &json_dir, None, None).unwrap();
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        world.producer_context_enabled = true;
        world.update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
            aircraft_type: Some("F-14B".into()),
            ..Default::default()
        });
        let now = ObservationTime::now();
        let at = |age: Duration| ObservationTime {
            wall: now.wall - age,
            instant: now.instant - age,
        };
        let binding = world.context.lifecycle.binding();
        world.observations.ready(
            kiki_api::world_model::SOURCE_DCS_LUA,
            "export-registration",
            Some("mission"),
            now,
        );
        world.bios_receiver_ready("receiver", at(Duration::from_secs(1)));

        // The vendored F-14 definitions pack TAC DATA at 0x12c2 bits 3..5,
        // CAP BTN 2 at 0x12f2 bit 8, and the roller at 0x1464.
        let packet = [
            0x55, 0x55, 0x55, 0x55, 0xc2, 0x12, 0x02, 0x00, 0x18, 0x00, 0xf2, 0x12, 0x04, 0x00,
            0x00, 0x01, 0x00, 0x00, 0x64, 0x14, 0x02, 0x00, 0xff, 0x3f,
        ];
        let record = |ingest: &mut IngestCoordinator, world: &mut WorldModel, at| {
            let completed = ingest.process_dcs_bios_packet(&packet);
            assert_eq!(completed, 3);
            let (values, updated) = f14_bios_packet(ingest);
            assert_eq!(
                values.get("RIO_TID_SRC_ROLLER"),
                Some(&kiki_core::context_v2::ControlValue::Integer(16383))
            );
            world.observe_bios_records("receiver", &binding, ingest.bios_receipts(), completed, at);
            world.observe_f14_bios(&values, &updated, at);
        };
        record(&mut ingest, &mut world, at(Duration::from_secs(1)));
        let sample = TidSample {
            available: true,
            input: Some(String::new()),
            left: Some("LN 31@35.9'".into()),
            right: Some("LE 34@30.4'".into()),
            extra_left: Some(String::new()),
            extra_right: Some(String::new()),
            track_br: false,
            track_aspect: false,
        };
        world.observe_f14_tid(
            &sample,
            1,
            "export",
            Some("export-registration"),
            None,
            at(Duration::from_millis(300)),
        );
        record(&mut ingest, &mut world, now);

        let result = serde_json::to_value(world.f14_display_status()).unwrap();
        assert_eq!(result["tid"]["context"], "navigation_slot");
        assert_eq!(result["tid"]["slot"], "WAY PT 2");
        assert_eq!(result["tid"]["left"], "LN 31@35.9'");
    }
}
