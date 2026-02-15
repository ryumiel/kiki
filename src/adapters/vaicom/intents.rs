use crate::comms::intents::{CommIntentCategory, COMM_INTENTS};
use crate::vaicom::client::VaicomClient;
use crate::vaicom::radio::VaicomRadioState;
use crate::vaicom::recipients::RecipientRegistry;
use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum CommResult {
    Executed,
    Blocked {
        reason: String,
        suggestions: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum CommError {
    RecipientNotFound {
        callsign: String,
        suggestions: Vec<String>,
    },
    FrequencyMismatch {
        required_freq: f64,
        current_freqs: Vec<f64>,
    },
    UnknownIntent {
        intent_id: String,
    },
    VaicomError(String),
}

impl fmt::Display for CommError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CommError::RecipientNotFound {
                callsign,
                suggestions,
            } => {
                if suggestions.is_empty() {
                    write!(f, "Recipient '{}' not found", callsign)
                } else {
                    write!(
                        f,
                        "Recipient '{}' not found. Did you mean: {}?",
                        callsign,
                        suggestions.join(", ")
                    )
                }
            }
            CommError::FrequencyMismatch {
                required_freq,
                current_freqs,
            } => {
                write!(
                    f,
                    "Frequency mismatch: required {} MHz, tuned to {:?}",
                    required_freq, current_freqs
                )
            }
            CommError::UnknownIntent { intent_id } => {
                write!(f, "Unknown intent: {}", intent_id)
            }
            CommError::VaicomError(msg) => {
                write!(f, "VAICOM error: {}", msg)
            }
        }
    }
}

impl std::error::Error for CommError {}

