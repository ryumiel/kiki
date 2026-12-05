use std::sync::OnceLock;

use kiki_dcs::producer::{
    encode_frame, parse_message, BridgeMessage, CapturePayload, FrameDecoder, OwnerChange,
    OwnerHandshake, OwnerPhase, OwnerSnapshot, OwnerUpdate, PeerHello, PeerQueue, PeerRole,
    PeerWelcome, ProducerEnvelope, ProducerEvent, ProducerKind, ProducerSession, Registration,
    MAX_FRAME_BYTES, MAX_QUEUE_BYTES, MAX_REGISTRATIONS, MAX_SEQUENCE,
};
use kiki_dcs::DcsError;
use serde_json::{json, Value};

fn registration() -> Registration {
    Registration {
        registration_id: "test-registration".into(),
        producer_id: "test-panel".into(),
        stream_id: "test-stream".into(),
        epoch: "test-occurrence".into(),
        player_epoch: Some("test-player".into()),
    }
}

fn envelope() -> ProducerEnvelope {
    ProducerEnvelope {
        game_time: None,
        protocol: 1,
        producer_id: "test-panel".into(),
        epoch: Some("test-occurrence".into()),
        stream_id: "test-stream".into(),
        sequence: 0,
        player_epoch: Some("test-player".into()),
        frame_id: None,
        kind: ProducerKind::Radio,
        payload: json!({"text": "test"}).as_object().unwrap().clone(),
        registration_id: Some("test-registration".into()),
    }
}

#[test]
fn capture_time_preserves_zero_start_and_legacy_captures() {
    let mut value = serde_json::to_value(envelope()).unwrap();
    let decode = |v: &Value| serde_json::from_value::<ProducerEnvelope>(v.clone());
    assert!(decode(&value).unwrap().game_time.is_none());
    value["game_time"] = json!({"elapsed_s": 0});
    let time = decode(&value).unwrap().game_time.unwrap();
    assert_eq!(time.elapsed_s, 0.0);
    assert!(time.mission_start_s.is_none());
    value["game_time"] = json!({"elapsed_s": 2, "mission_start_s": 86399});
    let time = decode(&value).unwrap().game_time.unwrap();
    assert_eq!(time.elapsed_s, 2.0);
    assert_eq!(time.mission_start_s, Some(86399.0));
    for bad in [
        json!(null),
        json!({"elapsed_s": -1}),
        json!({"mission_start_s": 2}),
    ] {
        value["game_time"] = bad;
        assert!(decode(&value).is_err());
    }
}

fn welcome(handshake: &OwnerHandshake, registrations: Vec<Registration>) -> PeerWelcome {
    PeerWelcome {
        protocol: 1,
        challenge: handshake.hello().challenge.clone(),
        registration_id: "test-core-peer".into(),
        phase: OwnerPhase::Active,
        epoch: Some("test-occurrence".into()),
        player_epoch: Some("test-player".into()),
        lifecycle_sequence: 1,
        owner_snapshot: Some(OwnerSnapshot {
            owner_control_sequence: 0,
            epoch: Some("test-occurrence".into()),
            player_epoch: Some("test-player".into()),
            registrations,
        }),
    }
}

fn session_for(item: Registration) -> ProducerSession {
    let mut handshake = OwnerHandshake::new();
    ProducerSession::new(handshake.accept(&welcome(&handshake, vec![item])).unwrap())
}

fn radio_capture() -> ProducerEnvelope {
    let mut value = envelope();
    value.payload = json!({"domsg":true,"eventid":42,"text":"capture"})
        .as_object()
        .unwrap()
        .clone();
    value
}

fn reference_capture(sequence: u64) -> ProducerEnvelope {
    let mut capture = envelope();
    capture.producer_id = "kiki_export".into();
    capture.kind = ProducerKind::References;
    capture.sequence = sequence;
    capture.payload = json!({"source":"ownship_route","available":true,"omitted_count":0,
        "limitations":[],"references":[{"id":"route:1","label":"WAY PT 1","kind":"waypoint",
        "meaning":"planned_location","position":{"latitude_deg":36.2,"longitude_deg":-115.0,"altitude_m":null}}]})
        .as_object().unwrap().clone();
    capture
}

#[test]
fn f14_mission_plan_requires_registered_panel_and_replaces_only_with_newer_valid_capture() {
    let native = include_str!("../../../contracts/fixtures/f14-elvis54-panel-plan.json");
    assert!(native.len() < MAX_FRAME_BYTES);
    let native_value: Value = serde_json::from_str(native).unwrap();
    assert!(schema().is_valid(&native_value));
    assert!(matches!(
        parse_message(native.as_bytes()).unwrap(),
        BridgeMessage::Envelope(_)
    ));
    let mut issued = registration();
    issued.producer_id = "kiki_panel_state".into();
    let mut session = session_for(issued.clone());
    let mut capture = envelope();
    capture.producer_id = issued.producer_id.clone();
    capture.kind = ProducerKind::References;
    capture.sequence = 4;
    capture.payload = json!({"source":"f14_mission_plan","available":true,
        "unknown_slots":["HB"],"slots":[{"slot":"FP","latitude_deg":41.0,"longitude_deg":40.0,
        "provenance":{"kind":"named","text_comment":"FP"}}]})
    .as_object()
    .unwrap()
    .clone();
    let wire = serde_json::to_value(&capture).unwrap();
    assert!(schema().is_valid(&wire), "schema rejected {wire}");
    assert!(matches!(
        parse_message(&serde_json::to_vec(&capture).unwrap()).unwrap(),
        BridgeMessage::Envelope(_)
    ));
    assert!(matches!(
        session.accept(capture.clone()).unwrap(),
        Some(ProducerEvent::Capture {
            payload: CapturePayload::F14MissionPlan(_),
            ..
        })
    ));
    let mut older = capture.clone();
    older.sequence = 3;
    assert!(matches!(
        session.accept(older).unwrap(),
        Some(ProducerEvent::Capture {
            payload: CapturePayload::SequenceOnly,
            ..
        })
    ));
    let mut wrong = capture.clone();
    wrong.sequence = 5;
    wrong.producer_id = "kiki_export".into();
    assert!(wrong.validate().is_err());
    let mut invalid = capture.clone();
    invalid.sequence = 5;
    invalid.payload["slots"][0]["latitude_deg"] = json!(91);
    assert!(session.accept(invalid).is_err());
    let mut unavailable = capture;
    unavailable.sequence = 5;
    unavailable.payload = json!({"source":"f14_mission_plan","available":false,
        "slots":[],"unknown_slots":[]})
    .as_object()
    .unwrap()
    .clone();
    assert!(
        matches!(session.accept(unavailable).unwrap(), Some(ProducerEvent::Capture {
        payload: CapturePayload::F14MissionPlan(plan), ..
    }) if !plan.available)
    );
}

