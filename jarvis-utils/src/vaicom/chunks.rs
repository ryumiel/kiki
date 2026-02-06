use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashMap;

fn deserialize_string_or_number<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    use serde::de::Error;
    let value: Option<serde_json::Value> = Option::deserialize(deserializer)?;
    match value {
        Some(serde_json::Value::String(s)) => Ok(Some(s)),
        Some(serde_json::Value::Number(n)) => Ok(Some(n.to_string())),
        Some(serde_json::Value::Null) | None => Ok(None),
        Some(other) => Err(D::Error::custom(format!(
            "expected string or number, got {:?}",
            other
        ))),
    }
}

fn deserialize_string_or_number_f64<'de, D>(deserializer: D) -> Result<Option<f64>, D::Error>
where
    D: Deserializer<'de>,
{
    use serde::de::Error;
    let value: Option<serde_json::Value> = Option::deserialize(deserializer)?;
    match value {
        Some(serde_json::Value::Number(n)) => Ok(n.as_f64()),
        Some(serde_json::Value::String(s)) => s
            .parse::<f64>()
            .map(Some)
            .map_err(|e| D::Error::custom(format!("invalid number: {}", e))),
        Some(serde_json::Value::Null) | None => Ok(None),
        Some(other) => Err(D::Error::custom(format!(
            "expected string or number, got {:?}",
            other
        ))),
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chunk1Payload {
    pub client: String,
    pub clientversion: Option<String>,
    pub mode: Option<String>,
    #[serde(rename = "type")]
    pub mission_type: Option<String>,
    pub dcsversion: Option<String>,
    pub root: Option<String>,
    pub multiplayer: Option<bool>,
    pub vrmode: Option<bool>,
    pub easycomms: Option<bool>,
    pub pausebasestate: Option<bool>,
    pub theatre: Option<String>,
    #[serde(deserialize_with = "deserialize_string_or_number", default)]
    pub sortie: Option<String>,
    pub task: Option<String>,
    pub country: Option<String>,
    pub options: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chunk2Payload {
    pub timer: Option<f64>,
    #[serde(deserialize_with = "deserialize_string_or_number", default)]
    pub tod: Option<String>,
    #[serde(deserialize_with = "deserialize_string_or_number", default)]
    pub id: Option<String>,
    pub playerusername: Option<String>,
    pub playercallsign: Option<String>,
    pub playercoalition: Option<String>,
    pub playerunitid: Option<u64>,
    pub playerunitcat: Option<String>,
    pub airborne: Option<bool>,
    #[serde(deserialize_with = "deserialize_string_or_number", default)]
    pub intercom: Option<String>,
    pub fsmstate: Option<String>,
    pub radios: Option<Vec<RadioInfo>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RadioInfo {
    #[serde(alias = "displayName")]
    pub name: String,
    #[serde(alias = "frequency")]
    pub freq: f64,
    pub modulation: Option<String>,
    pub volume: Option<f64>,
    pub guard: Option<bool>,
    pub on: Option<bool>,
    pub intercom: Option<bool>,
    pub deviceid: Option<u32>,
    pub isavailable: Option<bool>,
    #[serde(rename = "AM")]
    pub am: Option<bool>,
    #[serde(rename = "FM")]
    pub fm: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chunk3Payload {
    pub missiontitle: Option<String>,
    pub missionbriefing: Option<String>,
    pub missiondetails: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chunk4Payload {
    pub availablerecipients: Option<HashMap<String, Vec<Recipient>>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chunk5Payload {
    pub availablerecipients: Option<HashMap<String, Vec<Recipient>>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chunk6Payload {
    pub availablerecipients: Option<HashMap<String, Vec<Recipient>>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chunk7Payload {
    pub availablerecipients: Option<HashMap<String, Vec<Recipient>>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chunk8Payload {
    pub availablerecipients: Option<HashMap<String, Vec<Recipient>>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Recipient {
    #[serde(rename = "id_", default)]
    pub id: u64,
    #[serde(default)]
    pub callsign: String,
    #[serde(default)]
    pub fullname: Option<String>,
    #[serde(rename = "type", default)]
    pub unit_type: Option<String>,
    #[serde(deserialize_with = "deserialize_string_or_number_f64", default)]
    pub freq: Option<f64>,
    #[serde(default)]
    pub coalition: Option<String>,
    #[serde(default)]
    pub ishuman: Option<bool>,
    #[serde(rename = "mod", default)]
    pub modulation: Option<String>,
    #[serde(default)]
    pub index: Option<u32>,
    #[serde(default)]
    pub range: Option<f64>,
    #[serde(default)]
    pub pos: Option<serde_json::Value>,
    #[serde(default)]
    pub altfreq: Option<Vec<f64>>,
    #[serde(default)]
    pub playerid: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chunk9Payload {
    pub menuauxdata: Option<serde_json::Value>,
    pub cargodata: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chunk10Payload {
    pub riostate: Option<TomcatState>,
    pub bpos: Option<Position>,
    pub cpos: Option<Position>,
    pub viewexternal: Option<bool>,
    pub audio: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TomcatState {
    pub canopy: Option<bool>,
    pub rdr: Option<bool>,
    pub pdstt: Option<bool>,
    pub pstt: Option<bool>,
    pub amt: Option<bool>,
    pub tcn: Option<f64>,
    pub ics: Option<bool>,
    pub sngl: Option<bool>,
    pub jmr: Option<bool>,
    #[serde(rename = "AM182")]
    pub am182: Option<bool>,
    pub ejsn: Option<bool>,
    pub markers: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Position {
    pub lat: f64,
    pub lon: f64,
    pub alt: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chunk11Payload {
    pub payload: Option<serde_json::Value>,
}
