use std::sync::Arc;
use std::time::Duration;

use log::{debug, error, info, warn};

use tokio::sync::{broadcast, mpsc, RwLock};

use kiki_api::world_model::WorldModel;
use kiki_api::StreamBroadcaster;
use kiki_core::intents::catalog::IntentCatalog;
use kiki_core::routing::CommAudience;
use kiki_dcs::dcs_lua::DcsCommand;
use kiki_dcs::vaicom::state::{detect_new_mission, MissionIdentity};
use kiki_dcs::vaicom::{
    MissionLifecycleEvent, RecipientRegistry, VaicomClient, VaicomRadioState, VaicomState,
};

use super::RadioMessage;

type CommSnapshot = (VaicomRadioState, RecipientRegistry, Option<u64>);

fn numbered_radio_check(audience: Option<CommAudience>) -> bool {
    matches!(audience, Some(CommAudience::NumberedRadioCheck { .. }))
}

pub(crate) async fn worker_comm_snapshot(
    bound: bool,
    audience: Option<CommAudience>,
    world: &RwLock<WorldModel>,
    legacy: Option<&VaicomState>,
) -> CommSnapshot {
    if bound || numbered_radio_check(audience) {
        let model = world.read().await;
        if bound || model.producer_context_enabled {
            if !bound
                && model
                    .sources
                    .get(kiki_api::world_model::SOURCE_VAICOM_STATE)
                    .is_none_or(|source| source.realtime_stale())
            {
                return CommSnapshot::default();
            }
            return model
                .comms
                .as_ref()
                .map(|comms| {
                    (
                        VaicomRadioState::from_domain(&comms.radios),
                        RecipientRegistry::from_domain(&comms.recipients),
                        comms.player.unit_id,
                    )
                })
                .unwrap_or_default();
        }
    }
    (
        legacy
            .and_then(VaicomRadioState::from_state)
            .unwrap_or_default(),
        legacy
            .map(RecipientRegistry::from_state)
            .unwrap_or_default(),
        legacy.and_then(|s| s.chunk2.as_ref()?.playerunitid),
    )
}

pub struct VaicomManagerContext {
    pub catalog: Arc<IntentCatalog>,
    pub vaicom_client: Arc<VaicomClient>,
    pub command_rx: mpsc::Receiver<DcsCommand>,
    pub state_rx: mpsc::Receiver<VaicomState>,
    pub event_rx: mpsc::Receiver<kiki_dcs::vaicom::protocol::RadioEvent>,
    pub lifecycle_rx: mpsc::Receiver<MissionLifecycleEvent>,
    pub lifecycle_tx: mpsc::Sender<MissionLifecycleEvent>,
    pub world_model: Arc<RwLock<WorldModel>>,
    pub stream_broadcaster: Arc<StreamBroadcaster>,
    pub radio_tx: mpsc::Sender<RadioMessage>,
    pub shutdown: broadcast::Receiver<()>,
}

