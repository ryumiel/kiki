//! Consume admitted #493 observations under the same WorldModel publication lock.

use kiki_api::world_model::WorldModel;
use kiki_core::mission_context::LifecycleReason;
use kiki_dcs::producer::{CapturePayload, OwnerChange, OwnerPhase, ProducerEvent};

/// Returns publication change and any radio accepted by the mission reducer.
/// Adapter events are already challenged,
/// ordered, registration-admitted and assembled; no UDP arrival creates identity.
pub(super) fn apply_producer_event(
    model: &mut WorldModel,
    event: ProducerEvent,
) -> (bool, Option<Box<kiki_dcs::vaicom::protocol::RadioEvent>>) {
    let previous = model.context.lifecycle.binding();
    let mut withdraw = false;
    let mut published = false;
    let mut accepted_radio = None;
    let mut registrations = None;
    match event {
        ProducerEvent::Observed { revision, event } => {
            if revision < model.context.observation_revision {
                return (false, None);
            }
            model.context.observation_revision = revision;
            let changed = apply_producer_event(model, *event);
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
                }
            }
            OwnerChange::RegistrationRevoked { registration } => {
                published = model.mark_radio_incomplete();
                published |= model.revoke_navigation_registration(&registration.registration_id);
            }
            OwnerChange::RegistrationIssued { registration } => {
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
                    withdraw = model.context.end(epoch);
                }
                // Active sessions are established by challenged welcomes, never
                // promoted from data. Duplicate active notifications are harmless.
            }
        }
        ProducerEvent::Lost => {
            model.mark_radio_incomplete();
            withdraw = model.context.unknown(LifecycleReason::SourceLost);
        }
        ProducerEvent::Capture { envelope, payload } => {
            let current_mission = model.context.lifecycle.status
                == kiki_core::mission_context::LifecycleStatus::Active
                && envelope.epoch.is_some()
                && envelope.epoch == model.context.lifecycle.producer_epoch;
            match payload {
                CapturePayload::Telemetry(telemetry)
                    if model.context.accepts_capture(
                        envelope.epoch.as_deref(),
                        envelope.player_epoch.as_deref(),
                    ) =>
                {
                    model.update_from_associated_lua(&kiki_dcs::dcs_lua::lua_payload_to_snapshot(
                        &telemetry,
                    ));
                    published = true;
                }
                CapturePayload::State(state)
                    if model.context.accepts_capture(
                        envelope.epoch.as_deref(),
                        envelope.player_epoch.as_deref(),
                    ) =>
                {
                    let snapshot = kiki_dcs::vaicom::vaicom_state_to_snapshot(&state);
                    // Coalition/reference changes cannot leave previously authorized
                    // briefing/addressing projections visible during replacement.
                    if model
                        .comms
                        .as_ref()
                        .is_some_and(|old| old.player.coalition != snapshot.player.coalition)
                    {
                        model.withdraw_context(false);
                    }
                    model.update_from_associated_vaicom(&snapshot);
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
                                timestamp: std::time::SystemTime::now()
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .unwrap_or_default()
                                    .as_millis() as u64,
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
            "registration_id":"export-registration","payload":{"indicated_airspeed_kt":250.0,
                "ownship_position":{"latitude_deg":36.2,"longitude_deg":-115.0,"altitude_m":null},
                "magnetic_yaw_rad":-std::f64::consts::FRAC_PI_2}
        }))
        .unwrap();
        let capture = source.accept(envelope.clone()).unwrap().unwrap();
        let delayed = capture.clone();
        assert!(apply_producer_event(&mut model, capture).0);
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
