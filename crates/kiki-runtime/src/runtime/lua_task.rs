use log::{debug, error, info, warn};
use tokio::sync::{broadcast, mpsc};

use kiki_dcs::dcs_lua::{DcsCommand, DcsEvent, DcsLuaClient, TelemetryPayload};

use super::RadioMessage;

pub async fn run_dcs_lua_client(
    shutdown: broadcast::Receiver<()>,
    radio_tx: mpsc::Sender<RadioMessage>,
    command_rx: mpsc::Receiver<DcsCommand>,
    telemetry_tx: mpsc::Sender<TelemetryPayload>,
    world_model: std::sync::Arc<tokio::sync::RwLock<kiki_api::world_model::WorldModel>>,
    stream_broadcaster: std::sync::Arc<kiki_api::StreamBroadcaster>,
) {
    let (event_tx, mut event_rx) = mpsc::channel::<DcsEvent>(32);

    let fence = world_model.read().await.context.dispatch_fence.clone();
    let mut client = DcsLuaClient::new(event_tx).with_dispatch_fence(fence);

    let client_task = tokio::spawn(async move {
        if let Err(e) = client.run(shutdown, command_rx).await {
            error!("Client error: {}", e);
        }
    });

    while let Some(event) = event_rx.recv().await {
        match event {
            DcsEvent::Producer(event) => {
                handle_producer_event(*event, &world_model, &stream_broadcaster, &radio_tx).await;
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

async fn handle_producer_event(
    event: kiki_dcs::producer::ProducerEvent,
    world_model: &std::sync::Arc<tokio::sync::RwLock<kiki_api::world_model::WorldModel>>,
    stream_broadcaster: &kiki_api::StreamBroadcaster,
    radio_tx: &mpsc::Sender<RadioMessage>,
) {
    let radio = {
        let mut model = world_model.write().await;
        let (changed, radio) = super::context_task::apply_producer_event(&mut model, event);
        if changed {
            stream_broadcaster.emit_context(&model);
            stream_broadcaster.emit_telemetry(&model);
            stream_broadcaster.emit_state(&model);
            stream_broadcaster.emit_status(&model);
        }
        if let Some(event) = &radio {
            stream_broadcaster.emit_event(
                "radio_message",
                serde_json::json!({
                    "text": event.text,
                    "sender": event.sender.id.to_string(),
                    "receiver": event.receiver.id.to_string(),
                    "eventid": event.eventid,
                    "eventkey": event.eventkey,
                    "fsm": event.fsm,
                }),
                &model,
            );
        }
        radio
    };
    if let Some(event) = radio {
        let _ = radio_tx
            .send(RadioMessage {
                sender: event.sender.id.to_string(),
                text: event.text,
            })
            .await;
    }
}

#[cfg(test)]
mod radio_delivery_tests {
    use super::*;
    use kiki_api::{world_model::WorldModel, StreamBroadcaster};
    use kiki_dcs::{
        dcs_bios::{DcsBiosParser, DcsControlCatalog},
        producer::{OwnerHandshake, PeerWelcome, ProducerEnvelope, ProducerEvent, ProducerSession},
    };
    use serde_json::json;
    use std::{collections::HashMap, sync::Arc, time::Duration};

    fn fixture() -> (
        Arc<tokio::sync::RwLock<WorldModel>>,
        Arc<StreamBroadcaster>,
        ProducerSession,
        PeerWelcome,
    ) {
        let mut handshake = OwnerHandshake::new();
        let welcome: PeerWelcome = serde_json::from_value(json!({"protocol":1,"challenge":handshake.hello().challenge,"registration_id":"core-peer","phase":"active","epoch":"E1","player_epoch":"pilot","lifecycle_sequence":1,"owner_snapshot":{"owner_control_sequence":0,"epoch":"E1","player_epoch":"pilot","registrations":[{"registration_id":"radio-registration","producer_id":"vaicom","stream_id":"E1:radio","epoch":"E1","player_epoch":"pilot"}]}})).unwrap();
        let session = ProducerSession::new(handshake.accept(&welcome).unwrap());
        let world = Arc::new(tokio::sync::RwLock::new(WorldModel::default()));
        let stream = StreamBroadcaster::new(
            Box::new(DcsBiosParser::new()),
            "F-14B".into(),
            Box::new(DcsControlCatalog::new(HashMap::new())),
        );
        (world, stream, session, welcome)
    }
    fn envelope(sequence: u64) -> ProducerEnvelope {
        serde_json::from_value(json!({"protocol":1,"producer_id":"vaicom","epoch":"E1","stream_id":"E1:radio","sequence":sequence,"player_epoch":"pilot","frame_id":null,"kind":"radio","registration_id":"radio-registration","payload":{"domsg":true,"text":"Test radio","pMsgSender":{"id_":12},"pMsgReceiver":{"id_":34},"eventid":7,"eventkey":"test","fsm":"start"}})).unwrap()
    }
    async fn radio_frame(
        frames: &mut tokio::sync::broadcast::Receiver<kiki_api::stream::StreamFrame>,
    ) -> kiki_api::stream::StreamFrame {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let frame = frames.recv().await.unwrap();
                if frame.payload["kind"] == "radio_message" {
                    break frame;
                }
            }
        })
        .await
        .unwrap()
    }
    #[tokio::test]
    async fn admitted_radio_reaches_stream_and_subtitle() {
        let (world, stream, mut session, welcome) = fixture();
        let mut frames = stream.subscribe();
        let (tx, mut rx) = mpsc::channel(2);
        handle_producer_event(ProducerEvent::Connected(welcome), &world, &stream, &tx).await;
        let input = envelope(1);
        let event = session.accept(input.clone()).unwrap().unwrap();
        assert!(session.accept(input).unwrap().is_none());
        handle_producer_event(
            ProducerEvent::Observed {
                revision: 0,
                event: Box::new(event),
            },
            &world,
            &stream,
            &tx,
        )
        .await;
        let frame = radio_frame(&mut frames).await;
        assert_eq!(frame.payload["text"], "Test radio");
        assert_eq!(frame.payload["sender"], "12");
        assert_eq!(frame.payload["receiver"], "34");
        assert_eq!(frame.payload["eventid"], 7);
        assert_eq!(frame.payload["eventkey"], "test");
        assert_eq!(frame.payload["fsm"], "start");
        assert!(frame.payload["observed_at"].is_string());
        assert!(frame.snapshot_seq.is_some());
        let subtitle = rx.try_recv().unwrap();
        assert_eq!(
            (subtitle.sender.as_str(), subtitle.text.as_str()),
            ("12", "Test radio")
        );
        assert!(rx.try_recv().is_err());
        let model = world.read().await;
        let comms = model.comms.as_ref().unwrap();
        assert_eq!(comms.transcripts.len(), 1);
        assert_eq!(comms.last_event.as_ref().unwrap().text, "Test radio");
    }
    #[tokio::test]
    async fn blocked_and_closed_subtitle_queue_do_not_hold_or_rollback_model() {
        let (world, stream, mut session, welcome) = fixture();
        let (tx, mut rx) = mpsc::channel(1);
        handle_producer_event(ProducerEvent::Connected(welcome), &world, &stream, &tx).await;
        tx.send(RadioMessage {
            sender: "occupied".into(),
            text: "occupied".into(),
        })
        .await
        .unwrap();
        let event = session.accept(envelope(1)).unwrap().unwrap();
        let task = tokio::spawn({
            let world = world.clone();
            let stream = stream.clone();
            let tx = tx.clone();
            async move { handle_producer_event(event, &world, &stream, &tx).await }
        });
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if world
                    .read()
                    .await
                    .comms
                    .as_ref()
                    .is_some_and(|c| c.transcripts.len() == 1)
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(!task.is_finished());
        assert!(tokio::time::timeout(Duration::from_secs(1), world.write())
            .await
            .is_ok());
        drop(rx.recv().await);
        task.await.unwrap();
        drop(rx);
        handle_producer_event(
            session.accept(envelope(2)).unwrap().unwrap(),
            &world,
            &stream,
            &tx,
        )
        .await;
        assert_eq!(
            world.read().await.comms.as_ref().unwrap().transcripts.len(),
            2
        );
        assert!(session.accept(envelope(2)).unwrap().is_none());
    }
    #[tokio::test]
    async fn reducer_fences_do_not_deliver_admitted_radio() {
        for fence in ["older", "foreign", "ended", "lost"] {
            let (world, stream, mut session, welcome) = fixture();
            let (tx, mut rx) = mpsc::channel(2);
            handle_producer_event(ProducerEvent::Connected(welcome), &world, &stream, &tx).await;
            let event = session.accept(envelope(1)).unwrap().unwrap();
            {
                let mut model = world.write().await;
                match fence {
                    "older" => model.context.observation_revision = 2,
                    "foreign" => {
                        model.context.active("E2", Some("pilot"));
                    }
                    "ended" => {
                        model.context.end("E1");
                    }
                    "lost" => {
                        model
                            .context
                            .unknown(kiki_core::mission_context::LifecycleReason::SourceLost);
                    }
                    _ => unreachable!(),
                }
            }
            let mut frames = stream.subscribe();
            handle_producer_event(
                ProducerEvent::Observed {
                    revision: 1,
                    event: Box::new(event),
                },
                &world,
                &stream,
                &tx,
            )
            .await;
            assert!(rx.try_recv().is_err(), "{fence}");
            while let Ok(frame) = frames.try_recv() {
                assert_ne!(frame.payload["kind"], "radio_message", "{fence}");
            }
            assert!(
                world
                    .read()
                    .await
                    .comms
                    .as_ref()
                    .is_none_or(|c| c.transcripts.is_empty()),
                "{fence}"
            );
        }
    }
    #[tokio::test]
    async fn seat_change_preserves_missionwide_radio() {
        let (world, stream, mut session, welcome) = fixture();
        let (tx, mut rx) = mpsc::channel(2);
        handle_producer_event(ProducerEvent::Connected(welcome), &world, &stream, &tx).await;
        let event = session.accept(envelope(1)).unwrap().unwrap();
        let original = world.read().await.context.lifecycle.mission_id.clone();
        world.write().await.context.player_changed(Some("rio"));
        handle_producer_event(event, &world, &stream, &tx).await;
        assert_eq!(world.read().await.context.lifecycle.mission_id, original);
        assert_eq!(
            world.read().await.comms.as_ref().unwrap().transcripts.len(),
            1
        );
        assert_eq!(rx.try_recv().unwrap().text, "Test radio");
    }
    #[tokio::test]
    async fn nonradio_and_unadmitted_inputs_do_not_deliver() {
        let (world, stream, mut session, welcome) = fixture();
        let (tx, mut rx) = mpsc::channel(2);
        let mut frames = stream.subscribe();
        handle_producer_event(ProducerEvent::Connected(welcome), &world, &stream, &tx).await;
        let mut silent = envelope(1);
        silent.payload.insert("domsg".into(), false.into());
        assert!(session.accept(silent).unwrap().is_none());
        let mut unregistered = envelope(2);
        unregistered.registration_id = Some("unknown".into());
        assert!(session.accept(unregistered).unwrap().is_none());
        while let Ok(frame) = frames.try_recv() {
            assert_ne!(frame.payload["kind"], "radio_message");
        }
        assert!(rx.try_recv().is_err());
        assert!(world.read().await.comms.is_none());
        drop(frames);
        handle_producer_event(
            session.accept(envelope(3)).unwrap().unwrap(),
            &world,
            &stream,
            &tx,
        )
        .await;
        assert_eq!(rx.try_recv().unwrap().text, "Test radio");
        assert_eq!(
            world.read().await.comms.as_ref().unwrap().transcripts.len(),
            1
        );
    }
}