pub async fn run_vaicom_manager(ctx: VaicomManagerContext) {
    let VaicomManagerContext {
        catalog,
        vaicom_client,
        mut command_rx,
        mut state_rx,
        mut event_rx,
        mut lifecycle_rx,
        lifecycle_tx,
        world_model,
        stream_broadcaster,
        radio_tx,
        mut shutdown,
    } = ctx;

    info!("Manager started.");
    let mut current_state: Option<VaicomState> = None;
    let mut prev_mission_identity: Option<MissionIdentity> = None;
    let mut in_ready_room_mode = true;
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
                let scoped_client;
                let bound = expected.is_some();
                let vaicom_client = if let Some(expected) = expected {
                    let fence = world_model.read().await.context.dispatch_fence.clone();
                    scoped_client = vaicom_client.with_context(fence, expected);
                    &scoped_client
                } else { vaicom_client.as_ref() };
                if bound && world_model.read().await.sources.get(kiki_api::world_model::SOURCE_VAICOM_STATE).is_none_or(|source| source.realtime_stale()) {
                    warn!("Bound command rejected: qualified state unavailable");
                    continue;
                }
                let numbered = matches!(&cmd, DcsCommand::CommSend { payload, .. } if numbered_radio_check(payload.audience));
                let needs_legacy_refresh = async || {
                    !(bound || numbered && world_model.read().await.producer_context_enabled)
                };

                if current_state.as_ref().is_none_or(|s| s.is_stale()) && needs_legacy_refresh().await {
                    // Request fresh state and wait briefly for it
                    let _ = vaicom_client.send_request_update().await;
                    tokio::time::sleep(Duration::from_millis(300)).await;

                    // Drain any state updates that arrived
                    while let Ok(state) = state_rx.try_recv() {
                        current_state = Some(state);
                    }

                    let still_stale = current_state.as_ref().is_none_or(|s| s.is_stale());
                    if still_stale && needs_legacy_refresh().await {
                        if !in_ready_room_mode {
                            info!("State stale - entering Ready Room mode");
                            in_ready_room_mode = true;
                        }

                        match &cmd {
                            DcsCommand::CommSend { id, payload, .. } => {
                                let intent_id = payload.intent_id.as_deref().unwrap_or(id);
                                warn!("Comm intent {} blocked: STATE_STALE (Ready Room mode)", intent_id);
                            }
                            DcsCommand::JesterCommand { .. } => {
                                warn!("Jester command blocked: STATE_STALE (Ready Room mode)");
                            }
                            _ => {
                                warn!("Command blocked: STATE_STALE (Ready Room mode)");
                            }
                        }
                        continue;
                    }
                }

                match cmd {
                    DcsCommand::DeviceAction { payload, .. } => {
                        let Some(value) = payload.value.filter(|value| value.is_finite()) else {
                            warn!("Device action blocked: missing or non-finite value");
                            continue;
                        };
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
                            worker_comm_snapshot(bound, payload.audience, &world_model, current_state.as_ref()).await;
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
                        debug!("Routing Jester command");
                        if let Err(e) = kiki_dcs::vaicom::execute_jester_command(vaicom_client, payload.sequence).await {
                             error!("Failed to execute Jester command: {}", e);
                        }
                    }
                    _ => {
                        warn!("Unsupported command type: {:?}", cmd);
                    }
                }
            }
            Some(state) = state_rx.recv() => {
                if detect_new_mission(prev_mission_identity.as_ref(), &state) {
                    let _ = lifecycle_tx.send(MissionLifecycleEvent::MissionStart).await;
                }
                prev_mission_identity = Some(MissionIdentity::from(&state));

                let was_stale = current_state.as_ref().is_none_or(|s| s.is_stale());
                let is_now_fresh = state.is_fresh();

                if was_stale && is_now_fresh && in_ready_room_mode {
                    info!("State recovered - leaving Ready Room mode");
                    in_ready_room_mode = false;
                }

                let snapshot = kiki_dcs::vaicom::vaicom_state_to_snapshot(&state);
                let mut model = world_model.write().await;
                model.update_from_vaicom(&snapshot);
                stream_broadcaster.emit_status(&model);
                stream_broadcaster.emit_state(&model);
                current_state = Some(state);
            }
            Some(event) = event_rx.recv() => {
                 handle_legacy_radio(event, &world_model, &stream_broadcaster, &radio_tx, #[cfg(test)] None).await;
            }
             Some(lifecycle_event) = lifecycle_rx.recv() => {
                 match lifecycle_event {
                     MissionLifecycleEvent::MissionStart => {
                         info!("Mission started");
                         // Dedup guard: update prev_mission_identity from current_state to prevent
                         // detect_new_mission from also firing MissionStart on the next state update
                         if let Some(state) = &current_state {
                             prev_mission_identity = Some(MissionIdentity::from(state));
                         }
                         let mut wm = world_model.write().await;
                         if let Some(status) = wm.sources.get_mut(kiki_api::world_model::SOURCE_VAICOM_STATE) {
                             status.epoch = status.epoch.saturating_add(1);
                         }
                         stream_broadcaster.emit_status(&wm);
                         stream_broadcaster.emit_event(
                             "mission_start",
                             serde_json::json!({}),
                             &wm,
                         );
                     }
                    MissionLifecycleEvent::MissionEnd => {
                        info!("Mission ended");
                        let wm = world_model.read().await;
                        stream_broadcaster.emit_event(
                            "mission_end",
                            serde_json::json!({}),
                            &wm,
                        );
                        prev_mission_identity = None;
                        current_state = None;
                        in_ready_room_mode = true;
                    }
                }
            }
            _ = shutdown.recv() => {
                info!("Shutting down manager.");
                break;
            }
        }
    }
}

