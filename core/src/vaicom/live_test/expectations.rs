use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiveTestExpectations {
    pub metadata: ExpectationsMetadata,
    pub expected_theatre: String,
    pub expected_player_callsign: String,
    pub expected_recipients: Vec<String>,
    pub expected_radio_freq: f64,
    pub command_tests: Vec<CommandTest>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExpectationsMetadata {
    pub name: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CommandTest {
    pub name: String,
    pub intent: String,
    pub recipient: Option<String>,
    pub expected_result: String,
    pub expected_reason: Option<String>,
}

pub struct ExpectationsLoader;

impl ExpectationsLoader {
    #[cfg(feature = "scenario-yaml")]
    pub fn load_from_file<P: AsRef<Path>>(path: P) -> Result<LiveTestExpectations, String> {
        let content = std::fs::read_to_string(path)
            .map_err(|e| format!("Failed to read expectations file: {}", e))?;
        Self::load_from_str(&content)
    }

    #[cfg(feature = "scenario-yaml")]
    pub fn load_from_str(yaml: &str) -> Result<LiveTestExpectations, String> {
        serde_yaml::from_str(yaml).map_err(|e| format!("Failed to parse expectations YAML: {}", e))
    }

    #[cfg(not(feature = "scenario-yaml"))]
    pub fn load_from_file<P: AsRef<Path>>(_path: P) -> Result<LiveTestExpectations, String> {
        Err("scenario-yaml feature not enabled".to_string())
    }

    #[cfg(not(feature = "scenario-yaml"))]
    pub fn load_from_str(_yaml: &str) -> Result<LiveTestExpectations, String> {
        Err("scenario-yaml feature not enabled".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(feature = "scenario-yaml")]
    fn test_load_expectations_basic() {
        let yaml = r#"
metadata:
  name: "Basic Comm Test"
  description: "Tests basic tanker comms"
expected_theatre: "Caucasus"
expected_player_callsign: "Enfield 1-1"
expected_recipients:
  - "Texaco"
  - "Shell"
expected_radio_freq: 265.0
command_tests:
  - name: "Refuel Request"
    intent: "COMMS.TANKER_REQUEST_REFUEL"
    recipient: "Texaco"
    expected_result: "Executed"
"#;
        let expectations =
            ExpectationsLoader::load_from_str(yaml).expect("Should parse valid YAML");
        assert_eq!(expectations.metadata.name, "Basic Comm Test");
        assert_eq!(expectations.expected_theatre, "Caucasus");
        assert_eq!(expectations.expected_recipients.len(), 2);
        assert_eq!(expectations.command_tests.len(), 1);
        assert_eq!(
            expectations.command_tests[0].intent,
            "COMMS.TANKER_REQUEST_REFUEL"
        );
    }

    #[test]
    #[cfg(feature = "scenario-yaml")]
    fn test_load_expectations_full() {
        let yaml = r#"
metadata:
  name: "Full Test Suite"
expected_theatre: "Nevada"
expected_player_callsign: "Springfield 1-1"
expected_recipients: ["Texaco", "Overlord", "Nellis Tower"]
expected_radio_freq: 251.0
command_tests:
  - name: "AWACS Picture"
    intent: "COMMS.AWACS_PICTURE"
    recipient: "Overlord"
    expected_result: "Executed"
  - name: "Invalid Recipient"
    intent: "COMMS.TANKER_REQUEST_REFUEL"
    recipient: "WrongTanker"
    expected_result: "Blocked"
    expected_reason: "RECIPIENT_NOT_AVAILABLE"
"#;
        let expectations =
            ExpectationsLoader::load_from_str(yaml).expect("Should parse valid YAML");
        assert_eq!(expectations.expected_theatre, "Nevada");
        assert_eq!(expectations.command_tests.len(), 2);
        assert_eq!(
            expectations.command_tests[1].expected_reason,
            Some("RECIPIENT_NOT_AVAILABLE".to_string())
        );
    }

    #[test]
    #[cfg(not(feature = "scenario-yaml"))]
    fn test_load_expectations_disabled() {
        let yaml = "any: yaml";
        let result = ExpectationsLoader::load_from_str(yaml);
        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .contains("scenario-yaml feature not enabled"));
    }
}
