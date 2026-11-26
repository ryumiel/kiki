use crate::{
    ptt::PttTxSlot,
    settings::{PttBindingConfig, Settings},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "resource", rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum ConfigurationResource {
    RuntimeSettings,
    AircraftBindings { resource_key: String },
    RuntimeEnvironment,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum ConfigurationDocument {
    RuntimeSettings(Box<Settings>),
    AircraftBindings(HashMap<PttTxSlot, PttBindingConfig>),
    RuntimeEnvironment(BTreeMap<String, Option<String>>),
}

impl<'de> Deserialize<'de> for ConfigurationDocument {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Input {
            kind: String,
            value: Value,
        }
        let input = Input::deserialize(deserializer)?;
        let document = match input.kind.as_str() {
            "runtime_settings" => Self::RuntimeSettings(
                serde_json::from_value(input.value.clone()).map_err(serde::de::Error::custom)?,
            ),
            "aircraft_bindings" => Self::AircraftBindings(
                serde_json::from_value(input.value.clone()).map_err(serde::de::Error::custom)?,
            ),
            "runtime_environment" => Self::RuntimeEnvironment(
                serde_json::from_value(input.value.clone()).map_err(serde::de::Error::custom)?,
            ),
            _ => return Err(serde::de::Error::custom("invalid configuration document")),
        };
        require_complete(&input.value, &document_value(&document))
            .map_err(|_| serde::de::Error::custom("unknown configuration field"))?;
        Ok(document)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct ConfigurationSnapshot {
    pub resource: ConfigurationResource,
    pub revision: String,
    pub document: ConfigurationDocument,
    pub defaults: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct ConfigurationUpdate {
    pub resource: ConfigurationResource,
    pub expected_revision: String,
    pub document: ConfigurationDocument,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum ConfigurationApplication {
    Applied,
    RestartRequired,
    ApplyFailed,
    NotApplicable,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct FieldApplication {
    pub applied_revision: Option<String>,
    pub key: String,
    pub application: ConfigurationApplication,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct ConfigurationCommit {
    pub resource: ConfigurationResource,
    pub status: String,
    pub revision: Option<String>,
    pub application: ConfigurationApplication,
    pub error: Option<ConfigurationError>,
    pub fields: Vec<FieldApplication>,
}

#[derive(Debug, Clone, Serialize, Deserialize, thiserror::Error)]
#[error("configuration {code}; reload before retrying a rejected edit")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct ConfigurationError {
    pub code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct CredentialStatus {
    pub key: String,
    pub configured: bool,
    pub available: bool,
    pub revision: String,
}

/// Snapshot/change source for host coordinators. Registration and snapshot share
/// owner serialization; lag requires a fresh observation, never effect replay.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct ConfigurationProjection {
    pub instance_id: String,
    pub revision: u32,
    pub applications: Vec<ConfigurationCommit>,
}

impl ConfigurationError {
    pub fn new(code: &str) -> Self {
        Self { code: code.into() }
    }
}

pub fn document_value(document: &ConfigurationDocument) -> Value {
    match document {
        ConfigurationDocument::RuntimeSettings(s) => serde_json::to_value(s),
        ConfigurationDocument::AircraftBindings(b) => serde_json::to_value(b),
        ConfigurationDocument::RuntimeEnvironment(e) => serde_json::to_value(e),
    }
    .expect("serializable configuration document")
}
pub fn require_complete(input: &Value, shape: &Value) -> Result<(), ConfigurationError> {
    if let (Some(input), Some(shape)) = (input.as_object(), shape.as_object()) {
        if input.len() != shape.len() {
            return Err(ConfigurationError::new("invalid_request"));
        }
        for (key, value) in shape {
            require_complete(
                input
                    .get(key)
                    .ok_or_else(|| ConfigurationError::new("invalid_request"))?,
                value,
            )?;
        }
    }
    Ok(())
}
