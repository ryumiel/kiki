// Source: VAICOM-Community/RIO/Atoms.cs

/// Jester Device ID
pub const JESTER_DEVICE_ID: u32 = 62;

/// DCS F-14 PROXY device — routes SET commands (10000+) to internal handlers
pub const PROXY_DEVICE_ID: u32 = 1;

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

// Special SET commands (Source: docs/vaicom/jester-deep-integration-plan.md Section 1.2)
pub const CMD_SET_LANTIRN_AUTO: u32 = 10009; // 1=Disable, 0=Enable
pub const CMD_SET_SILENCE: u32 = 10010; // 1=Silence, 0=Unsilence
pub const CMD_SET_DISABLE: u32 = 10011; // 1=Disable, 0=Enable Jester
pub const CMD_SET_TRACK_UNIT: u32 = 10012; // 0.01-1.00 = Track unit 01-100
pub const CMD_SET_TRACK_ZONE: u32 = 10013; // 0.01-1.00 = Track zone 01-100
pub const CMD_SET_TUNE_ARC182: u32 = 10015; // 0.01-0.30 = Channel 01-30
pub const CMD_SET_TUNE_TACAN: u32 = 10016; // s0.XXXY = TACAN channel (sign, XXX=channel, Y=band)

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CommandType {
    Direct {
        device: u32,
        command: u32,
        value: f64,
    },
    MenuSequence(&'static [u8]),
    SetCommand {
        command: u32,
        value: f64,
    },
    Unverified,
}

#[allow(clippy::manual_non_exhaustive)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum JesterCommand {
    // RADAR - Verified
    RadarTws,
    RadarRws,
    RadarModeAuto,
    RadarBreakLock,
    RadarPulseStt,  // NEW
    RadarPdStt,     // NEW
    RadarSpotlight, // NEW

    // WEAPONS - Now verified (upgrade from stubbed)
    WeaponPhoenix,
    WeaponSparrow,
    WeaponSidewinder,
    WeaponGun, // NEW

    // NAVIGATION - NEW
    NavTacan,
    NavWptNext,
    NavWptPrev,

    // DATALINK - NEW
    DatalinkOn,
    DatalinkOff,

    // COUNTERMEASURES - Upgrade from stubbed + new
    CmChaff,
    CmFlare,
    CmEcm, // NEW

    // CREW - NEW
    CrewEjectWarn,

    // SYSTEM
    Silence,
    Unsilence, // NEW

    /// Internal variant for testing the Unverified error path.
    #[doc(hidden)]
    InternalTestUnverified,
}