#[test]
fn native_json_reference_publications_pass_strict_wire_and_authority_admission() {
    // Produced by lifecycle.lua's real Export/panel serializers with DCS JSON.lua.
    // Synthetic coordinates; this is codec interoperability, not native mapping proof.
    let lines = include_str!("fixtures/navigation-publications.jsonl");
    let mut sources = Vec::new();
    for line in lines.lines() {
        let BridgeMessage::Envelope(capture) = parse_message(line.as_bytes()).unwrap() else {
            panic!("expected reference envelope");
        };
        let registration = Registration {
            registration_id: capture.registration_id.clone().unwrap(),
            producer_id: capture.producer_id.clone(),
            stream_id: capture.stream_id.clone(),
            epoch: capture.epoch.clone().unwrap(),
            player_epoch: capture.player_epoch.clone(),
        };
        let mut handshake = OwnerHandshake::new();
        let mut owner = welcome(&handshake, vec![registration]);
        owner.epoch.clone_from(&capture.epoch);
        owner.player_epoch.clone_from(&capture.player_epoch);
        let snapshot = owner.owner_snapshot.as_mut().unwrap();
        snapshot.epoch.clone_from(&capture.epoch);
        snapshot.player_epoch.clone_from(&capture.player_epoch);
        let mut session = ProducerSession::new(handshake.accept(&owner).unwrap());
        let Some(ProducerEvent::Capture {
            payload: CapturePayload::References(publication),
            ..
        }) = session.accept(capture).unwrap()
        else {
            panic!("native reference publication was not admitted");
        };
        assert_eq!(publication.available, !publication.references.is_empty());
        for row in &publication.references {
            assert_eq!(row.position.altitude_m, None);
        }
        sources.push(publication.source.id());
    }
    assert_eq!(
        sources,
        [
            "ownship_route",
            "own_coalition_bullseye",
            "terrain_airfield"
        ]
    );
}

#[test]
fn references_reject_old_commits_revocation_and_invalid_source_coordinates() {
    let mut issued = registration();
    issued.producer_id = "kiki_export".into();
    let mut session = session_for(issued.clone());
    assert!(matches!(
        session.accept(reference_capture(3)).unwrap(),
        Some(ProducerEvent::Capture {
            payload: CapturePayload::References(_),
            ..
        })
    ));
    assert!(matches!(
        session.accept(reference_capture(2)).unwrap(),
        Some(ProducerEvent::Capture {
            payload: CapturePayload::SequenceOnly,
            ..
        })
    ));
    let mut invalid = reference_capture(4);
    invalid.payload["references"][0]["position"]["latitude_deg"] = 91.into();
    assert!(session.accept(invalid).is_err());
    let mut invalid = reference_capture(5);
    invalid.payload["references"][0]["kind"] = "bullseye".into();
    assert!(session.accept(invalid).is_err());
    let mut invalid = reference_capture(6);
    invalid.payload["references"][0]["position"]
        .as_object_mut()
        .unwrap()
        .remove("altitude_m");
    assert!(session.accept(invalid).is_err());
    let mut invalid = reference_capture(7);
    invalid.payload.insert("extra".into(), true.into());
    assert!(session.accept(invalid).is_err());
    session
        .apply(&OwnerUpdate {
            protocol: 1,
            owner_control_sequence: 1,
            update: OwnerChange::RegistrationRevoked {
                registration: issued,
            },
        })
        .unwrap();
    assert!(session.accept(reference_capture(8)).unwrap().is_none());
}

#[test]
fn reference_omission_counter_preserves_raw_json_integer_rules() {
    let raw = serde_json::to_string(&reference_capture(1)).unwrap();
    for counter in ["1.0", "1e0", "9007199254740991"] {
        let input = raw.replace(
            "\"omitted_count\":0",
            &format!("\"omitted_count\":{counter}"),
        );
        assert!(parse_message(input.as_bytes()).is_ok(), "{counter}");
    }
    for counter in [
        "1.00000000000000000000000000001",
        "9007199254740991.1",
        "1e-100",
        "-1",
        "true",
        "\"1\"",
    ] {
        let input = raw.replace(
            "\"omitted_count\":0",
            &format!("\"omitted_count\":{counter}"),
        );
        assert!(parse_message(input.as_bytes()).is_err(), "{counter}");
    }
}

fn chunk_capture(first: u64, cid: u32, frame: &str) -> ProducerEnvelope {
    let mut value = envelope();
    value.kind = ProducerKind::State;
    value.frame_id = Some(frame.into());
    value.sequence = first + u64::from(cid - 1);
    value.payload = json!({"cid":cid,"theatre":frame})
        .as_object()
        .unwrap()
        .clone();
    value
}

#[test]
fn rejected_frames_do_not_consume_sequences_or_create_gaps() {
    let mut session = session_for(registration());
    let mut radio = radio_capture();
    radio.sequence = 41;
    assert!(session.accept(radio.clone()).unwrap().is_some());

    let mut silent = radio.clone();
    silent.sequence = 50;
    silent.payload.insert("domsg".into(), false.into());
    assert!(session.accept(silent).unwrap().is_none());
    let mut malformed = radio.clone();
    malformed.sequence = 60;
    malformed.payload.insert("eventid".into(), "invalid".into());
    assert!(session.accept(malformed).is_err());

    radio.sequence = 42;
    assert!(session.accept(radio.clone()).unwrap().is_some());
    assert!(session.accept(radio).unwrap().is_none());
    assert!(!session.capture_incomplete());
}

#[test]
fn delayed_export_capture_proves_a_sequence_without_replacing_the_latest_sample() {
    let mut registration = registration();
    registration.producer_id = "kiki_export".into();
    let mut session = session_for(registration);
    let mut sample = envelope();
    sample.producer_id = "kiki_export".into();
    sample.kind = ProducerKind::State;
    sample.frame_id = Some("sample".into());
    sample.payload = json!({"indicated_airspeed_kt": 130.0})
        .as_object()
        .unwrap()
        .clone();
    for sequence in [1, 3] {
        sample.sequence = sequence;
        assert!(matches!(
            session.accept(sample.clone()).unwrap(),
            Some(ProducerEvent::Capture {
                payload: CapturePayload::Telemetry(_),
                ..
            })
        ));
    }
    sample.sequence = 2;
    assert!(matches!(
        session.accept(sample.clone()).unwrap(),
        Some(ProducerEvent::Capture {
            payload: CapturePayload::SequenceOnly,
            ..
        })
    ));
    assert!(!session.capture_incomplete());
    assert!(session.accept(sample).unwrap().is_none());
}

#[test]
fn captures_deduplicate_sequences_not_repeated_native_event_ids() {
    let mut session = session_for(registration());
    let mut radio = radio_capture();
    assert!(session.accept(radio.clone()).unwrap().is_some());
    assert!(session.accept(radio.clone()).unwrap().is_none());
    radio.sequence = 3;
    assert!(session.accept(radio.clone()).unwrap().is_some());
    assert!(session.capture_incomplete());
    radio.sequence = 2;
    assert!(session.accept(radio.clone()).unwrap().is_some());
    assert!(session.accept(radio.clone()).unwrap().is_none());
    radio.sequence = 1026;
    assert!(session.accept(radio.clone()).unwrap().is_some());
    radio.sequence = 1;
    assert!(session.accept(radio).unwrap().is_none());
    assert!(session.capture_incomplete());
}

