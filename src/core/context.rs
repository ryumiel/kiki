use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FlightPhase {
    Startup,
    Taxi,
    Takeoff,
    Enroute,
    Bfm,
    Refuel,
    Approach,
    Landing,
    Shutdown,
}

impl Default for FlightPhase {
    fn default() -> Self {
        Self::Startup
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Kinematics {
    pub indicated_airspeed_kt: Option<f32>,
    pub altitude_ft: Option<f32>,
    pub vertical_speed_fpm: Option<f32>,
    pub angle_of_attack: Option<f32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AircraftConfig {
    pub weight_on_wheels: Option<bool>,
    pub gear_down: Option<bool>,
    pub flaps_position: Option<String>,
    pub hook_down: Option<bool>,
    pub dlc_armed: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RadioState {
    pub selected: Option<String>,
    pub frequency_mhz: Option<f32>,
}

impl RadioState {
    pub fn is_selected(&self) -> bool {
        self.selected.is_some()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextSnapshot {
    pub timestamp: Option<String>,
    pub kinematics: Kinematics,
    pub config: AircraftConfig,
    pub radio: Option<RadioState>,
    pub phase: FlightPhase,
    pub phase_confidence: f32,
}

impl Default for ContextSnapshot {
    fn default() -> Self {
        Self {
            timestamp: None,
            kinematics: Kinematics::default(),
            config: AircraftConfig::default(),
            radio: None,
            phase: FlightPhase::Startup,
            phase_confidence: 0.3,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SnapshotSummary {
    pub phase: FlightPhase,
    pub has_radio: bool,
    pub phase_confidence: f32,
}

impl ContextSnapshot {
    pub fn update_phase(&mut self) {
        let weight_on_wheels = self.config.weight_on_wheels.unwrap_or(false);
        let ias = self.kinematics.indicated_airspeed_kt.unwrap_or(0.0);
        let gear_down = self.config.gear_down.unwrap_or(false);
        let flaps_extended = self
            .config
            .flaps_position
            .as_deref()
            .map(|position| position != "UP")
            .unwrap_or(false);

        let (phase, confidence) = if weight_on_wheels && ias < 5.0 {
            (FlightPhase::Startup, 0.8)
        } else if weight_on_wheels && ias < 40.0 {
            (FlightPhase::Taxi, 0.7)
        } else if weight_on_wheels && ias >= 40.0 {
            (FlightPhase::Takeoff, 0.7)
        } else if !weight_on_wheels && (gear_down || flaps_extended) {
            (FlightPhase::Approach, 0.6)
        } else if !weight_on_wheels {
            (FlightPhase::Enroute, 0.5)
        } else {
            (FlightPhase::Startup, 0.3)
        };

        self.phase = phase;
        self.phase_confidence = confidence;
    }

    pub fn summary(&self) -> SnapshotSummary {
        SnapshotSummary {
            phase: self.phase,
            has_radio: self
                .radio
                .as_ref()
                .map(|radio| radio.is_selected())
                .unwrap_or(false),
            phase_confidence: self.phase_confidence,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot_with(wow: bool, ias: f32, gear: bool, flaps: Option<&str>) -> ContextSnapshot {
        ContextSnapshot {
            timestamp: None,
            kinematics: Kinematics {
                indicated_airspeed_kt: Some(ias),
                altitude_ft: None,
                vertical_speed_fpm: None,
                angle_of_attack: None,
            },
            config: AircraftConfig {
                weight_on_wheels: Some(wow),
                gear_down: Some(gear),
                flaps_position: flaps.map(String::from),
                hook_down: None,
                dlc_armed: None,
            },
            radio: None,
            phase: FlightPhase::Startup,
            phase_confidence: 0.0,
        }
    }

    #[test]
    fn test_startup_wow_low_speed() {
        let mut s = snapshot_with(true, 0.0, true, Some("UP"));
        s.update_phase();
        assert_eq!(s.phase, FlightPhase::Startup);
        assert!(s.phase_confidence >= 0.7);
    }

    #[test]
    fn test_taxi_wow_medium_speed() {
        let mut s = snapshot_with(true, 20.0, true, Some("UP"));
        s.update_phase();
        assert_eq!(s.phase, FlightPhase::Taxi);
    }

    #[test]
    fn test_takeoff_wow_high_speed() {
        let mut s = snapshot_with(true, 120.0, true, Some("UP"));
        s.update_phase();
        assert_eq!(s.phase, FlightPhase::Takeoff);
    }

    #[test]
    fn test_enroute_airborne_clean() {
        let mut s = snapshot_with(false, 300.0, false, Some("UP"));
        s.update_phase();
        assert_eq!(s.phase, FlightPhase::Enroute);
    }

    #[test]
    fn test_approach_airborne_gear_down() {
        let mut s = snapshot_with(false, 150.0, true, Some("UP"));
        s.update_phase();
        assert_eq!(s.phase, FlightPhase::Approach);
    }

    #[test]
    fn test_approach_airborne_flaps_extended() {
        let mut s = snapshot_with(false, 150.0, false, Some("FULL"));
        s.update_phase();
        assert_eq!(s.phase, FlightPhase::Approach);
    }

    #[test]
    fn test_approach_gear_and_flaps() {
        let mut s = snapshot_with(false, 130.0, true, Some("HALF"));
        s.update_phase();
        assert_eq!(s.phase, FlightPhase::Approach);
    }

    #[test]
    fn test_taxi_boundary_39kt() {
        let mut s = snapshot_with(true, 39.0, true, Some("UP"));
        s.update_phase();
        assert_eq!(s.phase, FlightPhase::Taxi);
    }

    #[test]
    fn test_takeoff_boundary_40kt() {
        let mut s = snapshot_with(true, 40.0, true, Some("UP"));
        s.update_phase();
        assert_eq!(s.phase, FlightPhase::Takeoff);
    }

    #[test]
    fn test_startup_boundary_5kt() {
        let mut s = snapshot_with(true, 4.9, true, Some("UP"));
        s.update_phase();
        assert_eq!(s.phase, FlightPhase::Startup);

        let mut s2 = snapshot_with(true, 5.0, true, Some("UP"));
        s2.update_phase();
        assert_eq!(s2.phase, FlightPhase::Taxi);
    }

    #[test]
    fn test_default_snapshot_is_startup() {
        let s = ContextSnapshot::default();
        assert_eq!(s.phase, FlightPhase::Startup);
    }

    #[test]
    fn test_missing_data_defaults_to_enroute() {
        let mut s = ContextSnapshot::default();
        s.update_phase();
        assert_eq!(s.phase, FlightPhase::Enroute);
    }

    #[test]
    fn test_radio_is_selected() {
        let radio = RadioState {
            selected: Some("UHF".to_string()),
            frequency_mhz: Some(251.0),
        };
        assert!(radio.is_selected());

        let no_radio = RadioState {
            selected: None,
            frequency_mhz: None,
        };
        assert!(!no_radio.is_selected());
    }

    #[test]
    fn test_summary_captures_state() {
        let mut s = snapshot_with(false, 300.0, false, Some("UP"));
        s.radio = Some(RadioState {
            selected: Some("VHF".to_string()),
            frequency_mhz: None,
        });
        s.update_phase();

        let summary = s.summary();
        assert_eq!(summary.phase, FlightPhase::Enroute);
        assert!(summary.has_radio);
        assert!(summary.phase_confidence > 0.0);
    }
}
