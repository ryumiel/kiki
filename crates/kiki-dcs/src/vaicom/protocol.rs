use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceAction {
    pub device: u32,
    pub command: u32,
    pub value: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum VaicomCommand {
    #[serde(rename = "mission.player.aicomms")]
    AiComms {
        command: u32,
        dcsid: String,
        reccat: String,
        selectunit: u64,
        selectrecipient: String,
        insert: bool,
        parameters: Vec<serde_json::Value>,
        client: String,
    },
    #[serde(rename = "mission.player.devicecontrol")]
    DeviceControl {
        #[serde(skip_serializing_if = "Option::is_none")]
        device: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        command: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        value: Option<f64>,
        // The Lua receiver iterates both arrays, including empty ones.
        #[serde(default)]
        extsequence: Vec<DeviceAction>,
        #[serde(default)]
        devsequence: Vec<DeviceAction>,
        client: String,
    },
    #[serde(rename = "mission.player.requestupdate")]
    RequestUpdate { client: String, debug: bool },
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct StateChunk {
    #[serde(default)]
    pub cid: u32,
    #[serde(default)]
    pub client: String,
    #[serde(rename = "type")]
    pub chunk_type: Option<String>,
    pub mode: Option<String>,
    pub payload: Option<serde_json::Value>,
    #[serde(flatten)]
    pub data: serde_json::Value,
}

impl StateChunk {
    pub fn new(cid: u32, client: &str, data: serde_json::Value) -> Self {
        Self {
            cid,
            client: client.to_string(),
            chunk_type: Some("missiondata.update".to_string()),
            mode: None,
            payload: None,
            data,
        }
    }

    pub fn get_payload_data(&self) -> serde_json::Value {
        self.payload.clone().unwrap_or_else(|| self.data.clone())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Chunk2Payload {
    pub theatre: String,
    pub mission: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Chunk4Payload {
    pub units: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Chunk10Payload {
    pub frequencies: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RadioEvent {
    pub domsg: bool,
    pub eventid: u32,
    pub text: String,
    #[serde(rename = "pMsgSender")]
    pub sender: MsgEntity,
    #[serde(rename = "pMsgReceiver")]
    pub receiver: MsgEntity,
    #[serde(default)]
    pub eventkey: Option<String>,
    #[serde(default)]
    pub parameters: Option<serde_json::Value>,
    #[serde(default)]
    pub speech: Option<serde_json::Value>,
    #[serde(default)]
    pub fsm: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MsgEntity {
    #[serde(rename = "id_", default)]
    pub id: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_command_serialization() {
        let cmd = VaicomCommand::AiComms {
            command: 4105,
            dcsid: "wMsgLeaderInbound".to_string(),
            reccat: "ATC".to_string(),
            selectunit: 16777472,
            selectrecipient: "Batumi Tower".to_string(),
            insert: true,
            parameters: vec![],
            client: "KIKI".to_string(),
        };
        let json = serde_json::to_string(&cmd).unwrap();
        assert!(json.contains("mission.player.aicomms"));
        assert!(json.contains("4105"));
        assert!(json.contains("KIKI"));
    }

    #[test]
    fn test_ground_power_on_serialization() {
        let cmd = VaicomCommand::AiComms {
            command: 4174,
            dcsid: "wMsgLeaderGroundToggleElecPower".to_string(),
            reccat: "Crew".to_string(),
            selectunit: 0,
            selectrecipient: String::new(),
            insert: false,
            parameters: vec![serde_json::Value::Bool(true)],
            client: "KIKI".to_string(),
        };
        let json = serde_json::to_string_pretty(&cmd).unwrap();
        eprintln!("Ground power ON JSON:\n{}", json);
        assert!(
            json.contains("\"parameters\":[true]")
                || json.contains("\"parameters\": [\n    true\n  ]")
        );
        assert!(json.contains("\"insert\":false") || json.contains("\"insert\": false"));
        assert!(json.contains("\"reccat\":\"Crew\"") || json.contains("\"reccat\": \"Crew\""));
    }

    #[test]
    fn test_device_control_sequence_serialization() {
        let cmd = VaicomCommand::DeviceControl {
            device: None,
            command: None,
            value: None,
            extsequence: vec![
                DeviceAction {
                    device: 62,
                    command: 3550,
                    value: 1.0,
                },
                DeviceAction {
                    device: 62,
                    command: 3551,
                    value: 1.0,
                },
            ],
            devsequence: vec![],
            client: "KIKI".to_string(),
        };
        let json = serde_json::to_string(&cmd).unwrap();
        assert!(json.contains("mission.player.devicecontrol"));
        assert!(json.contains("extsequence"));
        assert!(json.contains("3550"));
        assert!(json.contains("3551"));
    }

    #[test]
    fn device_control_always_serializes_both_sequence_arrays() {
        let action = DeviceAction {
            device: 62,
            command: 3589,
            value: 1.0,
        };
        for (extsequence, devsequence) in [
            (vec![], vec![]),
            (vec![action.clone()], vec![]),
            (vec![], vec![action]),
        ] {
            let expected_ext = serde_json::to_value(&extsequence).unwrap();
            let expected_dev = serde_json::to_value(&devsequence).unwrap();
            let command = VaicomCommand::DeviceControl {
                device: None,
                command: None,
                value: None,
                extsequence,
                devsequence,
                client: "KIKI".to_string(),
            };
            let wire: serde_json::Value =
                serde_json::from_slice(&serde_json::to_vec(&command).unwrap()).unwrap();
            assert_eq!(wire["extsequence"], expected_ext);
            assert_eq!(wire["devsequence"], expected_dev);
        }
    }

    #[test]
    fn test_state_chunk_deserialization() {
        let json = r#"{
            "cid": 2,
            "client": "VAICOMPRO",
            "type": "missiondata.update",
            "theatre": "Caucasus",
            "mission": "Test Mission"
        }"#;
        let chunk: StateChunk = serde_json::from_str(json).unwrap();
        assert_eq!(chunk.cid, 2);
        assert_eq!(chunk.client, "VAICOMPRO");

        let payload: Chunk2Payload = serde_json::from_value(chunk.data).unwrap();
        assert_eq!(payload.theatre, "Caucasus");
        assert_eq!(payload.mission, "Test Mission");
    }

    #[test]
    fn test_radio_event_deserialization() {
        let json = r#"{
            "domsg": true,
            "eventid": 4162,
            "text": "Message text",
            "pMsgSender": { "id_": 123 },
            "pMsgReceiver": { "id_": 456 }
        }"#;
        let event: RadioEvent = serde_json::from_str(json).unwrap();
        assert!(event.domsg);
        assert_eq!(event.eventid, 4162);
        assert_eq!(event.sender.id, 123);
        assert_eq!(event.receiver.id, 456);
        assert!(event.eventkey.is_none());
        assert!(event.parameters.is_none());
        assert!(event.speech.is_none());
        assert!(event.fsm.is_none());
    }

    #[test]
    fn test_radio_event_full_on_msg_start() {
        let json = r#"{
            "domsg": true,
            "eventid": 4162,
            "eventkey": "wMsgLeaderInbound",
            "text": "Batumi Tower, Colt11, inbound for landing",
            "parameters": [true, 281.0],
            "speech": {"duration": 3.5, "files": ["msg_inbound.ogg"], "subtitle": "Inbound"},
            "pMsgSender": { "id_": 16777472 },
            "pMsgReceiver": { "id_": 16778240 },
            "fsm": "playing"
        }"#;
        let event: RadioEvent = serde_json::from_str(json).unwrap();
        assert!(event.domsg);
        assert_eq!(event.eventid, 4162);
        assert_eq!(event.text, "Batumi Tower, Colt11, inbound for landing");
        assert_eq!(event.sender.id, 16777472);
        assert_eq!(event.receiver.id, 16778240);
        assert_eq!(event.eventkey.as_deref(), Some("wMsgLeaderInbound"));
        assert_eq!(event.fsm.as_deref(), Some("playing"));
        assert!(event.parameters.is_some());
        assert!(event.parameters.unwrap().is_array());
        assert!(event.speech.is_some());
        let speech = event.speech.unwrap();
        assert_eq!(speech["duration"], 3.5);
        assert_eq!(speech["files"][0], "msg_inbound.ogg");
    }

    #[test]
    fn test_radio_event_sparse_on_msg_finish() {
        let json = r#"{"domsg": false, "fsm": "idle"}"#;
        let event: RadioEvent = serde_json::from_str(json).unwrap();
        assert!(!event.domsg);
        assert_eq!(event.eventid, 0);
        assert_eq!(event.text, "");
        assert_eq!(event.sender.id, 0);
        assert_eq!(event.receiver.id, 0);
        assert!(event.eventkey.is_none());
        assert!(event.parameters.is_none());
        assert!(event.speech.is_none());
        assert_eq!(event.fsm.as_deref(), Some("idle"));
    }

    #[test]
    fn test_state_chunk_with_payload_field() {
        // This is the actual VAICOM wire format with nested payload
        let json = r#"{
            "cid": 1,
            "client": "VAICOMPRO",
            "mode": "normal",
            "payload": {
                "theatre": "Caucasus",
                "playercallsign": "Colt11"
            }
        }"#;
        let chunk: StateChunk = serde_json::from_str(json).unwrap();
        assert_eq!(chunk.cid, 1);
        assert_eq!(chunk.client, "VAICOMPRO");
        assert_eq!(chunk.mode, Some("normal".to_string()));
        assert!(chunk.payload.is_some(), "payload field should be Some");

        let payload_data = chunk.get_payload_data();
        assert!(payload_data.is_object(), "payload_data should be an object");
        assert_eq!(payload_data["theatre"], "Caucasus");
        assert_eq!(payload_data["playercallsign"], "Colt11");
    }

    #[test]
    fn test_request_update_serializes_with_debug_field() {
        let cmd = VaicomCommand::RequestUpdate {
            client: "KIKI".to_string(),
            debug: false,
        };
        let json = serde_json::to_string(&cmd).unwrap();
        assert!(json.contains("\"debug\":false") || json.contains("\"debug\": false"));
        assert!(json.contains("\"client\":\"KIKI\"") || json.contains("\"client\": \"KIKI\""));
    }
}
