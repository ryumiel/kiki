use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FlightPhase {
    #[default]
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

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub enum PowerState {
    #[default]
    Unknown,
    Unpowered,
    Running,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SourceStatusResponse {
    pub connected: bool,
    pub stale: bool,
    pub epoch: u64,
}
