//! Integration tests for Jester command execution.

use naval_aviation_core::vaicom::jester::{
    build_command_actions, CommandType, IntentMatcher, JesterCommand, JESTER_DEVICE_ID,
};

#[test]
fn test_all_commands_are_verified() {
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

        let actions = build_command_actions(cmd);
        assert!(
            !actions.is_empty(),
            "Command {:?} should generate actions",
            cmd
        );
    }
}

#[test]
fn test_all_intents_have_matching_commands() {
    use naval_aviation_core::intents::catalog::IntentCatalog;

    let catalog = IntentCatalog::load_default().expect("catalog load failed");
    let matcher = IntentMatcher::from_catalog(&catalog);

    assert_eq!(matcher.pattern_count(), 22, "Expected 22 intent patterns");

    for pattern in matcher.patterns() {
        let first_phrase = &pattern.phrases[0];
        let result = matcher
            .match_intent(first_phrase)
            .unwrap_or_else(|| panic!("Phrase '{}' should match", first_phrase));
        assert_eq!(
            result.command, pattern.command,
            "Phrase '{}' should match {:?}",
            first_phrase, pattern.command
        );
    }
}

#[test]
fn test_menu_sequences_have_correct_structure() {
    // Menu sequences should: open menu, select options, close menu
    let seq_auto: &[u8] = &[2, 5, 1];
    let seq_phoenix: &[u8] = &[2, 1];
    let seq_nav: &[u8] = &[3, 2, 1];
    let menu_commands = [
        (JesterCommand::RadarModeAuto, seq_auto),
        (JesterCommand::WeaponPhoenix, seq_phoenix),
        (JesterCommand::NavWptNext, seq_nav),
    ];

    for (cmd, expected_seq) in menu_commands {
        match cmd.command_type() {
            CommandType::MenuSequence(seq) => {
                assert_eq!(
                    seq, expected_seq,
                    "Command {:?} should have sequence {:?}",
                    cmd, expected_seq
                );
            }
            _ => panic!("Command {:?} should be MenuSequence", cmd),
        }

        let actions = build_command_actions(cmd);
        // Menu sequence = 1 (open) + N (options) + 1 (close)
        assert_eq!(
            actions.len(),
            expected_seq.len() + 2,
            "Command {:?} should have {} actions",
            cmd,
            expected_seq.len() + 2
        );

        // First action is menu open
        assert_eq!(actions[0].command, 3550);
        assert_eq!(actions[0].value, -1.0);

        // Last action is menu close
        assert_eq!(actions.last().unwrap().command, 3725);
    }
}

#[test]
fn test_direct_commands_have_single_action() {
    let direct_commands = [
        JesterCommand::RadarTws,
        JesterCommand::RadarRws,
        JesterCommand::RadarBreakLock,
        JesterCommand::Silence,
        JesterCommand::Unsilence,
    ];

    for cmd in direct_commands {
        let actions = build_command_actions(cmd);
        assert_eq!(
            actions.len(),
            1,
            "Direct command {:?} should have exactly 1 action",
            cmd
        );
        assert_eq!(
            actions[0].device, JESTER_DEVICE_ID,
            "Direct command {:?} should target device 62",
            cmd
        );
    }
}

#[test]
fn test_silence_unsilence_values() {
    let silence_actions = build_command_actions(JesterCommand::Silence);
    assert_eq!(
        silence_actions[0].value, -1.0,
        "Silence should use value -1.0"
    );

    let unsilence_actions = build_command_actions(JesterCommand::Unsilence);
    assert_eq!(
        unsilence_actions[0].value, 0.0,
        "Unsilence should use value 0.0"
    );
}