#[test]
fn a_new_registration_can_reuse_a_requested_stream_without_reopening_the_old_one() {
    let mut session = session_for(registration());
    assert!(session.accept(radio_capture()).unwrap().is_some());
    session
        .apply(&OwnerUpdate {
            protocol: 1,
            owner_control_sequence: 1,
            update: OwnerChange::RegistrationRevoked {
                registration: registration(),
            },
        })
        .unwrap();
    let mut replacement = registration();
    replacement.registration_id = "replacement".into();
    session
        .apply(&OwnerUpdate {
            protocol: 1,
            owner_control_sequence: 2,
            update: OwnerChange::RegistrationIssued {
                registration: replacement,
            },
        })
        .unwrap();
    assert!(session.accept(radio_capture()).unwrap().is_none());
    let mut new_capture = radio_capture();
    new_capture.registration_id = Some("replacement".into());
    assert!(session.accept(new_capture).unwrap().is_some());
}

#[test]
fn reconnect_restores_only_snapshot_authority_and_preserves_capture_deduplication() {
    let mut session = session_for(registration());
    assert!(session.accept(radio_capture()).unwrap().is_some());
    session.invalidate();
    assert!(session.accept(radio_capture()).is_err());
    let mut handshake = OwnerHandshake::new();
    session = session.rebind(
        handshake
            .accept(&welcome(&handshake, vec![registration()]))
            .unwrap(),
    );
    assert!(session.accept(radio_capture()).unwrap().is_none());
    let mut next = radio_capture();
    next.sequence = 1;
    assert!(session.accept(next).unwrap().is_some());
    session.invalidate();
    let mut handshake = OwnerHandshake::new();
    session = session.rebind(handshake.accept(&welcome(&handshake, vec![])).unwrap());
    assert!(session.accept(radio_capture()).unwrap().is_none());
}

#[test]
fn mission_radio_survives_observed_player_change_with_explicit_unknown_seat() {
    let mut item = registration();
    item.player_epoch = None;
    let mut session = session_for(item);
    let mut radio = radio_capture();
    radio.player_epoch = None;
    assert!(session.accept(radio.clone()).unwrap().is_some());
    session
        .apply(&OwnerUpdate {
            protocol: 1,
            owner_control_sequence: 1,
            update: OwnerChange::PlayerBindingChanged {
                epoch: "test-occurrence".into(),
                player_epoch: Some("new-seat".into()),
            },
        })
        .unwrap();
    radio.sequence = 1;
    let Some(ProducerEvent::Capture {
        envelope,
        payload: CapturePayload::Radio(_),
    }) = session.accept(radio).unwrap()
    else {
        panic!("mission radio was lost on player change")
    };
    assert_eq!(envelope.epoch.as_deref(), Some("test-occurrence"));
    assert_eq!(envelope.player_epoch, None);
}

#[test]
fn chunk_assembly_never_joins_old_and_new_or_conflicting_frames() {
    let mut session = session_for(registration());
    assert!(matches!(
        session.accept(chunk_capture(1, 1, "old")).unwrap(),
        Some(ProducerEvent::Capture {
            payload: CapturePayload::StateChunk,
            ..
        })
    ));
    assert!(matches!(
        session.accept(chunk_capture(12, 1, "new")).unwrap(),
        Some(ProducerEvent::Capture {
            payload: CapturePayload::StateChunk,
            ..
        })
    ));
    for cid in 2..=11 {
        assert!(matches!(
            session.accept(chunk_capture(1, cid, "old")).unwrap(),
            Some(ProducerEvent::Capture {
                payload: CapturePayload::SequenceOnly,
                ..
            })
        ));
    }
    for cid in 2..11 {
        assert!(matches!(
            session.accept(chunk_capture(12, cid, "new")).unwrap(),
            Some(ProducerEvent::Capture {
                payload: CapturePayload::StateChunk,
                ..
            })
        ));
    }
    let Some(ProducerEvent::Capture {
        payload: CapturePayload::State { state, .. },
        ..
    }) = session.accept(chunk_capture(12, 11, "new")).unwrap()
    else {
        panic!("new frame not assembled")
    };
    assert_eq!(state.theatre(), Some("new"));
    assert!(session.capture_incomplete());

    let mut session = session_for(registration());
    session.accept(chunk_capture(1, 1, "A")).unwrap();
    session.accept(chunk_capture(1, 2, "B")).unwrap();
    for cid in 3..=11 {
        assert!(session
            .accept(chunk_capture(1, cid, "A"))
            .unwrap()
            .is_none());
    }
    assert!(session.capture_incomplete());
}

#[test]
fn normalized_recipient_text_completes_repeated_state_without_relaxing_utf8() {
    let mut session = session_for(registration());
    for first in [1, 12, 23] {
        for cid in 1..=11 {
            let mut capture = chunk_capture(first, cid, &format!("frame-{first}"));
            if cid == 5 {
                capture.payload.insert(
                    "availablerecipients".into(),
                    json!({"ATC": [{"id_": 42, "fullname": "Synthetic\u{fffd}"}]}),
                );
            }
            let bytes = serde_json::to_vec(&capture).unwrap();
            if cid == 5 {
                let at = bytes
                    .windows(3)
                    .position(|w| w == [0xef, 0xbf, 0xbd])
                    .unwrap();
                let mut invalid = bytes.clone();
                invalid.splice(at..at + 3, [0xe9]);
                assert!(
                    parse_message(&invalid).is_err(),
                    "malformed native bytes admitted"
                );
            }
            let BridgeMessage::Envelope(decoded) = parse_message(&bytes).unwrap() else {
                panic!("state envelope expected")
            };
            let event = session.accept(decoded).unwrap();
            if cid < 11 {
                assert!(
                    matches!(
                        event,
                        Some(ProducerEvent::Capture {
                            payload: CapturePayload::StateChunk,
                            ..
                        })
                    ),
                    "expected partial chunk receipt"
                );
            } else {
                let Some(ProducerEvent::Capture {
                    payload: CapturePayload::State { state, .. },
                    ..
                }) = event
                else {
                    panic!("recipient-bearing state not completed")
                };
                let recipients = state.chunk5.unwrap().availablerecipients.unwrap();
                assert_eq!(recipients["ATC"][0].id, 42);
                assert_eq!(
                    recipients["ATC"][0].fullname.as_deref(),
                    Some("Synthetic\u{fffd}")
                );
            }
        }
    }
    assert!(!session.capture_incomplete());
}

