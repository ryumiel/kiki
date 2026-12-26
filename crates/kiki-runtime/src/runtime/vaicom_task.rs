use std::sync::Arc;
use std::time::Duration;

use log::{debug, error, info, warn};

use tokio::sync::{broadcast, mpsc, RwLock};

use kiki_api::world_model::{CommsState, WorldModel, SOURCE_VAICOM_STATE};
use kiki_core::intents::catalog::IntentCatalog;
use kiki_core::routing::CommAudience;
use kiki_dcs::dcs_lua::DcsCommand;
use kiki_dcs::vaicom::{RecipientRegistry, VaicomClient, VaicomRadioState};

type CommSnapshot = (VaicomRadioState, RecipientRegistry, Option<u64>);

pub(crate) fn qualified_panel(model: &WorldModel) -> Option<&CommsState> {
    let source = model.sources.get(SOURCE_VAICOM_STATE)?;
    if !model.producer_context_enabled
        || !model.context.player_available()
        || !source.connected
        || source.stale
        || source.realtime_stale()
    {
        return None;
    }
    model.comms.as_ref()
}

pub(crate) fn worker_comm_snapshot(
    comms: &CommsState,
    audience: Option<CommAudience>,
) -> CommSnapshot {
    if matches!(audience, Some(CommAudience::NumberedRadioCheck { .. })) && !comms.roster_observed {
        return CommSnapshot::default();
    }
    (
        VaicomRadioState::from_domain(&comms.radios),
        RecipientRegistry::from_domain(&comms.recipients),
        comms.player.unit_id,
    )
}

pub struct VaicomManagerContext {
    pub catalog: Arc<IntentCatalog>,
    pub vaicom_client: Arc<VaicomClient>,
    pub command_rx: mpsc::Receiver<DcsCommand>,
    pub world_model: Arc<RwLock<WorldModel>>,
    pub shutdown: broadcast::Receiver<()>,
}

