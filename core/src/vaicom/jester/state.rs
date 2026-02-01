use super::commands::JesterCommand;
use std::time::Instant;

/// Radar mode as reported by RIO state (Chunk11).
///
/// NOTE: This is a stub for Sprint 3 Chunk11 integration.
/// Values default to `Unknown` until Chunk11 parsing is implemented.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum RadarMode {
    #[default]
    Unknown,
    Off,
    TwsAuto,
    Rws,
    PulseStt,
    PdStt,
    Spotlight,
}

/// Weapon type as reported by RIO state (Chunk11).
///
/// NOTE: This is a stub for Sprint 3 Chunk11 integration.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum WeaponType {
    #[default]
    Unknown,
    Phoenix,
    Sparrow,
    Sidewinder,
    Gun,
}

#[derive(Debug, Clone)]
pub struct JesterState {
    // Execution tracking (existing from Sprint 1)
    pub last_command: Option<JesterCommand>,
    pub last_command_time: Option<Instant>,
    pub menu_open: bool,

    // RIO state stubs (populated by Sprint 3 Chunk11 integration)
    pub radar_mode: RadarMode,
    pub selected_weapon: WeaponType,
    pub datalink_active: bool,
    pub jester_enabled: bool,
    pub jester_silenced: bool,
}

impl JesterState {
    pub fn new() -> Self {
        Self {
            last_command: None,
            last_command_time: None,
            menu_open: false,
            // RIO state defaults
            radar_mode: RadarMode::default(),
            selected_weapon: WeaponType::default(),
            datalink_active: false,
            jester_enabled: true, // Assume enabled by default
            jester_silenced: false,
        }
    }

    pub fn record_command(&mut self, command: JesterCommand) {
        self.last_command = Some(command);
        self.last_command_time = Some(Instant::now());

        // Update silenced state based on command
        match command {
            JesterCommand::Silence => self.jester_silenced = true,
            JesterCommand::Unsilence => self.jester_silenced = false,
            _ => {}
        }
    }

    pub fn reset(&mut self) {
        self.last_command = None;
        self.last_command_time = None;
        self.menu_open = false;
        self.radar_mode = RadarMode::default();
        self.selected_weapon = WeaponType::default();
        self.datalink_active = false;
        self.jester_enabled = true;
        self.jester_silenced = false;
    }
}

impl Default for JesterState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rio_state_defaults() {
        let state = JesterState::new();
        assert_eq!(state.radar_mode, RadarMode::Unknown);
        assert_eq!(state.selected_weapon, WeaponType::Unknown);
        assert!(!state.datalink_active);
        assert!(state.jester_enabled);
        assert!(!state.jester_silenced);
    }

    #[test]
    fn test_silence_updates_state() {
        let mut state = JesterState::new();
        state.record_command(JesterCommand::Silence);
        assert!(state.jester_silenced);

        state.record_command(JesterCommand::Unsilence);
        assert!(!state.jester_silenced);
    }

    #[test]
    fn test_radar_mode_enum() {
        assert_eq!(RadarMode::default(), RadarMode::Unknown);
    }

    #[test]
    fn test_weapon_type_enum() {
        assert_eq!(WeaponType::default(), WeaponType::Unknown);
    }

    #[test]
    fn test_record_command() {
        let mut state = JesterState::new();
        state.record_command(JesterCommand::RadarTws);

        assert_eq!(state.last_command, Some(JesterCommand::RadarTws));
        assert!(state.last_command_time.is_some());
    }

    #[test]
    fn test_reset() {
        let mut state = JesterState::new();
        state.record_command(JesterCommand::RadarRws);
        state.menu_open = true;

        state.reset();

        assert!(state.last_command.is_none());
        assert!(state.last_command_time.is_none());
        assert!(!state.menu_open);
        assert!(!state.jester_silenced);
    }
}
