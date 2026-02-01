// Source: VAICOM-Community/RIO/Atoms.cs

/// Jester Device ID
pub const JESTER_DEVICE_ID: u32 = 62;

// Menu control (Source: VAICOM-Community/RIO/Atoms.cs)
pub const CMD_MENU_TOGGLE: u32 = 3550; // value 1 = toggle, -1 = open
pub const CMD_MENU_OPTION_1: u32 = 3551; // through CMD_MENU_OPTION_8 = 3558
pub const CMD_MENU_OPTION_2: u32 = 3552;
pub const CMD_MENU_OPTION_3: u32 = 3553;
pub const CMD_MENU_OPTION_4: u32 = 3554;
pub const CMD_MENU_OPTION_5: u32 = 3555;
pub const CMD_MENU_OPTION_6: u32 = 3556;
pub const CMD_MENU_OPTION_7: u32 = 3557;
pub const CMD_MENU_OPTION_8: u32 = 3558;
pub const CMD_MENU_CLOSE: u32 = 3725;

// Direct radar commands (Source: VAICOM-Community/RIO/Atoms.cs lines ~50-70)
pub const CMD_RADAR_TWS: u32 = 3589; // value 1
pub const CMD_RADAR_RWS: u32 = 3590; // value 1
pub const CMD_RADAR_BREAK_LOCK: u32 = 3577; // value 1

// Jester control (Source: VAICOM-Community/RIO/Atoms.cs)
pub const CMD_JESTER_QUIET: u32 = 3564; // value -1 = quiet, 1 = talk

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CommandType {
    Direct {
        device: u32,
        command: u32,
        value: f64,
    },
    MenuSequence(&'static [u8]),
    Unverified,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum JesterCommand {
    // CONFIRMED
    RadarTws,
    RadarRws,
    RadarModeAuto,
    RadarBreakLock,
    Silence,

    // STUBBED
    WeaponPhoenix,
    WeaponSparrow,
    WeaponSidewinder,
    CmChaff,
    CmFlare,
}

impl JesterCommand {
    pub fn command_type(&self) -> CommandType {
        match self {
            JesterCommand::RadarTws => CommandType::Direct {
                device: JESTER_DEVICE_ID,
                command: CMD_RADAR_TWS,
                value: 1.0,
            },
            JesterCommand::RadarRws => CommandType::Direct {
                device: JESTER_DEVICE_ID,
                command: CMD_RADAR_RWS,
                value: 1.0,
            },
            JesterCommand::RadarModeAuto => CommandType::MenuSequence(&[2, 5, 1]),
            JesterCommand::RadarBreakLock => CommandType::Direct {
                device: JESTER_DEVICE_ID,
                command: CMD_RADAR_BREAK_LOCK,
                value: 1.0,
            },
            JesterCommand::Silence => CommandType::Direct {
                device: JESTER_DEVICE_ID,
                command: CMD_JESTER_QUIET,
                value: -1.0,
            },
            _ => CommandType::Unverified,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            JesterCommand::RadarTws => "radar_tws",
            JesterCommand::RadarRws => "radar_rws",
            JesterCommand::RadarModeAuto => "radar_mode_auto",
            JesterCommand::RadarBreakLock => "radar_break_lock",
            JesterCommand::Silence => "silence",
            JesterCommand::WeaponPhoenix => "weapon_phoenix",
            JesterCommand::WeaponSparrow => "weapon_sparrow",
            JesterCommand::WeaponSidewinder => "weapon_sidewinder",
            JesterCommand::CmChaff => "cm_chaff",
            JesterCommand::CmFlare => "cm_flare",
        }
    }

    pub fn is_verified(&self) -> bool {
        !matches!(self.command_type(), CommandType::Unverified)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_direct_commands() {
        let cmd = JesterCommand::RadarTws;
        match cmd.command_type() {
            CommandType::Direct {
                device,
                command,
                value,
            } => {
                assert_eq!(device, 62);
                assert_eq!(command, 3589);
                assert_eq!(value, 1.0);
            }
            _ => panic!("Expected direct command"),
        }
    }

    #[test]
    fn test_menu_sequence() {
        let cmd = JesterCommand::RadarModeAuto;
        match cmd.command_type() {
            CommandType::MenuSequence(seq) => {
                assert_eq!(seq, &[2, 5, 1]);
            }
            _ => panic!("Expected menu sequence"),
        }
    }

    #[test]
    fn test_silence_command() {
        let cmd = JesterCommand::Silence;
        match cmd.command_type() {
            CommandType::Direct { command, value, .. } => {
                assert_eq!(command, 3564);
                assert_eq!(value, -1.0);
            }
            _ => panic!("Expected direct command"),
        }
    }

    #[test]
    fn test_command_names() {
        assert_eq!(JesterCommand::RadarTws.name(), "radar_tws");
        assert_eq!(JesterCommand::RadarModeAuto.name(), "radar_mode_auto");
    }

    #[test]
    fn test_verification() {
        assert!(JesterCommand::RadarTws.is_verified());
        assert!(!JesterCommand::WeaponPhoenix.is_verified());
    }
}