#[test]
fn inconsistent_chunk_clock_does_not_change_frame_content_or_invent_time() {
    use kiki_core::world_model_types::GameTime;
    let captured = GameTime {
        elapsed_s: 2.0,
        mission_start_s: Some(86_399.0),
    };
    let elapsed_only = GameTime {
        mission_start_s: None,
        ..captured
    };
    let different = GameTime {
        elapsed_s: 3.0,
        ..captured
    };
    for (outlier, expected) in [
        (Some(captured), Some(captured)),
        (Some(elapsed_only), Some(elapsed_only)),
        (Some(different), None),
        (None, None),
    ] {
        let mut session = session_for(registration());
        for cid in 1..=11 {
            let mut chunk = chunk_capture(1, cid, "A");
            chunk.game_time = if cid == 5 { outlier } else { Some(captured) };
            let event = session.accept(chunk).unwrap().unwrap();
            if cid == 11 {
                let ProducerEvent::Capture {
                    payload: CapturePayload::State { state, game_time },
                    envelope,
                } = event
                else {
                    panic!("missing complete frame");
                };
                assert_eq!(state.theatre(), Some("A"));
                assert_eq!(envelope.game_time, Some(captured));
                assert_eq!(game_time, expected);
            }
        }
    }
}

#[test]
fn a_seat_change_discards_even_an_unbound_registrations_partial_frame() {
    let mut registration = registration();
    registration.player_epoch = None;
    let mut session = session_for(registration);
    let chunk = |cid| {
        let mut e = chunk_capture(1, cid, "unbound");
        e.player_epoch = None;
        e
    };
    assert!(session.accept(chunk(1)).unwrap().is_some());
    session
        .apply(&OwnerUpdate {
            protocol: 1,
            owner_control_sequence: 1,
            update: OwnerChange::PlayerBindingChanged {
                epoch: "test-occurrence".into(),
                player_epoch: Some("next-seat".into()),
            },
        })
        .unwrap();
    for cid in 2..=11 {
        assert!(session.accept(chunk(cid)).unwrap().is_none());
    }
    assert!(session.capture_incomplete());
}

#[test]
fn malformed_chunk_does_not_complete_and_revocation_discards_partial_frames() {
    let mut session = session_for(registration());
    let mut invalid = chunk_capture(1, 2, "A");
    invalid
        .payload
        .insert("airborne".into(), json!("invalid boolean"));
    assert!(session.accept(invalid).is_err());
    session.accept(chunk_capture(12, 1, "B")).unwrap();
    session
        .apply(&OwnerUpdate {
            protocol: 1,
            owner_control_sequence: 1,
            update: OwnerChange::RegistrationRevoked {
                registration: registration(),
            },
        })
        .unwrap();
    for cid in 2..=11 {
        assert!(session
            .accept(chunk_capture(12, cid, "B"))
            .unwrap()
            .is_none());
    }
    assert!(session.capture_incomplete());
}

#[test]
fn observed_owner_end_withdraws_all_prior_capture_authority() {
    let mut item = registration();
    item.producer_id = "kiki_export".into();
    let mut session = session_for(item);
    let mut end = envelope();
    end.producer_id = "kiki_export".into();
    end.kind = ProducerKind::Lifecycle;
    end.payload = json!({"phase":"ended","lifecycle_sequence":2})
        .as_object()
        .unwrap()
        .clone();
    assert!(matches!(
        session.accept(end.clone()).unwrap(),
        Some(ProducerEvent::Lifecycle(_))
    ));
    assert!(session.accept(end).unwrap().is_none());
    let mut stale = radio_capture();
    stale.producer_id = "kiki_export".into();
    assert!(session.accept(stale).unwrap().is_none());
}

#[test]
fn tagged_adapter_events_cannot_be_injected_through_legacy_json() {
    assert!(serde_json::from_value::<kiki_dcs::dcs_lua::DcsEvent>(
        json!({"type":"producer","protocol":1,"payload":{}})
    )
    .is_err());
}

// This probe connects to a local Windows DCS instance.
#[cfg(windows)]
#[tokio::test]
#[ignore = "Manual: patched DCS mission required; set KIKI_DCS_LIVE_TEST=1"]
async fn live_observed_producer_smoke() {
    use kiki_dcs::dcs_lua::{DcsEvent, DcsLuaClient};
    use std::time::Duration;
    use tokio::sync::{broadcast, mpsc};
    assert_eq!(
        std::env::var("KIKI_DCS_LIVE_TEST").as_deref(),
        Ok("1"),
        "Explicit live-test opt-in required"
    );
    let seconds = std::env::var("KIKI_DCS_LIVE_SECONDS")
        .map(|value| value.parse::<u64>().expect("Live duration must be seconds"))
        .unwrap_or(5);
    assert!(
        (1..=120).contains(&seconds),
        "Live duration must be 1..=120 seconds"
    );
    let (events_tx, mut events) = mpsc::channel(64);
    let (shutdown_tx, shutdown) = broadcast::channel(1);
    let (_commands_tx, commands) = mpsc::channel(1);
    let mut client = DcsLuaClient::new(events_tx);
    let task = tokio::spawn(async move { client.run(shutdown, commands).await });
    let requester = kiki_dcs::vaicom::VaicomClient::new().await.unwrap();
    let deadline = tokio::time::sleep(Duration::from_secs(seconds));
    tokio::pin!(deadline);
    let mut refresh = tokio::time::interval(Duration::from_millis(500));
    let (mut welcomed, mut telemetry, mut state, mut radio, mut gaps) = (0, 0, 0, 0, 0);
    let record_ownship = std::env::var("KIKI_DCS_OWNSHIP_CAPTURE").as_deref() == Ok("1");
    let mut last_ownship = std::time::Instant::now() - Duration::from_secs(1);
    loop {
        tokio::select! {
            _ = &mut deadline => break,
            _ = refresh.tick() => { requester.send_request_update().await.unwrap(); }
            event = events.recv() => {
                let Some(event) = event else { break; };
                if let DcsEvent::Producer(event) = event {
                    let ProducerEvent::Timed { event, .. } = *event else { panic!("missing receipt time") };
                    match *event {
                        ProducerEvent::Connected(welcome) => {
                            if welcome.phase == OwnerPhase::Active {
                                welcomed += 1;
                                println!("observed_session={} registrations={}",
                                    welcome.epoch.as_deref().unwrap_or("unknown"),
                                    welcome.owner_snapshot.as_ref().map_or(0, |s| s.registrations.len()));
                            }
                        }
                        ProducerEvent::Capture { envelope, payload } => match payload {
                            CapturePayload::Telemetry(payload) => {
                                telemetry += 1;
                                if record_ownship && last_ownship.elapsed() >= Duration::from_secs(1) {
                                    last_ownship = std::time::Instant::now();
                                    let snapshot = kiki_dcs::dcs_lua::lua_payload_to_snapshot(&payload);
                                    println!("ownship {}", serde_json::json!({
                                        "epoch": envelope.epoch,
                                        "player_epoch": envelope.player_epoch,
                                        "frame_id": envelope.frame_id,
                                        "model_time_s": payload.model_time_s,
                                        "magnetic_yaw_rad": payload.magnetic_yaw_rad,
                                        "magnetic_heading_deg": snapshot.magnetic_heading_deg,
                                        "position": snapshot.ownship_position
                                    }));
                                }
                            },
                            CapturePayload::State { .. } => state += 1,
                            CapturePayload::References(_) | CapturePayload::F14MissionPlan(_) | CapturePayload::SequenceOnly | CapturePayload::StateChunk => {},
                            CapturePayload::Radio(_) => {
                                radio += 1;
                                if radio == 1 {
                                    println!("First typed radio capture validated");
                                }
                            }
                        },
                        ProducerEvent::CoverageIncomplete { .. } | ProducerEvent::Lost => gaps += 1,
                        _ => {}
                    }
                }
            }
        }
    }
    let _ = shutdown_tx.send(());
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    println!(
        "validated captures: telemetry={telemetry} state={state} radio={radio} gaps_or_loss={gaps}"
    );
    assert!(
        welcomed > 0,
        "No active owner welcome; verify the patched Export bridge"
    );
    assert!(telemetry > 0, "No typed Export telemetry capture");
    assert!(
        state > 0,
        "No complete registered panel frame; verify cockpit initialization/export permission"
    );
}

