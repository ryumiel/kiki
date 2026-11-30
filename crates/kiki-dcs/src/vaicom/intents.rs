use crate::vaicom::client::VaicomClient;
use crate::vaicom::radio::VaicomRadioState;
use crate::vaicom::recipients::RecipientRegistry;
use kiki_core::intents::catalog::IntentCatalog;

pub use super::comm_types::{CommError, CommResult};
pub use super::intent_map::{command_insert_and_parameters, find_vaicom_mapping, INTENT_TO_VAICOM};

const FUZZY_THRESHOLD: f64 = 0.8;
const MAX_SUGGESTIONS: usize = 3;

pub async fn execute_comm_intent(
    client: &VaicomClient,
    catalog: &IntentCatalog,
    intent_id: &str,
    recipient_name: Option<String>,
    recipient_unit_id: Option<u64>,
    radio_state: &VaicomRadioState,
    registry: &RecipientRegistry,
) -> Result<CommResult, CommError> {
    let resolved = recipient_name.as_deref().and_then(|name| {
        registry
            .find_exact(name)
            .or_else(|| registry.find_fuzzy(name, FUZZY_THRESHOLD).first().copied())
    });
    let recipient = ResolvedRecipient {
        name: recipient_name,
        unit: recipient_unit_id,
        entry: resolved,
    };
    execute_resolved(client, catalog, intent_id, recipient, radio_state, registry).await
}

struct ResolvedRecipient<'a> {
    name: Option<String>,
    unit: Option<u64>,
    entry: Option<&'a super::chunks::Recipient>,
}

pub async fn execute_queued_comm(
    client: &VaicomClient,
    catalog: &IntentCatalog,
    intent_id: &str,
    payload: &crate::dcs_lua::protocol::CommSendPayload,
    radio_state: &VaicomRadioState,
    registry: &RecipientRegistry,
    player_unit: Option<u64>,
) -> Result<CommResult, CommError> {
    use kiki_core::routing::CommAudience;
    let name = payload.transport_recipient();
    if let Some(CommAudience::NumberedRadioCheck { unit_id }) = payload.audience {
        let mut matches = registry.iter_by_category().filter(|(category, rec)| {
            category.eq_ignore_ascii_case("Flight")
                && rec.id == unit_id
                && Some(rec.callsign.as_str()) == name
        });
        let entry = match (matches.next(), matches.next()) {
            (Some((_, entry)), None)
                if intent_id == "COMMS.FLIGHT_RADIO_CHECK"
                    && unit_id != 0
                    && Some(unit_id) != player_unit
                    && (entry.freq.is_some()
                        || entry
                            .altfreq
                            .as_ref()
                            .is_some_and(|freqs| !freqs.is_empty())) =>
            {
                entry
            }
            _ => {
                return Ok(CommResult::Blocked {
                    reason: "RECIPIENT_NOT_AVAILABLE".into(),
                    suggestions: vec![],
                })
            }
        };
        let recipient = ResolvedRecipient {
            name: name.map(str::to_owned),
            unit: Some(unit_id),
            entry: Some(entry),
        };
        return execute_resolved(client, catalog, intent_id, recipient, radio_state, registry)
            .await;
    }
    let unit = name
        .and_then(|name| registry.find_exact(name))
        .map(|rec| rec.id);
    execute_comm_intent(
        client,
        catalog,
        intent_id,
        name.map(str::to_owned),
        unit,
        radio_state,
        registry,
    )
    .await
}

