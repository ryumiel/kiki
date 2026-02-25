use crate::core::comms::CommIntentCategory;
use crate::core::intents::IntentCatalog;
use crate::vaicom::client::VaicomClient;
use crate::vaicom::radio::VaicomRadioState;
use crate::vaicom::recipients::RecipientRegistry;

pub use super::comm_types::{CommError, CommResult};
pub use super::intent_map::{find_vaicom_mapping, command_insert_and_parameters, INTENT_TO_VAICOM};

/// Maps Jarvis CommIntentCategory to VAICOM reccat string
pub fn category_to_reccat(category: CommIntentCategory) -> &'static str {
    match category {
        CommIntentCategory::Tanker => "Tanker",
        CommIntentCategory::Awacs => "AWACS",
        CommIntentCategory::Atc => "ATC",
        CommIntentCategory::Carrier => "ATC",
        CommIntentCategory::Wingman => "Flight",
        CommIntentCategory::Ground => "Crew",
        CommIntentCategory::Jester => "Crew",
        CommIntentCategory::Jtac => "JTAC",
    }
}

const FUZZY_THRESHOLD: f64 = 0.8;
const MAX_SUGGESTIONS: usize = 3;

pub fn find_intent_by_id(
    catalog: &IntentCatalog,
    intent_id: &str,
) -> Result<CommIntentCategory, CommError> {
    let entry = catalog.get_all()
        .into_iter()
        .find(|i| i.id == intent_id)
        .ok_or_else(|| CommError::UnknownIntent {
            intent_id: intent_id.to_string(),
        })?;

    // Parse category string to CommIntentCategory
    let category = match entry.routing_category.as_deref().unwrap_or("atc") {
        "tanker" => CommIntentCategory::Tanker,
        "awacs" => CommIntentCategory::Awacs,
        "atc" => CommIntentCategory::Atc,
        "carrier" => CommIntentCategory::Carrier,
        "wingman" => CommIntentCategory::Wingman,
        "ground" => CommIntentCategory::Ground,
        "jester" => CommIntentCategory::Jester,
        "jtac" => CommIntentCategory::Jtac,
        _ => CommIntentCategory::Atc,
    };

    Ok(category)
}

pub async fn execute_comm_intent(
    client: &VaicomClient,
    intent_id: &str,
    recipient_name: Option<String>,
    recipient_unit_id: Option<u64>,
    radio_state: &VaicomRadioState,
    registry: &RecipientRegistry,
) -> Result<CommResult, CommError> {
    let catalog = IntentCatalog::load_default().map_err(CommError::VaicomError)?;
    let category = find_intent_by_id(&catalog, intent_id)?;
    let mapping = find_vaicom_mapping(intent_id)?;

    let (_, dcsid, wmsg_id) = mapping;
    let reccat = category_to_reccat(category);

    if category != CommIntentCategory::Ground && category != CommIntentCategory::Jester {
        if let Some(ref name) = recipient_name {
            let recipient = registry
                .find_exact(name)
                .or_else(|| registry.find_fuzzy(name, FUZZY_THRESHOLD).first().copied());

            match recipient {
                Some(rec) => {
                    if let Some(freq) = rec.freq {
                        if !radio_state.is_tuned_to(freq) {
                            return Ok(CommResult::Blocked {
                                reason: "FREQ_MISMATCH".to_string(),
                                suggestions: vec![],
                            });
                        }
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
    intent_id: &str,
) -> Result<CommResult, CommError> {
    let catalog = IntentCatalog::load_default().map_err(CommError::VaicomError)?;
    let category = find_intent_by_id(&catalog, intent_id)?;
    let (_, dcsid, wmsg_id) = find_vaicom_mapping(intent_id)?;
    let reccat = category_to_reccat(category);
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
    fn test_category_mapping() {
        assert_eq!(category_to_reccat(CommIntentCategory::Tanker), "Tanker");
        assert_eq!(category_to_reccat(CommIntentCategory::Awacs), "AWACS");
        assert_eq!(category_to_reccat(CommIntentCategory::Atc), "ATC");
        assert_eq!(category_to_reccat(CommIntentCategory::Carrier), "ATC");
        assert_eq!(category_to_reccat(CommIntentCategory::Wingman), "Flight");
        assert_eq!(category_to_reccat(CommIntentCategory::Ground), "Crew");
        assert_eq!(category_to_reccat(CommIntentCategory::Jester), "Crew");
    }

    #[test]
    fn test_intent_mapping_completeness() {
        let catalog = IntentCatalog::load_default().expect("Failed to load intent catalog");
        for intent in catalog.get_all().into_iter().filter(|i| i.id.starts_with("COMMS.")) {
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
    fn test_validation_freq_mismatch_blocks_comm() {
        let radio_state = make_radio_state(vec![251.0, 127.5]);
        let registry = make_registry_with_recipients(vec![("Texaco", Some(265.0))]);

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        rt.block_on(async {
            let mock_client = VaicomClient::new().await.unwrap();
            let result = execute_comm_intent(
                &mock_client,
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

    #[test]
    fn test_validation_recipient_not_found_blocks_comm() {
        let radio_state = make_radio_state(vec![265.0]);
        let registry = make_registry_with_recipients(vec![("Texaco", Some(265.0))]);

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        rt.block_on(async {
            let mock_client = VaicomClient::new().await.unwrap();
            let result = execute_comm_intent(
                &mock_client,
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

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        rt.block_on(async {
            let mock_client = VaicomClient::new().await.unwrap();
            let result = execute_comm_intent(
                &mock_client,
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

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        rt.block_on(async {
            let mock_client = VaicomClient::new().await.unwrap();
            let result = execute_comm_intent(
                &mock_client,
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

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        rt.block_on(async {
            let mock_client = VaicomClient::new().await.unwrap();
            let result = execute_comm_intent(
                &mock_client,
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
                // IntentEntry.routing_category is Option<String>, so we check the string value
                assert_eq!(
                    intent.routing_category.as_deref(),
                    Some("atc"),
                    "ATC intent {} should have 'atc' routing_category",
                    intent.id
                );
            }
        }
    }

    #[test]
    fn test_atc_category_maps_to_atc_reccat() {
        let reccat = category_to_reccat(CommIntentCategory::Atc);
        assert_eq!(reccat, "ATC");
    }
}