// Owns the existing legacy mutation and publication sequence.
async fn handle_legacy_radio(
    event: kiki_dcs::vaicom::protocol::RadioEvent,
    world_model: &RwLock<WorldModel>,
    stream_broadcaster: &StreamBroadcaster,
    radio_tx: &mpsc::Sender<RadioMessage>,
    #[cfg(test)] pause: Option<(
        tokio::sync::oneshot::Sender<()>,
        tokio::sync::oneshot::Receiver<()>,
    )>,
) {
    // Pause before write admission to reproduce a producer winning the race.
    #[cfg(test)]
    if let Some((reached, resume)) = pause {
        let _ = reached.send(());
        let _ = resume.await;
    }
    let transmission = kiki_core::comms::TransmissionEvent {
        sender_id: event.sender.id,
        receiver_id: event.receiver.id,
        text: event.text.clone(),
        event_id: event.eventid,
    };

    let mut model = world_model.write().await;
    if model.producer_context_enabled {
        return;
    }
    model.update_from_transmission(&transmission);
    // Compatibility captures have no observed session and can never be promoted
    // into current or historical mission queries on a later handshake.
    let instance = model.context.lifecycle.core_instance_id.clone();
    let capture_sequence = model
        .radio_history
        .capture(
            &instance,
            kiki_core::transcript::radio::RadioCapture {
                mission_id: None,
                player_revision: None,
                sender: kiki_core::transcript::radio::Communicator::vaicom(event.sender.id),
                receiver: kiki_core::transcript::radio::Communicator::vaicom(event.receiver.id),
                upstream_event_id: Some(event.eventid.to_string()),
                text: event.text.clone(),
            },
        )
        .capture_sequence;
    model.prune_radio_transcripts();

    if let Some(comms) = &mut model.comms {
        use kiki_core::transcript::{TranscriptCategory, TranscriptEntry};
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        comms.transcripts.push_radio(
            TranscriptEntry {
                text: event.text.clone(),
                speaker: Some(event.sender.id.to_string()),
                category: TranscriptCategory::InGame,
                timestamp: ts,
                is_final: Some(true),
                confidence: None,
                recipient_class: None,
                session_id: None,
                intent_id: None,
            },
            capture_sequence,
        );
    }

    stream_broadcaster.emit_status(&model);
    let sender = event.sender.id.to_string();
    let receiver = event.receiver.id.to_string();
    stream_broadcaster.emit_event(
        "radio_message",
        serde_json::json!({
            "text": event.text,
            "sender": sender,
            "receiver": receiver,
            "eventid": event.eventid,
            "eventkey": event.eventkey,
            "fsm": event.fsm,
        }),
        &model,
    );
    let _ = radio_tx
        .send(RadioMessage {
            sender,
            text: event.text.clone(),
        })
        .await;
}

#[cfg(test)]
mod legacy_radio_tests {
    use super::*;
    use kiki_api::world_model::{CommsState, SOURCE_VAICOM_EVENTS};
    use kiki_dcs::{
        dcs_bios::{DcsBiosParser, DcsControlCatalog},
        producer::{OwnerHandshake, PeerWelcome, ProducerEvent},
    };
    use serde_json::json;
    use std::collections::HashMap;

    fn event() -> kiki_dcs::vaicom::protocol::RadioEvent {
        serde_json::from_value(json!({"domsg":true,"text":"Test radio","pMsgSender":{"id_":12},"pMsgReceiver":{"id_":34},"eventid":7,"eventkey":"test","fsm":"start"})).unwrap()
    }

