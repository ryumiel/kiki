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
    pub fn get_payload_data(&self) -> serde_json::Value {
        self.payload.clone().unwrap_or_else(|| self.data.clone())
    }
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
