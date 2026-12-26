use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{broadcast, RwLock};

use kiki_api::world_model::WorldModel;
use kiki_api::StreamBroadcaster;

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
