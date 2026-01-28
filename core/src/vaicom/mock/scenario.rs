//! Scenario loading and definition for VAICOM mock server.
//!
//! Scenarios define the mock state that will be sent to clients,
//! matching the VAICOM state chunk wire format.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

use crate::vaicom::chunks::{Position, RadioInfo, Recipient};

/// A complete scenario definition for the mock server.
///
/// Contains all chunk data that will be broadcast to connected clients.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Scenario {
    /// Scenario metadata
    #[serde(default)]
    pub metadata: ScenarioMetadata,

    /// Chunk 1: Client/mission basic info
    #[serde(default)]
    pub chunk1: ScenarioChunk1,

    /// Chunk 2: Player and radio state
    #[serde(default)]
    pub chunk2: ScenarioChunk2,

    /// Chunk 3: Mission info
    #[serde(default)]
    pub chunk3: ScenarioChunk3,

    /// Chunk 4-8: Recipients (flattened for simplicity)
    #[serde(default)]
    pub recipients: ScenarioRecipients,

    /// Chunk 10: Position data
    #[serde(default)]
    pub chunk10: ScenarioChunk10,
}

/// Scenario metadata (not sent as chunk data).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioMetadata {
    /// Human-readable name for this scenario
    pub name: Option<String>,
    /// Description of what this scenario tests
    pub description: Option<String>,
    /// Heartbeat interval in milliseconds (default: 500)
    #[serde(default = "default_heartbeat_interval")]
    pub heartbeat_interval_ms: u64,
}

impl Default for ScenarioMetadata {
    fn default() -> Self {
        Self {
            name: None,
            description: None,
            heartbeat_interval_ms: default_heartbeat_interval(),
        }
    }
}

fn default_heartbeat_interval() -> u64 {
    500
}

/// Chunk 1 data matching wire format.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioChunk1 {
    #[serde(default = "default_client")]
    pub client: String,
    pub clientversion: Option<String>,
    pub mode: Option<String>,
    #[serde(rename = "type")]
    pub mission_type: Option<String>,
    pub dcsversion: Option<String>,
    pub multiplayer: Option<bool>,
    pub vrmode: Option<bool>,
    pub easycomms: Option<bool>,
    pub theatre: Option<String>,
    pub sortie: Option<String>,
    pub task: Option<String>,
    pub country: Option<String>,
}

impl Default for ScenarioChunk1 {
    fn default() -> Self {
        Self {
            client: default_client(),
            clientversion: None,
            mode: None,
            mission_type: None,
            dcsversion: None,
            multiplayer: None,
            vrmode: None,
            easycomms: None,
            theatre: None,
            sortie: None,
            task: None,
            country: None,
        }
    }
}

fn default_client() -> String {
    "VAICOMPRO".to_string()
}

/// Chunk 2 data matching wire format.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScenarioChunk2 {
    pub timer: Option<f64>,
    pub tod: Option<String>,
    pub id: Option<u64>,
    pub playerusername: Option<String>,
    pub playercallsign: Option<String>,
    pub playercoalition: Option<String>,
    pub playerunitid: Option<u64>,
    pub playerunitcat: Option<String>,
    pub airborne: Option<bool>,
    pub intercom: Option<String>,
    pub fsmstate: Option<String>,
    pub radios: Option<Vec<RadioInfo>>,
}

/// Chunk 3 data matching wire format.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScenarioChunk3 {
    pub missiontitle: Option<String>,
    pub missionbriefing: Option<String>,
    pub missiondetails: Option<String>,
}

/// Combined recipients from chunks 4-8.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScenarioRecipients {
    /// Available recipients by category (Player, Flight, AWACS, Tanker, ATC, etc.)
    #[serde(default)]
    pub availablerecipients: HashMap<String, Vec<Recipient>>,
}

/// Chunk 10 data matching wire format.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScenarioChunk10 {
    pub bpos: Option<Position>,
    pub cpos: Option<Position>,
    pub viewexternal: Option<bool>,
}

