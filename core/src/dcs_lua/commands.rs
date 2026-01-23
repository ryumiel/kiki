use uuid::Uuid;

use super::protocol::{DcsCommand, DeviceActionPayload, QueryStatePayload};

pub struct DcsCommandBuilder;

impl DcsCommandBuilder {
    pub fn device_action(device: u32, command: u32, value: Option<f64>) -> DcsCommand {
        DcsCommand::DeviceAction {
            id: Uuid::new_v4().to_string(),
            payload: DeviceActionPayload {
                device,
                command,
                value,
            },
        }
    }

    pub fn jester_open_wheel() -> DcsCommand {
        Self::device_action(62, 3550, Some(1.0))
    }

    pub fn jester_close_wheel() -> DcsCommand {
        Self::device_action(62, 3725, Some(1.0))
    }

    pub fn jester_select_option(option: u32) -> DcsCommand {
        Self::device_action(62, 3550 + option, Some(-1.0))
    }

    pub fn query_mission_info() -> DcsCommand {
        DcsCommand::QueryState {
            id: Uuid::new_v4().to_string(),
            payload: QueryStatePayload {
                query_type: "mission_info".to_string(),
            },
        }
    }

    pub fn ping() -> DcsCommand {
        DcsCommand::Ping {
            id: Uuid::new_v4().to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jester_open_wheel_creates_correct_command() {
        let cmd = DcsCommandBuilder::jester_open_wheel();
        match cmd {
            DcsCommand::DeviceAction { payload, .. } => {
                assert_eq!(payload.device, 62);
                assert_eq!(payload.command, 3550);
                assert_eq!(payload.value, Some(1.0));
            }
            _ => panic!("Expected DeviceAction"),
        }
    }

    #[test]
    fn jester_select_option_creates_correct_command() {
        let cmd = DcsCommandBuilder::jester_select_option(3);
        match cmd {
            DcsCommand::DeviceAction { payload, .. } => {
                assert_eq!(payload.device, 62);
                assert_eq!(payload.command, 3553);
                assert_eq!(payload.value, Some(-1.0));
            }
            _ => panic!("Expected DeviceAction"),
        }
    }

    #[test]
    fn query_mission_info_creates_correct_command() {
        let cmd = DcsCommandBuilder::query_mission_info();
        match cmd {
            DcsCommand::QueryState { payload, .. } => {
                assert_eq!(payload.query_type, "mission_info");
            }
            _ => panic!("Expected QueryState"),
        }
    }
}
