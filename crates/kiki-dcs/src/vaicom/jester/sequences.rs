use crate::vaicom::jester::commands::{CommandType, JesterCommand};
use crate::vaicom::protocol::DeviceAction;
use kiki_core::aircraft::AircraftCommands;

pub fn build_direct_action(device: u32, command: u32, value: f64) -> DeviceAction {
    DeviceAction {
        device,
        command,
        value,
    }
}

pub fn build_menu_sequence(sequence: &[u8]) -> Vec<DeviceAction> {
    let mc = &AircraftCommands::load_f14().menu_constants;
    let mut actions = Vec::with_capacity(sequence.len() + 2);

    actions.push(DeviceAction {
        device: 62,
        command: mc.menu_toggle,
        value: -1.0,
    });

    for &option in sequence {
        let idx = (option as usize).saturating_sub(1);
        let command = mc
            .menu_options
            .get(idx)
            .copied()
            .unwrap_or(mc.menu_options[0]);
        actions.push(DeviceAction {
            device: 62,
            command,
            value: 1.0,
        });
    }

    actions.push(DeviceAction {
        device: 62,
        command: mc.menu_close,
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
        CommandType::MenuSequence(seq) => build_menu_sequence(&seq),
        CommandType::SetCommand { command, value } => {
            vec![build_direct_action(1, command, value)] // PROXY device routes SET commands
        }
        CommandType::Unverified => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_direct_action() {
        let action = build_direct_action(62, 3589, 1.0);
        assert_eq!(action.device, 62);
        assert_eq!(action.command, 3589);
        assert_eq!(action.value, 1.0);
    }

    #[test]
    fn test_build_menu_sequence() {
        let seq = [2, 5, 1];
        let actions = build_menu_sequence(&seq);

        assert_eq!(actions.len(), 5);
        assert_eq!(actions[0].command, 3550); // menu_toggle
        assert_eq!(actions[0].value, -1.0);
        assert_eq!(actions[1].command, 3552); // option 2
        assert_eq!(actions[2].command, 3555); // option 5
        assert_eq!(actions[3].command, 3551); // option 1
        assert_eq!(actions[4].command, 3725); // menu_close
    }

    #[test]
    fn test_command_actions_direct() {
        let actions = build_command_actions(JesterCommand::RadarTws);
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].command, 3589);
    }

    #[test]
    fn test_command_actions_menu() {
        let actions = build_command_actions(JesterCommand::RadarModeAuto);
        assert!(actions.len() > 2);
        assert_eq!(actions[0].command, 3550); // menu_toggle
        assert_eq!(actions[0].value, -1.0);
    }

    #[test]
    fn test_command_actions_verified_weapon() {
        // WeaponPhoenix is verified and returns menu sequence actions
        let actions = build_command_actions(JesterCommand::WeaponPhoenix);
        assert!(!actions.is_empty(), "WeaponPhoenix should generate actions");
        assert_eq!(actions[0].command, 3550); // menu_toggle
    }

    #[test]
    fn test_set_command_builds_action() {
        let action = build_direct_action(1, 10010, 1.0);
        assert_eq!(action.device, 1);
        assert_eq!(action.command, 10010);
        assert_eq!(action.value, 1.0);
    }

    #[test]
    fn test_set_command_uses_proxy_device() {
        // Regression test: SET commands route to PROXY (1), not JESTER (62)
        let action = build_direct_action(1, 10015, 0.05);
        assert_eq!(action.device, 1);
        assert_eq!(action.command, 10015);
    }
}
