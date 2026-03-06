use crate::vaicom::jester::commands::{
    CommandType, JesterCommand, CMD_MENU_CLOSE, CMD_MENU_OPTION_1, CMD_MENU_TOGGLE,
    JESTER_DEVICE_ID, PROXY_DEVICE_ID,
};
use crate::vaicom::protocol::DeviceAction;

pub fn build_direct_action(device: u32, command: u32, value: f64) -> DeviceAction {
    DeviceAction {
        device,
        command,
        value,
    }
}

pub fn build_menu_sequence(sequence: &[u8]) -> Vec<DeviceAction> {
    let mut actions = Vec::with_capacity(sequence.len() + 2);

    actions.push(DeviceAction {
        device: JESTER_DEVICE_ID,
        command: CMD_MENU_TOGGLE,
        value: -1.0,
    });

    for &option in sequence {
        actions.push(DeviceAction {
            device: JESTER_DEVICE_ID,
            command: CMD_MENU_OPTION_1 + (option as u32) - 1,
            value: 1.0,
        });
    }

    actions.push(DeviceAction {
        device: JESTER_DEVICE_ID,
        command: CMD_MENU_CLOSE,
        value: 1.0,
    });

    actions
}

pub fn build_command_actions(command: JesterCommand) -> Vec<DeviceAction> {
    match command.command_type() {
        CommandType::Direct {
            device,
            command,
            value,
        } => vec![build_direct_action(device, command, value)],
        CommandType::MenuSequence(seq) => build_menu_sequence(seq),
        CommandType::SetCommand { command, value } => {
            vec![build_direct_action(PROXY_DEVICE_ID, command, value)]
        }
        CommandType::Unverified => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vaicom::jester::commands::{CMD_RADAR_TWS, CMD_SET_TUNE_ARC182, JESTER_DEVICE_ID};

    #[test]
    fn test_build_direct_action() {
        let action = build_direct_action(JESTER_DEVICE_ID, CMD_RADAR_TWS, 1.0);
        assert_eq!(action.device, JESTER_DEVICE_ID);
        assert_eq!(action.command, CMD_RADAR_TWS);
        assert_eq!(action.value, 1.0);
    }

    #[test]
    fn test_build_menu_sequence() {
        let seq = [2, 5, 1];
        let actions = build_menu_sequence(&seq);

        assert_eq!(actions.len(), 5);
        assert_eq!(actions[0].command, CMD_MENU_TOGGLE);
        assert_eq!(actions[0].value, -1.0);
        assert_eq!(actions[1].command, 3552);
        assert_eq!(actions[2].command, 3555);
        assert_eq!(actions[3].command, 3551);
        assert_eq!(actions[4].command, CMD_MENU_CLOSE);
    }

    #[test]
    fn test_command_actions_direct() {
        let actions = build_command_actions(JesterCommand::RadarTws);
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].command, CMD_RADAR_TWS);
    }

    #[test]
    fn test_command_actions_menu() {
        let actions = build_command_actions(JesterCommand::RadarModeAuto);
        assert!(actions.len() > 2);
        assert_eq!(actions[0].command, CMD_MENU_TOGGLE);
        assert_eq!(actions[0].value, -1.0);
    }

    #[test]
    fn test_command_actions_verified_weapon() {
        // WeaponPhoenix is now verified and returns menu sequence actions
        let actions = build_command_actions(JesterCommand::WeaponPhoenix);
        assert!(!actions.is_empty(), "WeaponPhoenix should generate actions");
        assert_eq!(actions[0].command, CMD_MENU_TOGGLE);
    }

    #[test]
    fn test_set_command_builds_action() {
        // SetCommand is not currently used by JesterCommand enum,
        // but this test ensures the pattern works when needed
        let action = build_direct_action(PROXY_DEVICE_ID, 10010, 1.0);
        assert_eq!(action.device, PROXY_DEVICE_ID);
        assert_eq!(action.command, 10010);
        assert_eq!(action.value, 1.0);
    }

    #[test]
    fn test_set_command_uses_proxy_device() {
        // Regression test: SET commands route to PROXY (1), not JESTER (62)
        let action = build_direct_action(PROXY_DEVICE_ID, CMD_SET_TUNE_ARC182, 0.05);
        assert_eq!(action.device, PROXY_DEVICE_ID);
        assert_eq!(action.device, 1); // Explicit: device 1
        assert_eq!(action.command, 10015);
    }
}