fn schema() -> &'static jsonschema::JSONSchema {
    static SCHEMA: OnceLock<jsonschema::JSONSchema> = OnceLock::new();
    SCHEMA.get_or_init(|| {
        let value: Value =
            serde_json::from_str(include_str!("../../../contracts/dcs-producer.schema.json"))
                .unwrap();
        jsonschema::JSONSchema::options()
            .with_document(
                "urn:kiki:context".into(),
                serde_json::from_str(include_str!("../../../contracts/context.schema.json"))
                    .unwrap(),
            )
            .with_format("kiki-context-identifier", |text| {
                !text.is_empty() && text.len() <= 128
            })
            .with_draft(jsonschema::Draft::Draft7)
            .with_format("kiki-dcs-identifier", |value: &str| {
                !value.is_empty() && value.len() <= 128
            })
            .should_validate_formats(true)
            .compile(&value)
            .unwrap()
    })
}

fn wire_accepts(value: &Value) -> bool {
    parse_message(&serde_json::to_vec(value).unwrap()).is_ok()
}

#[test]
fn raw_integer_number_spellings_match_the_schema_across_bridge_shapes() {
    let handshake = OwnerHandshake::new();
    let update = json!({"protocol":1,"owner_control_sequence":1,
        "update":{"kind":"registration_revoked","registration":registration()}});
    let lifecycle = json!({"protocol":1,"producer_id":"kiki_export","epoch":null,
        "stream_id":"export","sequence":0,"player_epoch":null,"frame_id":null,
        "kind":"lifecycle","payload":{"phase":"active","lifecycle_sequence":1}});
    let cases = [
        (
            serde_json::to_value(handshake.hello()).unwrap(),
            "protocol",
            "1",
        ),
        (
            serde_json::to_value(welcome(&handshake, vec![])).unwrap(),
            "protocol",
            "1",
        ),
        (serde_json::to_value(envelope()).unwrap(), "protocol", "1"),
        (update.clone(), "protocol", "1"),
        (serde_json::to_value(envelope()).unwrap(), "sequence", "0"),
        (update, "owner_control_sequence", "1"),
        (
            serde_json::to_value(welcome(&handshake, vec![])).unwrap(),
            "owner_control_sequence",
            "0",
        ),
        (
            serde_json::to_value(welcome(&handshake, vec![])).unwrap(),
            "lifecycle_sequence",
            "1",
        ),
        (lifecycle, "lifecycle_sequence", "1"),
    ];
    for (value, field, original) in cases {
        let canonical = serde_json::to_string(&value).unwrap();
        let marker = format!("\"{field}\":{original}");
        assert!(canonical.contains(&marker), "missing test field {marker}");
        for number in ["1.0", "1e0", "1E+0", "10e-1"] {
            let raw = canonical.replacen(&marker, &format!("\"{field}\":{number}"), 1);
            let decoded: Value = serde_json::from_str(&raw).unwrap();
            assert!(schema().is_valid(&decoded), "schema rejected {raw}");
            assert!(
                parse_message(raw.as_bytes()).is_ok(),
                "codec rejected {raw}"
            );
        }
    }
}

#[test]
fn raw_counter_spellings_preserve_safe_bounds_and_reject_other_types() {
    let canonical = serde_json::to_string(&envelope()).unwrap();
    let raw =
        |number: &str| canonical.replacen("\"sequence\":0", &format!("\"sequence\":{number}"), 1);
    for number in [
        "0.0",
        "0e0",
        "9007199254740991",
        "9007199254740991.0",
        "9.007199254740991e15",
    ] {
        let bytes = raw(number);
        let value: Value = serde_json::from_str(&bytes).unwrap();
        assert!(schema().is_valid(&value), "schema rejected {number}");
        let BridgeMessage::Envelope(decoded) = parse_message(bytes.as_bytes()).unwrap() else {
            panic!("expected capture envelope");
        };
        assert_eq!(
            decoded.sequence,
            if number.starts_with('0') {
                0
            } else {
                MAX_SEQUENCE
            },
            "{number}"
        );
        let lifecycle = format!(
            r#"{{"protocol":1,"producer_id":"kiki_export","epoch":null,"stream_id":"export","sequence":0,"player_epoch":null,"frame_id":null,"kind":"lifecycle","payload":{{"phase":"active","lifecycle_sequence":{number}}}}}"#
        );
        let BridgeMessage::Envelope(decoded) = parse_message(lifecycle.as_bytes()).unwrap() else {
            panic!("expected lifecycle envelope");
        };
        assert_eq!(
            decoded.payload["lifecycle_sequence"].as_u64(),
            Some(if number.starts_with('0') {
                0
            } else {
                MAX_SEQUENCE
            }),
            "nested {number}"
        );
    }
    for number in [
        "1.5",
        "15e-1",
        "-1.0",
        "9007199254740992.0",
        "9.007199254740992e15",
        "18446744073709551615",
        "true",
        "\"1\"",
        "null",
        "{}",
        "[]",
    ] {
        let bytes = raw(number);
        let value: Value = serde_json::from_str(&bytes).unwrap();
        assert!(!schema().is_valid(&value), "schema accepted {number}");
        assert!(
            parse_message(bytes.as_bytes()).is_err(),
            "codec accepted {number}"
        );
    }
}

