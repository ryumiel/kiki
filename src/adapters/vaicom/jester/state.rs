use super::commands::JesterCommand;
use crate::vaicom::chunks::{Chunk10Payload, TomcatState};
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

impl RadarMode {
    /// Map TomcatState boolean flags to RadarMode enum
    pub fn from_tomcat_state(state: &TomcatState) -> Self {
        match (state.rdr, state.pdstt, state.pstt, state.amt) {
            (Some(false), _, _, _) => RadarMode::Off,
            (_, Some(true), _, _) => RadarMode::PdStt,
            (_, _, Some(true), _) => RadarMode::PulseStt,
            (Some(true), _, _, Some(true)) => RadarMode::TwsAuto,
            (Some(true), Some(false), Some(false), Some(false)) => RadarMode::Rws,
            _ => RadarMode::Unknown,
        }
    }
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

impl WeaponType {
    pub fn from_tomcat_state(state: &TomcatState) -> Self {
        if state.am182 == Some(true) {
            WeaponType::Sparrow
        } else {
            WeaponType::Unknown
        }
    }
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

    pub fn from_chunk10(chunk: &Chunk10Payload) -> Self {
        let mut state = Self::new();

        if let Some(ref rio) = chunk.riostate {
            state.radar_mode = RadarMode::from_tomcat_state(rio);
            state.selected_weapon = WeaponType::from_tomcat_state(rio);
            state.jester_enabled = true;
        }

        state
    }

    pub fn update_from_chunk10(&mut self, chunk: &Chunk10Payload) {
        if let Some(ref rio) = chunk.riostate {
            self.radar_mode = RadarMode::from_tomcat_state(rio);
            self.selected_weapon = WeaponType::from_tomcat_state(rio);
        }
    }

    /// Check if command would be redundant given current state
    pub fn is_redundant(&self, command: JesterCommand) -> bool {
        match command {
            JesterCommand::RadarTws => self.radar_mode == RadarMode::TwsAuto,
            JesterCommand::RadarRws => self.radar_mode == RadarMode::Rws,
            JesterCommand::RadarPulseStt => self.radar_mode == RadarMode::PulseStt,
            JesterCommand::RadarPdStt => self.radar_mode == RadarMode::PdStt,
            JesterCommand::RadarSpotlight => self.radar_mode == RadarMode::Spotlight,
            JesterCommand::Silence => self.jester_silenced,
            JesterCommand::Unsilence => !self.jester_silenced,
            JesterCommand::WeaponSparrow => self.selected_weapon == WeaponType::Sparrow,
            JesterCommand::WeaponPhoenix => self.selected_weapon == WeaponType::Phoenix,
            JesterCommand::WeaponSidewinder => self.selected_weapon == WeaponType::Sidewinder,
            JesterCommand::WeaponGun => self.selected_weapon == WeaponType::Gun,
            _ => false,
        }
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

    #[test]
    fn test_radar_mode_tws_auto() {
        let state = TomcatState {
            rdr: Some(true),
            amt: Some(true),
            pdstt: Some(false),
            pstt: Some(false),
            ..Default::default()
        };
        assert_eq!(RadarMode::from_tomcat_state(&state), RadarMode::TwsAuto);
    }

    #[test]
    fn test_radar_mode_rws() {
        let state = TomcatState {
            rdr: Some(true),
            amt: Some(false),
            pdstt: Some(false),
            pstt: Some(false),
            ..Default::default()
        };
        assert_eq!(RadarMode::from_tomcat_state(&state), RadarMode::Rws);
    }

    #[test]
    fn test_radar_mode_off() {
        let state = TomcatState {
            rdr: Some(false),
            ..Default::default()
        };
        assert_eq!(RadarMode::from_tomcat_state(&state), RadarMode::Off);
    }

    #[test]
    fn test_jester_state_from_chunk10() {
        use crate::vaicom::chunks::{Chunk10Payload, TomcatState};

        let chunk = Chunk10Payload {
            riostate: Some(TomcatState {
                rdr: Some(true),
                amt: Some(true),
                ..Default::default()
            }),
            bpos: None,
            cpos: None,
            viewexternal: None,
            audio: None,
        };

        let state = JesterState::from_chunk10(&chunk);
        assert_eq!(state.radar_mode, RadarMode::TwsAuto);
        assert!(state.jester_enabled);
    }

    #[test]
    fn test_jester_state_from_chunk10_none() {
        use crate::vaicom::chunks::Chunk10Payload;

        let chunk = Chunk10Payload {
            riostate: None,
            bpos: None,
            cpos: None,
            viewexternal: None,
            audio: None,
        };

        let state = JesterState::from_chunk10(&chunk);
        assert_eq!(state.radar_mode, RadarMode::Unknown);
        assert!(state.jester_enabled);
    }

    #[test]
    fn test_is_redundant_radar_tws() {
        let mut state = JesterState::new();
        state.radar_mode = RadarMode::TwsAuto;
        assert!(state.is_redundant(JesterCommand::RadarTws));
        assert!(!state.is_redundant(JesterCommand::RadarRws));
    }

    #[test]
    fn test_is_redundant_silence() {
        let mut state = JesterState::new();
        state.jester_silenced = true;
        assert!(state.is_redundant(JesterCommand::Silence));
        assert!(!state.is_redundant(JesterCommand::Unsilence));
    }

    #[test]
    fn test_is_redundant_unknown_state() {
        let state = JesterState::new();
        assert!(!state.is_redundant(JesterCommand::RadarTws));
    }
}