impl JesterCommand {
    pub fn command_type(&self) -> CommandType {
        match self {
            // RADAR - Direct commands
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
            JesterCommand::RadarBreakLock => CommandType::Direct {
                device: JESTER_DEVICE_ID,
                command: CMD_RADAR_BREAK_LOCK,
                value: 1.0,
            },

            // RADAR - Menu sequences
            JesterCommand::RadarModeAuto => CommandType::MenuSequence(&[2, 5, 1]),
            JesterCommand::RadarPulseStt => CommandType::MenuSequence(&[1, 3]),
            JesterCommand::RadarPdStt => CommandType::MenuSequence(&[1, 4]),
            JesterCommand::RadarSpotlight => CommandType::MenuSequence(&[1, 5]),

            // WEAPONS - Menu sequences
            JesterCommand::WeaponPhoenix => CommandType::MenuSequence(&[2, 1]),
            JesterCommand::WeaponSparrow => CommandType::MenuSequence(&[2, 2]),
            JesterCommand::WeaponSidewinder => CommandType::MenuSequence(&[2, 3]),
            JesterCommand::WeaponGun => CommandType::MenuSequence(&[2, 4]),

            // NAVIGATION - Menu sequences
            JesterCommand::NavTacan => CommandType::MenuSequence(&[3, 1]),
            JesterCommand::NavWptNext => CommandType::MenuSequence(&[3, 2, 1]),
            JesterCommand::NavWptPrev => CommandType::MenuSequence(&[3, 2, 2]),

            // DATALINK - Menu sequences
            JesterCommand::DatalinkOn => CommandType::MenuSequence(&[4, 1]),
            JesterCommand::DatalinkOff => CommandType::MenuSequence(&[4, 2]),

            // COUNTERMEASURES - Menu sequences
            JesterCommand::CmChaff => CommandType::MenuSequence(&[5, 1]),
            JesterCommand::CmFlare => CommandType::MenuSequence(&[5, 2]),
            JesterCommand::CmEcm => CommandType::MenuSequence(&[5, 3]),

            // CREW - Menu sequences
            JesterCommand::CrewEjectWarn => CommandType::MenuSequence(&[6, 1]),

            // SYSTEM - Direct commands
            JesterCommand::Silence => CommandType::Direct {
                device: JESTER_DEVICE_ID,
                command: CMD_JESTER_QUIET,
                value: -1.0,
            },
            JesterCommand::Unsilence => CommandType::Direct {
                device: JESTER_DEVICE_ID,
                command: CMD_JESTER_QUIET,
                value: 0.0,
            },
            JesterCommand::InternalTestUnverified => CommandType::Unverified,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            JesterCommand::RadarTws => "radar_tws",
            JesterCommand::RadarRws => "radar_rws",
            JesterCommand::RadarModeAuto => "radar_mode_auto",
            JesterCommand::RadarBreakLock => "radar_break_lock",
            JesterCommand::RadarPulseStt => "radar_pulse_stt",
            JesterCommand::RadarPdStt => "radar_pd_stt",
            JesterCommand::RadarSpotlight => "radar_spotlight",
            JesterCommand::WeaponPhoenix => "weapon_phoenix",
            JesterCommand::WeaponSparrow => "weapon_sparrow",
            JesterCommand::WeaponSidewinder => "weapon_sidewinder",
            JesterCommand::WeaponGun => "weapon_gun",
            JesterCommand::NavTacan => "nav_tacan",
            JesterCommand::NavWptNext => "nav_wpt_next",
            JesterCommand::NavWptPrev => "nav_wpt_prev",
            JesterCommand::DatalinkOn => "datalink_on",
            JesterCommand::DatalinkOff => "datalink_off",
            JesterCommand::CmChaff => "cm_chaff",
            JesterCommand::CmFlare => "cm_flare",
            JesterCommand::CmEcm => "cm_ecm",
            JesterCommand::CrewEjectWarn => "crew_eject_warn",
            JesterCommand::Silence => "silence",
            JesterCommand::Unsilence => "unsilence",
            JesterCommand::InternalTestUnverified => "internal_test_unverified",
        }
    }

    pub fn is_verified(&self) -> bool {
        !matches!(self.command_type(), CommandType::Unverified)
    }

