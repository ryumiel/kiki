use serde::Deserialize;
use serde::Serialize;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    pub version: String,
    pub aircraft: String,
    pub generated_at: String,
    pub source: Source,
    pub controls: Vec<Control>,
}

#[derive(Debug, Serialize)]
pub struct Source {
    pub path: String,
    pub hash: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Control {
    pub id: String,
    pub data_type: String,
    pub read: ReadSpec,
    pub units: Option<String>,
    pub category: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadSpec {
    pub address: u16,
    pub mask: Option<u16>,
    pub shift: Option<u8>,
    pub max_value: Option<u32>,
    pub length: Option<u16>,
}

#[derive(Debug, Deserialize)]
pub struct RuntimeControl {
    pub outputs: Vec<RuntimeOutput>,
}

#[derive(Debug, Deserialize)]
pub struct RuntimeOutput {
    pub address: u16,
    pub mask: Option<u16>,
    #[serde(rename = "shift_by")]
    pub shift: Option<u8>,
    pub max_value: Option<u16>,
}