pub static INTENT_TO_VAICOM: &[(&str, &str, u32)] = &[
    ("COMMS.TANKER_REQUEST_REFUEL", "wMsgLeaderRefueling", 4125),
    (
        "COMMS.TANKER_READY_PRECONTACT",
        "wMsgLeaderRefuelingReadyPre",
        4127,
    ),
    (
        "COMMS.TANKER_REFUELING_COMPLETE",
        "wMsgLeaderRefuelingDone",
        4128,
    ),
    ("COMMS.AWACS_DECLARE", "wMsgLeaderDeclareBogey", 4121),
    ("COMMS.AWACS_PICTURE", "wMsgLeaderRequestPicture", 4122),
    ("COMMS.ATC_INBOUND", "wMsgLeaderInbound", 4105),
    (
        "COMMS.ATC_REQUEST_LANDING",
        "wMsgLeaderRequestLanding",
        4107,
    ),
    (
        "COMMS.ATC_REQUEST_ENGINES_LAUNCH",
        "wMsgLeaderRequestEnginesLaunch",
        4099,
    ),
    (
        "COMMS.ATC_REQUEST_TAXI_TO_RUNWAY",
        "wMsgLeaderRequestTaxiToRunway",
        4101,
    ),
    (
        "COMMS.ATC_REQUEST_TAKEOFF",
        "wMsgLeaderRequestTakeOff",
        4102,
    ),
    ("COMMS.ATC_ABORT_TAKEOFF", "wMsgLeaderAbortTakeoff", 4103),
    (
        "COMMS.ATC_REQUEST_AZIMUTH",
        "wMsgLeaderRequestAzimuth",
        4104,
    ),
    ("COMMS.ATC_ABORT_INBOUND", "wMsgLeaderAbortInbound", 4106),
    (
        "COMMS.ATC_REQUEST_TAXI_FOR_TAKEOFF",
        "wMsgLeaderRequestTaxiForTakeoff",
        4108,
    ),
    (
        "COMMS.ATC_REQUEST_TAXI_TO_PARKING",
        "wMsgLeaderRequestTaxiToParking",
        4109,
    ),
    (
        "COMMS.ATC_TOWER_REQUEST_TAKEOFF",
        "wMsgLeaderTowerRequestTakeOff",
        4110,
    ),
    (
        "COMMS.ATC_INBOUND_STRAIGHT",
        "wMsgLeaderInboundStraight",
        4111,
    ),
    (
        "COMMS.ATC_APPROACH_OVERHEAD",
        "wMsgLeaderApproachOverhead",
        4112,
    ),
    (
        "COMMS.ATC_APPROACH_STRAIGHT",
        "wMsgLeaderApproachStraight",
        4113,
    ),
    (
        "COMMS.ATC_APPROACH_INSTRUMENT",
        "wMsgLeaderApproachInstrument",
        4114,
    ),
    ("COMMS.MARSHAL_CHECKIN", "wMsgATCMarshallCheckIn", 4188),
    ("COMMS.BALL_CALL", "wMsgATCLSOBallCall", 4198),
    (
        "COMMS.CARRIER_CONFIRM_LANDING",
        "wMsgLeaderConfirmLandingOnCarrier",
        4189,
    ),
    (
        "COMMS.CARRIER_REQUEST_LAUNCH",
        "wMsgLeaderRequestLaunchCarrier",
        4190,
    ),
    (
        "COMMS.CARRIER_REQUEST_INBOUND",
        "wMsgLeaderRequestInboundCarrier",
        4191,
    ),
    (
        "COMMS.CARRIER_DECLARE_EMERGENCY",
        "wMsgLeaderDeclareEmergencyCarrier",
        4192,
    ),
    (
        "COMMS.CARRIER_FUEL_STATE",
        "wMsgLeaderFuelStateCarrier",
        4193,
    ),
    (
        "COMMS.CARRIER_REQUEST_MARSHALL",
        "wMsgLeaderRequestMarshallCarrier",
        4194,
    ),
    (
        "COMMS.CARRIER_MARSHALL_AT_ANGELS",
        "wMsgLeaderMarshallAtAngelsCarrier",
        4195,
    ),
    (
        "COMMS.CARRIER_COMMENCING",
        "wMsgLeaderCommencingCarrier",
        4196,
    ),
    ("COMMS.CARRIER_PLATFORM", "wMsgLeaderPlatformCarrier", 4197),
    ("COMMS.CARRIER_CLARA_BALL", "wMsgLeaderClaraBall", 4199),
    ("COMMS.CARRIER_WAVEOFF", "wMsgLeaderWaveoffCarrier", 4200),
    ("COMMS.CARRIER_BOLTER", "wMsgLeaderBolterCarrier", 4201),
    (
        "COMMS.CARRIER_REQUEST_TAXI_TO_CAT",
        "wMsgLeaderRequestTaxiToCatCarrier",
        4202,
    ),
    (
        "COMMS.CARRIER_REQUEST_TAKEOFF",
        "wMsgLeaderRequestTakeoffCarrier",
        4203,
    ),
    (
        "COMMS.CARRIER_ABORT_TAKEOFF",
        "wMsgLeaderAbortTakeoffCarrier",
        4204,
    ),
    ("COMMS.WINGMAN_ATTACK", "wMsgLeaderEngageMyTarget", 4003),
    ("COMMS.WINGMAN_COVER", "wMsgLeaderCoverMe", 4020),
    ("COMMS.WINGMAN_REJOIN", "wMsgLeaderRejoin", 4039),
    (
        "COMMS.GROUND_POWER_ON",
        "wMsgLeaderGroundToggleElecPower",
        4174,
    ),
    (
        "COMMS.GROUND_POWER_OFF",
        "wMsgLeaderGroundToggleElecPower",
        4174,
    ),
    (
        "COMMS.GROUND_CHOCKS_PLACE",
        "wMsgLeaderGroundToggleWheelChocks",
        4174,
    ),
    (
        "COMMS.GROUND_CHOCKS_REMOVE",
        "wMsgLeaderGroundToggleWheelChocks",
        4174,
    ),
    (
        "COMMS.GROUND_CANOPY_OPEN",
        "wMsgLeaderGroundToggleCanopy",
        4174,
    ),
    (
        "COMMS.GROUND_CANOPY_CLOSE",
        "wMsgLeaderGroundToggleCanopy",
        4174,
    ),
    (
        "COMMS.GROUND_AIR_CONNECT",
        "wMsgLeaderGroundToggleAir",
        4174,
    ),
    (
        "COMMS.GROUND_AIR_DISCONNECT",
        "wMsgLeaderGroundToggleAir",
        4174,
    ),
    ("COMMS.GROUND_REPAIR", "wMsgLeaderGroundRepair", 4174),
    ("COMMS.GROUND_REARM", "wMsgLeaderRequestRearming", 4174),
    ("COMMS.GROUND_SALUTE", "wMsgLeaderGroundGestureSalut", 4174),
    (
        "COMMS.GROUND_CAT_LAUNCH",
        "wMsgLeaderGroundRequestLaunch",
        4174,
    ),
];

