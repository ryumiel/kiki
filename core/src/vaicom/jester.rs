use crate::vaicom::protocol::{DeviceAction, VaicomCommand};
use crate::vaicom::client::VaicomClient;

/// Maps a Jester command sequence to VAICOM DeviceControl format and executes it.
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
        // Command = 3550 + u8
        // Each u8 in sequence becomes a device action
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
    fn test_sequence_conversion() {
        let sequence = vec![1, 2];
        let mut extsequence = Vec::new();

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

        assert_eq!(extsequence.len(), 3);
        assert_eq!(extsequence[0].command, 3550);
        assert_eq!(extsequence[1].command, 3551);
        assert_eq!(extsequence[2].command, 3552);
    }
}
