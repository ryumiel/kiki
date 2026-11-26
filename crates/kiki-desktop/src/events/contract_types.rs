use kiki_runtime::SourceStatusResponse;
use serde::Serialize;
#[cfg(test)]
use ts_rs::TS;

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(TS))]
pub struct ConnectivityChangedPayload {
    #[cfg_attr(test, ts(type = "SourceStatus"))]
    pub dcs_bios: SourceStatusResponse,
    #[cfg_attr(test, ts(type = "SourceStatus"))]
    pub vaicom_state: SourceStatusResponse,
    #[cfg_attr(test, ts(type = "SourceStatus"))]
    pub vaicom_events: SourceStatusResponse,
    #[cfg_attr(test, ts(type = "SourceStatus"))]
    pub dcs_lua: SourceStatusResponse,
    #[cfg_attr(test, ts(type = "SourceStatus"))]
    pub rio: SourceStatusResponse,
}

/// Mirrors `CommsResponseData` but with `#[ts(type)]` overrides
/// pointing at the JSON-Schema-generated identifiers in
/// `desktop/src/contracts/generated-types.ts`. The runtime
/// `CommsResponseData` uses `serde_json::Value` for mission/player
/// because those are already-serialized JSON blobs assembled in
/// `state_contract.rs`; ts-rs cannot derive a TypeScript type from
/// `Value`, so each field carries an explicit override.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(TS))]
pub struct CommsChangedPayload {
    #[cfg_attr(test, ts(type = "MissionContext"))]
    pub mission: serde_json::Value,
    #[cfg_attr(test, ts(type = "PlayerInfo"))]
    pub player: serde_json::Value,
    #[cfg_attr(test, ts(type = "CommsRadio[]"))]
    pub radios: Vec<serde_json::Value>,
    #[cfg_attr(test, ts(type = "{ [key: string]: RecipientInfo[] | undefined }"))]
    pub recipients: serde_json::Value,
    #[cfg_attr(test, ts(optional))]
    pub roster_observed: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(TS))]
pub struct FlightContextChangedPayload {
    #[cfg_attr(test, ts(type = "FlightPhaseName"))]
    pub phase: kiki_core::context::FlightPhase,
    pub phase_confidence: f32,
    #[cfg_attr(test, ts(type = "PowerState"))]
    pub power_state: kiki_core::context_v2::PowerState,
    pub altitude_ft: Option<f64>,
    pub ias_kts: Option<f64>,
    pub aircraft_type: Option<String>,
}
