use crate::vaicom::chunks::{Chunk10Payload, TomcatState};

/// Radar mode inferred from VAICOM Tomcat state snapshots.
///
/// Current inference uses the `Chunk10Payload` `TomcatState` booleans exposed by
/// the VAICOM adapter. Any unsupported or missing state remains `Unknown`.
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

/// Weapon type inferred from VAICOM Tomcat state snapshots.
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
    // Best-effort RIO state inferred from current VAICOM Tomcat payloads.
    pub radar_mode: RadarMode,
    pub selected_weapon: WeaponType,
    pub datalink_active: bool,
    pub jester_enabled: bool,
}

impl JesterState {
    pub fn new() -> Self {
        Self {
            radar_mode: RadarMode::default(),
            selected_weapon: WeaponType::default(),
            datalink_active: false,
            jester_enabled: true, // Assume enabled by default
        }
    }

    pub fn from_chunk10(chunk: &Chunk10Payload) -> Self {
        let mut state = Self::new();
        state.update_from_chunk10(chunk);
        state
    }

    pub fn update_from_chunk10(&mut self, chunk: &Chunk10Payload) {
        if let Some(ref rio) = chunk.riostate {
            self.radar_mode = RadarMode::from_tomcat_state(rio);
            self.selected_weapon = WeaponType::from_tomcat_state(rio);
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
}
