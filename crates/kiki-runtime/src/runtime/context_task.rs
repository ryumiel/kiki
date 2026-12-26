//! Consume admitted #493 observations under the same WorldModel publication lock.

use kiki_api::world_model::{
    observations::ObservationTime, WorldModel, SOURCE_DCS_LUA, SOURCE_VAICOM_EVENTS,
    SOURCE_VAICOM_STATE,
};
use kiki_core::mission_context::{LifecycleReason, LifecycleStatus};
use kiki_dcs::producer::Registration;
use kiki_dcs::producer::{CapturePayload, OwnerChange, OwnerPhase, ProducerEvent};

const OWNER_SOURCES: [&str; 3] = [SOURCE_DCS_LUA, SOURCE_VAICOM_STATE, SOURCE_VAICOM_EVENTS];

fn source_for(producer: &str) -> Option<&'static str> {
    match producer {
        "kiki_export" => Some(SOURCE_DCS_LUA),
        "kiki_panel_state" => Some(SOURCE_VAICOM_STATE),
        "kiki_panel_radio" => Some(SOURCE_VAICOM_EVENTS),
        _ => None,
    }
}

fn ready(model: &mut WorldModel, registration: &Registration, at: ObservationTime) {
    if let Some(source) = source_for(&registration.producer_id) {
        model.observations.ready(
            source,
            &registration.registration_id,
            model.context.lifecycle.mission_id.as_deref(),
            at,
        );
    }
}

fn record_receipt(
    model: &mut WorldModel,
    envelope: &kiki_dcs::producer::ProducerEnvelope,
    payload: &CapturePayload,
    at: ObservationTime,
) {
    let (Some(source), Some(registration)) = (
        source_for(&envelope.producer_id),
        envelope.registration_id.as_deref(),
    ) else {
        return;
    };
    model
        .observations
        .sequence(source, registration, envelope.sequence, at);
    let kind = match payload {
        CapturePayload::Telemetry(_) => Some("sample"),
        CapturePayload::References(_) | CapturePayload::F14MissionPlan(_) => Some("reference"),
        CapturePayload::Radio(_) => Some("radio"),
        CapturePayload::State { .. } | CapturePayload::StateChunk => {
            let complete = matches!(payload, CapturePayload::State { .. });
            if let Some(first) = envelope
                .payload
                .get("cid")
                .and_then(serde_json::Value::as_u64)
                .and_then(|cid| envelope.sequence.checked_sub(cid.checked_sub(1)?))
            {
                model
                    .observations
                    .chunk(source, registration, first, complete);
            }
            model
                .observations
                .receive(source, registration, "chunk", envelope.game_time, at);
            if let CapturePayload::State { game_time, .. } = payload {
                model
                    .observations
                    .receive(source, registration, "frame", *game_time, at);
            }
            None
        }
        CapturePayload::SequenceOnly => None,
    };
    if let Some(kind) = kind {
        model
            .observations
            .receive(source, registration, kind, envelope.game_time, at);
    }
}

/// Returns publication change and any radio accepted by the mission reducer.
/// Adapter events are already challenged,
/// ordered, registration-admitted and assembled; no UDP arrival creates identity.
pub(super) fn apply_producer_event(
    model: &mut WorldModel,
    event: ProducerEvent,
) -> (bool, Option<Box<kiki_dcs::vaicom::protocol::RadioEvent>>) {
    reduce_at(model, event, ObservationTime::now())
}