async fn execute_resolved(
    client: &VaicomClient,
    catalog: &IntentCatalog,
    intent_id: &str,
    recipient: ResolvedRecipient<'_>,
    radio_state: &VaicomRadioState,
    registry: &RecipientRegistry,
) -> Result<CommResult, CommError> {
    let entry = catalog
        .find_by_id(intent_id)
        .ok_or_else(|| CommError::UnknownIntent {
            intent_id: intent_id.to_string(),
        })?;
    if entry.vaicom_message_key.is_none() || entry.vaicom_message_id.is_none() {
        return Ok(CommResult::Blocked {
            reason: "NOT_IMPLEMENTED".into(),
            suggestions: vec![],
        });
    }
    let category = entry
        .routing_category
        .ok_or_else(|| CommError::UnknownIntent {
            intent_id: intent_id.to_string(),
        })?;
    let mapping = find_vaicom_mapping(intent_id)?;

    let (_, dcsid, wmsg_id) = mapping;
    let reccat = category.vaicom_reccat();

    if !category.requires_ics() {
        if let Some(ref name) = recipient.name {
            match recipient.entry {
                Some(rec) => {
                    let mut frequencies = rec
                        .freq
                        .iter()
                        .chain(rec.altfreq.iter().flatten())
                        .copied()
                        .peekable();
                    if frequencies.peek().is_some()
                        && !frequencies.any(|frequency| radio_state.is_tuned_to(frequency))
                    {
                        return Ok(CommResult::Blocked {
                            reason: "FREQ_MISMATCH".to_string(),
                            suggestions: vec![],
                        });
                    }
                }
                None => {
                    let suggestions = registry.suggest_alternatives(name, MAX_SUGGESTIONS);
                    return Ok(CommResult::Blocked {
                        reason: "RECIPIENT_NOT_AVAILABLE".to_string(),
                        suggestions,
                    });
                }
            }
        }
    }
    let (insert, parameters) = command_insert_and_parameters(intent_id, category);

    client
        .send_aicomms(
            wmsg_id,
            dcsid.to_string(),
            reccat.to_string(),
            recipient.unit.unwrap_or(0),
            recipient.name.unwrap_or_default(),
            insert,
            parameters,
        )
        .await
        .map_err(|e| CommError::VaicomError(e.to_string()))?;

    Ok(CommResult::Executed)
}

