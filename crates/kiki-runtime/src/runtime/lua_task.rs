use log::{debug, error, info, warn};
use tokio::sync::{broadcast, mpsc};

use kiki_dcs::dcs_lua::{DcsCommand, DcsEvent, DcsLuaClient, TelemetryPayload};

use super::RadioMessage;

pub async fn run_dcs_lua_client(
    shutdown: broadcast::Receiver<()>,
    radio_tx: mpsc::Sender<RadioMessage>,
    command_rx: mpsc::Receiver<DcsCommand>,
    telemetry_tx: mpsc::Sender<TelemetryPayload>,
) {
    let (event_tx, mut event_rx) = mpsc::channel::<DcsEvent>(32);

    let mut client = DcsLuaClient::new(event_tx);

    let client_task = tokio::spawn(async move {
        if let Err(e) = client.run(shutdown, command_rx).await {
            error!("Client error: {}", e);
        }
    });

    while let Some(event) = event_rx.recv().await {
        match event {
            DcsEvent::Producer(event) => {
                // #493 exposes validated observations at the adapter boundary.
                // The mission reducer/history integration is owned by #497/#498;
                // legacy telemetry/UDP continue supplying compatibility views.
                debug!(
                    "Validated DCS producer event: {}",
                    match *event {
                        kiki_dcs::producer::ProducerEvent::Connected(_) => "connected",
                        kiki_dcs::producer::ProducerEvent::Updated(_) => "owner_update",
                        kiki_dcs::producer::ProducerEvent::Lifecycle(_) => "lifecycle",
                        kiki_dcs::producer::ProducerEvent::CoverageIncomplete { .. } =>
                            "capture_incomplete",
                        kiki_dcs::producer::ProducerEvent::Capture { .. } => "capture",
                        kiki_dcs::producer::ProducerEvent::Lost => "lost",
                    }
                );
            }
            DcsEvent::Hello(payload) => {
                info!(
                    "Hello from DCS: version={}, source={:?}",
                    payload.version, payload.source
                );
            }
            DcsEvent::MissionChange { payload } => {
                info!(
                    "Mission changed: {:?} ({:?})",
                    payload.mission_name, payload.theatre
                );
            }
            DcsEvent::SimulationStop { .. } => {
                info!("Simulation stopped");
            }
            DcsEvent::Response(response) => {
                debug!("Response for {}: success={}", response.id, response.success);
            }
            DcsEvent::Message { payload } => {
                let sender = payload.sender.as_deref().unwrap_or("Unknown");
                debug!("Message from {}: {}", sender, payload.text);

                let _ = radio_tx
                    .send(RadioMessage {
                        sender: sender.to_string(),
                        text: payload.text.clone(),
                    })
                    .await;
            }
            DcsEvent::Telemetry { payload } => {
                if let Err(e) = telemetry_tx.send(*payload).await {
                    warn!("Failed to send telemetry: {}", e);
                }
            }
        }
    }

    let _ = client_task.await;
}