/// Loads scenarios from YAML files.
pub struct ScenarioLoader;

impl ScenarioLoader {
    /// Load a scenario from a YAML file path.
    ///
    /// # Errors
    /// Returns an error if the file cannot be read or parsed.
    #[cfg(feature = "scenario-yaml")]
    pub fn load_from_file<P: AsRef<Path>>(path: P) -> Result<Scenario, ScenarioLoadError> {
        let content = std::fs::read_to_string(path.as_ref())
            .map_err(|e| ScenarioLoadError::Io(e.to_string()))?;
        Self::load_from_str(&content)
    }

    /// Load a scenario from a YAML string.
    ///
    /// # Errors
    /// Returns an error if the YAML cannot be parsed.
    #[cfg(feature = "scenario-yaml")]
    pub fn load_from_str(yaml: &str) -> Result<Scenario, ScenarioLoadError> {
        serde_yaml::from_str(yaml).map_err(|e| ScenarioLoadError::Parse(e.to_string()))
    }

    /// Load a scenario from a YAML file path (dev/test only).
    #[cfg(not(feature = "scenario-yaml"))]
    pub fn load_from_file<P: AsRef<Path>>(_path: P) -> Result<Scenario, ScenarioLoadError> {
        Err(ScenarioLoadError::FeatureDisabled(
            "scenario-yaml feature not enabled".to_string(),
        ))
    }

    /// Load a scenario from a YAML string (dev/test only).
    #[cfg(not(feature = "scenario-yaml"))]
    pub fn load_from_str(_yaml: &str) -> Result<Scenario, ScenarioLoadError> {
        Err(ScenarioLoadError::FeatureDisabled(
            "scenario-yaml feature not enabled".to_string(),
        ))
    }
}

/// Errors that can occur when loading a scenario.
#[derive(Debug, Clone)]
pub enum ScenarioLoadError {
    /// IO error reading file
    Io(String),
    /// Parse error in YAML
    Parse(String),
    /// Feature not enabled
    FeatureDisabled(String),
}

impl std::fmt::Display for ScenarioLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "IO error: {}", e),
            Self::Parse(e) => write!(f, "Parse error: {}", e),
            Self::FeatureDisabled(e) => write!(f, "Feature disabled: {}", e),
        }
    }
}

impl std::error::Error for ScenarioLoadError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_scenario_default() {
        let scenario = Scenario::default();
        assert_eq!(scenario.chunk1.client, "VAICOMPRO");
        assert_eq!(scenario.metadata.heartbeat_interval_ms, 500);
    }

    #[test]
    fn test_scenario_metadata() {
        let meta = ScenarioMetadata {
            name: Some("Test Scenario".to_string()),
            description: Some("A test".to_string()),
            heartbeat_interval_ms: 1000,
        };
        assert_eq!(meta.name, Some("Test Scenario".to_string()));
        assert_eq!(meta.heartbeat_interval_ms, 1000);
    }

    #[test]
    fn test_scenario_chunk1_serialization() {
        let chunk1 = ScenarioChunk1 {
            client: "VAICOMPRO".to_string(),
            theatre: Some("Caucasus".to_string()),
            ..Default::default()
        };
        let json = serde_json::to_string(&chunk1).unwrap();
        assert!(json.contains("VAICOMPRO"));
        assert!(json.contains("Caucasus"));
    }

    #[test]
    fn test_scenario_recipients() {
        let mut recipients = ScenarioRecipients::default();
        recipients.availablerecipients.insert(
            "AWACS".to_string(),
            vec![Recipient {
                id: 1001,
                callsign: "Overlord".to_string(),
                fullname: None,
                unit_type: None,
                freq: Some(251.0),
            }],
        );
        assert_eq!(recipients.availablerecipients.len(), 1);
        assert!(recipients.availablerecipients.contains_key("AWACS"));
    }
}