#[test]
fn raw_integer_precision_is_checked_without_a_rounded_value_oracle() {
    let handshake = OwnerHandshake::new();
    let update = json!({"protocol":1,"owner_control_sequence":1,
        "update":{"kind":"registration_revoked","registration":registration()}});
    let lifecycle = json!({"protocol":1,"producer_id":"kiki_export","epoch":null,
        "stream_id":"export","sequence":0,"player_epoch":null,"frame_id":null,
        "kind":"lifecycle","payload":{"phase":"active","lifecycle_sequence":1}});
    let cases = [
        (
            serde_json::to_value(handshake.hello()).unwrap(),
            "protocol",
            "1",
            "protocol",
            true,
        ),
        (
            serde_json::to_value(welcome(&handshake, vec![])).unwrap(),
            "protocol",
            "1",
            "protocol",
            true,
        ),
        (
            serde_json::to_value(envelope()).unwrap(),
            "protocol",
            "1",
            "protocol",
            true,
        ),
        (update.clone(), "protocol", "1", "protocol", true),
        (
            serde_json::to_value(envelope()).unwrap(),
            "sequence",
            "0",
            "sequence",
            false,
        ),
        (
            update,
            "owner_control_sequence",
            "1",
            "owner_control_sequence",
            false,
        ),
        (
            serde_json::to_value(welcome(&handshake, vec![])).unwrap(),
            "owner_control_sequence",
            "0",
            "owner_snapshot.owner_control_sequence",
            false,
        ),
        (
            serde_json::to_value(welcome(&handshake, vec![])).unwrap(),
            "lifecycle_sequence",
            "1",
            "lifecycle_sequence",
            false,
        ),
        (
            lifecycle,
            "lifecycle_sequence",
            "1",
            "payload.lifecycle_sequence",
            false,
        ),
    ];
    for (value, field, original, path, is_protocol) in cases {
        let canonical = serde_json::to_string(&value).unwrap();
        let marker = format!("\"{field}\":{original}");
        assert!(canonical.contains(&marker));
        let raw = |number| canonical.replacen(&marker, &format!("\"{field}\":{number}"), 1);
        // Value and the schema library round these tokens through f64. These
        // expectations instead follow exact mathematical integer/bound rules.
        for number in [
            "1.0000000000000001",
            "1.00000000000000000000000000001e0",
            "0.99999999999999999",
            "9007199254740991.1",
            "-1e-999",
            "1e-999",
            "-0.00000000000000000000000000001",
            "9007199254740992",
            "18446744073709551615",
            "1e99999999999999999999999999",
            "1e-99999999999999999999999999",
            "1e9223372036854775807",
            "1e-9223372036854775807",
        ] {
            assert!(
                parse_message(raw(number).as_bytes()).is_err(),
                "accepted {path}={number}"
            );
        }
        for (number, expected) in [
            ("-0.0", 0),
            ("0e99999999999999999999999999", 0),
            ("-0e-99999999999999999999999999", 0),
            ("1.0", 1),
            ("1e0", 1),
            ("10e-1", 1),
            ("0.001e3", 1),
            ("0.000000000000000000000000000001e30", 1),
            ("1000000000000000000000000000000e-30", 1),
            ("9007199254740991.0", MAX_SEQUENCE),
            ("90071992547409910e-1", MAX_SEQUENCE),
        ] {
            let parsed = parse_message(raw(number).as_bytes());
            if is_protocol && expected != 1 {
                assert!(parsed.is_err(), "accepted protocol {number}");
            } else {
                let parsed = serde_json::to_value(parsed.unwrap()).unwrap();
                let numeric = path.split('.').fold(&parsed, |value, field| &value[field]);
                assert_eq!(numeric.as_u64(), Some(expected), "{path}={number}");
            }
        }
    }
    // A coefficient close to the wire limit can still be a small exact integer.
    let coefficient = format!("1{}", "0".repeat(63_000));
    let canonical = serde_json::to_string(&envelope()).unwrap();
    let raw = canonical.replacen(
        "\"sequence\":0",
        &format!("\"sequence\":{coefficient}e-63000"),
        1,
    );
    let BridgeMessage::Envelope(parsed) = parse_message(raw.as_bytes()).unwrap() else {
        panic!("expected envelope");
    };
    assert_eq!(parsed.sequence, 1);
    let fraction = raw.replace("e-63000", "e-63001");
    assert!(parse_message(fraction.as_bytes()).is_err());
    let nonzero_coefficient = format!("1{}e-63000", "234567890".repeat(7_000));
    let fraction = canonical.replacen(
        "\"sequence\":0",
        &format!("\"sequence\":{nonzero_coefficient}"),
        1,
    );
    assert!(parse_message(fraction.as_bytes()).is_err());
    for coefficient in ["0", "1"] {
        let number = format!("{coefficient}e{}", "9".repeat(63_000));
        let raw = canonical.replacen("\"sequence\":0", &format!("\"sequence\":{number}"), 1);
        let parsed = parse_message(raw.as_bytes());
        if coefficient == "0" {
            let BridgeMessage::Envelope(parsed) = parsed.unwrap() else {
                panic!("expected envelope");
            };
            assert_eq!(parsed.sequence, 0);
        } else {
            assert!(parsed.is_err());
        }
    }
}

#[test]
fn strict_wire_examples_conform_to_the_authoritative_schema() {
    let mut handshake = OwnerHandshake::new();
    let accepted = welcome(&handshake, vec![registration()]);
    let values = [
        serde_json::to_value(handshake.hello()).unwrap(),
        json!({"protocol": 1, "role": "radio_panel", "challenge": "test-nonce", "producer_id": "test-panel", "stream_id": "test-stream"}),
        serde_json::to_value(&accepted).unwrap(),
        serde_json::to_value(envelope()).unwrap(),
        json!({"protocol": 1, "producer_id": "test-export", "epoch": null, "stream_id": "test-stream", "sequence": 0, "player_epoch": null, "frame_id": "test-frame", "kind": "state", "payload": {}}),
        json!({"protocol": 1, "producer_id": "test-export", "epoch": null, "stream_id": "test-stream", "sequence": 0, "player_epoch": null, "frame_id": null, "kind": "lifecycle", "payload": {"phase": "active", "lifecycle_sequence": 1}}),
        json!({"protocol": 1, "owner_control_sequence": 1, "update": {"kind": "registration_revoked", "registration": registration()}}),
    ];
    for value in values {
        assert!(schema().is_valid(&value), "schema rejected {value}");
        assert!(wire_accepts(&value), "codec rejected {value}");
        let object = value.as_object().unwrap();
        for name in object
            .keys()
            .filter(|name| *name != "registration_id" || !object.contains_key("kind"))
        {
            let mut missing = value.clone();
            missing.as_object_mut().unwrap().remove(name);
            assert!(
                !schema().is_valid(&missing),
                "schema accepted missing {name}: {missing}"
            );
            assert!(
                !wire_accepts(&missing),
                "codec accepted missing {name}: {missing}"
            );
        }
        let mut extra = value;
        extra["unexpected"] = json!(true);
        assert!(!schema().is_valid(&extra));
        assert!(!wire_accepts(&extra));
    }
    handshake.accept(&accepted).unwrap();
}