pub async fn run_vaicom_manager(ctx: VaicomManagerContext) {
    let VaicomManagerContext {
        catalog,
        vaicom_client,
        mut command_rx,
        world_model,
        mut shutdown,
    } = ctx;

    info!("Manager started.");
    let mut poll_interval = tokio::time::interval(Duration::from_secs(2));
    poll_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = poll_interval.tick() => {
                // Always request an update unconditionally.  The previous
                // `is_stale()` guard skipped requests when data was fresh,
                // but because the stale threshold equalled the poll interval
                // (both 2 s) data always went stale before the next poll,
                // causing status oscillation.  See GitHub issue #63.
                if let Err(e) = vaicom_client.send_request_update().await {
                    warn!("Periodic RequestUpdate failed: {}", e);
                }
            }
            Some(cmd) = command_rx.recv() => {
                let (cmd, expected) = match cmd {
                    DcsCommand::Bound { expected_context, command } => (*command, Some(expected_context)),
                    command => (command, None),
                };
                if !matches!(cmd, DcsCommand::CommSend { .. } | DcsCommand::JesterCommand { .. } | DcsCommand::DeviceAction { .. }) {
                    warn!("Unsupported command type: {:?}", cmd);
                    continue;
                }
                let bound = expected.is_some();
                let mut model = world_model.read().await;
                if !model.producer_context_enabled || !model.context.player_available() {
                    drop(model);
                    let _ = vaicom_client.send_request_update().await;
                    warn!("Command blocked: no current producer/player context");
                    continue;
                }
                // Pin unbound commands before refresh so a new player cannot inherit one.
                let expected = expected.unwrap_or_else(|| model.context.lifecycle.binding());
                if qualified_panel(&model).is_none() {
                    drop(model);
                    let _ = vaicom_client.send_request_update().await;
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    model = world_model.read().await;
                }
                let Some(comms) = qualified_panel(&model) else {
                    warn!("Command blocked: qualified panel state unavailable");
                    continue;
                };
                let vaicom_client = &vaicom_client.with_context(model.context.dispatch_fence.clone(), expected);

                match cmd {
                    DcsCommand::DeviceAction { payload, .. } => {
                        // The WCS can change after queue admission.
                        if super::dcs_attachment::is_radar_knob(payload.device, payload.command)
                            && !super::dcs_attachment::radar_knobs_available(
                                model.f14_display_status().wcs.mode)
                        {
                            warn!("Radar knob request dropped: cannot confirm RWS or TWS MAN");
                            continue;
                        }
                        drop(model);
                        let Some(value) = payload.value.filter(|value| value.is_finite()) else {
                            warn!("Device action blocked: missing or non-finite value");
                            continue;
                        };
                        if (payload.device, payload.command) == (62, 3855) {
                            if !bound {
                                warn!("Azimuth requires a bound pilot context");
                            } else if let Err(reason) = super::azimuth::execute(&world_model, vaicom_client, value).await {
                                warn!("Azimuth stopped: {reason}");
                            }
                            continue;
                        }
                        let command = kiki_dcs::vaicom::protocol::VaicomCommand::DeviceControl {
                            device: None,
                            command: None,
                            value: None,
                            extsequence: vec![kiki_dcs::vaicom::protocol::DeviceAction {
                                device: payload.device,
                                command: payload.command,
                                value,
                            }],
                            devsequence: Vec::new(),
                            client: "KIKI".to_string(),
                        };
                        if let Err(e) = vaicom_client.send_command(command).await {
                            error!("Failed to execute device action: {}", e);
                        }
                    }
                    DcsCommand::CommSend { id, payload, .. } => {
                        let intent_id = payload.intent_id.as_deref().unwrap_or(&id);
                        debug!("Routing comm intent {}", intent_id);

                        let (radio_state, registry, player_unit) =
                            worker_comm_snapshot(comms, payload.audience);
                        drop(model);
                        match kiki_dcs::vaicom::intents::execute_queued_comm(
                            vaicom_client,
                            &catalog,
                            intent_id,
                            &payload,
                            &radio_state,
                            &registry,
                            player_unit,
                        ).await {
                            Ok(kiki_dcs::vaicom::CommResult::Executed) => {
                                debug!("Comm intent {} executed", intent_id);
                            }
                            Ok(kiki_dcs::vaicom::CommResult::Blocked { reason, suggestions }) => {
                                if suggestions.is_empty() {
                                    warn!("Comm intent {} blocked: {}", intent_id, reason);
                                } else {
                                    warn!("Comm intent {} blocked: {}. Suggestions: {:?}", intent_id, reason, suggestions);
                                }
                            }
                            Err(e) => {
                                error!("Failed to execute comm intent: {}", e);
                            }
                        }
                    }
                    DcsCommand::JesterCommand { payload, .. } => {
                        drop(model);
                        debug!("Routing Jester command");
                        if let Err(e) = kiki_dcs::vaicom::execute_jester_command(vaicom_client, payload.sequence).await {
                             error!("Failed to execute Jester command: {}", e);
                        }
                    }
                    _ => unreachable!("filtered unsupported command"),
                }
            }
            _ = shutdown.recv() => {
                info!("Shutting down manager.");
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_dcs::producer::{OwnerHandshake, PeerWelcome, ProducerEvent};
    use kiki_dcs::vaicom::VaicomState;
    use serde_json::json;

    #[test]
    fn dispatch_requires_current_player_and_five_second_panel_freshness() {
        let mut model = WorldModel::default();
        connect_producer(&mut model);
        assert!(qualified_panel(&model).is_none());
        model.update_from_associated_vaicom(&Default::default());
        let now = std::time::Instant::now();
        for (age, available) in [(4, true), (6, false), (0, true)] {
            model
                .sources
                .get_mut(SOURCE_VAICOM_STATE)
                .unwrap()
                .last_seen_at = Some(now - Duration::from_secs(age));
            assert_eq!(qualified_panel(&model).is_some(), available);
        }
        model.context.player_changed(None);
        assert!(qualified_panel(&model).is_none());
    }

    #[tokio::test]
    async fn observed_transition_blocks_unbound_radio_check_until_fresh_b() {
        use kiki_dcs::{dcs_lua::DcsCommandBuilder, vaicom::protocol::VaicomCommand};
        use tokio::net::UdpSocket;

        fn snapshot(title: &str, unit: u64, freq: f64) -> VaicomState {
            let mut state: VaicomState = serde_json::from_value(json!({
                "chunk2": {"radios":[{"name":"UHF","freq":freq}], "playerunitid":unit - 1},
                "chunk3": {"missiontitle":title},
                "chunk4": {"availablerecipients":{"Flight":[
                    {"id_":unit,"callsign":"Enfield12","freq":freq}
                ]}}
            }))
            .unwrap();
            state.last_update = Some(std::time::Instant::now());
            state
        }

        tokio::time::timeout(Duration::from_secs(5), async {
            let capture = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let client = VaicomClient::with_target(capture.local_addr().unwrap())
                .await
                .unwrap();
            let (command, command_rx) = mpsc::channel(1);
            let (shutdown, shutdown_rx) = broadcast::channel(1);
            let world = Arc::new(RwLock::new(WorldModel::default()));
            let manager = run_vaicom_manager(VaicomManagerContext {
                catalog: Arc::new(IntentCatalog::load_default().unwrap()),
                vaicom_client: Arc::new(client),
                command_rx,
                world_model: world.clone(),
                shutdown: shutdown_rx,
            });
            let check = || {
                DcsCommandBuilder::comm_send_intent("COMMS.FLIGHT_RADIO_CHECK", Some("Enfield12"))
            };
            let verify = async {
                // Polling must start even before a producer has connected.
                let mut buf = [0; 8192];
                let n = capture.recv(&mut buf).await.unwrap();
                assert!(matches!(
                    serde_json::from_slice::<VaicomCommand>(&buf[..n]).unwrap(),
                    VaicomCommand::RequestUpdate { .. }
                ));
                let a = snapshot("A", 12, 251.0);
                let revision = {
                    let mut model = world.write().await;
                    connect_producer(&mut model);
                    model.update_from_associated_vaicom(
                        &kiki_dcs::vaicom::vaicom_state_to_snapshot(&a),
                    );
                    assert!(qualified_panel(&model).is_some());
                    let fence = model.context.dispatch_fence.clone();
                    drop(model);
                    // Bridge has observed the transition; withhold reducer delivery.
                    let revision = fence.lock().unwrap().withdraw_for_observation();
                    revision
                };
                command.send(check()).await.unwrap();
                // The single-slot FIFO marker is consumed after the check finishes.
                command
                    .send(DcsCommand::Ping {
                        id: "marker".into(),
                    })
                    .await
                    .unwrap();
                drop(command.reserve().await.unwrap());
                assert!(a.is_fresh());
                let next_action = async || loop {
                    let mut buf = [0; 8192];
                    let n = capture.recv(&mut buf).await.unwrap();
                    let packet = serde_json::from_slice::<VaicomCommand>(&buf[..n]).unwrap();
                    if !matches!(packet, VaicomCommand::RequestUpdate { .. }) {
                        break packet;
                    }
                };
                if let Ok(packet) =
                    tokio::time::timeout(Duration::from_millis(40), next_action()).await
                {
                    panic!("command crossed mission start: {packet:?}");
                }
                {
                    let mut model = world.write().await;
                    super::super::context_task::apply_producer_event(
                        &mut model,
                        ProducerEvent::Observed {
                            revision,
                            event: Box::new(ProducerEvent::Connected(welcome("E2"))),
                        },
                    );
                    assert!(qualified_panel(&model).is_none());
                    model.update_from_associated_vaicom(
                        &kiki_dcs::vaicom::vaicom_state_to_snapshot(&snapshot("B", 22, 265.0)),
                    );
                }
                command.send(check()).await.unwrap();
                assert!(matches!(next_action().await, VaicomCommand::AiComms {
                    command: 4021, selectunit: 22, selectrecipient, ..
                } if selectrecipient == "Enfield12"));
                shutdown.send(()).unwrap();
            };
            tokio::join!(manager, verify);
        })
        .await
        .expect("mission start routing did not finish");
    }

    fn welcome(epoch: &str) -> PeerWelcome {
        let mut handshake = OwnerHandshake::new();
        let welcome: PeerWelcome = serde_json::from_value(json!({"protocol":1,"challenge":handshake.hello().challenge,"registration_id":"core-peer","phase":"active","epoch":epoch,"player_epoch":"pilot","lifecycle_sequence":1,"owner_snapshot":{"owner_control_sequence":0,"epoch":epoch,"player_epoch":"pilot","registrations":[{"registration_id":"radio-registration","producer_id":"vaicom","stream_id":format!("{epoch}:radio"),"epoch":epoch,"player_epoch":"pilot"}]}})).unwrap();
        handshake.accept(&welcome).unwrap();
        welcome
    }

    fn connect_producer(model: &mut WorldModel) {
        super::super::context_task::apply_producer_event(
            model,
            ProducerEvent::Connected(welcome("E1")),
        );
    }
}
