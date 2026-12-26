use log::{debug, error, info};
use tokio::sync::{broadcast, mpsc};

use kiki_dcs::dcs_lua::{DcsCommand, DcsEvent, DcsLuaClient};

use super::RadioMessage;

pub async fn run_dcs_lua_client(
    shutdown: broadcast::Receiver<()>,
    radio_tx: mpsc::Sender<RadioMessage>,
    command_rx: mpsc::Receiver<DcsCommand>,
    world_model: std::sync::Arc<tokio::sync::RwLock<kiki_api::world_model::WorldModel>>,
    stream_broadcaster: std::sync::Arc<kiki_api::StreamBroadcaster>,
) {
    let (event_tx, event_rx) = mpsc::channel::<DcsEvent>(32);

    let fence = world_model.read().await.context.dispatch_fence.clone();
    let mut client = DcsLuaClient::new(event_tx).with_dispatch_fence(fence);

    let client_task = tokio::spawn(async move {
        if let Err(e) = client.run(shutdown, command_rx).await {
            error!("Client error: {}", e);
        }
    });

    run_lua_events(
        client_task,
        event_rx,
        radio_tx,
        world_model,
        stream_broadcaster,
    )
    .await;
}

async fn run_lua_events(
    client_task: tokio::task::JoinHandle<()>,
    mut event_rx: mpsc::Receiver<DcsEvent>,
    radio_tx: mpsc::Sender<RadioMessage>,
    world_model: std::sync::Arc<tokio::sync::RwLock<kiki_api::world_model::WorldModel>>,
    stream_broadcaster: std::sync::Arc<kiki_api::StreamBroadcaster>,
) {
    while let Some(event) = event_rx.recv().await {
        match event {
            DcsEvent::Producer(event) => {
                handle_producer_event(*event, &world_model, &stream_broadcaster, &radio_tx).await;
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
        }
    }

    // Cleanup joins only the outer task. Preserve the client's original panic.
    if let Err(error) = client_task.await {
        if error.is_panic() {
            std::panic::resume_unwind(error.into_panic());
        }
        panic!("DCS Lua client task failed: {error}");
    }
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
        for id in std::mem::take(&mut model.pending_mission_timer_events) {
            stream_broadcaster.emit_mission_timer_elapsed(&id, &model);
        }
        if let Some(event) = &radio {
            if let Some(record) = model.radio_history.latest() {
                stream_broadcaster.emit_radio(record, &model);
            }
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
mod tests {
    use super::*;
    use kiki_api::{world_model::WorldModel, StreamBroadcaster};
    use kiki_dcs::{
        dcs_bios::DcsControlCatalog,
        producer::{OwnerHandshake, PeerWelcome, ProducerEnvelope, ProducerEvent, ProducerSession},
    };
    use serde_json::json;
    use std::{collections::HashMap, sync::Arc, time::Duration};

    #[tokio::test]
    async fn lua_client_panic_reaches_outer_join_for_cleanup() {
        let (world, stream, _, _) = fixture();
        let (event_tx, event_rx) = mpsc::channel(2);
        let (radio_tx, _radio_rx) = mpsc::channel(1);
        let client = tokio::spawn(async move {
            let _events = event_tx;
            panic!("injected Lua client failure");
        });
        let outer = tokio::spawn(run_lua_events(client, event_rx, radio_tx, world, stream));
        let error = outer.await.expect_err("cleanup must see the client panic");
        assert!(error.is_panic());
        assert_eq!(
            error.into_panic().downcast_ref::<&str>(),
            Some(&"injected Lua client failure")
        );
    }

    #[tokio::test]
    async fn lua_client_clean_exit_joins_successfully() {
        let (world, stream, _, _) = fixture();
        let (event_tx, event_rx) = mpsc::channel(2);
        let (radio_tx, _radio_rx) = mpsc::channel(1);
        let client = tokio::spawn(async move { drop(event_tx) });
        let outer = tokio::spawn(run_lua_events(client, event_rx, radio_tx, world, stream));
        outer.await.expect("clean client shutdown");
    }

    #[tokio::test]
    async fn mission_wide_radio_ledger_and_live_records_survive_seat_change_without_readdressing() {
        let (world, stream, _, mut welcome) = fixture();
        let mut handshake = OwnerHandshake::new();
        welcome.challenge = handshake.hello().challenge.clone();
        welcome.owner_snapshot.as_mut().unwrap().registrations[0].player_epoch = None;
        let mut session = ProducerSession::new(handshake.accept(&welcome).unwrap());
        let (tx, mut rx) = mpsc::channel(8);
        handle_producer_event(ProducerEvent::Connected(welcome), &world, &stream, &tx).await;
        let binding = world.read().await.context.lifecycle.binding();
        let mut frames = stream.subscribe();
        for sequence in 1..=2 {
            if sequence == 2 {
                let mut model = world.write().await;
                model.context.player_changed(Some("rio"));
                model.withdraw_context(false);
            }
            let mut e = envelope(sequence);
            e.player_epoch = None;
            e.game_time = Some(kiki_core::world_model_types::GameTime {
                elapsed_s: 2.0,
                mission_start_s: Some(86399.0),
            });
            let event = session.accept(e.clone()).unwrap().unwrap();
            assert!(session.accept(e).unwrap().is_none());
            // A newer telemetry sample can reach Core while this radio event is in flight.
            world
                .write()
                .await
                .observe_mission_clock(Some(0.0), Some(90.0));
            handle_producer_event(event, &world, &stream, &tx).await;
            let record = loop {
                let frame = frames.recv().await.unwrap();
                if frame.payload["kind"] == "context_event"
                    && frame.payload["event"]["kind"] == "radio"
                {
                    break frame.payload["event"]["record"].clone();
                }
            };
            assert_eq!(record["capture_sequence"], sequence);
            assert_eq!(record["game_time"]["elapsed_s"], 2.0);
            assert!(record["received_at_unix_ms"].is_u64());
            assert_eq!(
                record["mission_id"],
                serde_json::to_value(&binding.mission_id).unwrap()
            );
            assert_eq!(record["association"], "confirmed");
            assert!(record["player_revision"].is_null());
            assert_eq!(record["addressed_to"], "unknown");
            assert_eq!(record["sender"]["communicator_id"], "vaicom:12");
            assert_eq!(record["audio_state"], "not_observed");
            assert!(rx.try_recv().is_ok());
        }
        let mut model = world.write().await;
        let query = kiki_core::transcript::radio::RadioQuery {
            kind: "radio".into(),
            scope: kiki_core::transcript::radio::RadioScope::Current { current: true },
            sender_id: None,
            receiver_id: None,
            after_sequence: None,
            before_sequence: None,
            cursor: None,
        };
        let current = model.context.lifecycle.binding();
        let read = model
            .radio_history
            .history(&current, query.clone(), true, 1)
            .unwrap();
        assert_eq!(read.page.records.len(), 2);
        assert!(read
            .page
            .records
            .iter()
            .all(|r| r.game_time.unwrap().elapsed_s == 2.0));
        let resume = kiki_core::transcript::radio::RadioResume {
            core_instance_id: current.core_instance_id.clone(),
            capture_sequence: read.page.records[1].capture_sequence,
        };
        let resumed = model
            .radio_history
            .replay(&current, Some(resume), None, true, 1)
            .unwrap();
        assert_eq!(resumed.page.records.len(), 1);
        assert_eq!(
            resumed.page.records[0].record_id,
            read.page.records[0].record_id
        );
        assert_ne!(
            read.page.records[0].record_id,
            read.page.records[1].record_id
        );
        assert_eq!(
            read.page.records[0].upstream_event_id,
            read.page.records[1].upstream_event_id
        );
        apply_restart(&mut model);
        let mut old = envelope(3);
        old.player_epoch = None;
        assert!(
            !super::super::context_task::apply_producer_event(
                &mut model,
                session.accept(old).unwrap().unwrap()
            )
            .0
        );
        let next = model.context.lifecycle.binding();
        assert!(model
            .radio_history
            .history(&next, query, true, 2)
            .unwrap()
            .page
            .records
            .is_empty());
    }

    fn apply_restart(model: &mut WorldModel) {
        model.context.end("E1");
        model.context.active("E2", Some("pilot"));
        model.withdraw_context(true);
    }

    #[tokio::test]
    async fn revoked_registration_coverage_survives_healthy_reissue_and_sequence_restart() {
        use kiki_dcs::producer::{OwnerChange, OwnerUpdate};
        let (world, stream, mut session, welcome) = fixture();
        let registration = welcome.owner_snapshot.as_ref().unwrap().registrations[0].clone();
        let (tx, mut rx) = mpsc::channel(8);
        handle_producer_event(ProducerEvent::Connected(welcome), &world, &stream, &tx).await;
        handle_producer_event(
            session.accept(envelope(1)).unwrap().unwrap(),
            &world,
            &stream,
            &tx,
        )
        .await;
        let before = world.read().await.context.lifecycle.binding();
        let revoke = OwnerUpdate {
            protocol: 1,
            owner_control_sequence: 1,
            update: OwnerChange::RegistrationRevoked {
                registration: registration.clone(),
            },
        };
        session.apply(&revoke).unwrap();
        handle_producer_event(ProducerEvent::Updated(revoke), &world, &stream, &tx).await;
        assert!(session.accept(envelope(2)).unwrap().is_none());
        let mut replacement = registration;
        replacement.registration_id = "replacement-radio".into();
        replacement.stream_id = "E1:replacement-radio".into();
        let issued = OwnerUpdate {
            protocol: 1,
            owner_control_sequence: 2,
            update: OwnerChange::RegistrationIssued {
                registration: replacement.clone(),
            },
        };
        session.apply(&issued).unwrap();
        handle_producer_event(ProducerEvent::Updated(issued), &world, &stream, &tx).await;
        let mut fresh = envelope(1);
        fresh.registration_id = Some(replacement.registration_id);
        fresh.stream_id = replacement.stream_id;
        handle_producer_event(
            session.accept(fresh).unwrap().unwrap(),
            &world,
            &stream,
            &tx,
        )
        .await;
        assert!(rx.try_recv().is_ok());
        assert!(rx.try_recv().is_ok());
        let model = world.read().await;
        assert_eq!(model.context.lifecycle.binding(), before);
        assert!(!model.sources[kiki_api::world_model::SOURCE_VAICOM_EVENTS].realtime_stale());
        let read = model
            .radio_history
            .replay(&before, None, None, true, 1)
            .unwrap();
        assert_eq!(read.page.records.len(), 2);
        assert!(read
            .page
            .coverage
            .iter()
            .any(|flag| flag == "capture_incomplete"));
    }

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
        let stream = StreamBroadcaster::new(Box::new(DcsControlCatalog::new(HashMap::new())));
        (world, stream, session, welcome)
    }
    fn envelope(sequence: u64) -> ProducerEnvelope {
        serde_json::from_value(json!({"protocol":1,"producer_id":"vaicom","epoch":"E1","stream_id":"E1:radio","sequence":sequence,"player_epoch":"pilot","frame_id":null,"kind":"radio","registration_id":"radio-registration","payload":{"domsg":true,"text":"Test radio","pMsgSender":{"id_":12},"pMsgReceiver":{"id_":34},"eventid":7,"eventkey":"test","fsm":"start"}})).unwrap()
    }

    #[tokio::test]
    async fn recovery_triggering_radio_preserves_uninterrupted_mixed_fifo() {
        use kiki_core::transcript::{TranscriptCategory, TranscriptEntry};
        let (world, _, mut session, welcome) = fixture();
        let mut model = world.write().await;
        super::super::context_task::apply_producer_event(
            &mut model,
            ProducerEvent::Connected(welcome.clone()),
        );
        for sequence in 1..=500 {
            let mut input = envelope(sequence);
            input.payload["text"] = json!(format!("radio-{sequence}"));
            let event = session.accept(input).unwrap().unwrap();
            super::super::context_task::apply_producer_event(&mut model, event);
        }
        model
            .comms
            .as_mut()
            .unwrap()
            .transcripts
            .push(TranscriptEntry {
                text: "later admitted Rio with a prelock timestamp".into(),
                speaker: Some("Rio".into()),
                category: TranscriptCategory::Rio,
                timestamp: 0,
                is_final: Some(true),
                confidence: None,
                recipient_class: None,
                session_id: None,
                intent_id: None,
            });
        let mut uninterrupted = model.clone();
        for sequence in 501..=503 {
            super::super::context_task::apply_producer_event(&mut model, ProducerEvent::Lost);
            super::super::context_task::apply_producer_event(
                &mut model,
                ProducerEvent::Connected(welcome.clone()),
            );
            assert!(model.comms.is_none());
            let event = session.accept(envelope(sequence)).unwrap().unwrap();
            super::super::context_task::apply_producer_event(&mut uninterrupted, event.clone());
            super::super::context_task::apply_producer_event(&mut model, event);
            let entries = |model: &WorldModel| {
                let mut entries =
                    serde_json::to_value(model.comms.as_ref().unwrap().transcripts.entries())
                        .unwrap();
                // Each reducer samples its own clock only for the new append.
                for entry in entries
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .rev()
                    .take((sequence - 500) as usize)
                {
                    entry["timestamp"] = json!(0);
                }
                entries
            };
            let actual = entries(&model);
            let expected = entries(&uninterrupted);
            assert_eq!(
                actual.as_array().unwrap().len(),
                expected.as_array().unwrap().len()
            );
            for (index, (actual, expected)) in actual
                .as_array()
                .unwrap()
                .iter()
                .zip(expected.as_array().unwrap())
                .enumerate()
            {
                assert_eq!(actual, expected, "FIFO slot {index}, capture {sequence}");
            }
        }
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
        let record = model.radio_history.latest().unwrap();
        assert_eq!(record.text.as_deref(), Some("Test radio"));
        assert_eq!(record.upstream_event_id.as_deref(), Some("7"));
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
