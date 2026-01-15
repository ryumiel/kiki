#[derive(Debug, Clone, Copy)]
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
    pub phase: FlightPhase,
    pub radio: Option<RadioState>,
}

impl Default for ContextSnapshot {
    fn default() -> Self {
        Self {
            phase: FlightPhase::Startup,
            radio: None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SnapshotSummary {
    pub phase: FlightPhase,
    pub has_radio: bool,
}

impl ContextSnapshot {
    pub fn summary(&self) -> SnapshotSummary {
        SnapshotSummary {
            phase: self.phase,
            has_radio: self
                .radio
                .as_ref()
                .map(|radio| radio.is_selected())
                .unwrap_or(false),
        }
    }
}