#[test]
fn malformed_roles_identifiers_counters_and_frame_kinds_are_rejected() {
    let base = serde_json::to_value(envelope()).unwrap();
    for (field, bad) in [
        ("protocol", json!(2)),
        ("producer_id", json!("")),
        ("producer_id", json!("界".repeat(43))),
        ("sequence", json!(-1)),
        ("sequence", json!(MAX_SEQUENCE + 1)),
        ("payload", json!([])),
        ("frame_id", json!("not-an-event-frame")),
        ("registration_id", Value::Null),
    ] {
        let mut value = base.clone();
        value[field] = bad;
        assert!(!schema().is_valid(&value), "schema accepted {value}");
        assert!(!wire_accepts(&value), "codec accepted {value}");
    }
    let invalids = [
        json!({"protocol": 1, "role": "core", "challenge": "test", "producer_id": "panel", "stream_id": null}),
        json!({"protocol": 1, "role": "radio_panel", "challenge": "test", "producer_id": null, "stream_id": null}),
    ];
    for value in invalids {
        assert!(!schema().is_valid(&value));
        assert!(!wire_accepts(&value));
    }
    let mut value = base;
    value["kind"] = json!("state");
    assert!(!schema().is_valid(&value));
    assert!(!wire_accepts(&value));
}

#[test]
fn identifier_byte_limit_and_maximum_counter_are_accepted_exactly() {
    let mut value = envelope();
    value.producer_id = "界".repeat(42) + "ab";
    value.sequence = MAX_SEQUENCE;
    let message = BridgeMessage::Envelope(value);
    let frame = encode_frame(&message).unwrap();
    assert_eq!(parse_message(&frame[..frame.len() - 1]).unwrap(), message);
    assert!(schema().is_valid(&serde_json::to_value(message).unwrap()));
}

#[test]
fn nullable_fields_are_required_in_nested_owner_shapes() {
    let handshake = OwnerHandshake::new();
    let base = serde_json::to_value(welcome(&handshake, vec![registration()])).unwrap();
    for path in [
        "/owner_snapshot/epoch",
        "/owner_snapshot/player_epoch",
        "/owner_snapshot/registrations/0/player_epoch",
    ] {
        let (parent, key) = path.rsplit_once('/').unwrap();
        let mut value = base.clone();
        value
            .pointer_mut(parent)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove(key);
        assert!(!schema().is_valid(&value));
        assert!(!wire_accepts(&value));
    }
}

fn maximum_frame() -> BridgeMessage {
    let mut value = envelope();
    value.payload.insert("text".into(), json!(""));
    let base_len = encode_frame(&BridgeMessage::Envelope(value.clone()))
        .unwrap()
        .len();
    value
        .payload
        .insert("text".into(), json!("x".repeat(MAX_FRAME_BYTES - base_len)));
    BridgeMessage::Envelope(value)
}

#[test]
fn framing_handles_fragmented_utf8_and_coalesced_frames() {
    let mut value = envelope();
    value.payload.insert("text".into(), json!("管制"));
    let message = BridgeMessage::Envelope(value);
    let frame = encode_frame(&message).unwrap();
    let mut decoder = FrameDecoder::default();
    let mut decoded = Vec::new();
    for byte in &frame {
        let mut input = std::slice::from_ref(byte);
        if let Some(item) = decoder.next_frame(&mut input).unwrap() {
            decoded.push(item);
        }
        assert!(input.is_empty());
    }
    assert_eq!(decoded.as_slice(), std::slice::from_ref(&message));
    let joined = [frame.clone(), frame].concat();
    let mut input = joined.as_slice();
    assert_eq!(
        decoder.next_frame(&mut input).unwrap(),
        Some(message.clone())
    );
    assert_eq!(decoder.next_frame(&mut input).unwrap(), Some(message));
    assert!(input.is_empty());
    decoder.finish().unwrap();
}

#[test]
fn maximum_wire_frame_includes_the_delimiter() {
    let message = maximum_frame();
    let frame = encode_frame(&message).unwrap();
    assert_eq!(frame.len(), MAX_FRAME_BYTES);
    let mut decoder = FrameDecoder::default();
    assert_eq!(
        decoder.next_frame(&mut frame.as_slice()).unwrap(),
        Some(message.clone())
    );
    let BridgeMessage::Envelope(mut oversized) = message else {
        unreachable!()
    };
    oversized.payload["text"] = json!("x".repeat(MAX_FRAME_BYTES));
    assert!(matches!(
        encode_frame(&BridgeMessage::Envelope(oversized)),
        Err(DcsError::ProducerFrameTooLarge { .. })
    ));
}

#[test]
fn malformed_oversize_and_incomplete_frames_invalidate_the_peer() {
    for bytes in [
        b"\n".to_vec(),
        b"{bad}\n".to_vec(),
        vec![0xff, b'\n'],
        vec![b'x'; MAX_FRAME_BYTES],
    ] {
        let mut decoder = FrameDecoder::default();
        assert!(decoder.next_frame(&mut bytes.as_slice()).is_err());
        let valid = encode_frame(&BridgeMessage::Hello(PeerHello::core())).unwrap();
        assert!(matches!(
            decoder.next_frame(&mut valid.as_slice()),
            Err(DcsError::ProducerPeerInvalid)
        ));
    }
    let mut decoder = FrameDecoder::default();
    assert!(decoder.next_frame(&mut b"{".as_slice()).unwrap().is_none());
    assert!(matches!(
        decoder.finish(),
        Err(DcsError::ProducerIncompleteFrame)
    ));
    assert!(matches!(
        decoder.finish(),
        Err(DcsError::ProducerPeerInvalid)
    ));
}

#[test]
fn partial_writes_preserve_order_and_account_only_unsent_bytes() {
    let message = BridgeMessage::Hello(PeerHello::core());
    let frame = encode_frame(&message).unwrap();
    let mut queue = PeerQueue::default();
    queue.push(&message).unwrap();
    queue.push(&message).unwrap();
    queue.advance(0).unwrap();
    assert_eq!(queue.front().unwrap(), frame);
    queue.advance(3).unwrap();
    assert_eq!(queue.front().unwrap(), &frame[3..]);
    assert_eq!(queue.pending_bytes(), frame.len() * 2 - 3);
    queue.advance(frame.len() - 3).unwrap();
    assert_eq!(queue.front().unwrap(), frame);
    queue.advance(frame.len()).unwrap();
    assert_eq!(queue.pending_bytes(), 0);
    assert!(queue.front().is_none());
    assert!(queue.advance(1).is_err());
}

#[test]
fn queue_overflow_invalidates_and_releases_all_pending_data() {
    let message = maximum_frame();
    let mut queue = PeerQueue::default();
    for _ in 0..4 {
        queue.push(&message).unwrap();
    }
    assert_eq!(queue.pending_bytes(), MAX_QUEUE_BYTES);
    assert!(matches!(
        queue.push(&BridgeMessage::Hello(PeerHello::core())),
        Err(DcsError::ProducerQueueFull { .. })
    ));
    assert!(queue.front().is_none());
    assert_eq!(queue.pending_bytes(), 0);
    assert!(matches!(
        queue.push(&message),
        Err(DcsError::ProducerPeerInvalid)
    ));
}

