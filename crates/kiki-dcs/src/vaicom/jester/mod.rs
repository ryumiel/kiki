//! F-14 Jester wheel execution, tuning encoders and Chunk 10 state.
//!
//! Core resolves catalog mappings and queues direct device actions separately.

use crate::error::DcsError;
use crate::vaicom::client::VaicomClient;
use crate::vaicom::protocol::{DeviceAction, VaicomCommand};
use std::fmt;

pub mod state;
pub mod tuning;

pub use state::{JesterState, RadarMode, WeaponType};

#[derive(Debug, Clone)]
pub enum JesterError {
    InvalidCommand(String),
}

impl fmt::Display for JesterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JesterError::InvalidCommand(msg) => write!(f, "Invalid command: {}", msg),
        }
    }
}

impl std::error::Error for JesterError {}

/// Opens the Jester wheel and sends the selected options in one VAICOM datagram.
pub async fn execute_jester_command(
    client: &VaicomClient,
    sequence: Vec<u8>,
) -> Result<(), DcsError> {
    let mut extsequence = Vec::new();

    // Kiki uses "Device 62, Command 3550, Value 1" for "Open Wheel".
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
        client: "KIKI".to_string(),
    };

    client.send_command(cmd).await
}