/// Send a VAICOM intent directly without radio/recipient validation.
/// For CLI testing tools - bypasses frequency checks and recipient registry.
pub async fn send_intent_direct(
    client: &VaicomClient,
    catalog: &IntentCatalog,
    intent_id: &str,
) -> Result<CommResult, CommError> {
    let entry = catalog
        .find_by_id(intent_id)
        .ok_or_else(|| CommError::UnknownIntent {
            intent_id: intent_id.to_string(),
        })?;
    if entry.vaicom_message_key.is_none() || entry.vaicom_message_id.is_none() {
        return Ok(CommResult::Blocked {
            reason: "NOT_IMPLEMENTED".into(),
            suggestions: vec![],
        });
    }
    let category = entry
        .routing_category
        .ok_or_else(|| CommError::UnknownIntent {
            intent_id: intent_id.to_string(),
        })?;
    let (_, dcsid, wmsg_id) = find_vaicom_mapping(intent_id)?;
    let reccat = category.vaicom_reccat();
    let (insert, parameters) = command_insert_and_parameters(intent_id, category);

    client
        .send_aicomms(
            wmsg_id,
            dcsid.to_string(),
            reccat.to_string(),
            0,
            String::new(),
            insert,
            parameters,
        )
        .await
        .map_err(|e| CommError::VaicomError(e.to_string()))?;

    Ok(CommResult::Executed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vaicom::chunks::{Chunk2Payload, Chunk4Payload, RadioInfo, Recipient};
    use crate::vaicom::state::VaicomState;
    use kiki_core::intents::catalog::RoutingCategory;
    use std::collections::HashMap;

    fn make_radio_state(freqs: Vec<f64>) -> VaicomRadioState {
        let radios = freqs
            .into_iter()
            .enumerate()
            .map(|(i, freq)| RadioInfo {
                name: format!("Radio{}", i),
                freq,
                modulation: Some("AM".to_string()),
                volume: Some(1.0),
                guard: Some(false),
                on: None,
                intercom: None,
                deviceid: None,
                isavailable: None,
                am: None,
                fm: None,
            })
            .collect();
        let chunk2 = Chunk2Payload {
            radios: Some(radios),
            ..Default::default()
        };
        VaicomRadioState::from_chunk2(&chunk2)
    }

    fn make_registry_with_recipients(recipients: Vec<(&str, Option<f64>)>) -> RecipientRegistry {
        let mut state = VaicomState::default();
        let mut chunk4_recipients = HashMap::new();
        chunk4_recipients.insert(
            "Tanker".to_string(),
            recipients
                .into_iter()
                .enumerate()
                .map(|(i, (callsign, freq))| Recipient {
                    id: i as u64 + 1,
                    callsign: callsign.to_string(),
                    freq,
                    ..Default::default()
                })
                .collect(),
        );
        state.chunk4 = Some(Chunk4Payload {
            availablerecipients: Some(chunk4_recipients),
        });
        RecipientRegistry::from_state(&state)
    }

    #[test]
    fn test_routing_category_vaicom_reccat() {
        assert_eq!(RoutingCategory::Tanker.vaicom_reccat(), "Tanker");
        assert_eq!(RoutingCategory::Awacs.vaicom_reccat(), "AWACS");
        assert_eq!(RoutingCategory::Atc.vaicom_reccat(), "ATC");
        assert_eq!(RoutingCategory::Carrier.vaicom_reccat(), "ATC");
        assert_eq!(RoutingCategory::Wingman.vaicom_reccat(), "Flight");
        assert_eq!(RoutingCategory::Ground.vaicom_reccat(), "Crew");
        assert_eq!(RoutingCategory::Jester.vaicom_reccat(), "Crew");
        assert_eq!(RoutingCategory::Jtac.vaicom_reccat(), "JTAC");
    }

    #[test]
    fn test_intent_mapping_completeness() {
        let catalog = IntentCatalog::load_default().expect("Failed to load intent catalog");
        for intent in catalog
            .get_all()
            .into_iter()
            .filter(|i| i.id.starts_with("COMMS."))
        {
            let mapping = INTENT_TO_VAICOM.iter().find(|(id, _, _)| *id == intent.id);
            if intent.vaicom_message_key.is_none() && intent.vaicom_message_id.is_none() {
                assert!(
                    mapping.is_none(),
                    "Unimplemented intent {} has a fallback",
                    intent.id
                );
                assert!(
                    matches!(
                        intent.id.as_str(),
                        "COMMS.CARRIER_BOLTER"
                            | "COMMS.CARRIER_WAVEOFF"
                            | "COMMS.CARRIER_DECLARE_EMERGENCY"
                            | "COMMS.CARRIER_REQUEST_TAXI_TO_CAT"
                    ),
                    "Unexpected unmapped intent {}",
                    intent.id
                );
                assert!(intent.vaicom_slug.is_none());
                continue;
            }
            assert!(
                mapping.is_some(),
                "Intent {} is missing VAICOM mapping",
                intent.id
            );
        }
    }

    #[test]
    fn test_vaicom_mappings_have_comm_intents() {
        let catalog = IntentCatalog::load_default().expect("Failed to load intent catalog");
        for (id, _, _) in INTENT_TO_VAICOM {
            let exists = catalog.get_all().iter().any(|i| i.id == *id);
            assert!(
                exists,
                "VAICOM mapping ID {} does not exist in intent catalog",
                id
            );
        }
    }

    #[test]
    fn test_vaicom_mapping_parity_with_catalog_metadata() {
        let catalog = IntentCatalog::load_default().expect("Failed to load intent catalog");
        let mut ids = std::collections::HashSet::new();

        for (id, expected_key, expected_msg_id) in INTENT_TO_VAICOM {
            assert!(ids.insert(id), "Duplicate VAICOM mapping for {id}");
            let entry = catalog
                .find_by_id(id)
                .unwrap_or_else(|| panic!("missing intent in catalog: {}", id));

            let actual_key = entry.vaicom_message_key.as_deref();
            assert_eq!(
                actual_key,
                Some(*expected_key),
                "VAICOM key mismatch for {}",
                id
            );

            assert_eq!(
                entry.vaicom_message_id,
                Some(*expected_msg_id),
                "VAICOM message ID mismatch for {}",
                id
            );

            if let Some(legacy_slug) = entry.vaicom_slug.as_deref() {
                assert_eq!(
                    legacy_slug, *expected_key,
                    "Legacy VAICOM slug mismatch for {}",
                    id
                );
            }
        }
    }

    // Expectations come from DCS F-14 comm.lua (NM -> metres, flight selector 5)
    // and Common/JTAC.lua (minutes -> seconds), not the production mapping table.
    #[tokio::test]
    async fn numeric_variants_survive_production_udp_serialization() {
        let catalog = IntentCatalog::load_default().unwrap();
        let capture = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let client = VaicomClient::with_target(capture.local_addr().unwrap())
            .await
            .unwrap();
        let radio = make_radio_state(vec![265.0]);
        let registry = make_registry_with_recipients(vec![("Test Recipient", Some(265.0))]);
        let mut cases = Vec::new();
        for (suffix, metres) in [
            ("1_MILE", 1852),
            ("2_MILES", 3704),
            ("3_MILES", 5556),
            ("5_MILES", 9260),
            ("8_MILES", 14816),
            ("10_MILES", 18520),
        ] {
            cases.push((
                format!("COMMS.FLIGHT_MAKE_RECON_{suffix}"),
                "wMsgLeaderMakeRecon",
                4041,
                "Flight",
                false,
                serde_json::json!([5, metres]),
            ));
        }
        for (minutes, seconds) in [
            (5, 300),
            (10, 600),
            (15, 900),
            (20, 1200),
            (25, 1500),
            (30, 1800),
            (35, 2100),
            (40, 2400),
            (45, 2700),
            (50, 3000),
            (55, 3300),
            (60, 3600),
        ] {
            cases.push((
                format!("COMMS.JTAC_CHECK_IN_{minutes}_MINUTES"),
                "wMsgLeaderCheckIn",
                4131,
                "JTAC",
                true,
                serde_json::json!([seconds]),
            ));
        }
        cases.push((
            "COMMS.JTAC_CHECK_IN".into(),
            "wMsgLeaderCheckIn",
            4131,
            "JTAC",
            true,
            serde_json::json!([]),
        ));
        for id in ["COMMS.GROUND_CAT_LAUNCH", "COMMS.CARRIER_REQUEST_LAUNCH"] {
            cases.push((
                id.into(),
                "wMsgLeaderGroundRequestLaunch",
                4182,
                "Crew",
                false,
                serde_json::json!([true]),
            ));
        }

        for (id, key, command, category, insert, parameters) in cases {
            for direct in [false, true] {
                let result = if direct {
                    send_intent_direct(&client, &catalog, &id).await
                } else {
                    execute_comm_intent(
                        &client,
                        &catalog,
                        &id,
                        Some("Test Recipient".into()),
                        Some(12345),
                        &radio,
                        &registry,
                    )
                    .await
                };
                assert_eq!(result.unwrap(), CommResult::Executed, "{id}");
                let mut buffer = [0; 8192];
                let (size, _) = tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    capture.recv_from(&mut buffer),
                )
                .await
                .expect("command did not reach test socket")
                .unwrap();
                let packet: serde_json::Value = serde_json::from_slice(&buffer[..size]).unwrap();
                assert_eq!(packet["type"], "mission.player.aicomms", "{id}");
                assert_eq!(packet["dcsid"], key, "{id}");
                assert_eq!(packet["command"], command, "{id}");
                assert_eq!(packet["reccat"], category, "{id}");
                assert_eq!(packet["insert"], insert, "{id}");
                assert_eq!(packet["parameters"], parameters, "{id}");
                assert_eq!(packet["selectunit"], if direct { 0 } else { 12345 }, "{id}");
                assert_eq!(
                    packet["selectrecipient"],
                    if direct { "" } else { "Test Recipient" },
                    "{id}"
                );
            }
        }
    }

    #[tokio::test]
    async fn carrier_phrases_send_the_evidenced_message() {
        use kiki_core::intents::catalog::RecipientClass;

        let catalog = IntentCatalog::load_default().unwrap();
        let capture = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let client = VaicomClient::with_target(capture.local_addr().unwrap())
            .await
            .unwrap();
        // Pinned VAICOM DcsMessageTable.cs and Aliases/Commands.cs expectations;
        // these must not be generated from the catalog under test.
        for (phrase, id, key, command) in [
            (
                "commencing",
                "COMMS.CARRIER_COMMENCING",
                "wMsgLeaderCommencing",
                4193,
            ),
            (
                "platform",
                "COMMS.CARRIER_PLATFORM",
                "wMsgLeaderPlatform",
                4195,
            ),
            (
                "needles",
                "COMMS.CARRIER_SAY_NEEDLES",
                "wMsgLeaderSayNeedle",
                4196,
            ),
            (
                "up and left",
                "COMMS.CARRIER_SAY_NEEDLES",
                "wMsgLeaderSayNeedle",
                4196,
            ),
            (
                "see you at ten",
                "COMMS.CARRIER_SEE_YOU_AT_TEN",
                "wMsgLeaderSeeYouAtTen",
                4197,
            ),
            (
                "tomcat ball",
                "COMMS.BALL_CALL",
                "wMsgLeaderHornetBall",
                4198,
            ),
            (
                "clara ball",
                "COMMS.CARRIER_CLARA_BALL",
                "wMsgLeaderCLARA",
                4199,
            ),
            (
                "request inbound",
                "COMMS.CARRIER_REQUEST_INBOUND",
                "wMsgLeaderInboundCarrier",
                4188,
            ),
            (
                "marshal check in",
                "COMMS.MARSHAL_CHECKIN",
                "wMsgLeaderInboundCarrier",
                4188,
            ),
            (
                "fuel state report",
                "COMMS.CARRIER_FUEL_STATE",
                "wMsgLeaderConfirmRemainingFuel",
                4190,
            ),
            (
                "established marshal",
                "COMMS.CARRIER_MARSHALL_AT_ANGELS",
                "wMsgLeaderEstablished",
                4192,
            ),
            (
                "request marshall",
                "COMMS.CARRIER_REQUEST_MARSHALL",
                "wMsgLeaderInboundCarrier",
                4188,
            ),
            (
                "request carrier takeoff",
                "COMMS.CARRIER_REQUEST_TAKEOFF",
                "wMsgLeaderRequestTakeOff",
                4102,
            ),
            (
                "abort carrier takeoff",
                "COMMS.CARRIER_ABORT_TAKEOFF",
                "wMsgLeaderAbortTakeoff",
                4103,
            ),
            (
                "overhead",
                "COMMS.CARRIER_OVERHEAD",
                "wMsgLeaderTowerOverhead",
                4201,
            ),
        ] {
            assert_eq!(
                catalog.resolve_phrase(RecipientClass::Carrier, phrase),
                Some(id)
            );
            assert_eq!(
                send_intent_direct(&client, &catalog, id).await.unwrap(),
                CommResult::Executed
            );
            let mut buffer = [0; 8192];
            let (size, _) = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                capture.recv_from(&mut buffer),
            )
            .await
            .expect("carrier command did not reach test socket")
            .unwrap();
            let packet: serde_json::Value = serde_json::from_slice(&buffer[..size]).unwrap();
            assert_eq!(packet["dcsid"], key, "{phrase}");
            assert_eq!(packet["command"], command, "{phrase}");
            assert_eq!(packet["reccat"], "ATC", "{phrase}");
            assert_eq!(packet["insert"], true, "{phrase}");
            assert_eq!(packet["parameters"], serde_json::json!([]), "{phrase}");
        }
    }

    #[tokio::test]
    async fn recognized_unmapped_carrier_commands_emit_no_packet() {
        use kiki_core::intents::catalog::RecipientClass;
        let catalog = IntentCatalog::load_default().unwrap();
        let capture = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let client = VaicomClient::with_target(capture.local_addr().unwrap())
            .await
            .unwrap();
        for (phrase, id) in [
            ("bolter", "COMMS.CARRIER_BOLTER"),
            ("wave off", "COMMS.CARRIER_WAVEOFF"),
            ("declare emergency", "COMMS.CARRIER_DECLARE_EMERGENCY"),
            ("taxi to cat", "COMMS.CARRIER_REQUEST_TAXI_TO_CAT"),
        ] {
            assert_eq!(
                catalog.resolve_phrase(RecipientClass::Carrier, phrase),
                Some(id)
            );
            assert!(
                find_vaicom_mapping(id).is_err(),
                "{id} retains an executable fallback"
            );
            for direct in [false, true] {
                let result = if direct {
                    send_intent_direct(&client, &catalog, id).await
                } else {
                    execute_comm_intent(
                        &client,
                        &catalog,
                        id,
                        None,
                        None,
                        &VaicomRadioState::default(),
                        &RecipientRegistry::default(),
                    )
                    .await
                };
                assert_eq!(
                    result.unwrap(),
                    CommResult::Blocked {
                        reason: "NOT_IMPLEMENTED".into(),
                        suggestions: vec![],
                    }
                );
            }
        }
        let mut buffer = [0; 8192];
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(100),
                capture.recv_from(&mut buffer)
            )
            .await
            .is_err(),
            "blocked command emitted a packet"
        );
    }

    #[test]
    fn test_validation_freq_mismatch_blocks_comm() {
        let radio_state = make_radio_state(vec![251.0, 127.5]);
        let registry = make_registry_with_recipients(vec![("Texaco", Some(265.0))]);
        let catalog = IntentCatalog::load_default().expect("Failed to load intent catalog");

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        rt.block_on(async {
            let capture = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let mock_client = VaicomClient::with_target(capture.local_addr().unwrap())
                .await
                .unwrap();
            let result = execute_comm_intent(
                &mock_client,
                &catalog,
                "COMMS.TANKER_REQUEST_REFUEL",
                Some("Texaco".to_string()),
                None,
                &radio_state,
                &registry,
            )
            .await;

            match result {
                Ok(CommResult::Blocked { reason, .. }) => {
                    assert_eq!(reason, "FREQ_MISMATCH");
                }
                other => panic!("Expected Blocked with FREQ_MISMATCH, got {:?}", other),
            }
        });
    }

    #[test]
    fn test_validation_executes_when_tuned() {
        let radio_state = make_radio_state(vec![265.0, 127.5]);
        let registry = make_registry_with_recipients(vec![("Texaco", Some(265.0))]);

        let recipient = registry.find_exact("Texaco").unwrap();
        assert!(radio_state.is_tuned_to(recipient.freq.unwrap()));
    }

    #[tokio::test]
    async fn alternate_only_frequency_mismatch_is_blocked_at_execution() {
        let state = VaicomState {
            chunk4: Some(Chunk4Payload {
                availablerecipients: Some(HashMap::from([(
                    "ATC".into(),
                    vec![Recipient {
                        id: 5_000_010,
                        callsign: "Khanskaya".into(),
                        freq: None,
                        altfreq: Some(vec![125_000_039.048_43]),
                        ..Default::default()
                    }],
                )])),
            }),
            ..Default::default()
        };
        let registry = RecipientRegistry::from_state(&state);
        let catalog = IntentCatalog::load_default().unwrap();
        let capture = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let client = VaicomClient::with_target(capture.local_addr().unwrap())
            .await
            .unwrap();
        let result = execute_comm_intent(
            &client,
            &catalog,
            "COMMS.ATC_REQUEST_TAKEOFF",
            Some("Khanskaya".into()),
            Some(5_000_010),
            &make_radio_state(vec![126.0]),
            &registry,
        )
        .await
        .unwrap();
        assert!(
            matches!(result, CommResult::Blocked { ref reason, .. } if reason == "FREQ_MISMATCH"),
            "{result:?}"
        );
        let mut packet = [0; 2048];
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(100),
                capture.recv(&mut packet),
            )
            .await
            .is_err(),
            "a rejected frequency must not send a VAICOM packet"
        );
    }

    #[test]
    fn test_validation_recipient_not_found_blocks_comm() {
        let radio_state = make_radio_state(vec![265.0]);
        let registry = make_registry_with_recipients(vec![("Texaco", Some(265.0))]);
        let catalog = IntentCatalog::load_default().expect("Failed to load intent catalog");

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        rt.block_on(async {
            let capture = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let mock_client = VaicomClient::with_target(capture.local_addr().unwrap())
                .await
                .unwrap();
            let result = execute_comm_intent(
                &mock_client,
                &catalog,
                "COMMS.TANKER_REQUEST_REFUEL",
                Some("Unknown".to_string()),
                None,
                &radio_state,
                &registry,
            )
            .await;

            match result {
                Ok(CommResult::Blocked { reason, .. }) => {
                    assert_eq!(reason, "RECIPIENT_NOT_AVAILABLE");
                }
                other => panic!(
                    "Expected Blocked with RECIPIENT_NOT_AVAILABLE, got {:?}",
                    other
                ),
            }
        });
    }

    #[test]
    fn test_validation_suggestions_included_when_not_found() {
        let radio_state = make_radio_state(vec![265.0]);
        let registry = make_registry_with_recipients(vec![
            ("Texaco", Some(265.0)),
            ("Shell", Some(270.0)),
            ("Arco", Some(275.0)),
        ]);
        let catalog = IntentCatalog::load_default().expect("Failed to load intent catalog");

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        rt.block_on(async {
            let capture = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let mock_client = VaicomClient::with_target(capture.local_addr().unwrap())
                .await
                .unwrap();
            let result = execute_comm_intent(
                &mock_client,
                &catalog,
                "COMMS.TANKER_REQUEST_REFUEL",
                Some("Txc".to_string()),
                None,
                &radio_state,
                &registry,
            )
            .await;

            match result {
                Ok(CommResult::Blocked {
                    reason,
                    suggestions,
                }) => {
                    assert_eq!(reason, "RECIPIENT_NOT_AVAILABLE");
                    assert!(!suggestions.is_empty(), "Suggestions should not be empty");
                    assert!(
                        suggestions.contains(&"Texaco".to_string()),
                        "Suggestions should contain 'Texaco'"
                    );
                }
                other => panic!("Expected Blocked with suggestions, got {:?}", other),
            }
        });
    }

    #[test]
    fn test_ground_power_bypasses_frequency_validation() {
        let radio_state = make_radio_state(vec![251.0]);
        let registry = make_registry_with_recipients(vec![]);
        let catalog = IntentCatalog::load_default().expect("Failed to load intent catalog");

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        rt.block_on(async {
            let capture = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let mock_client = VaicomClient::with_target(capture.local_addr().unwrap())
                .await
                .unwrap();
            let result = execute_comm_intent(
                &mock_client,
                &catalog,
                "COMMS.GROUND_POWER_ON",
                Some("Ground Crew".to_string()),
                None,
                &radio_state,
                &registry,
            )
            .await;

            match result {
                Err(CommError::VaicomError(_)) | Ok(CommResult::Executed) => {}
                Ok(CommResult::Blocked { reason, .. }) => {
                    panic!(
                        "GROUND_POWER_ON should bypass validation, but got blocked: {}",
                        reason
                    );
                }
                other => panic!("Expected VaicomError or Executed, got {:?}", other),
            }
        });
    }

    #[test]
    fn test_unknown_intent_returns_error() {
        let radio_state = make_radio_state(vec![265.0]);
        let registry = make_registry_with_recipients(vec![]);
        let catalog = IntentCatalog::load_default().expect("Failed to load intent catalog");

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        rt.block_on(async {
            let capture = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let mock_client = VaicomClient::with_target(capture.local_addr().unwrap())
                .await
                .unwrap();
            let result = execute_comm_intent(
                &mock_client,
                &catalog,
                "COMMS.DOES_NOT_EXIST",
                None,
                None,
                &radio_state,
                &registry,
            )
            .await;

            match result {
                Err(CommError::UnknownIntent { intent_id }) => {
                    assert_eq!(intent_id, "COMMS.DOES_NOT_EXIST");
                }
                other => panic!("Expected UnknownIntent error, got {:?}", other),
            }
        });
    }

    #[test]
    fn test_atc_intents_have_atc_category() {
        let catalog = IntentCatalog::load_default().expect("Failed to load intent catalog");
        for intent in catalog.get_all() {
            if intent.id.starts_with("COMMS.ATC_") {
                assert_eq!(
                    intent.routing_category,
                    Some(RoutingCategory::Atc),
                    "ATC intent {} should have Atc routing_category",
                    intent.id
                );
            }
        }
    }

    #[test]
    fn test_atc_category_maps_to_atc_reccat() {
        let reccat = RoutingCategory::Atc.vaicom_reccat();
        assert_eq!(reccat, "ATC");
    }
}
