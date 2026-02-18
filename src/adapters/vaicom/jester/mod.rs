//! Jester (F-14 AI RIO) voice control integration.
//!
//! This module provides:
//! - Intent-based command matching from voice transcripts
//! - Jester wheel menu navigation via VAICOM DeviceControl
//! - Direct command execution (TWS, RWS, break lock, silence)
//! - JesterController for stateful, serialized command execution
//!
//! # Architecture
//!
//! ```text
//! Voice Input → match_intent() → JesterCommand → execute_command() → VAICOM UDP
//! ```
//!
//! # Example
//!
//! ```no_run
//! use naval_aviation_core::vaicom::{VaicomClient, jester::JesterController};
//! use std::sync::Arc;
//!
//! # tokio::runtime::Runtime::new().unwrap().block_on(async {
//! let client = Arc::new(VaicomClient::new().await.unwrap());
//! let controller = JesterController::new(client);
//!
//! // From voice: "set radar to track while scan"
//! controller.execute_from_voice("track while scan").await.unwrap();
//!
//! // Direct command
//! controller.set_silenced(true).await.unwrap();
//! # });
//! ```
//!
//! # Sprint Status
//!
//! - Sprint 1: Foundation (COMPLETE) - Module structure, 10 intents
//! - Sprint 2: Full Coverage (IN PROGRESS) - 22 intents, JesterController
//! - Sprint 3: State Awareness (PLANNED) - Chunk11 integration

use crate::vaicom::client::VaicomClient;
use crate::vaicom::protocol::{DeviceAction, VaicomCommand};
use std::fmt;
use std::sync::Arc;
use tokio::sync::Mutex;

pub mod commands;
pub mod intents;
pub mod sequences;
pub mod state;

pub use commands::{
    CommandType, JesterCommand, CMD_JESTER_QUIET, CMD_MENU_CLOSE, CMD_MENU_TOGGLE,
    CMD_RADAR_BREAK_LOCK, CMD_RADAR_RWS, CMD_RADAR_TWS, CMD_SET_DISABLE, CMD_SET_LANTIRN_AUTO,
    CMD_SET_SILENCE, CMD_SET_TRACK_UNIT, CMD_SET_TRACK_ZONE, CMD_SET_TUNE_ARC182,
    CMD_SET_TUNE_TACAN, JESTER_DEVICE_ID, PROXY_DEVICE_ID,
};
pub use intents::{list_intents, match_intent, IntentMatch, IntentPattern, INTENT_PATTERNS};
pub use sequences::{build_command_actions, build_direct_action, build_menu_sequence};
pub use state::{JesterState, RadarMode, WeaponType};

#[derive(Debug, Clone)]
pub enum JesterError {
    Unverified {
        intent_id: String,
    },
    Transport(String),
    InvalidCommand(String),
    Redundant {
        command: String,
        current_state: String,
    },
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
            JesterError::Redundant {
                command,
                current_state,
            } => write!(
                f,
                "Command '{}' is redundant (already in {})",
                command, current_state
            ),
        }
    }
}

impl std::error::Error for JesterError {}

/// Controller for stateful Jester command execution.
///
/// Uses a mutex to serialize command execution, preventing
/// overlapping sequences that could cause menu state desync.
pub struct JesterController {
    client: Arc<VaicomClient>,
    state: Mutex<JesterState>,
}

impl JesterController {
    pub fn new(client: Arc<VaicomClient>) -> Self {
        Self {
            client,
            state: Mutex::new(JesterState::new()),
        }
    }

    pub async fn execute(&self, command: JesterCommand) -> Result<(), JesterError> {
        let mut state = self.state.lock().await;

        if state.is_redundant(command) {
            tracing::warn!(
                command = command.name(),
                radar_mode = ?state.radar_mode,
                "Redundant Jester command, executing anyway"
            );
        }

        execute_command(&self.client, command).await?;
        state.record_command(command);
        Ok(())
    }

    pub async fn observe_chunk10(&self, chunk: &crate::vaicom::chunks::Chunk10Payload) {
        let mut state = self.state.lock().await;
        state.update_from_chunk10(chunk);
    }

    pub async fn execute_from_voice(&self, input: &str) -> Result<JesterCommand, JesterError> {
        let intent = match_intent(input)
            .ok_or_else(|| JesterError::InvalidCommand(format!("No match: {}", input)))?;
        self.execute(intent.command).await?;
        Ok(intent.command)
    }

    pub async fn set_silenced(&self, silenced: bool) -> Result<(), JesterError> {
        let command = if silenced {
            JesterCommand::Silence
        } else {
            JesterCommand::Unsilence
        };
        self.execute(command).await
    }

    pub async fn send_set_command(&self, command: u32, value: f64) -> Result<(), JesterError> {
        use crate::vaicom::protocol::DeviceAction;

        let action = DeviceAction {
            device: PROXY_DEVICE_ID,
            command,
            value,
        };

        let cmd = VaicomCommand::DeviceControl {
            device: None,
            command: None,
            value: None,
            extsequence: vec![action],
            devsequence: Vec::new(),
            client: "JARVIS".to_string(),
        };

        self.client
            .send_command(cmd)
            .await
            .map_err(|e| JesterError::Transport(e.to_string()))
    }

    pub fn state(&self) -> &Mutex<JesterState> {
        &self.state
    }
}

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

pub async fn execute_from_intent(client: &VaicomClient, input: &str) -> Result<(), JesterError> {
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
        let result = execute_command(&client, JesterCommand::InternalTestUnverified).await;
        match result {
            Err(JesterError::Unverified { intent_id }) => {
                assert_eq!(intent_id, "internal_test_unverified");
            }
            _ => panic!("Expected unverified error"),
        }
    }

    #[test]
    fn test_execute_jester_command_signature() {
        let _ = execute_jester_command;
    }
}

#[cfg(test)]
mod controller_tests {
    use super::*;

    #[test]
    fn test_controller_type_signature() {
        // Verify JesterController exists and has expected methods
        fn _assert_send_sync<T: Send + Sync>() {}
        // JesterController should be Send + Sync for async use
        // This is a compile-time check
        _assert_send_sync::<JesterController>();
    }
}
