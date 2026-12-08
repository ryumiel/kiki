use std::sync::Arc;
use std::time::Duration;

use log::info;

use tokio::sync::{broadcast, mpsc, RwLock};

use kiki_api::world_model::WorldModel;
use kiki_api::StreamBroadcaster;
use kiki_dcs::dcs_lua::TelemetryPayload;

pub async fn run_lua_telemetry_consumer(
    mut telemetry_rx: mpsc::Receiver<TelemetryPayload>,
    world_model: Arc<RwLock<WorldModel>>,
    stream_broadcaster: Arc<StreamBroadcaster>,
    mut shutdown: broadcast::Receiver<()>,
) {
    info!("Telemetry consumer started");
    loop {
        tokio::select! {
            Some(payload) = telemetry_rx.recv() => {
                let lua_snap = kiki_dcs::dcs_lua::lua_payload_to_snapshot(&payload);
                let mut model = world_model.write().await;
                model.update_from_lua(&lua_snap);
                stream_broadcaster.emit_telemetry(&model);
                stream_broadcaster.emit_status(&model);
            }
            _ = shutdown.recv() => {
                info!("Telemetry consumer shutting down");
                break;
            }
        }
    }
}

pub async fn run_stream_status_monitor(
    world_model: Arc<RwLock<WorldModel>>,
    stream_broadcaster: Arc<StreamBroadcaster>,
    mut shutdown: broadcast::Receiver<()>,
) {
    let mut interval = tokio::time::interval(Duration::from_millis(500));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = interval.tick() => {
                let model = world_model.read().await;
                stream_broadcaster.emit_status(&model);
                if model.context.lifecycle.status == kiki_core::mission_context::LifecycleStatus::Active {
                    stream_broadcaster.emit_context(&model);
                }
            }
            _ = shutdown.recv() => {
                break;
            }
        }
    }
}
