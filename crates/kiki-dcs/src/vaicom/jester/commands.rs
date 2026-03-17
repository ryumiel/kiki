use kiki_core::aircraft::AircraftCommands;

#[derive(Debug, Clone, PartialEq)]
pub enum CommandType {
    Direct {
        device: u32,
        command: u32,
        value: f64,
    },
    MenuSequence(Vec<u8>),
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
    RadarPulseStt,
    RadarPdStt,
    RadarSpotlight,

    // WEAPONS - Now verified (upgrade from stubbed)
    WeaponPhoenix,
    WeaponSparrow,
    WeaponSidewinder,
    WeaponGun,

    // NAVIGATION
    NavTacan,
    NavWptNext,
    NavWptPrev,

    // DATALINK
    DatalinkOn,
    DatalinkOff,

    // COUNTERMEASURES
    CmChaff,
    CmFlare,
    CmEcm,

    // CREW
    CrewEjectWarn,

    // SYSTEM
    Silence,
    Unsilence,

    /// Internal variant for testing the Unverified error path.
    #[doc(hidden)]
    InternalTestUnverified,
}

impl JesterCommand {
    pub fn intent_id(&self) -> &'static str {
        match self {
            JesterCommand::RadarTws => "JESTER.RADAR_TWS",
            JesterCommand::RadarRws => "JESTER.RADAR_RWS",
            JesterCommand::RadarModeAuto => "JESTER.RADAR_MODE_AUTO",
            JesterCommand::RadarBreakLock => "JESTER.RADAR_BREAK_LOCK",
            JesterCommand::RadarPulseStt => "JESTER.RADAR_PULSE_STT",
            JesterCommand::RadarPdStt => "JESTER.RADAR_PD_STT",
            JesterCommand::RadarSpotlight => "JESTER.RADAR_SPOTLIGHT",
            JesterCommand::WeaponPhoenix => "JESTER.WEAPON_PHOENIX",
            JesterCommand::WeaponSparrow => "JESTER.WEAPON_SPARROW",
            JesterCommand::WeaponSidewinder => "JESTER.WEAPON_SIDEWINDER",
            JesterCommand::WeaponGun => "JESTER.WEAPON_GUN",
            JesterCommand::NavTacan => "JESTER.NAV_TACAN",
            JesterCommand::NavWptNext => "JESTER.NAV_WPT_NEXT",
            JesterCommand::NavWptPrev => "JESTER.NAV_WPT_PREV",
            JesterCommand::DatalinkOn => "JESTER.DATALINK_ON",
            JesterCommand::DatalinkOff => "JESTER.DATALINK_OFF",
            JesterCommand::CmChaff => "JESTER.CM_CHAFF",
            JesterCommand::CmFlare => "JESTER.CM_FLARE",
            JesterCommand::CmEcm => "JESTER.CM_ECM",
            JesterCommand::CrewEjectWarn => "JESTER.CREW_EJECT_WARNING",
            JesterCommand::Silence => "JESTER.SILENCE",
            JesterCommand::Unsilence => "JESTER.UNSILENCE",
            JesterCommand::InternalTestUnverified => "JESTER.__INTERNAL_TEST_UNVERIFIED",
        }
    }

    pub fn command_type(&self) -> CommandType {
        if matches!(self, JesterCommand::InternalTestUnverified) {
            return CommandType::Unverified;
        }

        let commands = AircraftCommands::load_f14();
        match commands.lookup_by_intent_id(self.intent_id()) {
            Some(entry) => match entry.command_type.as_str() {
                "direct" => {
                    let (Some(device), Some(command)) = (entry.device_id, entry.command_id) else {
                        log::warn!(
                            "Direct command '{}' missing device_id or command_id in commands.json",
                            entry.id
                        );
                        return CommandType::Unverified;
                    };
                    CommandType::Direct {
                        device,
                        command,
                        value: entry.value.unwrap_or(0.0),
                    }
                }
                "menu" => CommandType::MenuSequence(entry.sequence.clone().unwrap_or_default()),
                "set" => {
                    let Some(command) = entry.command_id else {
                        log::warn!(
                            "Set command '{}' missing command_id in commands.json",
                            entry.id
                        );
                        return CommandType::Unverified;
                    };
                    CommandType::SetCommand {
                        command,
                        value: entry.value.unwrap_or(0.0),
                    }
                }
                _ => CommandType::Unverified,
            },
            None => CommandType::Unverified,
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
                assert_eq!(command, 3564);
                assert_eq!(value, 0.0);
            }
            _ => panic!("Expected direct command"),
        }
    }

    #[test]
    fn test_weapon_menu_sequences() {
        assert!(matches!(
            JesterCommand::WeaponPhoenix.command_type(),
            CommandType::MenuSequence(ref seq) if seq == &[2, 1]
        ));
        assert!(matches!(
            JesterCommand::WeaponGun.command_type(),
            CommandType::MenuSequence(ref seq) if seq == &[2, 4]
        ));
    }

    #[test]
    fn test_navigation_menu_sequences() {
        assert!(matches!(
            JesterCommand::NavWptNext.command_type(),
            CommandType::MenuSequence(ref seq) if seq == &[3, 2, 1]
        ));
        assert!(matches!(
            JesterCommand::NavWptPrev.command_type(),
            CommandType::MenuSequence(ref seq) if seq == &[3, 2, 2]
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
                "from_intent_id({}) failed",
                id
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
    fn test_intent_id_roundtrip() {
        let variants = [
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
        for cmd in variants {
            let id = cmd.intent_id();
            assert_eq!(
                JesterCommand::from_intent_id(id),
                Some(cmd),
                "intent_id() → from_intent_id() roundtrip failed for {:?}",
                cmd
            );
        }
    }

    // Snapshot test: verify each variant's command_type() matches expected values.
    // This ensures zero behavioral change from the old hardcoded match arms.
    #[test]
    fn test_snapshot_command_types() {
        // Direct commands
        assert_eq!(
            JesterCommand::RadarTws.command_type(),
            CommandType::Direct {
                device: 62,
                command: 3589,
                value: 1.0
            }
        );
        assert_eq!(
            JesterCommand::RadarRws.command_type(),
            CommandType::Direct {
                device: 62,
                command: 3590,
                value: 1.0
            }
        );
        assert_eq!(
            JesterCommand::RadarBreakLock.command_type(),
            CommandType::Direct {
                device: 62,
                command: 3577,
                value: 1.0
            }
        );
        assert_eq!(
            JesterCommand::Silence.command_type(),
            CommandType::Direct {
                device: 62,
                command: 3564,
                value: -1.0
            }
        );
        assert_eq!(
            JesterCommand::Unsilence.command_type(),
            CommandType::Direct {
                device: 62,
                command: 3564,
                value: 0.0
            }
        );

        // Menu sequences
        assert_eq!(
            JesterCommand::RadarModeAuto.command_type(),
            CommandType::MenuSequence(vec![2, 5, 1])
        );
        assert_eq!(
            JesterCommand::RadarPulseStt.command_type(),
            CommandType::MenuSequence(vec![1, 3])
        );
        assert_eq!(
            JesterCommand::RadarPdStt.command_type(),
            CommandType::MenuSequence(vec![1, 4])
        );
        assert_eq!(
            JesterCommand::RadarSpotlight.command_type(),
            CommandType::MenuSequence(vec![1, 5])
        );
        assert_eq!(
            JesterCommand::WeaponPhoenix.command_type(),
            CommandType::MenuSequence(vec![2, 1])
        );
        assert_eq!(
            JesterCommand::WeaponSparrow.command_type(),
            CommandType::MenuSequence(vec![2, 2])
        );
        assert_eq!(
            JesterCommand::WeaponSidewinder.command_type(),
            CommandType::MenuSequence(vec![2, 3])
        );
        assert_eq!(
            JesterCommand::WeaponGun.command_type(),
            CommandType::MenuSequence(vec![2, 4])
        );
        assert_eq!(
            JesterCommand::NavTacan.command_type(),
            CommandType::MenuSequence(vec![3, 1])
        );
        assert_eq!(
            JesterCommand::NavWptNext.command_type(),
            CommandType::MenuSequence(vec![3, 2, 1])
        );
        assert_eq!(
            JesterCommand::NavWptPrev.command_type(),
            CommandType::MenuSequence(vec![3, 2, 2])
        );
        assert_eq!(
            JesterCommand::DatalinkOn.command_type(),
            CommandType::MenuSequence(vec![4, 1])
        );
        assert_eq!(
            JesterCommand::DatalinkOff.command_type(),
            CommandType::MenuSequence(vec![4, 2])
        );
        assert_eq!(
            JesterCommand::CmChaff.command_type(),
            CommandType::MenuSequence(vec![5, 1])
        );
        assert_eq!(
            JesterCommand::CmFlare.command_type(),
            CommandType::MenuSequence(vec![5, 2])
        );
        assert_eq!(
            JesterCommand::CmEcm.command_type(),
            CommandType::MenuSequence(vec![5, 3])
        );
        assert_eq!(
            JesterCommand::CrewEjectWarn.command_type(),
            CommandType::MenuSequence(vec![6, 1])
        );

        // Unverified
        assert_eq!(
            JesterCommand::InternalTestUnverified.command_type(),
            CommandType::Unverified
        );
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
