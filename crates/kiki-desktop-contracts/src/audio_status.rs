use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ObservationStatus {
    Starting,
    Current,
    Paused,
    Unavailable,
    Unsupported,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum SessionObservation {
    NotRequested,
    ActiveRequested,
    Interrupted,
    Unknown,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum EngineObservation {
    Uninitialized,
    Initialized,
    Retired,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct AudioStatusSnapshot {
    pub sequence: u32,
    #[cfg_attr(feature = "typegen", ts(inline))]
    pub status: ObservationStatus,
    pub observed_at_ms: Option<f64>,
    #[cfg_attr(feature = "typegen", ts(inline))]
    pub session: Option<SessionObservation>,
    pub input_routes: Option<Vec<String>>,
    pub output_routes: Option<Vec<String>>,
    pub output_volume: Option<f32>,
    pub category: Option<String>,
    pub mode: Option<String>,
    #[cfg_attr(feature = "typegen", ts(inline))]
    pub engine: Option<EngineObservation>,
    pub engine_running: Option<bool>,
    pub input_voice_processing: Option<bool>,
    pub output_voice_processing: Option<bool>,
    pub input_muted: Option<bool>,
    pub agc_enabled: Option<bool>,
}

impl AudioStatusSnapshot {
    pub fn empty(status: ObservationStatus) -> Self {
        Self {
            sequence: 0,
            status,
            observed_at_ms: None,
            session: None,
            input_routes: None,
            output_routes: None,
            output_volume: None,
            category: None,
            mode: None,
            engine: None,
            engine_running: None,
            input_voice_processing: None,
            output_voice_processing: None,
            input_muted: None,
            agc_enabled: None,
        }
    }
}