const GROUND_BOOL_PARAMETERS: &[(&str, bool)] = &[
    ("COMMS.GROUND_POWER_ON", true),
    ("COMMS.GROUND_POWER_OFF", false),
    ("COMMS.GROUND_CHOCKS_PLACE", true),
    ("COMMS.GROUND_CHOCKS_REMOVE", false),
    ("COMMS.GROUND_CANOPY_OPEN", true),
    ("COMMS.GROUND_CANOPY_CLOSE", false),
    ("COMMS.GROUND_AIR_CONNECT", true),
    ("COMMS.GROUND_AIR_DISCONNECT", false),
    ("COMMS.GROUND_SALUTE", true),
    ("COMMS.GROUND_CAT_LAUNCH", true),
];

/// Maps Jarvis CommIntentCategory to VAICOM reccat string
pub fn category_to_reccat(category: CommIntentCategory) -> &'static str {
    match category {
        CommIntentCategory::Tanker => "Tanker",
        CommIntentCategory::Awacs => "AWACS",
        CommIntentCategory::Atc => "ATC",
        CommIntentCategory::Carrier => "ATC",
        CommIntentCategory::Wingman => "Flight",
        CommIntentCategory::Ground => "Crew",
    }
}

const FUZZY_THRESHOLD: f64 = 0.8;
const MAX_SUGGESTIONS: usize = 3;

pub fn find_intent_by_id(
    intent_id: &str,
) -> Result<&'static crate::comms::intents::CommIntent, CommError> {
    COMM_INTENTS
        .iter()
        .find(|i| i.id == intent_id)
        .ok_or_else(|| CommError::UnknownIntent {
            intent_id: intent_id.to_string(),
        })
}

pub fn find_vaicom_mapping(
    intent_id: &str,
) -> Result<(&'static str, &'static str, u32), CommError> {
    INTENT_TO_VAICOM
        .iter()
        .find(|(id, _, _)| *id == intent_id)
        .copied()
        .ok_or_else(|| CommError::UnknownIntent {
            intent_id: intent_id.to_string(),
        })
}

pub fn command_insert_and_parameters(
    intent_id: &str,
    category: CommIntentCategory,
) -> (bool, Vec<serde_json::Value>) {
    if category != CommIntentCategory::Ground {
        return (true, vec![]);
    }

    let bool_param = GROUND_BOOL_PARAMETERS
        .iter()
        .find(|(id, _)| *id == intent_id)
        .map(|(_, value)| *value);

    let parameters = match bool_param {
        Some(value) => vec![serde_json::Value::Bool(value)],
        None => vec![],
    };

    (false, parameters)
}

pub async fn execute_comm_intent(
    client: &VaicomClient,
    intent_id: &str,
    recipient_name: Option<String>,
    recipient_unit_id: Option<u64>,
    radio_state: &VaicomRadioState,
    registry: &RecipientRegistry,
) -> Result<CommResult, CommError> {
    let intent = find_intent_by_id(intent_id)?;
    let mapping = find_vaicom_mapping(intent_id)?;

    let (_, dcsid, wmsg_id) = mapping;
    let reccat = category_to_reccat(intent.category);

    if intent.category != CommIntentCategory::Ground {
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
    let (insert, parameters) = command_insert_and_parameters(intent_id, intent.category);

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
    let intent = find_intent_by_id(intent_id)?;
    let (_, dcsid, wmsg_id) = find_vaicom_mapping(intent_id)?;
    let reccat = category_to_reccat(intent.category);
    let (insert, parameters) = command_insert_and_parameters(intent_id, intent.category);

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
    }

    #[test]
    fn test_intent_mapping_completeness() {
        for intent in COMM_INTENTS {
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
        for (id, _, _) in INTENT_TO_VAICOM {
            let exists = COMM_INTENTS.iter().any(|i| i.id == *id);
            assert!(
                exists,
                "VAICOM mapping ID {} does not exist in COMM_INTENTS",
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
        for intent in COMM_INTENTS {
            if intent.id.starts_with("COMMS.ATC_") {
                assert_eq!(
                    intent.category,
                    CommIntentCategory::Atc,
                    "ATC intent {} should have Atc category",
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
