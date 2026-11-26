use crate::telemetry::{FlightPhase, PowerState, SourceStatusResponse};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct ConnectivityChangedPayload {
    #[cfg_attr(feature = "typegen", ts(type = "SourceStatus"))]
    pub dcs_bios: SourceStatusResponse,
    #[cfg_attr(feature = "typegen", ts(type = "SourceStatus"))]
    pub vaicom_state: SourceStatusResponse,
    #[cfg_attr(feature = "typegen", ts(type = "SourceStatus"))]
    pub vaicom_events: SourceStatusResponse,
    #[cfg_attr(feature = "typegen", ts(type = "SourceStatus"))]
    pub dcs_lua: SourceStatusResponse,
    #[cfg_attr(feature = "typegen", ts(type = "SourceStatus"))]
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
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct CommsChangedPayload {
    #[cfg_attr(feature = "typegen", ts(type = "MissionContext"))]
    pub mission: serde_json::Value,
    #[cfg_attr(feature = "typegen", ts(type = "PlayerInfo"))]
    pub player: serde_json::Value,
    #[cfg_attr(feature = "typegen", ts(type = "CommsRadio[]"))]
    pub radios: Vec<serde_json::Value>,
    #[cfg_attr(
        feature = "typegen",
        ts(type = "{ [key: string]: RecipientInfo[] | undefined }")
    )]
    pub recipients: serde_json::Value,
    #[cfg_attr(feature = "typegen", ts(optional))]
    pub roster_observed: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct FlightContextChangedPayload {
    #[cfg_attr(feature = "typegen", ts(type = "FlightPhaseName"))]
    pub phase: FlightPhase,
    pub phase_confidence: f32,
    #[cfg_attr(feature = "typegen", ts(type = "PowerState"))]
    pub power_state: PowerState,
    pub altitude_ft: Option<f64>,
    pub ias_kts: Option<f64>,
    pub aircraft_type: Option<String>,
}
