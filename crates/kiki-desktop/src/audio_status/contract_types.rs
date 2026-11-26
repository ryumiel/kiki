use serde::{Deserialize, Serialize};
#[cfg(test)]
use ts_rs::TS;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "snake_case")]
pub enum ObservationStatus {
    Starting,
    Current,
    Paused,
    Unavailable,
    Unsupported,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "snake_case")]
pub enum SessionObservation {
    NotRequested,
    ActiveRequested,
    Interrupted,
    Unknown,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "snake_case")]
pub enum EngineObservation {
    Uninitialized,
    Initialized,
    Retired,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS))]
#[serde(deny_unknown_fields)]
pub struct AudioStatusSnapshot {
    pub sequence: u32,
    #[cfg_attr(test, ts(inline))]
    pub status: ObservationStatus,
    pub observed_at_ms: Option<f64>,
    #[cfg_attr(test, ts(inline))]
    pub session: Option<SessionObservation>,
    pub input_routes: Option<Vec<String>>,
    pub output_routes: Option<Vec<String>>,
    pub output_volume: Option<f32>,
    pub category: Option<String>,
    pub mode: Option<String>,
    #[cfg_attr(test, ts(inline))]
    pub engine: Option<EngineObservation>,
    pub engine_running: Option<bool>,
    pub input_voice_processing: Option<bool>,
    pub output_voice_processing: Option<bool>,
    pub input_muted: Option<bool>,
    pub agc_enabled: Option<bool>,
}