fn reduce_at(
    model: &mut WorldModel,
    event: ProducerEvent,
    at: ObservationTime,
) -> (bool, Option<Box<kiki_dcs::vaicom::protocol::RadioEvent>>) {
    let previous = model.context.lifecycle.binding();
    let mut withdraw = false;
    let mut published = false;
    let mut accepted_radio = None;
    let mut registrations = None;
    match event {
        ProducerEvent::Timed {
            wall,
            instant,
            event,
        } => {
            return reduce_at(model, *event, ObservationTime { wall, instant });
        }
        ProducerEvent::Observed { revision, event } => {
            if revision < model.context.observation_revision {
                return (false, None);
            }
            model.context.observation_revision = revision;
            let changed = reduce_at(model, *event, at);
            // A queued older observation must not reopen an authority already
            // withdrawn for a newer adapter-side player/loss transition.
            model.context.refresh_dispatch();
            return changed;
        }
        ProducerEvent::Connected(welcome) => {
            registrations = Some(welcome.owner_snapshot.as_ref().map_or_else(
                Vec::new,
                |snapshot| {
                    snapshot
                        .registrations
                        .iter()
                        .map(|row| row.registration_id.clone())
                        .collect()
                },
            ));
            let first_association = !model.producer_context_enabled;
            model.producer_context_enabled = true;
            match (welcome.phase, welcome.epoch.as_deref()) {
                (OwnerPhase::Active, Some(epoch)) => {
                    withdraw = model.context.active(epoch, welcome.player_epoch.as_deref());
                }
                (OwnerPhase::Ended, Some(epoch)) => {
                    withdraw = model.context.end(epoch);
                    if !withdraw {
                        withdraw = model.context.unknown(LifecycleReason::Ended);
                    }
                }
                _ => withdraw = model.context.unknown(LifecycleReason::SourceLost),
            }
            let rows = welcome
                .owner_snapshot
                .as_ref()
                .map(|snapshot| snapshot.registrations.as_slice())
                .unwrap_or_default();
            for source in OWNER_SOURCES {
                if let Some(row) = rows.iter().find(|row| {
                    source_for(&row.producer_id) == Some(source)
                        && welcome.phase == OwnerPhase::Active
                }) {
                    ready(model, row, at);
                } else {
                    model.observations.close(source, at);
                }
            }
            withdraw |= first_association;
            published = true;
        }
        ProducerEvent::Updated(update) => match update.update {
            OwnerChange::PlayerBindingChanged {
                epoch,
                player_epoch,
            } => {
                if model.context.lifecycle.producer_epoch.as_ref() == Some(&epoch) {
                    withdraw = model.context.player_changed(player_epoch.as_deref());
                    if withdraw {
                        model.observations.abandon_frame(SOURCE_VAICOM_STATE);
                    }
                }
            }
            // Revocation fences both mission projections and registered navigation.
            // Recollection decides reference continuity after a player update.
            OwnerChange::RegistrationRevoked { registration } => {
                if let Some(source) = source_for(&registration.producer_id) {
                    if model.observations.registration(source)
                        == Some(registration.registration_id.as_str())
                    {
                        model.observations.close(source, at);
                    }
                }
                // Older producer identities have no source-specific routing information.
                published = matches!(
                    source_for(&registration.producer_id),
                    Some(SOURCE_VAICOM_EVENTS) | None
                ) && model.mark_radio_incomplete();
                published |= model.revoke_navigation_registration(&registration.registration_id);
                withdraw = true;
            }
            OwnerChange::RegistrationIssued { registration } => {
                ready(model, &registration, at);
                model.issue_navigation_registration(registration.registration_id);
            }
        },
        ProducerEvent::Lifecycle(envelope) => {
            if let Some(epoch) = envelope.epoch.as_deref() {
                if envelope
                    .payload
                    .get("phase")
                    .and_then(serde_json::Value::as_str)
                    == Some("ended")
                {
                    if let Some(registration) = envelope.registration_id.as_deref() {
                        model.observations.sequence(
                            SOURCE_DCS_LUA,
                            registration,
                            envelope.sequence,
                            at,
                        );
                    }
                    withdraw = model.context.end(epoch);
                    if withdraw {
                        for source in OWNER_SOURCES {
                            model.observations.close(source, at);
                        }
                    }
                }
                // Active sessions are established by challenged welcomes, never
                // promoted from data. Duplicate active notifications are harmless.
            }
        }
        ProducerEvent::Lost => {
            for source in OWNER_SOURCES {
                model.observations.close(source, at);
            }
            published = model.mark_radio_incomplete();
            // The export owner closes the stream after a confirmed end.
            // A bare disconnect only invalidates an unconfirmed mission state.
            if model.context.lifecycle.status != LifecycleStatus::Ended {
                withdraw = model.context.unknown(LifecycleReason::SourceLost);
            }
        }
        ProducerEvent::Capture { envelope, payload } => {
            let current_mission = model.context.lifecycle.status == LifecycleStatus::Active
                && envelope.epoch.is_some()
                && envelope.epoch == model.context.lifecycle.producer_epoch;
            if current_mission {
                record_receipt(model, &envelope, &payload, at);
            }
            match payload {
                CapturePayload::Telemetry(telemetry)
                    if current_mission
                        && envelope.player_epoch.as_deref() == model.context.player_epoch() =>
                {
                    model.observe_mission_clock_at(
                        telemetry.mission_start_s,
                        telemetry.model_time_s,
                        at.instant,
                    );
                    if model.context.accepts_capture(
                        envelope.epoch.as_deref(),
                        envelope.player_epoch.as_deref(),
                    ) {
                        let mut lua = kiki_dcs::dcs_lua::lua_payload_to_snapshot(&telemetry);
                        lua.updated_at = Some(at.instant);
                        // Export attests elapsed seconds. No verified rate or calendar basis yet.
                        model.update_from_export(
                            &lua,
                            kiki_api::world_model::MissionClockInput {
                                elapsed_s: telemetry.model_time_s,
                                ..Default::default()
                            },
                            telemetry
                                .seat_index
                                .filter(|_| envelope.producer_id == "kiki_export"),
                        );
                        model.observe_note_lua(telemetry.model_time_s);
                        if envelope.producer_id == "kiki_export" {
                            if let (Some(displays), Some(registration)) = (
                                &telemetry.f14_nav_displays,
                                envelope.registration_id.as_deref(),
                            ) {
                                model.observe_f14_nav_displays(displays, registration, at);
                                model.observe_f14_ins_tid(&displays.tid, registration, at);
                            }
                            if let Some(tid) = &telemetry.f14_tid {
                                model.observe_f14_tid(
                                    tid,
                                    envelope.sequence,
                                    &envelope.stream_id,
                                    envelope.registration_id.as_deref(),
                                    envelope.game_time,
                                    at,
                                );
                            }
                            model.observe_f14_stores(
                                &lua,
                                telemetry.weapon_stations.is_some(),
                                envelope.registration_id.as_deref(),
                                at.instant,
                            );
                            model.observe_f14_azimuth(
                                telemetry
                                    .f14_azimuth
                                    .filter(|_| telemetry.seat_index == Some(0)),
                                envelope.registration_id.as_deref(),
                                at.instant,
                            );
                        }
                    }
                    published = true;
                }
                CapturePayload::State { state, .. }
                    if model.context.accepts_capture(
                        envelope.epoch.as_deref(),
                        envelope.player_epoch.as_deref(),
                    ) =>
                {
                    let snapshot = kiki_dcs::vaicom::vaicom_state_to_snapshot(&state);
                    // Reference authorization/content is reconciled atomically
                    // by WorldModel before replacing the public projection.
                    if model
                        .comms
                        .as_ref()
                        .is_some_and(|old| old.player.coalition != snapshot.player.coalition)
                    {
                        model.withdraw_context(false);
                    }
                    model.update_from_panel(&snapshot, state.roster_count(), at.instant);
                    published = true;
                }
                CapturePayload::References(references)
                    if model.context.accepts_capture(
                        envelope.epoch.as_deref(),
                        envelope.player_epoch.as_deref(),
                    ) =>
                {
                    if let Some(registration) = envelope.registration_id.as_deref() {
                        published |= model.update_navigation_references(*references, registration);
                    }
                }
                CapturePayload::F14MissionPlan(plan)
                    if model.context.accepts_capture(
                        envelope.epoch.as_deref(),
                        envelope.player_epoch.as_deref(),
                    ) =>
                {
                    if let Some(registration) = envelope.registration_id.as_deref() {
                        published |=
                            model.update_f14_mission_plan(*plan, registration, at.unix_ms());
                    }
                }
                CapturePayload::Radio(radio) if current_mission => {
                    model.restore_mission_transcripts();
                    let instance = model.context.lifecycle.core_instance_id.clone();
                    let mission_id = model.context.lifecycle.mission_id.clone();
                    let player_revision = (envelope.player_epoch.is_some()
                        && envelope.player_epoch.as_deref() == model.context.player_epoch())
                    .then_some(model.context.lifecycle.player_revision);
                    let capture_sequence = model
                        .radio_history
                        .capture(
                            &instance,
                            kiki_core::transcript::radio::RadioCapture {
                                received_at_unix_ms: Some(at.unix_ms()),
                                game_time: envelope.game_time,
                                mission_id,
                                player_revision,
                                sender: kiki_core::transcript::radio::Communicator::from_producer(
                                    &envelope.producer_id,
                                    radio.sender.id,
                                ),
                                receiver: kiki_core::transcript::radio::Communicator::from_producer(
                                    &envelope.producer_id,
                                    radio.receiver.id,
                                ),
                                upstream_event_id: Some(radio.eventid.to_string()),
                                text: radio.text.clone(),
                            },
                        )
                        .capture_sequence;
                    model.prune_radio_transcripts();
                    model.update_from_transmission(&kiki_core::comms::TransmissionEvent {
                        sender_id: radio.sender.id,
                        receiver_id: radio.receiver.id,
                        text: radio.text.clone(),
                        event_id: radio.eventid,
                    });
                    if let Some(comms) = &mut model.comms {
                        comms.transcripts.push_radio(
                            kiki_core::transcript::TranscriptEntry {
                                text: radio.text.clone(),
                                speaker: Some(radio.sender.id.to_string()),
                                category: kiki_core::transcript::TranscriptCategory::InGame,
                                timestamp: at.unix_ms(),
                                is_final: Some(true),
                                confidence: None,
                                recipient_class: None,
                                session_id: None,
                                intent_id: None,
                            },
                            capture_sequence,
                        );
                    }
                    accepted_radio = Some(radio);
                    published = true;
                }
                _ => {}
            }
        }
        ProducerEvent::CoverageIncomplete {
            kind: kiki_dcs::producer::ProducerKind::Radio,
            ..
        } => {
            published = model.mark_radio_incomplete();
        }
        ProducerEvent::CoverageIncomplete { .. } => {}
    }
    if withdraw {
        let next = model.context.lifecycle.binding();
        model.withdraw_context(!previous.mission_matches(&next));
    }
    if let Some(registrations) = registrations {
        model.replace_navigation_registrations(registrations);
    }
    (published || withdraw, accepted_radio)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_dcs::producer::{
        OwnerHandshake, OwnerSnapshot, OwnerUpdate, PeerWelcome, ProducerEnvelope, ProducerSession,
        Registration,
    };
    use serde_json::json;

    #[test]
    fn admitted_panel_frames_keep_their_own_time_across_later_lua_samples() {
        let mut model = WorldModel::default();
        let mut handshake = OwnerHandshake::new();
        let mut peer = welcome(&handshake, "M", "pilot");
        let rows = &mut peer.owner_snapshot.as_mut().unwrap().registrations;
        rows.push(Registration {
            producer_id: "kiki_panel_state".into(),
            registration_id: "panel".into(),
            stream_id: "panel-stream".into(),
            ..rows[0].clone()
        });
        let mut session = ProducerSession::new(handshake.accept(&peer).unwrap());
        apply_producer_event(&mut model, ProducerEvent::Connected(peer));
        let panel = |first: u64, cid: u64| {
            serde_json::from_value(json!({
            "protocol":1,"producer_id":"kiki_panel_state","epoch":"M","stream_id":"panel-stream",
            "sequence":first+cid-1,"player_epoch":"pilot","frame_id":format!("frame-{first}"),
            "kind":"state","registration_id":"panel","payload":{"cid":cid},
            "game_time":{"elapsed_s":first}
        })).unwrap()
        };
        for (first, count) in [(1, 10), (12, 11)] {
            for cid in 1..=count {
                let capture = session.accept(panel(first, cid)).unwrap().unwrap();
                apply_producer_event(&mut model, capture);
            }
        }
        let sample = serde_json::from_value(json!({
            "protocol":1,"producer_id":"kiki_export","epoch":"M","stream_id":"M:export",
            "sequence":1,"player_epoch":"pilot","frame_id":"sample-1","kind":"state",
            "registration_id":"export-registration","payload":{"model_time_s":50},
            "game_time":{"elapsed_s":50}
        }))
        .unwrap();
        let capture = session.accept(sample).unwrap().unwrap();
        apply_producer_event(&mut model, capture);
        assert_eq!(
            model.query_clock_sample().unwrap().elapsed_s.value,
            Some(50.0)
        );
        let current = model.observations.current();
        let state = &current[SOURCE_VAICOM_STATE];
        assert_eq!(state["last"]["frame"]["game_time"]["elapsed_s"], 12.0);
        assert_eq!(state["last"]["chunk"]["game_time"]["elapsed_s"], 12.0);
        assert_eq!(state["incomplete_frames"], 1);
        assert_eq!(state["missing_chunks"], 1);
        assert_eq!(
            current[SOURCE_DCS_LUA]["last"]["sample"]["game_time"]["elapsed_s"],
            50.0
        );
        for cid in 1..=11 {
            let mut chunk: ProducerEnvelope = panel(23, cid);
            if cid == 4 {
                chunk.game_time = None;
            }
            let event = session.accept(chunk).unwrap().unwrap();
            apply_producer_event(&mut model, event);
        }
        let current = model.observations.current();
        let last = &current[SOURCE_VAICOM_STATE]["last"];
        assert_eq!(last["chunk"]["game_time"]["elapsed_s"], 23.0);
        assert!(last["frame"].get("game_time").is_none());
    }

    #[test]
    fn confirmed_end_survives_the_loss_of_its_producer_stream() {
        let mut model = WorldModel::default();
        let observe = |model: &mut WorldModel, event| {
            let revision = model
                .context
                .dispatch_fence
                .lock()
                .unwrap()
                .withdraw_for_observation();
            apply_producer_event(
                model,
                ProducerEvent::Observed {
                    revision,
                    event: Box::new(event),
                },
            );
        };
        let handshake = OwnerHandshake::new();
        observe(
            &mut model,
            ProducerEvent::Connected(welcome(&handshake, "E1", "pilot")),
        );
        let end = serde_json::from_value(json!({
            "protocol":1,"producer_id":"kiki_export","epoch":"E1","stream_id":"E1:export",
            "sequence":1,"player_epoch":"pilot","frame_id":null,"kind":"lifecycle",
            "registration_id":"export-registration","payload":{"phase":"ended","lifecycle_sequence":2}
        })).unwrap();
        model.observe_mission_clock(Some(0.0), Some(42.0));
        observe(&mut model, ProducerEvent::Lifecycle(end));
        assert_eq!(model.mission_clock_seconds(), Err("unavailable"));
        observe(&mut model, ProducerEvent::Lost);
        assert_eq!(model.context.lifecycle.status, LifecycleStatus::Ended);
        assert!(model.context.observation_is_current());
        assert!(!model.context.player_available());

        observe(
            &mut model,
            ProducerEvent::Connected(welcome(&handshake, "E2", "pilot")),
        );
        model.observe_mission_clock(Some(0.0), Some(84.0));
        observe(&mut model, ProducerEvent::Lost);
        assert_eq!(model.mission_clock_seconds(), Err("unavailable"));
        assert_eq!(model.context.lifecycle.status, LifecycleStatus::Unknown);
        assert_eq!(model.context.lifecycle.reason, LifecycleReason::SourceLost);
    }

    fn welcome(handshake: &OwnerHandshake, epoch: &str, player: &str) -> PeerWelcome {
        let registration = Registration {
            registration_id: "export-registration".into(),
            producer_id: "kiki_export".into(),
            stream_id: format!("{epoch}:export"),
            epoch: epoch.into(),
            player_epoch: Some(player.into()),
        };
        PeerWelcome {
            protocol: 1,
            challenge: handshake.hello().challenge.clone(),
            registration_id: "core-peer".into(),
            phase: OwnerPhase::Active,
            epoch: Some(epoch.into()),
            player_epoch: Some(player.into()),
            lifecycle_sequence: 1,
            owner_snapshot: Some(OwnerSnapshot {
                owner_control_sequence: 0,
                epoch: Some(epoch.into()),
                player_epoch: Some(player.into()),
                registrations: vec![registration],
            }),
        }
    }

    #[test]
    fn panel_mission_plan_is_player_bound_and_withdrawn_on_registration_loss() {
        let mut model = WorldModel::default();
        let handshake = OwnerHandshake::new();
        let mut peer = welcome(&handshake, "M", "pilot");
        let panel = Registration {
            registration_id: "panel-registration".into(),
            producer_id: "kiki_panel_state".into(),
            stream_id: "panel-stream".into(),
            epoch: "M".into(),
            player_epoch: Some("pilot".into()),
        };
        peer.owner_snapshot
            .as_mut()
            .unwrap()
            .registrations
            .push(panel.clone());
        apply_producer_event(&mut model, ProducerEvent::Connected(peer));

        let envelope: ProducerEnvelope = serde_json::from_value(json!({
            "protocol":1,"producer_id":"kiki_panel_state","epoch":"M",
            "stream_id":"panel-stream","sequence":1,"player_epoch":"pilot",
            "frame_id":null,"kind":"references","registration_id":"panel-registration",
            "payload":{"source":"f14_mission_plan","available":true,"unknown_slots":["HB"],
                "slots":[{"slot":"FP","latitude_deg":41.0,"longitude_deg":40.0,
                    "provenance":{"kind":"named","text_comment":"FP"}}]}
        }))
        .unwrap();
        let plan = kiki_core::f14_navigation::F14MissionPlan::decode(serde_json::Value::Object(
            envelope.payload.clone(),
        ))
        .unwrap();
        apply_producer_event(
            &mut model,
            ProducerEvent::Capture {
                envelope: Box::new(envelope),
                payload: CapturePayload::F14MissionPlan(Box::new(plan)),
            },
        );
        let values = serde_json::to_value(model.f14_navigation_points()).unwrap();
        let slots = values["slots"].as_array().unwrap();
        let slot = |name| slots.iter().find(|value| value["slot"] == name).unwrap();
        assert_eq!(slot("FP")["mission"]["availability"], "available");
        assert_eq!(slot("HB")["mission"]["availability"], "unknown");
        assert_eq!(slot("IP")["mission"]["availability"], "absent");

        apply_producer_event(
            &mut model,
            ProducerEvent::Updated(OwnerUpdate {
                protocol: 1,
                owner_control_sequence: 1,
                update: OwnerChange::RegistrationRevoked {
                    registration: panel,
                },
            }),
        );
        let values = serde_json::to_value(model.f14_navigation_points()).unwrap();
        assert!(values["slots"]
            .as_array()
            .unwrap()
            .iter()
            .all(|value| value["mission"]["availability"] == "unavailable"));
    }

    #[test]
    fn elvis54_native_panel_frame_and_tid_replay_match_seven_slots() {
        use kiki_core::context_v2::ControlValue;
        use kiki_core::f14_display::TidSample;
        use std::collections::HashMap;
        use std::time::Duration;

        // Frame generated by the Lua panel test from Elvis5's seven mission
        // coordinates. The expected cockpit samples are from the live capture.
        let raw = include_str!("../../../../contracts/fixtures/f14-elvis54-panel-plan.json");
        assert!(raw.len() < kiki_dcs::producer::MAX_FRAME_BYTES);
        let envelope: ProducerEnvelope = serde_json::from_str(raw).unwrap();
        let mut handshake = OwnerHandshake::new();
        let mut peer = welcome(&handshake, "observed-session", "current-player");
        peer.owner_snapshot
            .as_mut()
            .unwrap()
            .registrations
            .push(Registration {
                registration_id: envelope.registration_id.clone().unwrap(),
                producer_id: envelope.producer_id.clone(),
                stream_id: envelope.stream_id.clone(),
                epoch: envelope.epoch.clone().unwrap(),
                player_epoch: envelope.player_epoch.clone(),
            });
        let mut session = ProducerSession::new(handshake.accept(&peer).unwrap());
        let mut model = WorldModel::default();
        apply_producer_event(&mut model, ProducerEvent::Connected(peer));
        let admitted = session.accept(envelope).unwrap().unwrap();
        apply_producer_event(&mut model, admitted);

        let rows = include_str!("../../../kiki-core/tests/fixtures/elvis54-tid.jsonl");
        let now = ObservationTime::now();
        let base = ObservationTime {
            wall: now.wall - Duration::from_secs(10),
            instant: now.instant - Duration::from_secs(10),
        };
        let stamp = |duration: Duration| ObservationTime {
            wall: base.wall + duration,
            instant: base.instant + duration,
        };
        for (step, line) in rows.lines().skip(3).take(7).enumerate() {
            let row: serde_json::Value = serde_json::from_str(line).unwrap();
            let selected = row["buttons"][0].as_u64().unwrap();
            let mut bios: HashMap<String, ControlValue> = HashMap::new();
            bios.insert("RIO_CAP_CATRGORY".into(), ControlValue::Integer(3));
            bios.insert(
                "RIO_TID_SRC_ROLLER".into(),
                ControlValue::Integer(row["source"].as_u64().unwrap() as u16),
            );
            for button in 1..=10 {
                bios.insert(
                    format!("RIO_CAP_LIGHT_BTN{button}"),
                    ControlValue::Integer(u16::from(button == selected)),
                );
            }
            let updated: Vec<_> = bios.keys().cloned().collect();
            let start = Duration::from_millis(step as u64 * 1000);
            model.observe_f14_bios(&bios, &updated, stamp(start));
            let sample = TidSample {
                available: true,
                input: Some(String::new()),
                left: Some(row["left"].as_str().unwrap().into()),
                right: Some(row["right"].as_str().unwrap().into()),
                extra_left: Some(String::new()),
                extra_right: Some(String::new()),
                track_br: false,
                track_aspect: false,
            };
            model.observe_f14_tid(
                &sample,
                step as u64 + 1,
                "export",
                Some("export-registration"),
                None,
                stamp(start + Duration::from_millis(600)),
            );
            model.observe_f14_bios(&bios, &updated, stamp(start + Duration::from_millis(800)));
        }
        let response = serde_json::to_value(model.f14_navigation_points()).unwrap();
        let slots = response["slots"].as_array().unwrap();
        assert_eq!(slots.len(), 9);
        for name in ["WAY PT 1", "FP", "IP", "DP", "HA", "ST", "HB"] {
            let slot = slots.iter().find(|slot| slot["slot"] == name).unwrap();
            assert_eq!(slot["comparison"], "matching", "{name}: {slot}");
        }
        for name in ["WAY PT 2", "WAY PT 3"] {
            let slot = slots.iter().find(|slot| slot["slot"] == name).unwrap();
            assert_eq!(slot["mission"]["availability"], "absent");
        }
    }

    #[test]
    fn query_regression_mission_clock_gap() {
        let mut model = WorldModel::default();
        let mut peer = welcome(&OwnerHandshake::new(), "E1", "pilot");
        peer.player_epoch = None;
        apply_producer_event(&mut model, ProducerEvent::Connected(peer));
        let mut capture = |sequence: u64| {
            let envelope = serde_json::from_value(json!({
                "protocol":1,"producer_id":"kiki_export","epoch":"E1","stream_id":"E1:export",
                "sequence":sequence,"player_epoch":null,"frame_id":null,"kind":"state",
                "registration_id":"export-registration","payload":{}
            }))
            .unwrap();
            let telemetry = kiki_dcs::dcs_lua::TelemetryPayload {
                model_time_s: Some(sequence as f64),
                ..Default::default()
            };
            apply_producer_event(
                &mut model,
                ProducerEvent::Capture {
                    envelope,
                    payload: CapturePayload::Telemetry(Box::new(telemetry)),
                },
            );
            assert_eq!(
                model.query_clock_sample().unwrap().elapsed_s.value,
                Some(sequence as f64)
            );
            model.context_snapshot().observation_validity["mission_clock"].clone()
        };
        let first = capture(1);
        assert_eq!(first, capture(2));
        assert_ne!(first, capture(4));
    }

    #[test]
    fn world_model_preserves_timed_altitude_before_queueing() {
        use std::time::{Duration, Instant, SystemTime};
        let mut model = WorldModel::default();
        apply_producer_event(
            &mut model,
            ProducerEvent::Connected(welcome(&OwnerHandshake::new(), "E1", "pilot")),
        );
        let now = Instant::now();
        let capture = |model: &mut WorldModel, sequence: u64, age: u64| {
            let envelope = serde_json::from_value(json!({
                "protocol":1,"producer_id":"kiki_export","epoch":"E1","stream_id":"E1:export",
                "sequence":sequence,"player_epoch":"pilot","frame_id":null,"kind":"state",
                "registration_id":"export-registration","payload":{}
            }))
            .unwrap();
            let telemetry = kiki_dcs::dcs_lua::TelemetryPayload {
                altitude_ft_fallback: Some(1200.0),
                model_time_s: Some(50.),
                ..Default::default()
            };
            apply_producer_event(
                model,
                ProducerEvent::Timed {
                    instant: now - Duration::from_millis(age),
                    wall: SystemTime::now() - Duration::from_millis(age),
                    event: Box::new(ProducerEvent::Capture {
                        envelope,
                        payload: CapturePayload::Telemetry(Box::new(telemetry)),
                    }),
                },
            );
            model.lua_samples().copied()
        };
        assert!(capture(&mut model, 3, 4000).is_none());
        let first = capture(&mut model, 4, 300).unwrap();
        assert!(first.source_generation > 0);
        assert_eq!(first.elapsed_s.value, Some(50.));
        assert_eq!(first.rate.value, None);
        assert_eq!(
            first.elapsed_s.observed_at_ms,
            first.altitude_ft.observed_at_ms
        );
        assert_eq!(model.lua_samples().unwrap().altitude_ft, first.altitude_ft);
        let next = capture(&mut model, 5, 100).unwrap();
        assert_eq!(next.altitude_ft.value, Some(1200.0));
        assert_eq!(
            next.altitude_ft.observed_at_ms - first.altitude_ft.observed_at_ms,
            200
        );
        assert_eq!(first.source_generation, next.source_generation);
        assert_eq!(first.altitude_ft.continuity, next.altitude_ft.continuity);
    }

    #[test]
    fn accepted_f14_display_capture_retains_stream_and_sample_time() {
        let mut model = WorldModel::default();
        apply_producer_event(
            &mut model,
            ProducerEvent::Connected(welcome(&OwnerHandshake::new(), "E1", "pilot")),
        );
        let capture = |sequence, player: &str, available| {
            let envelope = serde_json::from_value(json!({
                "protocol": 1, "producer_id": "kiki_export", "epoch": "E1",
                "stream_id": "E1:export", "sequence": sequence, "player_epoch": player,
                "frame_id": null, "kind": "state", "registration_id": "export-registration",
                "game_time": {"elapsed_s": 42.0, "mission_start_s": 100.0}, "payload": {}
            }))
            .unwrap();
            let telemetry = kiki_dcs::dcs_lua::TelemetryPayload {
                aircraft_type: Some("F-14B".into()),
                seat_index: Some(if available { 0 } else { 1 }),
                f14_azimuth: Some(kiki_core::f14_display::AzimuthSample {
                    center: 0.0,
                    half_width: 40,
                    wheel: kiki_core::f14_display::Wheel::Closed,
                }),
                f14_nav_displays: Some(kiki_core::f14_nav_display::F14NavDisplays {
                    tid: kiki_core::f14_nav_display::F14TidNav {
                        available,
                        mode: available.then(|| "IN".into()),
                        sample_elapsed_s: Some(42.0),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
                f14_tid: Some(kiki_core::f14_display::TidSample {
                    available,
                    input: Some(String::new()),
                    left: Some(String::new()),
                    right: Some(String::new()),
                    extra_left: Some(String::new()),
                    extra_right: Some(String::new()),
                    track_br: false,
                    track_aspect: false,
                }),
                ..Default::default()
            };
            ProducerEvent::Capture {
                envelope,
                payload: CapturePayload::Telemetry(Box::new(telemetry)),
            }
        };
        apply_producer_event(&mut model, capture(3, "pilot", true));
        let status = serde_json::to_value(model.f14_display_status()).unwrap();
        assert_eq!(status["tid"]["capture_stream"], "E1:export");
        assert_eq!(status["tid"]["capture_sequence"], 3);
        assert_eq!(status["tid"]["game_time"]["elapsed_s"], 42.0);
        assert!(status["tid"]["observed_at_ms"].is_u64());

        apply_producer_event(&mut model, capture(4, "other-player", false));
        let status = serde_json::to_value(model.f14_display_status()).unwrap();
        assert_eq!(status["tid"]["capture_sequence"], 3);
        let nav = model.f14_navigation_status();
        assert_eq!(nav["ins"]["tid_mode"], "IN");
        assert_eq!(nav["ins"]["tid_mode_observed_at"]["model_time_s"], 42.0);
        assert_eq!(model.f14_azimuth().unwrap().0.half_width, 40);
        apply_producer_event(&mut model, capture(5, "pilot", false));
        assert!(model.f14_azimuth().is_none());
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    #[test]
    fn replay_observed_aircraft_catalog_and_midnight_clock() {
        use crate::protected_rio_transport::VerifiedCoreRelay;
        use std::sync::Arc;
        use tokio::sync::{broadcast, mpsc, RwLock};

        let mut world = WorldModel::default();
        let instance = world.context.lifecycle.core_instance_id.clone();
        let (commands, _commands) = mpsc::channel(4);
        let (overlay, _feedback) = broadcast::channel(4);
        let mut core = crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
        core.context_fence = Some(world.context.dispatch_fence.clone());
        apply_producer_event(
            &mut world,
            ProducerEvent::Connected(welcome(&OwnerHandshake::new(), "E1", "pilot")),
        );
        let world = Arc::new(RwLock::new(world));
        let core = Arc::new(RwLock::new(core));
        let mut relay = VerifiedCoreRelay::from_local_runtime(instance, &world, &core);
        let capture = |sequence: u64, aircraft: Option<&str>| {
            let player = world
                .try_read()
                .unwrap()
                .context
                .player_epoch()
                .unwrap()
                .to_owned();
            let envelope = serde_json::from_value(
                json!({"protocol":1,"producer_id":"kiki_export","epoch":"E1",
                "stream_id":"E1:export","sequence":sequence,"player_epoch":player,"frame_id":null,
                "kind":"state","registration_id":"export-registration","payload":{}}),
            )
            .unwrap();
            let telemetry = kiki_dcs::dcs_lua::TelemetryPayload {
                aircraft_type: aircraft.map(str::to_owned),
                mission_start_s: Some(86399.0),
                model_time_s: Some(2.0),
                ..Default::default()
            };
            apply_producer_event(
                &mut world.try_write().unwrap(),
                ProducerEvent::Capture {
                    envelope,
                    payload: CapturePayload::Telemetry(Box::new(telemetry)),
                },
            );
        };
        let ack = |request, publication| {
            json!({"type":"core_relay_publish_reply","request_id":request,
            "provider_id":"fixture","publication_id":publication,"result":"ok"})
        };
        let request = |call, publication| {
            json!({"type":"core_relay_invoke","provider_id":"fixture",
            "conversation_id":"replay","call_id":call,"publication_id":publication,"capability_id":"query_mission_time","read_only":true,"arguments":{}})
        };
        let end_mission = || {
            let end = serde_json::from_value(json!({"protocol":1,"producer_id":"kiki_export","epoch":"E1",
            "stream_id":"E1:export","sequence":6,"player_epoch":"pilot","frame_id":null,"kind":"lifecycle",
            "registration_id":"export-registration","payload":{"phase":"ended","lifecycle_sequence":2}})).unwrap();
            apply_producer_event(
                &mut world.try_write().unwrap(),
                ProducerEvent::Lifecycle(end),
            );
        };
        capture(1, Some("F-14B"));
        if let Ok(address) = std::env::var("KIKI_TEST_REPLAY_LISTENER") {
            use std::io::{BufRead, Write};
            use std::net::{SocketAddr, TcpStream};
            use std::time::Duration;
            let address: SocketAddr = address.parse().unwrap();
            assert!(address.ip().is_loopback());
            let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(3)).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(120)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut read = || {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                serde_json::from_str::<serde_json::Value>(&line).unwrap()
            };
            let start = read();
            let conversation = start["conversation_id"].as_str().unwrap().to_owned();
            if start["qualification"] == "catalog" {
                // Drive the actual observation reducer and verified writer from the product test.
                // Only a synthetic mission-clock read can execute in this fixture.
                let mut sequence = 1;
                let mut executions = 0;
                let mut observed_aircraft = String::new();
                // Keep replay telemetry live while the remote adapter processes speech.
                // Reintroducing a sample only at invocation is an outage and starts
                // a new catalog generation even when the aircraft name is identical.
                let (frames, incoming) = std::sync::mpsc::sync_channel(1);
                std::thread::spawn(move || {
                    for line in reader.lines() {
                        let frame =
                            serde_json::from_str::<serde_json::Value>(&line.unwrap()).unwrap();
                        if frames.send(frame).is_err() {
                            break;
                        }
                    }
                });
                let cadence = Duration::from_millis(100);
                let mut next_sample = std::time::Instant::now() + cadence;
                loop {
                    if std::time::Instant::now() >= next_sample {
                        if !observed_aircraft.is_empty() {
                            sequence += 1;
                            capture(sequence, Some(&observed_aircraft));
                        }
                        next_sample = std::time::Instant::now() + cadence;
                    }
                    let frame = match incoming.recv_timeout(
                        next_sample.saturating_duration_since(std::time::Instant::now()),
                    ) {
                        Ok(frame) => frame,
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                            panic!("qualification driver disconnected")
                        }
                    };
                    match frame["type"].as_str().unwrap() {
                        "observe" => {
                            sequence += 1;
                            if frame["new_seat"] == true {
                                apply_producer_event(
                                    &mut world.try_write().unwrap(),
                                    ProducerEvent::Updated(OwnerUpdate {
                                        protocol: 1,
                                        owner_control_sequence: 1,
                                        update: OwnerChange::PlayerBindingChanged {
                                            epoch: "E1".into(),
                                            player_epoch: Some("fixture-seat".into()),
                                        },
                                    }),
                                );
                            }
                            observed_aircraft = frame["aircraft"].as_str().unwrap().to_owned();
                            capture(sequence, Some(&observed_aircraft));
                            let packet = relay
                                .refresh(&conversation, || Some(sequence as u32 + 100))
                                .unwrap()
                                .unwrap();
                            writeln!(stream, "{packet}").unwrap();
                        }
                        "core_relay_publish_reply" => {
                            relay.receive(&conversation, &frame).unwrap();
                        }
                        "core_relay_invoke" => {
                            assert_eq!(frame["capability_id"], "query_mission_time");
                            let result = relay.receive(&conversation, &frame).unwrap().unwrap();
                            if result["result"] == "executed" {
                                executions += 1;
                            }
                            writeln!(
                                stream,
                                "{}",
                                json!({"result_frame":result,"executions":executions})
                            )
                            .unwrap();
                        }
                        "finish" => return,
                        _ => panic!("unexpected qualification frame"),
                    }
                }
            }
            relay.negotiate_inert_replay(&start["hello"]);
            let first = relay.refresh(&conversation, || Some(20)).unwrap().unwrap();
            writeln!(stream, "{first}").unwrap();
            relay.receive(&conversation, &read()).unwrap();
            let result = relay.receive(&conversation, &read()).unwrap().unwrap();
            writeln!(stream, "{result}").unwrap();
            end_mission();
            let ended = relay.refresh(&conversation, || Some(22)).unwrap().unwrap();
            writeln!(stream, "{ended}").unwrap();
            relay.receive(&conversation, &read()).unwrap();
            return;
        }
        let first = relay.refresh("replay", || Some(1)).unwrap().unwrap();
        assert_eq!(first["context"], json!({"aircraft":"F-14B"}));
        let capabilities = first["capabilities"].as_array().unwrap();
        assert_eq!(capabilities.len(), 14);
        assert!(capabilities
            .iter()
            .any(|tool| tool["id"] == "query_checklist_status" && tool["readOnly"] == true));
        assert!(capabilities
            .iter()
            .any(|tool| tool["id"] == "list_f14_navigation_points" && tool["readOnly"] == true));
        assert!(capabilities
            .iter()
            .any(|tool| tool["id"] == "query_f14_display_status"));
        relay.receive("replay", &ack(1, "p1")).unwrap();
        let result = relay
            .receive("replay", &request("1", "p1"))
            .unwrap()
            .unwrap();
        assert_eq!(
            result["output"]["data"],
            json!({"status":"partial","data":{"elapsed":2.0}})
        );
        let proof = &result["output"]["observation"];
        assert_eq!(proof["context_scope_id"], first["context_scope_id"]);
        let clock_token = first["observation_validity"]["mission_clock"]
            .as_str()
            .filter(|token| !token.is_empty())
            .expect("clock validity token");
        assert_eq!(proof["dependencies"], json!({"mission_clock": clock_token}));
        capture(2, Some("Trainer"));
        let other = relay.refresh("replay", || Some(2)).unwrap().unwrap();
        assert_eq!(other["capabilities"].as_array().unwrap().len(), 7);
        capture(3, Some("F-14B"));
        relay.receive("replay", &ack(2, "p2")).unwrap();
        assert_eq!(
            relay
                .receive("replay", &request("2", "p2"))
                .unwrap()
                .unwrap()["result"],
            "rejected"
        );
        let restored = relay.refresh("replay", || Some(3)).unwrap().unwrap();
        assert_eq!(restored["capabilities"], first["capabilities"]);
        assert_eq!(restored["context"], first["context"]);
        relay.receive("replay", &ack(3, "p3")).unwrap();
        apply_producer_event(
            &mut world.try_write().unwrap(),
            ProducerEvent::Updated(OwnerUpdate {
                protocol: 1,
                owner_control_sequence: 1,
                update: OwnerChange::PlayerBindingChanged {
                    epoch: "E1".into(),
                    player_epoch: Some("second-seat".into()),
                },
            }),
        );
        capture(4, Some("F-14B"));
        let seat = relay.refresh("replay", || Some(7)).unwrap().unwrap();
        assert_eq!(seat["context"], restored["context"]);
        assert_eq!(seat["capabilities"], restored["capabilities"]);
        assert_ne!(seat["context_scope_id"], restored["context_scope_id"]);
        relay.receive("replay", &ack(7, "seat")).unwrap();
        capture(5, Some("F-14A-135-GR"));
        let variant = relay.refresh("replay", || Some(4)).unwrap().unwrap();
        assert_ne!(variant["context"], first["context"]);
        assert_eq!(variant["capabilities"], first["capabilities"]);
        relay.receive("replay", &ack(4, "p4")).unwrap();
        capture(6, None);
        let anonymous = relay.refresh("replay", || Some(5)).unwrap().unwrap();
        assert_eq!(anonymous["context"], json!({}));
        assert_eq!(anonymous["capabilities"].as_array().unwrap().len(), 1);
        assert_eq!(anonymous["capabilities"][0]["purpose"], "mission_time");
        relay.receive("replay", &ack(5, "p5")).unwrap();
        end_mission();
        let ended = relay.refresh("replay", || Some(6)).unwrap().unwrap();
        assert_eq!(ended["availability"], "unavailable");
        assert_eq!(ended["capabilities"], json!([]));
        let mut expected: serde_json::Value =
            serde_json::from_str(include_str!("../../../../test-data/core-clock-replay.json"))
                .unwrap();
        // Keep runtime-generated identities, including all repeated references.
        assert_ne!(
            first["activity_definition"]["definition_revision"],
            ended["activity_definition"]["definition_revision"]
        );
        for (key, frame) in [("publication", &first), ("ended", &ended)] {
            let revision = &frame["activity_definition"]["definition_revision"];
            uuid::Uuid::parse_str(revision.as_str().unwrap()).unwrap();
            expected[key]["activity_definition"]["definition_revision"] = revision.clone();
            expected[key]["source_instance_id"] = frame["source_instance_id"].clone();
            expected[key]["context_scope_id"] = frame["context_scope_id"].clone();
            assert!(frame["observation_revision"].is_string());
            assert!(frame["transition_revision"].is_string());
            expected[key]["observation_revision"] = frame["observation_revision"].clone();
            expected[key]["transition_revision"] = frame["transition_revision"].clone();
        }
        // Tokens include runtime-specific source state. Their relation to the
        // clock proof is asserted above; preserve their opaque values here.
        expected["publication"]["observation_validity"] = first["observation_validity"].clone();
        expected["ended"]["observation_validity"] = ended["observation_validity"].clone();
        assert_eq!(
            json!({"publication":first,"clock":result["output"]["data"],"ended":ended}),
            expected
        );
    }

    fn state(player: &str, unit: u64, coalition: &str, text: &str) -> ProducerEvent {
        use kiki_dcs::vaicom::chunks::{Chunk2Payload, Chunk3Payload};
        use kiki_dcs::vaicom::state::VaicomState;
        let envelope = serde_json::from_value(json!({
            "protocol":1,"producer_id":"kiki_panel_state","epoch":"E1","stream_id":"state",
            "sequence":1,"player_epoch":player,"frame_id":"complete-frame","kind":"state",
            "registration_id":"state-registration","payload":{}
        }))
        .unwrap();
        ProducerEvent::Capture {
            envelope: Box::new(envelope),
            payload: CapturePayload::State {
                game_time: None,
                state: Box::new(VaicomState {
                    chunk2: Some(Chunk2Payload {
                        id: Some("F-14B".into()),
                        playerunitid: Some(unit),
                        playercoalition: Some(coalition.into()),
                        ..Default::default()
                    }),
                    chunk3: Some(Chunk3Payload {
                        missiontitle: Some("Same title".into()),
                        missionbriefing: Some(text.into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
            },
        }
    }

    #[test]
    fn panel_slot_transition_retires_previous_lua_identity_and_readings() {
        let mut model = WorldModel::default();
        apply_producer_event(
            &mut model,
            ProducerEvent::Connected(welcome(&OwnerHandshake::new(), "E1", "pilot")),
        );
        apply_producer_event(&mut model, state("pilot", 1, "blue", "briefing"));
        let mut sample = kiki_core::context_v2::LuaSnapshot {
            aircraft_type: Some("F-14B".into()),
            altitude_ft: Some(1000.0),
            ..Default::default()
        };
        model.update_from_associated_lua(&sample);
        let revision = model.relay_aircraft_scope().0;
        apply_producer_event(&mut model, state("pilot", 2, "blue", "briefing"));
        assert_ne!(model.relay_aircraft_scope().0, revision);
        assert_eq!(model.relay_aircraft_scope().1, None);
        sample.altitude_ft = None;
        model.update_from_associated_lua(&sample);
        assert_eq!(model.relay_aircraft_scope().1, Some("F-14B"));
        assert_eq!(model.snapshot_v2.lua.altitude_ft, None);
        sample.aircraft_type = Some("Trainer".into());
        model.update_from_associated_lua(&sample);
        assert_eq!(model.relay_aircraft_scope().1, None);
    }

    #[test]
    fn mission_references_survive_verified_seat_only_recollection_and_expire_on_slot_change() {
        let mut model = WorldModel::default();
        let mut handshake = OwnerHandshake::new();
        let mut first = welcome(&handshake, "E1", "pilot");
        first
            .owner_snapshot
            .as_mut()
            .unwrap()
            .registrations
            .push(Registration {
                registration_id: "state-registration".into(),
                producer_id: "kiki_panel_state".into(),
                stream_id: "state".into(),
                epoch: "E1".into(),
                player_epoch: Some("pilot".into()),
            });
        let mut source = ProducerSession::new(handshake.accept(&first).unwrap());
        let registrations = first.owner_snapshot.as_ref().unwrap().registrations.clone();
        apply_producer_event(&mut model, ProducerEvent::Connected(first));
        apply_producer_event(&mut model, state("pilot", 42, "blue", "Original plan"));
        let mission = model.context.lifecycle.binding();
        let reference = model.context.lifecycle.reference_revision;
        let delayed = state("pilot", 42, "blue", "Stale plan");
        let player_update_sequence = registrations.len() as u64 + 1;
        // Production renewPlayer must revoke player registrations before the
        // owner can admit PlayerBindingChanged. Exercise that required order.
        for (index, registration) in registrations.into_iter().enumerate() {
            let update = OwnerUpdate {
                protocol: 1,
                owner_control_sequence: index as u64 + 1,
                update: OwnerChange::RegistrationRevoked { registration },
            };
            source.apply(&update).unwrap();
            apply_producer_event(&mut model, ProducerEvent::Updated(update));
        }
        let update = OwnerUpdate {
            protocol: 1,
            owner_control_sequence: player_update_sequence,
            update: OwnerChange::PlayerBindingChanged {
                epoch: "E1".into(),
                player_epoch: Some("rio".into()),
            },
        };
        source.apply(&update).unwrap();
        apply_producer_event(&mut model, ProducerEvent::Updated(update));
        assert!(model.comms.as_ref().unwrap().mission.briefing.is_none());
        assert!(!model
            .context
            .dispatch_fence
            .lock()
            .unwrap()
            .permits(&mission));
        assert!(!apply_producer_event(&mut model, delayed).0);
        assert_eq!(model.context.lifecycle.reference_revision, reference);
        apply_producer_event(&mut model, state("rio", 42, "blue", "Original plan"));
        assert_eq!(model.context.lifecycle.reference_revision, reference);
        assert_eq!(
            model.comms.as_ref().unwrap().mission.briefing.as_deref(),
            Some("Original plan")
        );
        apply_producer_event(&mut model, state("rio", 42, "blue", "Edited plan"));
        assert!(model.context.lifecycle.reference_revision > reference);
        let edited = model.context.lifecycle.reference_revision;
        apply_producer_event(&mut model, state("rio", 43, "red", "Other slot plan"));
        assert!(model.context.lifecycle.reference_revision > edited);
        assert_eq!(
            model.comms.as_ref().unwrap().mission.briefing.as_deref(),
            Some("Other slot plan")
        );
        assert!(mission.mission_matches(&model.context.lifecycle.binding()));
    }

    #[tokio::test]
    async fn revoked_registration_withdraws_mission_reads_and_expires_cursors_on_recollection() {
        use std::sync::{atomic::AtomicBool, Arc};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::{TcpListener, TcpStream};
        use tokio::sync::{broadcast, mpsc, RwLock};

        async fn query(addr: std::net::SocketAddr, body: serde_json::Value) -> serde_json::Value {
            let body = body.to_string();
            let mut stream = TcpStream::connect(addr).await.unwrap();
            stream.write_all(format!("POST /v1/context/query HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer revocation-test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).await.unwrap();
            serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
        }

        let mut model = WorldModel::default();
        apply_producer_event(
            &mut model,
            ProducerEvent::Connected(welcome(&OwnerHandshake::new(), "E1", "pilot")),
        );
        let collection = state("pilot", 42, "blue", &"Planned text. ".repeat(800));
        apply_producer_event(&mut model, collection.clone());
        let binding = model.context.lifecycle.binding();
        let reference = model.context.lifecycle.reference_revision;
        let world = Arc::new(RwLock::new(model));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (shutdown, stop) = broadcast::channel(1);
        let (commands, _receiver) = mpsc::channel(1);
        let (overlay, _) = broadcast::channel(1);
        let core = super::super::CoreRuntime::new(commands, false, overlay, None, None, None);
        let server = tokio::spawn(kiki_api::server::serve_http_listener(
            listener,
            Arc::new(RwLock::new(core)),
            world.clone(),
            kiki_api::StreamBroadcaster::new(Box::new(kiki_dcs::dcs_bios::DcsControlCatalog::new(
                Default::default(),
            ))),
            Arc::new(AtomicBool::new(false)),
            stop,
            Some(Arc::from("revocation-test")),
        ));
        let mut request = json!({"version":1,"call_id":"mission", "binding":binding,
            "query":{"kind":"mission","section":"briefing","cursor":null}});
        let first = query(addr, request.clone()).await;
        assert_eq!(first["status"], "partial");
        let cursor = first["next_cursor"].as_str().unwrap().to_owned();
        let untouched_cursor = query(addr, request.clone()).await["next_cursor"]
            .as_str()
            .unwrap()
            .to_owned();
        let revoked = ProducerEvent::Updated(OwnerUpdate {
            protocol: 1,
            owner_control_sequence: 1,
            update: OwnerChange::RegistrationRevoked {
                registration: Registration {
                    registration_id: "state-registration".into(),
                    producer_id: "kiki_panel_state".into(),
                    stream_id: "state".into(),
                    epoch: "E1".into(),
                    player_epoch: Some("pilot".into()),
                },
            },
        });
        {
            let mut model = world.write().await;
            apply_producer_event(&mut model, revoked.clone());
        }
        let withdrawn = query(addr, request.clone()).await;
        assert_eq!(withdrawn["status"], "unavailable");
        assert!(withdrawn["data"].is_null());
        request["query"]["cursor"] = json!(cursor);
        let cursor_during_loss = query(addr, request.clone()).await;
        assert_eq!(cursor_during_loss["status"], "unavailable");
        assert!(cursor_during_loss["data"].is_null());
        assert!(cursor_during_loss["next_cursor"].is_null());
        {
            let mut model = world.write().await;
            assert!(binding.mission_matches(&model.context.lifecycle.binding()));
            apply_producer_event(&mut model, collection);
            assert!(model.context.lifecycle.reference_revision > reference);
        }
        request["query"]["cursor"] = json!(untouched_cursor);
        assert_eq!(
            query(addr, request.clone()).await["error"],
            "cursor_expired"
        );
        request["query"]["cursor"] = serde_json::Value::Null;
        let recovered = query(addr, request.clone()).await;
        assert_eq!(recovered["status"], "partial");
        request["query"]["cursor"] = recovered["next_cursor"].clone();
        let seat_reference = world.read().await.context.lifecycle.reference_revision;
        {
            let mut model = world.write().await;
            apply_producer_event(&mut model, revoked);
        }
        assert_eq!(query(addr, request.clone()).await["status"], "unavailable");
        {
            let mut model = world.write().await;
            apply_producer_event(
                &mut model,
                ProducerEvent::Updated(OwnerUpdate {
                    protocol: 1,
                    owner_control_sequence: 2,
                    update: OwnerChange::PlayerBindingChanged {
                        epoch: "E1".into(),
                        player_epoch: Some("rio".into()),
                    },
                }),
            );
            apply_producer_event(
                &mut model,
                state("rio", 42, "blue", &"Planned text. ".repeat(800)),
            );
            assert_eq!(model.context.lifecycle.reference_revision, seat_reference);
        }
        let continued = query(addr, request).await;
        assert_eq!(continued["status"], "partial");
        assert!(continued["error"].is_null());
        shutdown.send(()).unwrap();
        server.await.unwrap();
    }

    #[test]
    fn queued_older_observations_cannot_reopen_a_newer_adapter_dispatch_barrier() {
        let mut model = WorldModel::default();
        model.context.active("E1", Some("pilot"));
        let original = model.context.lifecycle.binding();
        let fence = model.context.dispatch_fence.clone();
        let handshake_revision = fence.lock().unwrap().withdraw_for_observation();
        let player_revision = fence.lock().unwrap().withdraw_for_observation();
        let hello = OwnerHandshake::new();
        apply_producer_event(
            &mut model,
            ProducerEvent::Observed {
                revision: handshake_revision,
                event: Box::new(ProducerEvent::Connected(welcome(&hello, "E1", "pilot"))),
            },
        );
        assert!(!fence.lock().unwrap().permits(&original));
        assert!(!model.context.player_available());
        apply_producer_event(
            &mut model,
            ProducerEvent::Observed {
                revision: player_revision,
                event: Box::new(ProducerEvent::Updated(OwnerUpdate {
                    protocol: 1,
                    owner_control_sequence: 1,
                    update: OwnerChange::PlayerBindingChanged {
                        epoch: "E1".into(),
                        player_epoch: Some("rio".into()),
                    },
                })),
            },
        );
        let current = model.context.lifecycle.binding();
        assert_eq!(original.generation, current.generation);
        assert!(!fence.lock().unwrap().permits(&original));
        assert!(fence.lock().unwrap().permits(&current));
    }

    #[test]
    fn reference_publication_rechecks_registration_at_the_world_model_boundary() {
        let mut handshake = OwnerHandshake::new();
        let connected = welcome(&handshake, "E1", "pilot");
        let mut source = ProducerSession::new(handshake.accept(&connected).unwrap());
        let mut model = WorldModel::default();
        apply_producer_event(&mut model, ProducerEvent::Connected(connected.clone()));
        model.update_from_associated_vaicom(&kiki_core::comms::VaicomSnapshot {
            player: kiki_core::comms::PlayerInfo {
                unit_id: Some(42),
                coalition: Some("BLUE".into()),
                ..Default::default()
            },
            ..Default::default()
        });
        let capture: ProducerEnvelope = serde_json::from_value(json!({
            "protocol":1,"producer_id":"kiki_export","epoch":"E1","stream_id":"E1:export",
            "sequence":1,"player_epoch":"pilot","frame_id":null,"kind":"references",
            "registration_id":"export-registration","payload":{"source":"ownship_route",
            "available":true,"omitted_count":0,"limitations":[],"references":[{
                "id":"route:1","label":"WAY PT 1","kind":"waypoint","meaning":"planned_location",
                "position":{"latitude_deg":36.2,"longitude_deg":-115.0,"altitude_m":null}
            }]}
        }))
        .unwrap();
        let admitted = source.accept(capture.clone()).unwrap().unwrap();
        let delayed = admitted.clone();
        assert!(apply_producer_event(&mut model, admitted).0);
        let revision = model.context.lifecycle.reference_revision;
        assert_eq!(
            model
                .navigation_query("references", &["route:1".into()], "q".into())
                .status,
            "ok"
        );
        let revoke = OwnerUpdate {
            protocol: 1,
            owner_control_sequence: 1,
            update: OwnerChange::RegistrationRevoked {
                registration: connected.owner_snapshot.unwrap().registrations.remove(0),
            },
        };
        source.apply(&revoke).unwrap();
        assert!(apply_producer_event(&mut model, ProducerEvent::Updated(revoke)).0);
        assert!(!apply_producer_event(&mut model, delayed).0);
        assert!(source.accept(capture).unwrap().is_none());
        assert_eq!(
            model
                .navigation_query("references", &["route:1".into()], "q".into())
                .status,
            "unavailable"
        );
        assert_eq!(model.context.lifecycle.reference_revision, revision);
    }

    #[test]
    fn real_producer_admission_drives_atomic_player_withdrawal_and_recovery() {
        let mut handshake = OwnerHandshake::new();
        let first = welcome(&handshake, "E1", "pilot");
        let mut source = ProducerSession::new(handshake.accept(&first).unwrap());
        let mut model = WorldModel::default();
        assert!(apply_producer_event(&mut model, ProducerEvent::Connected(first.clone())).0);
        let original = model.context.lifecycle.binding();
        let envelope: ProducerEnvelope = serde_json::from_value(json!({
            "protocol":1,"producer_id":"kiki_export","epoch":"E1","stream_id":"E1:export",
            "sequence":1,"player_epoch":"pilot","frame_id":"frame-1","kind":"state",
            "registration_id":"export-registration","payload":{"indicated_airspeed_kt":250.0,"mission_start_s":86390.5,"model_time_s":11.7,
                "ownship_position":{"latitude_deg":36.2,"longitude_deg":-115.0,"altitude_m":null},
                "magnetic_yaw_rad":-std::f64::consts::FRAC_PI_2}
        }))
        .unwrap();
        let capture = source.accept(envelope.clone()).unwrap().unwrap();
        let delayed = capture.clone();
        assert!(apply_producer_event(&mut model, capture).0);
        assert_eq!(model.mission_clock_seconds(), Ok(2));
        assert_eq!(model.snapshot_v2.lua.ias_kts, Some(250.0));
        assert_eq!(
            model.snapshot_for_publication().lua.magnetic_heading_deg,
            Some(270.0)
        );
        assert!(model
            .snapshot_for_publication()
            .lua
            .ownship_position
            .is_some());
        assert!(source.accept(envelope).unwrap().is_none());
        model.restore_mission_transcripts();
        let revoke = OwnerUpdate {
            protocol: 1,
            owner_control_sequence: 1,
            update: OwnerChange::RegistrationRevoked {
                registration: first.owner_snapshot.unwrap().registrations.remove(0),
            },
        };
        source.apply(&revoke).unwrap();
        apply_producer_event(&mut model, ProducerEvent::Updated(revoke));
        let change = OwnerUpdate {
            protocol: 1,
            owner_control_sequence: 2,
            update: OwnerChange::PlayerBindingChanged {
                epoch: "E1".into(),
                player_epoch: Some("rio".into()),
            },
        };
        source.apply(&change).unwrap();
        assert!(apply_producer_event(&mut model, ProducerEvent::Updated(change)).0);
        let snapshot = model.context_snapshot();
        assert_eq!(snapshot.binding.generation, original.generation);
        assert_eq!(snapshot.binding.mission_id, original.mission_id);
        assert!(snapshot.binding.player_revision > original.player_revision);
        assert!(model.snapshot_for_publication().lua.ias_kts.is_none());
        assert!(model
            .snapshot_for_publication()
            .lua
            .ownship_position
            .is_none());
        assert!(!model
            .context
            .dispatch_fence
            .lock()
            .unwrap()
            .permits(&original));
        assert!(!apply_producer_event(&mut model, delayed).0);
        assert_eq!(model.mission_clock_seconds(), Err("unavailable"));
        assert!(model
            .snapshot_for_publication()
            .lua
            .magnetic_heading_deg
            .is_none());
        assert!(model.snapshot_for_publication().lua.ias_kts.is_none());
        assert!(apply_producer_event(&mut model, ProducerEvent::Lost).0);
        assert!(!apply_producer_event(&mut model, ProducerEvent::Lost).0);
        let mut reconnect = OwnerHandshake::new();
        let restored = welcome(&reconnect, "E1", "rio");
        reconnect.accept(&restored).unwrap();
        apply_producer_event(&mut model, ProducerEvent::Connected(restored));
        assert_eq!(model.context.lifecycle.mission_id, original.mission_id);
        assert!(model.context.lifecycle.generation > original.generation);
        let mut restart = OwnerHandshake::new();
        let restarted = welcome(&restart, "E2", "pilot");
        restart.accept(&restarted).unwrap();
        apply_producer_event(&mut model, ProducerEvent::Connected(restarted));
        assert_ne!(model.context.lifecycle.mission_id, original.mission_id);
    }
}
