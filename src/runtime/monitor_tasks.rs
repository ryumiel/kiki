use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{broadcast, mpsc, RwLock};

use crate::api::StreamBroadcaster;
use crate::core::world_model::WorldModel;
use crate::dcs_lua::TelemetryPayload;

pub async fn run_lua_telemetry_consumer(
    mut telemetry_rx: mpsc::Receiver<TelemetryPayload>,
    world_model: Arc<RwLock<WorldModel>>,
    stream_broadcaster: Arc<StreamBroadcaster>,
    mut shutdown: broadcast::Receiver<()>,
) {
    println!("[DCS-Lua] Telemetry consumer started");
    loop {
        tokio::select! {
            Some(payload) = telemetry_rx.recv() => {
                let mut model = world_model.write().await;
                model.update_from_lua_telemetry(&payload);
                stream_broadcaster.emit_telemetry(&model);
                stream_broadcaster.emit_status(&model);
            }
            _ = shutdown.recv() => {
                println!("[DCS-Lua] Telemetry consumer shutting down");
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
            }
            _ = shutdown.recv() => {
                break;
            }
        }
    }
}