#[test]
fn handshake_challenges_are_fresh_one_use_and_role_bound() {
    let mut first = OwnerHandshake::new();
    let second = OwnerHandshake::new();
    assert_ne!(first.hello().challenge, second.hello().challenge);
    let stale = welcome(&second, vec![]);
    assert!(first.accept(&stale).is_err());
    let current = welcome(&first, vec![]);
    assert!(matches!(
        first.accept(&current),
        Err(DcsError::ProducerPeerInvalid)
    ));
    let mut first = OwnerHandshake::new();
    let mut wrong_role = welcome(&first, vec![]);
    wrong_role.owner_snapshot = None;
    assert!(matches!(
        first.accept(&wrong_role),
        Err(DcsError::HandshakeRoleMismatch)
    ));
    let panel = PeerHello {
        protocol: 1,
        role: PeerRole::RadioPanel,
        challenge: "test".into(),
        producer_id: Some("panel".into()),
        stream_id: Some("stream".into()),
    };
    assert!(welcome(&second, vec![]).validate_for(&panel).is_err());
    let mut successful = OwnerHandshake::new();
    let response = welcome(&successful, vec![]);
    successful.accept(&response).unwrap();
    assert!(matches!(
        successful.accept(&response),
        Err(DcsError::ProducerPeerInvalid)
    ));
}

#[test]
fn inconsistent_snapshot_identity_and_duplicate_streams_are_rejected() {
    for change in ["epoch", "player", "duplicate_id", "duplicate_stream"] {
        let mut handshake = OwnerHandshake::new();
        let mut response = welcome(&handshake, vec![registration()]);
        let snapshot = response.owner_snapshot.as_mut().unwrap();
        match change {
            "epoch" => snapshot.epoch = Some("another-occurrence".into()),
            "player" => snapshot.registrations[0].player_epoch = Some("another-player".into()),
            "duplicate_id" => {
                let mut duplicate = registration();
                duplicate.stream_id = "another-stream".into();
                snapshot.registrations.push(duplicate);
            }
            _ => {
                let mut duplicate = registration();
                duplicate.registration_id = "another-registration".into();
                snapshot.registrations.push(duplicate);
            }
        }
        assert!(handshake.accept(&response).is_err(), "accepted {change}");
    }
}

#[test]
fn player_binding_updates_require_explicit_nullable_identity() {
    let value = json!({"protocol": 1, "owner_control_sequence": 1,
        "update": {"kind": "player_binding_changed", "epoch": "test-occurrence", "player_epoch": null}});
    assert!(schema().is_valid(&value));
    assert!(wire_accepts(&value));
    let mut missing = value;
    missing["update"]
        .as_object_mut()
        .unwrap()
        .remove("player_epoch");
    assert!(!schema().is_valid(&missing));
    assert!(!wire_accepts(&missing));
}

#[test]
fn packets_cannot_issue_or_recreate_revoked_registration() {
    let mut handshake = OwnerHandshake::new();
    let mut authority = handshake.accept(&welcome(&handshake, vec![])).unwrap();
    let packet = envelope();
    assert!(authority.registration_for(&packet).unwrap().is_none());
    authority
        .apply(&OwnerUpdate {
            protocol: 1,
            owner_control_sequence: 1,
            update: OwnerChange::RegistrationIssued {
                registration: registration(),
            },
        })
        .unwrap();
    assert!(authority.registration_for(&packet).unwrap().is_some());
    authority
        .apply(&OwnerUpdate {
            protocol: 1,
            owner_control_sequence: 2,
            update: OwnerChange::RegistrationRevoked {
                registration: registration(),
            },
        })
        .unwrap();
    assert!(authority.registration_for(&packet).unwrap().is_none());
    assert!(authority.registration_for(&packet).unwrap().is_none());
}

#[test]
fn entire_registration_identity_and_player_revoke_order_are_enforced() {
    let mut handshake = OwnerHandshake::new();
    let mut authority = handshake
        .accept(&welcome(&handshake, vec![registration()]))
        .unwrap();
    for field in [
        "registration_id",
        "producer_id",
        "stream_id",
        "epoch",
        "player_epoch",
    ] {
        let mut value = serde_json::to_value(envelope()).unwrap();
        value[field] = json!("other");
        let changed: ProducerEnvelope = serde_json::from_value(value).unwrap();
        assert!(authority.registration_for(&changed).unwrap().is_none());
    }
    assert!(authority
        .apply(&OwnerUpdate {
            protocol: 1,
            owner_control_sequence: 1,
            update: OwnerChange::PlayerBindingChanged {
                epoch: "test-occurrence".into(),
                player_epoch: Some("new-player".into())
            }
        })
        .is_err());
    assert!(matches!(
        authority.registration_for(&envelope()),
        Err(DcsError::ProducerPeerInvalid)
    ));
}

#[test]
fn control_gaps_withdraw_authority_and_require_a_fresh_handshake() {
    let mut handshake = OwnerHandshake::new();
    let mut authority = handshake
        .accept(&welcome(&handshake, vec![registration()]))
        .unwrap();
    let gap = OwnerUpdate {
        protocol: 1,
        owner_control_sequence: 2,
        update: OwnerChange::RegistrationRevoked {
            registration: registration(),
        },
    };
    assert!(matches!(
        authority.apply(&gap),
        Err(DcsError::ProducerControlGap {
            expected: 1,
            received: 2
        })
    ));
    assert!(matches!(
        authority.registration_for(&envelope()),
        Err(DcsError::ProducerPeerInvalid)
    ));
    assert!(matches!(
        authority.apply(&gap),
        Err(DcsError::ProducerPeerInvalid)
    ));
}

#[test]
fn unknown_welcome_stays_unknown_and_registration_capacity_is_bounded() {
    let mut handshake = OwnerHandshake::new();
    let mut unknown = welcome(&handshake, vec![]);
    unknown.phase = OwnerPhase::Unknown;
    unknown.epoch = None;
    unknown.player_epoch = None;
    let snapshot = unknown.owner_snapshot.as_mut().unwrap();
    snapshot.epoch = None;
    snapshot.player_epoch = None;
    let authority = handshake.accept(&unknown).unwrap();
    assert!(authority.registration_for(&envelope()).unwrap().is_none());
    let mut handshake = OwnerHandshake::new();
    let registrations = (0..MAX_REGISTRATIONS)
        .map(|index| {
            let mut item = registration();
            item.registration_id = format!("registration-{index}");
            item.stream_id = format!("stream-{index}");
            item
        })
        .collect();
    let mut authority = handshake
        .accept(&welcome(&handshake, registrations))
        .unwrap();
    assert!(authority
        .apply(&OwnerUpdate {
            protocol: 1,
            owner_control_sequence: 1,
            update: OwnerChange::RegistrationIssued {
                registration: registration()
            }
        })
        .is_err());
}
