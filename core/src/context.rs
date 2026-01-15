#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

#[derive(Debug, Clone, Default)]
pub struct Kinematics {
    pub indicated_airspeed_kt: Option<f32>,
    pub altitude_ft: Option<f32>,
    pub vertical_speed_fpm: Option<f32>,
    pub angle_of_attack: Option<f32>,
}

#[derive(Debug, Clone, Default)]
pub struct AircraftConfig {
    pub weight_on_wheels: Option<bool>,
    pub gear_down: Option<bool>,
    pub flaps_position: Option<String>,
    pub hook_down: Option<bool>,
    pub dlc_armed: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct RadioState {
    pub selected: Option<String>,
    pub frequency_mhz: Option<f32>,
}

impl RadioState {
    pub fn is_selected(&self) -> bool {
        self.selected.is_some()
    }
}

#[derive(Debug, Clone)]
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
