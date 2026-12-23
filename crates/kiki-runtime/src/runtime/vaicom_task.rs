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
    VaicomStateUpdate,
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
    let numbered = numbered_radio_check(audience);
    if bound || numbered {
        let model = world.read().await;
        if numbered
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
            .filter(|comms| !numbered || comms.roster_observed)
            .map(|comms| {
                (
                    VaicomRadioState::from_domain(&comms.radios),
                    RecipientRegistry::from_domain(&comms.recipients),
                    comms.player.unit_id,
                )
            })
            .unwrap_or_default();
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
    pub state_rx: mpsc::Receiver<VaicomStateUpdate>,
    pub event_rx: mpsc::Receiver<kiki_dcs::vaicom::protocol::RadioEvent>,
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
        world_model,
        stream_broadcaster,
        radio_tx,
        mut shutdown,
    } = ctx;

    info!("Manager started.");
    let mut legacy = LegacyIngestion {
        ready_room: true,
        ..Default::default()
    };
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

                if legacy.current.as_deref().is_none_or(|s| s.is_stale()) && needs_legacy_refresh().await {
                    // Request fresh state and wait briefly for it
                    let _ = vaicom_client.send_request_update().await;
                    tokio::time::sleep(Duration::from_millis(300)).await;

                    // Drain any state updates that arrived
                    while let Ok(update) = state_rx.try_recv() {
                        legacy.ingest(update, &world_model, &stream_broadcaster).await;
                    }

                    let still_stale = legacy.current.as_deref().is_none_or(|s| s.is_stale());
                    if still_stale && needs_legacy_refresh().await {
                        if !legacy.ready_room {
                            info!("State stale - entering Ready Room mode");
                            legacy.ready_room = true;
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
                        // The WCS can change after queue admission.
                        if super::dcs_attachment::is_radar_knob(payload.device, payload.command)
                            && !super::dcs_attachment::radar_knobs_available(
                                world_model.read().await.f14_display_status().wcs.mode)
                        {
                            warn!("Radar knob request dropped: cannot confirm RWS or TWS MAN");
                            continue;
                        }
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
                            worker_comm_snapshot(bound, payload.audience, &world_model, legacy.current.as_deref()).await;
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
            Some(update) = state_rx.recv() => {
                legacy.ingest(update, &world_model, &stream_broadcaster).await;
            }
            Some(event) = event_rx.recv() => {
                 handle_legacy_radio(event, &world_model, &stream_broadcaster, &radio_tx, #[cfg(test)] None).await;
            }
            _ = shutdown.recv() => {
                info!("Shutting down manager.");
                break;
            }
        }
    }
}

#[derive(Default)]
struct LegacyIngestion {
    current: Option<Box<VaicomState>>,
    identity: Option<MissionIdentity>,
    explicit_start_pending: bool,
    ready_room: bool,
}

impl LegacyIngestion {
    async fn ingest(
        &mut self,
        update: VaicomStateUpdate,
        world: &RwLock<WorldModel>,
        stream: &StreamBroadcaster,
    ) {
        // Producer takeover and legacy publication serialize on the same admission lock.
        let mut model = world.write().await;
        match update {
            VaicomStateUpdate::Lifecycle(event) => {
                publish_legacy_boundary(event, &mut model, stream);
                self.explicit_start_pending = event == MissionLifecycleEvent::MissionStart;
                self.identity = None;
                self.current = None;
                self.ready_room = true;
            }
            VaicomStateUpdate::Snapshot(state) => {
                if !self.explicit_start_pending
                    && detect_new_mission(self.identity.as_ref(), &state)
                {
                    publish_legacy_boundary(
                        MissionLifecycleEvent::MissionStart,
                        &mut model,
                        stream,
                    );
                }
                self.explicit_start_pending = false;
                self.identity = Some(MissionIdentity::from(state.as_ref()));
                if self.ready_room && state.is_fresh() {
                    info!("State recovered - leaving Ready Room mode");
                    self.ready_room = false;
                }
                if !model.producer_context_enabled {
                    model.update_from_vaicom(&kiki_dcs::vaicom::vaicom_state_to_snapshot(&state));
                    stream.emit_status(&model);
                    stream.emit_state(&model);
                }
                self.current = Some(state);
            }
        }
    }
}

fn publish_legacy_boundary(
    event: MissionLifecycleEvent,
    model: &mut WorldModel,
    stream: &StreamBroadcaster,
) {
    if model.producer_context_enabled {
        return;
    }
    let kind = match event {
        MissionLifecycleEvent::MissionStart => {
            if let Some(status) = model
                .sources
                .get_mut(kiki_api::world_model::SOURCE_VAICOM_STATE)
            {
                status.epoch = status.epoch.saturating_add(1);
            }
            stream.emit_status(model);
            "mission_start"
        }
        MissionLifecycleEvent::MissionEnd => "mission_end",
    };
    if model.reset_roster_observation() {
        stream.emit_state(model);
    }
    stream.emit_event(kind, serde_json::json!({}), model);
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
    let received_at_unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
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
                received_at_unix_ms: Some(received_at_unix_ms),
                game_time: None,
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
        comms.transcripts.push_radio(
            TranscriptEntry {
                text: event.text.clone(),
                speaker: Some(event.sender.id.to_string()),
                category: TranscriptCategory::InGame,
                timestamp: received_at_unix_ms,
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
    async fn queued_rosters_follow_listener_order() {
        verify_roster_ingestion(false).await;
    }

    #[tokio::test]
    async fn command_refresh_observes_the_same_roster_boundaries() {
        verify_roster_ingestion(true).await;
    }

    async fn verify_roster_ingestion(during_refresh: bool) {
        use kiki_dcs::vaicom::{
            mock::{Scenario, StateEmitter},
            VaicomStateListener,
        };
        use tokio::net::UdpSocket;

        tokio::time::timeout(Duration::from_secs(5), async {
            let reservation = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let address = reservation.local_addr().unwrap();
            let (updates, state_rx) = mpsc::channel(8);
            let listener = VaicomStateListener::new(address.port(), updates.clone());
            drop(reservation);
            let listening = listener.run();
            tokio::pin!(listening);
            assert!(futures_util::poll!(&mut listening).is_pending());

            let emitter = StateEmitter::new(address.port()).await.unwrap();
            let capture = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let client = VaicomClient::with_target(capture.local_addr().unwrap())
                .await
                .unwrap();
            let (command, command_rx) = mpsc::channel(1);
            let (_events, event_rx) = mpsc::channel(1);
            let (radio_tx, _radio) = mpsc::channel(1);
            let (shutdown, shutdown_rx) = broadcast::channel(1);
            let world = Arc::new(RwLock::new(WorldModel::default()));
            let stream = stream();
            let mut frames = stream.subscribe();
            let manager = run_vaicom_manager(VaicomManagerContext {
                catalog: Arc::new(IntentCatalog::load_default().unwrap()),
                vaicom_client: Arc::new(client),
                command_rx,
                state_rx,
                event_rx,
                world_model: world.clone(),
                stream_broadcaster: stream,
                radio_tx,
                shutdown: shutdown_rx,
            });
            tokio::pin!(manager);
            if during_refresh {
                command
                    .send(DcsCommand::Ping {
                        id: "passive-test".into(),
                    })
                    .await
                    .unwrap();
                while command.capacity() == 0 {
                    assert!(futures_util::poll!(&mut manager).is_pending());
                    tokio::task::yield_now().await;
                }
            }

            // Keep the manager suspended while the real listener fills its FIFO.
            let mut fixture = Scenario::default();
            let produce = async {
                for (index, input) in ["Old", "end", "start", "Fresh", "Inferred"]
                    .iter()
                    .enumerate()
                {
                    match *input {
                        "end" => {
                            capture
                                .send_to(b"missiondata.update.beacon.unlock", address)
                                .await
                                .unwrap();
                        }
                        "start" => {
                            capture
                                .send_to(b"missiondata.update.beacon.lock", address)
                                .await
                                .unwrap();
                        }
                        title => {
                            fixture.chunk3.missiontitle = Some(title.into());
                            emitter.emit_frame(&fixture).await.unwrap();
                        }
                    }
                    while updates.max_capacity() - updates.capacity() <= index {
                        tokio::task::yield_now().await;
                    }
                }
            };
            tokio::select! {
                result = &mut listening => panic!("listener exited: {result:?}"),
                _ = produce => {}
            }

            let verify = async {
                let mut trace = Vec::new();
                loop {
                    let frame = frames.recv().await.unwrap();
                    let payload = frame.payload;
                    match payload["kind"].as_str() {
                        Some("mission_start") => trace.push("start".into()),
                        Some("mission_end") => trace.push("end".into()),
                        Some("comms") => {
                            let comms = &payload["comms"];
                            let title = comms["mission"]["title"].as_str().unwrap();
                            let observed = comms["roster_observed"].as_bool().unwrap();
                            trace.push(format!("{title}:{observed}"));
                            if title == "Inferred" && observed {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                assert_eq!(
                    trace,
                    [
                        "start",
                        "Old:true",
                        "Old:false",
                        "end",
                        "start",
                        "Fresh:true",
                        "Fresh:false",
                        "start",
                        "Inferred:true"
                    ]
                );
                let model = world.read().await;
                let comms = model.comms.as_ref().unwrap();
                assert!(comms.roster_observed && comms.recipients.is_empty());
                shutdown.send(()).unwrap();
            };
            tokio::join!(manager, verify);
        })
        .await
        .expect("passive ingestion did not finish");
    }

    #[tokio::test]
    async fn start_retires_fresh_command_state_without_an_end() {
        verify_start_without_end(false).await;
    }

    #[tokio::test]
    async fn refresh_drain_retires_snapshot_followed_by_start() {
        verify_start_without_end(true).await;
    }

    async fn verify_start_without_end(during_refresh: bool) {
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
            let (updates, state_rx) = mpsc::channel(2);
            let (_events, event_rx) = mpsc::channel(1);
            let (radio_tx, _radio) = mpsc::channel(1);
            let (shutdown, shutdown_rx) = broadcast::channel(1);
            let stream = stream();
            let mut frames = stream.subscribe();
            let manager = run_vaicom_manager(VaicomManagerContext {
                catalog: Arc::new(IntentCatalog::load_default().unwrap()),
                vaicom_client: Arc::new(client),
                command_rx,
                state_rx,
                event_rx,
                world_model: Arc::new(RwLock::new(WorldModel::default())),
                stream_broadcaster: stream,
                radio_tx,
                shutdown: shutdown_rx,
            });
            let check = || {
                DcsCommandBuilder::comm_send_intent("COMMS.FLIGHT_RADIO_CHECK", Some("Enfield12"))
            };
            let verify = async {
                if during_refresh {
                    command.send(check()).await.unwrap();
                    // With no state the worker must enter refresh before A is queued.
                    drop(command.reserve().await.unwrap());
                }
                let a = snapshot("A", 12, 251.0);
                updates
                    .send(VaicomStateUpdate::Snapshot(Box::new(a.clone())))
                    .await
                    .unwrap();
                updates
                    .send(VaicomStateUpdate::Lifecycle(
                        MissionLifecycleEvent::MissionStart,
                    ))
                    .await
                    .unwrap();
                // A itself infers a start. Wait for the subsequent explicit one.
                while frames.recv().await.unwrap().payload["kind"] != "comms" {}
                while frames.recv().await.unwrap().payload["kind"] != "mission_start" {}
                if !during_refresh {
                    command.send(check()).await.unwrap();
                }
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
                updates
                    .send(VaicomStateUpdate::Snapshot(Box::new(snapshot(
                        "B", 22, 265.0,
                    ))))
                    .await
                    .unwrap();
                loop {
                    let frame = frames.recv().await.unwrap().payload;
                    assert_ne!(frame["kind"], "mission_start");
                    if frame["kind"] == "comms" && frame["comms"]["mission"]["title"] == "B" {
                        break;
                    }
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

    fn connect_producer(model: &mut WorldModel) {
        let mut handshake = OwnerHandshake::new();
        let welcome: PeerWelcome = serde_json::from_value(json!({"protocol":1,"challenge":handshake.hello().challenge,"registration_id":"core-peer","phase":"active","epoch":"E1","player_epoch":"pilot","lifecycle_sequence":1,"owner_snapshot":{"owner_control_sequence":0,"epoch":"E1","player_epoch":"pilot","registrations":[{"registration_id":"radio-registration","producer_id":"vaicom","stream_id":"E1:radio","epoch":"E1","player_epoch":"pilot"}]}})).unwrap();
        handshake.accept(&welcome).unwrap();
        super::super::context_task::apply_producer_event(model, ProducerEvent::Connected(welcome));
    }

    #[tokio::test]
    async fn producer_takeover_precedes_queued_legacy_roster_writes() {
        for update in [
            VaicomStateUpdate::Lifecycle(MissionLifecycleEvent::MissionStart),
            VaicomStateUpdate::Lifecycle(MissionLifecycleEvent::MissionEnd),
            VaicomStateUpdate::Snapshot(Box::default()),
        ] {
            let world = RwLock::new(WorldModel::default());
            let stream = stream();
            let mut frames = stream.subscribe();
            let mut legacy = LegacyIngestion::default();
            let mut guard = world.write().await;
            let pending = legacy.ingest(update, &world, &stream);
            tokio::pin!(pending);
            assert!(futures_util::poll!(&mut pending).is_pending());
            connect_producer(&mut guard);
            guard.update_from_associated_vaicom(&kiki_core::comms::VaicomSnapshot {
                roster_observed: true,
                ..Default::default()
            });
            let revision = guard.revision;
            drop(guard);
            pending.await;
            let model = world.read().await;
            assert!(model.comms.as_ref().unwrap().roster_observed);
            assert_eq!(model.revision, revision);
            assert!(frames.try_recv().is_err());
        }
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
        connect_producer(&mut guard);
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