    pub fn from_intent_id(id: &str) -> Option<JesterCommand> {
        match id {
            "JESTER.RADAR_TWS" => Some(JesterCommand::RadarTws),
            "JESTER.RADAR_RWS" => Some(JesterCommand::RadarRws),
            "JESTER.RADAR_MODE_AUTO" => Some(JesterCommand::RadarModeAuto),
            "JESTER.RADAR_BREAK_LOCK" => Some(JesterCommand::RadarBreakLock),
            "JESTER.RADAR_PULSE_STT" => Some(JesterCommand::RadarPulseStt),
            "JESTER.RADAR_PD_STT" => Some(JesterCommand::RadarPdStt),
            "JESTER.RADAR_SPOTLIGHT" => Some(JesterCommand::RadarSpotlight),
            "JESTER.WEAPON_PHOENIX" => Some(JesterCommand::WeaponPhoenix),
            "JESTER.WEAPON_SPARROW" => Some(JesterCommand::WeaponSparrow),
            "JESTER.WEAPON_SIDEWINDER" => Some(JesterCommand::WeaponSidewinder),
            "JESTER.WEAPON_GUN" => Some(JesterCommand::WeaponGun),
            "JESTER.NAV_TACAN" => Some(JesterCommand::NavTacan),
            "JESTER.NAV_WPT_NEXT" => Some(JesterCommand::NavWptNext),
            "JESTER.NAV_WPT_PREV" => Some(JesterCommand::NavWptPrev),
            "JESTER.DATALINK_ON" => Some(JesterCommand::DatalinkOn),
            "JESTER.DATALINK_OFF" => Some(JesterCommand::DatalinkOff),
            "JESTER.CM_CHAFF" => Some(JesterCommand::CmChaff),
            "JESTER.CM_FLARE" => Some(JesterCommand::CmFlare),
            "JESTER.CM_ECM" => Some(JesterCommand::CmEcm),
            "JESTER.CREW_EJECT_WARNING" => Some(JesterCommand::CrewEjectWarn),
            "JESTER.SILENCE" => Some(JesterCommand::Silence),
            "JESTER.UNSILENCE" => Some(JesterCommand::Unsilence),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_set_command_constants() {
        assert_eq!(CMD_SET_LANTIRN_AUTO, 10009);
        assert_eq!(CMD_SET_SILENCE, 10010);
        assert_eq!(CMD_SET_DISABLE, 10011);
        assert_eq!(CMD_SET_TRACK_UNIT, 10012);
        assert_eq!(CMD_SET_TRACK_ZONE, 10013);
        assert_eq!(CMD_SET_TUNE_ARC182, 10015);
        assert_eq!(CMD_SET_TUNE_TACAN, 10016);
    }

    #[test]
    fn test_proxy_device_id_is_1() {
        assert_eq!(PROXY_DEVICE_ID, 1);
        assert_eq!(JESTER_DEVICE_ID, 62);
        assert_ne!(PROXY_DEVICE_ID, JESTER_DEVICE_ID);
    }

    #[test]
    fn test_all_commands_verified() {
        let commands = [
            JesterCommand::RadarTws,
            JesterCommand::RadarRws,
            JesterCommand::RadarModeAuto,
            JesterCommand::RadarBreakLock,
            JesterCommand::RadarPulseStt,
            JesterCommand::RadarPdStt,
            JesterCommand::RadarSpotlight,
            JesterCommand::WeaponPhoenix,
            JesterCommand::WeaponSparrow,
            JesterCommand::WeaponSidewinder,
            JesterCommand::WeaponGun,
            JesterCommand::NavTacan,
            JesterCommand::NavWptNext,
            JesterCommand::NavWptPrev,
            JesterCommand::DatalinkOn,
            JesterCommand::DatalinkOff,
            JesterCommand::CmChaff,
            JesterCommand::CmFlare,
            JesterCommand::CmEcm,
            JesterCommand::CrewEjectWarn,
            JesterCommand::Silence,
            JesterCommand::Unsilence,
        ];

        for cmd in commands {
            assert!(cmd.is_verified(), "Command {:?} should be verified", cmd);
        }
    }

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
    fn test_unsilence_command() {
        let cmd = JesterCommand::Unsilence;
        match cmd.command_type() {
            CommandType::Direct { command, value, .. } => {
                assert_eq!(command, CMD_JESTER_QUIET);
                assert_eq!(value, 0.0);
            }
            _ => panic!("Expected direct command"),
        }
    }

    #[test]
    fn test_weapon_menu_sequences() {
        assert!(matches!(
            JesterCommand::WeaponPhoenix.command_type(),
            CommandType::MenuSequence(&[2, 1])
        ));
        assert!(matches!(
            JesterCommand::WeaponGun.command_type(),
            CommandType::MenuSequence(&[2, 4])
        ));
    }

    #[test]
    fn test_navigation_menu_sequences() {
        assert!(matches!(
            JesterCommand::NavWptNext.command_type(),
            CommandType::MenuSequence(&[3, 2, 1])
        ));
        assert!(matches!(
            JesterCommand::NavWptPrev.command_type(),
            CommandType::MenuSequence(&[3, 2, 2])
        ));
    }

    #[test]
    fn test_command_names() {
        assert_eq!(JesterCommand::RadarTws.name(), "radar_tws");
        assert_eq!(JesterCommand::RadarModeAuto.name(), "radar_mode_auto");
        assert_eq!(JesterCommand::NavTacan.name(), "nav_tacan");
    }

    #[test]
    fn test_from_intent_id_all_variants() {
        let ids = [
            ("JESTER.RADAR_TWS", JesterCommand::RadarTws),
            ("JESTER.RADAR_RWS", JesterCommand::RadarRws),
            ("JESTER.RADAR_MODE_AUTO", JesterCommand::RadarModeAuto),
            ("JESTER.RADAR_BREAK_LOCK", JesterCommand::RadarBreakLock),
            ("JESTER.RADAR_PULSE_STT", JesterCommand::RadarPulseStt),
            ("JESTER.RADAR_PD_STT", JesterCommand::RadarPdStt),
            ("JESTER.RADAR_SPOTLIGHT", JesterCommand::RadarSpotlight),
            ("JESTER.WEAPON_PHOENIX", JesterCommand::WeaponPhoenix),
            ("JESTER.WEAPON_SPARROW", JesterCommand::WeaponSparrow),
            ("JESTER.WEAPON_SIDEWINDER", JesterCommand::WeaponSidewinder),
            ("JESTER.WEAPON_GUN", JesterCommand::WeaponGun),
            ("JESTER.NAV_TACAN", JesterCommand::NavTacan),
            ("JESTER.NAV_WPT_NEXT", JesterCommand::NavWptNext),
            ("JESTER.NAV_WPT_PREV", JesterCommand::NavWptPrev),
            ("JESTER.DATALINK_ON", JesterCommand::DatalinkOn),
            ("JESTER.DATALINK_OFF", JesterCommand::DatalinkOff),
            ("JESTER.CM_CHAFF", JesterCommand::CmChaff),
            ("JESTER.CM_FLARE", JesterCommand::CmFlare),
            ("JESTER.CM_ECM", JesterCommand::CmEcm),
            ("JESTER.CREW_EJECT_WARNING", JesterCommand::CrewEjectWarn),
            ("JESTER.SILENCE", JesterCommand::Silence),
            ("JESTER.UNSILENCE", JesterCommand::Unsilence),
        ];
        for (id, expected) in ids {
            assert_eq!(
                JesterCommand::from_intent_id(id),
                Some(expected),
                "from_intent_id({}) failed", id
            );
        }
    }

    #[test]
    fn test_from_intent_id_unknown() {
        assert_eq!(JesterCommand::from_intent_id("JESTER.NONEXISTENT"), None);
        assert_eq!(JesterCommand::from_intent_id("COMMS.ATC_INBOUND"), None);
        assert_eq!(JesterCommand::from_intent_id(""), None);
    }

    #[test]
    fn test_arc182_channel_encoding() {
        let value = format!("0.{:02}", 1).parse::<f64>().unwrap();
        assert_eq!(value, 0.01);

        let value = format!("0.{:02}", 20).parse::<f64>().unwrap();
        assert_eq!(value, 0.20);

        let value = format!("0.{:02}", 30).parse::<f64>().unwrap();
        assert_eq!(value, 0.30);
    }

    #[test]
    fn test_tacan_value_encoding() {
        let channel = 63;
        let band = 0;
        let value_str = format!("t0.{:03}{}", channel, band);
        assert_eq!(value_str, "t0.0630");
        let numeric_part = value_str[1..].parse::<f64>().unwrap();
        assert_eq!(numeric_part, 0.0630);

        let channel = 8;
        let band = 1;
        let value_str = format!("a0.{:03}{}", channel, band);
        assert_eq!(value_str, "a0.0081");
        let numeric_part = value_str[1..].parse::<f64>().unwrap();
        assert_eq!(numeric_part, 0.0081);

        let channel = 126;
        let band = 0;
        let value_str = format!("t0.{:03}{}", channel, band);
        assert_eq!(value_str, "t0.1260");
        let numeric_part = value_str[1..].parse::<f64>().unwrap();
        assert_eq!(numeric_part, 0.1260);
    }
}