    fn stream() -> Arc<StreamBroadcaster> {
        StreamBroadcaster::new(
            Box::new(DcsBiosParser::new()),
            "F-14B".into(),
            Box::new(DcsControlCatalog::new(HashMap::new())),
        )
    }

    #[tokio::test]
    async fn producer_winning_write_admission_rejects_legacy_effects() {
        let world = Arc::new(RwLock::new(WorldModel::default()));
        let stream = stream();
        let (tx, mut rx) = mpsc::channel(2);
        assert!(!world.read().await.producer_context_enabled);
        let (reached_tx, reached_rx) = tokio::sync::oneshot::channel();
        let (resume_tx, resume_rx) = tokio::sync::oneshot::channel();
        let task =
            handle_legacy_radio(event(), &world, &stream, &tx, Some((reached_tx, resume_rx)));
        tokio::pin!(task);
        assert!(futures_util::poll!(&mut task).is_pending());
        reached_rx.await.unwrap();
        let mut guard = world.write().await;
        let mut handshake = OwnerHandshake::new();
        let welcome: PeerWelcome = serde_json::from_value(json!({"protocol":1,"challenge":handshake.hello().challenge,"registration_id":"core-peer","phase":"active","epoch":"E1","player_epoch":"pilot","lifecycle_sequence":1,"owner_snapshot":{"owner_control_sequence":0,"epoch":"E1","player_epoch":"pilot","registrations":[{"registration_id":"radio-registration","producer_id":"vaicom","stream_id":"E1:radio","epoch":"E1","player_epoch":"pilot"}]}})).unwrap();
        handshake.accept(&welcome).unwrap();
        super::super::context_task::apply_producer_event(
            &mut guard,
            ProducerEvent::Connected(welcome),
        );
        guard.comms = Some(CommsState::default());
        let baseline = guard.clone();
        let mut frames = stream.subscribe();
        drop(guard);
        resume_tx.send(()).unwrap();
        task.await;
        let model = world.read().await;
        assert_eq!(model.revision, baseline.revision);
        assert_eq!(model.last_updated, baseline.last_updated);
        assert_eq!(
            format!("{:?}", model.sources),
            format!("{:?}", baseline.sources)
        );
        assert_eq!(
            format!("{:?}", model.snapshot_v2),
            format!("{:?}", baseline.snapshot_v2)
        );
        assert!(model.comms.as_ref().unwrap().last_event.is_none());
        assert!(model.comms.as_ref().unwrap().transcripts.is_empty());
        assert!(frames.try_recv().is_err());
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn legacy_radio_delivers_before_producer_with_or_without_comms() {
        for has_comms in [true, false] {
            let mut model = WorldModel::default();
            if has_comms {
                model.comms = Some(CommsState::default());
            }
            let world = RwLock::new(model);
            let stream = stream();
            let mut frames = stream.subscribe();
            let (tx, mut rx) = mpsc::channel(2);
            handle_legacy_radio(event(), &world, &stream, &tx, None).await;
            let model = world.read().await;
            assert_eq!(model.revision, 1);
            assert!(model.sources[SOURCE_VAICOM_EVENTS].connected);
            if let Some(comms) = &model.comms {
                assert_eq!(comms.last_event.as_ref().unwrap().text, "Test radio");
                assert_eq!(comms.transcripts.len(), 1);
            }
            let collected: Vec<_> = std::iter::from_fn(|| frames.try_recv().ok()).collect();
            assert!(collected.iter().any(|f| f.lane_type == "status"));
            assert!(collected
                .iter()
                .any(|f| f.payload["kind"] == "radio_message"
                    && f.payload["sender"] == "12"
                    && f.payload["receiver"] == "34"
                    && f.payload["eventid"] == 7
                    && f.payload["eventkey"] == "test"
                    && f.payload["fsm"] == "start"));
            let radio = rx.try_recv().unwrap();
            assert_eq!(
                (radio.sender.as_str(), radio.text.as_str()),
                ("12", "Test radio")
            );
            drop(model);
            drop(rx);
            handle_legacy_radio(event(), &world, &stream, &tx, None).await;
            assert_eq!(world.read().await.revision, 2);
        }
    }
}
