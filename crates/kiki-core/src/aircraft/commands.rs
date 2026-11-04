use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

const F14_COMMANDS_JSON: &str = include_str!("../../../../contracts/aircraft/f-14/commands.json");

static F14_COMMANDS: LazyLock<AircraftCommands> = LazyLock::new(|| {
    serde_json::from_str(F14_COMMANDS_JSON)
        .expect("failed to parse contracts/aircraft/f-14/commands.json")
});

/// Menu control command IDs for the Jester AI interface.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MenuConstants {
    pub menu_toggle: u32,
    pub menu_options: Vec<u32>,
    pub menu_close: u32,
}

/// Catalog-owned parameter encoding for a DCS device action.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ValueParameter {
    pub name: String,
    pub encoding: String,
}

/// A single aircraft command entry loaded from the contracts JSON.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandEntry {
    /// Intent ID (e.g. `"JESTER.RADAR_TWS"`).
    pub id: String,
    /// Snake-case name for programmatic use.
    pub name: String,
    pub category: String,
    pub command_type: String,
    pub device_id: Option<u32>,
    pub command_id: Option<u32>,
    pub value: Option<f64>,
    pub value_parameter: Option<ValueParameter>,
    pub sequence: Option<Vec<u8>>,
    pub label: String,
    pub description: String,
    pub voice_feedback: String,
    pub triggers: Vec<String>,
    #[serde(default)]
    pub slots: Vec<String>,
    pub verified: bool,
}

/// All aircraft commands for a single airframe, loaded from a contract JSON.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AircraftCommands {
    pub version: String,
    pub menu_constants: MenuConstants,
    pub commands: Vec<CommandEntry>,
}

impl AircraftCommands {
    /// Return the statically-loaded F-14 command set.
    pub fn load_f14() -> &'static Self {
        &F14_COMMANDS
    }

    /// Look up a command entry by its intent ID (e.g. `"JESTER.RADAR_TWS"`).
    pub fn lookup_by_intent_id(&self, id: &str) -> Option<&CommandEntry> {
        self.commands.iter().find(|c| c.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_load_f14_parses_successfully() {
        let cmds = AircraftCommands::load_f14();
        assert_eq!(cmds.version, "1.0.0");
        assert!(!cmds.commands.is_empty());
    }

    #[test]
    fn test_all_commands_present() {
        let cmds = AircraftCommands::load_f14();
        assert_eq!(cmds.commands.len(), 29);
    }

    #[test]
    fn test_menu_constants() {
        let cmds = AircraftCommands::load_f14();
        assert_eq!(cmds.menu_constants.menu_toggle, 3550);
        assert_eq!(cmds.menu_constants.menu_options.len(), 8);
        assert_eq!(cmds.menu_constants.menu_options[0], 3551);
        assert_eq!(cmds.menu_constants.menu_options[7], 3558);
        assert_eq!(cmds.menu_constants.menu_close, 3725);
    }

    #[test]
    fn test_lookup_by_intent_id_direct_command() {
        let cmds = AircraftCommands::load_f14();
        let entry = cmds.lookup_by_intent_id("JESTER.RADAR_TWS").unwrap();
        assert_eq!(entry.name, "radar_tws");
        assert_eq!(entry.command_type, "direct");
        assert_eq!(entry.device_id, Some(62));
        assert_eq!(entry.command_id, Some(3589));
        assert_eq!(entry.value, Some(1.0));
        assert!(entry.sequence.is_none());
        assert!(entry.verified);
    }

    #[test]
    fn test_lookup_by_intent_id_menu_command() {
        let cmds = AircraftCommands::load_f14();
        let entry = cmds.lookup_by_intent_id("JESTER.RADAR_MODE_AUTO").unwrap();
        assert_eq!(entry.name, "radar_mode_auto");
        assert_eq!(entry.command_type, "menu");
        assert!(entry.device_id.is_none());
        assert!(entry.command_id.is_none());
        assert!(entry.value.is_none());
        assert_eq!(entry.sequence.as_deref(), Some([2u8, 5, 1].as_slice()));
        assert!(entry.verified);
    }

    #[test]
    fn test_lookup_by_intent_id_unknown_returns_none() {
        let cmds = AircraftCommands::load_f14();
        assert!(cmds.lookup_by_intent_id("JESTER.NONEXISTENT").is_none());
        assert!(cmds.lookup_by_intent_id("").is_none());
    }

    #[test]
    fn test_silence_command_negative_value() {
        let cmds = AircraftCommands::load_f14();
        let entry = cmds.lookup_by_intent_id("JESTER.SILENCE").unwrap();
        assert_eq!(entry.value, Some(-1.0));
    }

    #[test]
    fn test_nav_tacan_has_slot() {
        let cmds = AircraftCommands::load_f14();
        let entry = cmds.lookup_by_intent_id("JESTER.NAV_TACAN").unwrap();
        assert!(entry.slots.contains(&"tacan_channel".to_string()));
    }

    #[test]
    fn test_all_commands_verified() {
        let cmds = AircraftCommands::load_f14();
        for cmd in &cmds.commands {
            assert!(cmd.verified, "Command {} should be verified", cmd.id);
        }
    }
}
