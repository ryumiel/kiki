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
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        extsequence: Vec<DeviceAction>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        devsequence: Vec<DeviceAction>,
        client: String,
    },
    #[serde(rename = "mission.player.requestupdate")]
    RequestUpdate { client: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateChunk {
    pub cid: u32,
    pub client: String,
    #[serde(rename = "type")]
    pub chunk_type: String,
    #[serde(flatten)]
    pub data: serde_json::Value,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RadioEvent {
    pub domsg: bool,
    pub eventid: u32,
    pub text: String,
    #[serde(rename = "pMsgSender")]
    pub sender: MsgEntity,
    #[serde(rename = "pMsgReceiver")]
    pub receiver: MsgEntity,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MsgEntity {
    #[serde(rename = "id_")]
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
            client: "JARVIS".to_string(),
        };
        let json = serde_json::to_string(&cmd).unwrap();
        assert!(json.contains("mission.player.aicomms"));
        assert!(json.contains("4105"));
        assert!(json.contains("JARVIS"));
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
            client: "JARVIS".to_string(),
        };
        let json = serde_json::to_string(&cmd).unwrap();
        assert!(json.contains("mission.player.devicecontrol"));
        assert!(json.contains("extsequence"));
        assert!(json.contains("3550"));
        assert!(json.contains("3551"));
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
    }
}
