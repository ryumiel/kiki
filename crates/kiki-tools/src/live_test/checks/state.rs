use crate::live_test::expectations::LiveTestExpectations;
use crate::live_test::results::CheckResult;
use crate::vaicom::chunks::Recipient;
use crate::vaicom::state::VaicomState;
use std::collections::HashMap;

pub struct StateParsingCheck;

impl StateParsingCheck {
    pub fn perform(state: &VaicomState, expectations: &LiveTestExpectations) -> CheckResult {
        let mut success = true;
        let mut errors = Vec::new();
        let mut evidence = Vec::new();

        let actual_theatre = state.theatre();
        evidence.push(format!("Theatre: {}", actual_theatre.unwrap_or("None")));
        if actual_theatre != Some(&expectations.expected_theatre) {
            success = false;
            errors.push(format!(
                "Expected theatre '{}', found '{}'",
                expectations.expected_theatre,
                actual_theatre.unwrap_or("None")
            ));
        }

        let actual_callsign = state.player_callsign();
        evidence.push(format!("Callsign: {}", actual_callsign.unwrap_or("None")));
        if actual_callsign != Some(&expectations.expected_player_callsign) {
            success = false;
            errors.push(format!(
                "Expected player callsign '{}', found '{}'",
                expectations.expected_player_callsign,
                actual_callsign.unwrap_or("None")
            ));
        }

        let actual_recipients = Self::collect_all_recipients(state);
        let actual_recipients_str = actual_recipients.join(", ");
        evidence.push(format!("Recipients: [{}]", actual_recipients_str));

        for expected in &expectations.expected_recipients {
            if !actual_recipients.contains(expected) {
                success = false;
                errors.push(format!("Missing expected recipient: '{}'", expected));
            }
        }

        let message = if success {
            Some(format!(
                "State parsed successfully. {}",
                evidence.join("; ")
            ))
        } else {
            Some(format!(
                "State validation failed: {}. Evidence: {}",
                errors.join(", "),
                evidence.join("; ")
            ))
        };

        CheckResult {
            name: "State Parsing".to_string(),
            success,
            message,
        }
    }

    fn collect_all_recipients(state: &VaicomState) -> Vec<String> {
        let mut recipients = Vec::new();

        if let Some(c) = &state.chunk4 {
            Self::extract_from_map(&mut recipients, &c.availablerecipients);
        }
        if let Some(c) = &state.chunk5 {
            Self::extract_from_map(&mut recipients, &c.availablerecipients);
        }
        if let Some(c) = &state.chunk6 {
            Self::extract_from_map(&mut recipients, &c.availablerecipients);
        }
        if let Some(c) = &state.chunk7 {
            Self::extract_from_map(&mut recipients, &c.availablerecipients);
        }
        if let Some(c) = &state.chunk8 {
            Self::extract_from_map(&mut recipients, &c.availablerecipients);
        }

        recipients.sort();
        recipients
    }

    fn extract_from_map(
        recipients: &mut Vec<String>,
        r_map_opt: &Option<HashMap<String, Vec<Recipient>>>,
    ) {
        if let Some(r_map) = r_map_opt {
            for recipient_list in r_map.values() {
                for r in recipient_list {
                    if !recipients.contains(&r.callsign) {
                        recipients.push(r.callsign.clone());
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_test::expectations::ExpectationsMetadata;
    use crate::vaicom::chunks::{Chunk1Payload, Chunk2Payload, Chunk4Payload, Recipient};
    use std::collections::HashMap;

    #[test]
    fn test_state_parsing_check_success() {
        let mut state = VaicomState {
            chunk1: Some(Chunk1Payload {
                theatre: Some("Caucasus".to_string()),
                ..Default::default()
            }),
            chunk2: Some(Chunk2Payload {
                playercallsign: Some("Enfield 1-1".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        };

        let mut recipients = HashMap::new();
        recipients.insert(
            "Tanker".to_string(),
            vec![Recipient {
                id: 1,
                callsign: "Texaco".to_string(),
                freq: None,
                ..Default::default()
            }],
        );
        state.chunk4 = Some(Chunk4Payload {
            availablerecipients: Some(recipients),
        });

        let expectations = LiveTestExpectations {
            metadata: ExpectationsMetadata {
                name: "Test".to_string(),
                description: None,
            },
            expected_theatre: "Caucasus".to_string(),
            expected_player_callsign: "Enfield 1-1".to_string(),
            expected_recipients: vec!["Texaco".to_string()],
            expected_radio_freq: 251.0,
            command_tests: vec![],
        };

        let result = StateParsingCheck::perform(&state, &expectations);
        assert!(result.success);
        assert!(result.message.unwrap().contains("Caucasus"));
    }

    #[test]
    fn test_state_parsing_check_failure() {
        let state = VaicomState {
            chunk1: Some(Chunk1Payload {
                theatre: Some("Nevada".to_string()),
                ..Default::default()
            }),
            chunk2: Some(Chunk2Payload {
                playercallsign: Some("Viper 1-1".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        };

        let expectations = LiveTestExpectations {
            metadata: ExpectationsMetadata {
                name: "Test".to_string(),
                description: None,
            },
            expected_theatre: "Caucasus".to_string(),
            expected_player_callsign: "Enfield 1-1".to_string(),
            expected_recipients: vec![],
            expected_radio_freq: 251.0,
            command_tests: vec![],
        };

        let result = StateParsingCheck::perform(&state, &expectations);
        assert!(!result.success);
        assert!(result
            .message
            .as_ref()
            .unwrap()
            .contains("Expected theatre 'Caucasus', found 'Nevada'"));
        assert!(result
            .message
            .as_ref()
            .unwrap()
            .contains("Expected player callsign 'Enfield 1-1', found 'Viper 1-1'"));
    }
}
