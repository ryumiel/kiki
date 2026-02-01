use crate::vaicom::client::VaicomClient;
use crate::vaicom::protocol::{DeviceAction, VaicomCommand};
use std::fmt;

pub mod commands;
pub mod intents;
pub mod sequences;
pub mod state;

pub use commands::{CommandType, JesterCommand, JESTER_DEVICE_ID};
pub use intents::{list_intents, match_intent, IntentMatch, IntentPattern, INTENT_PATTERNS};
pub use sequences::{build_command_actions, build_direct_action, build_menu_sequence};
pub use state::JesterState;

#[derive(Debug, Clone)]
pub enum JesterError {
    Unverified { intent_id: String },
    Transport(String),
    InvalidCommand(String),
}

impl fmt::Display for JesterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JesterError::Unverified { intent_id } => write!(
                f,
                "Command '{}' not yet verified from VAICOM research",
                intent_id
            ),
            JesterError::Transport(msg) => write!(f, "VAICOM transport error: {}", msg),
            JesterError::InvalidCommand(msg) => write!(f, "Invalid command: {}", msg),
        }
    }
}

impl std::error::Error for JesterError {}

pub async fn execute_command(
    client: &VaicomClient,
    command: JesterCommand,
) -> Result<(), JesterError> {
    if !command.is_verified() {
        return Err(JesterError::Unverified {
            intent_id: command.name().to_string(),
        });
    }

    let actions = build_command_actions(command);
    if actions.is_empty() {
        return Err(JesterError::InvalidCommand(format!(
            "No actions generated for command {}",
            command.name()
        )));
    }

    let cmd = VaicomCommand::DeviceControl {
        device: None,
        command: None,
        value: None,
        extsequence: actions,
        devsequence: Vec::new(),
        client: "JARVIS".to_string(),
    };

    client
        .send_command(cmd)
        .await
        .map_err(|e| JesterError::Transport(e.to_string()))
}

pub async fn execute_from_intent(
    client: &VaicomClient,
    input: &str,
) -> Result<(), JesterError> {
    match match_intent(input) {
        Some(intent_match) => execute_command(client, intent_match.command).await,
        None => Err(JesterError::InvalidCommand(format!(
            "No intent matched for input: {}",
            input
        ))),
    }
}

/// Maps a Jester command sequence to VAICOM DeviceControl format and executes it.
/// BACKWARD COMPATIBILITY: This is the legacy API from the old jester.rs
pub async fn execute_jester_command(
    client: &VaicomClient,
    sequence: Vec<u8>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut extsequence = Vec::new();

    // Jarvis uses "Device 62, Command 3550, Value 1" for "Open Wheel".
    extsequence.push(DeviceAction {
        device: 62,
        command: 3550,
        value: 1.0,
    });

    for s in sequence {
        extsequence.push(DeviceAction {
            device: 62,
            command: 3550 + s as u32,
            value: 1.0,
        });
    }

    let cmd = VaicomCommand::DeviceControl {
        device: None,
        command: None,
        value: None,
        extsequence,
        devsequence: Vec::new(),
        client: "JARVIS".to_string(),
    };

    client.send_command(cmd).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_jester_error_display_unverified() {
        let err = JesterError::Unverified {
            intent_id: "radar_tws".to_string(),
        };
        assert_eq!(
            err.to_string(),
            "Command 'radar_tws' not yet verified from VAICOM research"
        );
    }

    #[tokio::test]
    async fn test_unverified_command_returns_error() {
        let client = VaicomClient::new().await.expect("client init");
        let result = execute_command(&client, JesterCommand::WeaponPhoenix).await;
        match result {
            Err(JesterError::Unverified { intent_id }) => {
                assert_eq!(intent_id, "weapon_phoenix");
            }
            _ => panic!("Expected unverified error"),
        }
    }

    #[test]
    fn test_execute_jester_command_signature() {
        let _ = execute_jester_command;
    }
}
