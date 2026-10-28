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
    let entry = catalog
        .find_by_id(intent_id)
        .ok_or_else(|| CommError::UnknownIntent {
            intent_id: intent_id.to_string(),
        })?;
    let category = entry
        .routing_category
        .ok_or_else(|| CommError::UnknownIntent {
            intent_id: intent_id.to_string(),
        })?;
    let mapping = find_vaicom_mapping(intent_id)?;

    let (_, dcsid, wmsg_id) = mapping;
    let reccat = category.vaicom_reccat();

    if !category.requires_ics() {
        if let Some(ref name) = recipient_name {
            let recipient = registry
                .find_exact(name)
                .or_else(|| registry.find_fuzzy(name, FUZZY_THRESHOLD).first().copied());

            match recipient {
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
            recipient_unit_id.unwrap_or(0),
            recipient_name.unwrap_or_default(),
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

        for (id, expected_key, expected_msg_id) in INTENT_TO_VAICOM {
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
        let client = VaicomClient::new().await.unwrap();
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
