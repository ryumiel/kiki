use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::world_model::{CommsRadio, CommsState};

#[derive(Debug, Clone, Serialize)]
pub struct CommsResponseData {
    pub mission: Value,
    pub player: Value,
    pub radios: Vec<CommsRadio>,
    pub recipients: Value,
}

pub(crate) fn comms_response_data(comms: &CommsState) -> CommsResponseData {
    CommsResponseData {
        mission: serde_json::to_value(&comms.mission).unwrap_or(json!({})),
        player: serde_json::to_value(&comms.player).unwrap_or(json!({})),
        radios: comms.radios.clone(),
        recipients: serialize_recipients(comms),
    }
}

fn serialize_recipients(comms: &CommsState) -> Value {
    let categories = comms
        .recipients
        .iter()
        .map(|(category, recipients)| {
            let mut ordered = recipients.iter().collect::<Vec<_>>();
            ordered.sort_by_key(|(id, _)| *id);
            let values = ordered
                .into_iter()
                .filter_map(|(_, recipient)| serde_json::to_value(recipient).ok())
                .collect::<Vec<_>>();
            (category.clone(), Value::Array(values))
        })
        .collect::<Map<String, Value>>();
    Value::Object(categories)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::world_model::{CommsRadio, MissionContext, PlayerInfo};
    use kiki_dcs::vaicom::chunks::Recipient;

    #[test]
    fn comms_response_preserves_existing_radio_field_names() {
        let comms = CommsState {
            mission: MissionContext {
                theatre: Some("Caucasus".to_string()),
                ..Default::default()
            },
            player: PlayerInfo {
                callsign: Some("Sniper 1-1".to_string()),
                ..Default::default()
            },
            radios: vec![CommsRadio {
                name: "UHF".to_string(),
                frequency_mhz: 251.0,
                modulation: Some("AM".to_string()),
                volume: Some(1.0),
                guard: Some(false),
                intercom: Some(false),
                device_id: Some(1),
            }],
            recipients: HashMap::new(),
            ..Default::default()
        };

        let value = serde_json::to_value(comms_response_data(&comms)).unwrap();
        assert_eq!(value["radios"][0]["frequencyMhz"], 251.0);
        assert_eq!(value["radios"][0]["intercom"], false);
        assert_eq!(value["radios"][0]["device_id"], 1);
    }

    #[test]
    fn comms_response_serializes_recipients_as_objects() {
        let comms = CommsState {
            recipients: HashMap::from([(
                "ATC".to_string(),
                HashMap::from([
                    (
                        1001,
                        Recipient {
                            id: 1001,
                            callsign: "Batumi Tower".to_string(),
                            ..Default::default()
                        },
                    ),
                    (
                        1002,
                        Recipient {
                            id: 1002,
                            callsign: "Kutaisi Tower".to_string(),
                            freq: Some(251_000_000.0),
                            ..Default::default()
                        },
                    ),
                ]),
            )]),
            ..Default::default()
        };

        let value = serde_json::to_value(comms_response_data(&comms)).unwrap();
        let recipients = value["recipients"]["ATC"].as_array().unwrap();
        assert_eq!(recipients.len(), 2);
        assert!(recipients.iter().all(serde_json::Value::is_object));
    }
}
