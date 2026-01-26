use crate::vaicom::client::VaicomClient;
use crate::comms::intents::{CommIntentCategory, COMM_INTENTS};

pub static INTENT_TO_VAICOM: &[(&str, &str, u32)] = &[
    ("COMMS.TANKER_REQUEST_REFUEL", "wMsgLeaderRefueling", 4125),
    ("COMMS.TANKER_READY_PRECONTACT", "wMsgLeaderRefuelingReadyPre", 4127),
    ("COMMS.TANKER_REFUELING_COMPLETE", "wMsgLeaderRefuelingDone", 4128),
    ("COMMS.AWACS_DECLARE", "wMsgLeaderDeclareBogey", 4121),
    ("COMMS.AWACS_PICTURE", "wMsgLeaderRequestPicture", 4122),
    ("COMMS.ATC_INBOUND", "wMsgLeaderInbound", 4105),
    ("COMMS.ATC_REQUEST_LANDING", "wMsgLeaderRequestLanding", 4107),
    ("COMMS.MARSHAL_CHECKIN", "wMsgATCMarshallCheckIn", 4188),
    ("COMMS.BALL_CALL", "wMsgATCLSOBallCall", 4198),
    ("COMMS.WINGMAN_ATTACK", "wMsgLeaderEngageMyTarget", 4003),
    ("COMMS.WINGMAN_COVER", "wMsgLeaderCoverMe", 4020),
    ("COMMS.WINGMAN_REJOIN", "wMsgLeaderRejoin", 4039),
    ("COMMS.GROUND_POWER_ON", "wMsgLeaderGroundToggleElecPower", 4174),
];

/// Maps Jarvis CommIntentCategory to VAICOM reccat string
pub fn category_to_reccat(category: CommIntentCategory) -> &'static str {
    match category {
        CommIntentCategory::Tanker => "Tanker",
        CommIntentCategory::Awacs => "AWACS",
        CommIntentCategory::Atc => "ATC",
        CommIntentCategory::Carrier => "ATC",
        CommIntentCategory::Wingman => "Flight",
        CommIntentCategory::Ground => "Ground",
    }
}

/// Executes a communication intent via VAICOM
pub async fn execute_comm_intent(
    client: &VaicomClient,
    intent_id: &str,
    recipient_name: Option<String>,
    recipient_unit_id: Option<u64>,
) -> Result<(), Box<dyn std::error::Error>> {
    let intent = COMM_INTENTS.iter().find(|i| i.id == intent_id)
        .ok_or_else(|| format!("Unknown intent ID: {}", intent_id))?;

    let mapping = INTENT_TO_VAICOM.iter().find(|(id, _, _)| *id == intent_id)
        .ok_or_else(|| format!("No VAICOM mapping for intent ID: {}", intent_id))?;

    let (_, dcsid, wmsg_id) = mapping;
    let reccat = category_to_reccat(intent.category);

    client.send_aicomms(
        *wmsg_id,
        dcsid.to_string(),
        reccat.to_string(),
        recipient_unit_id.unwrap_or(0),
        recipient_name.unwrap_or_default(),
        true, // insert: true (matches JarvisHook.lua behavior)
        vec![],
    ).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_category_mapping() {
        assert_eq!(category_to_reccat(CommIntentCategory::Tanker), "Tanker");
        assert_eq!(category_to_reccat(CommIntentCategory::Awacs), "AWACS");
        assert_eq!(category_to_reccat(CommIntentCategory::Atc), "ATC");
        assert_eq!(category_to_reccat(CommIntentCategory::Carrier), "ATC");
        assert_eq!(category_to_reccat(CommIntentCategory::Wingman), "Flight");
        assert_eq!(category_to_reccat(CommIntentCategory::Ground), "Ground");
    }

    #[test]
    fn test_intent_mapping_completeness() {
        for intent in COMM_INTENTS {
            // COMMS.GROUND_POWER_ON is in JarvisHook.lua but maybe not in COMM_INTENTS yet
            // Let's just verify what we have in COMM_INTENTS is mapped
            let mapping = INTENT_TO_VAICOM.iter().find(|(id, _, _)| *id == intent.id);
            assert!(mapping.is_some(), "Intent {} is missing VAICOM mapping", intent.id);
        }
    }

    #[test]
    fn test_vaicom_mappings_have_comm_intents() {
        for (id, _, _) in INTENT_TO_VAICOM {
            let exists = COMM_INTENTS.iter().any(|i| i.id == *id);
            assert!(exists, "VAICOM mapping ID {} does not exist in COMM_INTENTS", id);
        }
    }
}
