//! Wire-format payloads for the three domain-scoped Tauri event
//! channels. ts-rs-derived; emitted from `wiring.rs::TauriEventBus`
//! via `app.emit`.
//!
//! Type references go through `kiki_runtime::…` (re-exports of the
//! `kiki_api` types) — this preserves the
//! `kiki-desktop → kiki-runtime → kiki-api` dep graph. See ADR-020.

use serde::Serialize;
use ts_rs::TS;

use kiki_runtime::events::{ConnectivitySnapshot, FlightContextSnapshot};
use kiki_runtime::{CommsResponseData, SourceStatusResponse};

// `#[allow(dead_code)]` on each payload struct below is temporary:
// Task 15 will wire them into the `TauriEventBus` match arms in
// `wiring.rs`, removing the dead-code warnings. The structs are
// exercised today via the unit tests at the bottom of this file
// and via the auto-generated `export_bindings_*` ts-rs tests.

// ── ConnectivityChangedPayload ────────────────────────────────────

#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
#[ts(export_to = "../../../desktop/src/contracts/")]
pub struct ConnectivityChangedPayload {
    #[ts(type = "SourceStatus")]
    pub dcs_bios: SourceStatusResponse,
    #[ts(type = "SourceStatus")]
    pub vaicom_state: SourceStatusResponse,
    #[ts(type = "SourceStatus")]
    pub vaicom_events: SourceStatusResponse,
    #[ts(type = "SourceStatus")]
    pub dcs_lua: SourceStatusResponse,
    #[ts(type = "SourceStatus")]
    pub rio: SourceStatusResponse,
}

impl From<&ConnectivitySnapshot> for ConnectivityChangedPayload {
    fn from(snap: &ConnectivitySnapshot) -> Self {
        Self {
            dcs_bios: snap.dcs_bios.clone(),
            vaicom_state: snap.vaicom_state.clone(),
            vaicom_events: snap.vaicom_events.clone(),
            dcs_lua: snap.dcs_lua.clone(),
            rio: snap.rio.clone(),
        }
    }
}

// ── CommsChangedPayload ───────────────────────────────────────────

/// Mirrors `CommsResponseData` but with `#[ts(type)]` overrides
/// pointing at the JSON-Schema-generated identifiers in
/// `desktop/src/contracts/generated-types.ts`. The runtime
/// `CommsResponseData` uses `serde_json::Value` for mission/player
/// because those are already-serialized JSON blobs assembled in
/// `state_contract.rs`; ts-rs cannot derive a TypeScript type from
/// `Value`, so each field carries an explicit override.
#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
#[ts(export_to = "../../../desktop/src/contracts/")]
pub struct CommsChangedPayload {
    #[ts(type = "MissionContext")]
    pub mission: serde_json::Value,
    #[ts(type = "PlayerInfo")]
    pub player: serde_json::Value,
    #[ts(type = "CommsRadio[]")]
    pub radios: Vec<serde_json::Value>,
    #[ts(type = "{ [key: string]: RecipientInfo[] | undefined }")]
    pub recipients: serde_json::Value,
}

impl From<&CommsResponseData> for CommsChangedPayload {
    fn from(data: &CommsResponseData) -> Self {
        Self {
            mission: data.mission.clone(),
            player: data.player.clone(),
            radios: data.radios.clone(),
            recipients: data.recipients.clone(),
        }
    }
}

// ── FlightContextChangedPayload ──────────────────────────────────

#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
#[ts(export_to = "../../../desktop/src/contracts/")]
pub struct FlightContextChangedPayload {
    #[ts(type = "FlightPhaseName")]
    pub phase: kiki_core::context::FlightPhase,
    pub phase_confidence: f32,
    #[ts(type = "PowerState")]
    pub power_state: kiki_core::context_v2::PowerState,
    pub altitude_ft: Option<f64>,
    pub ias_kts: Option<f64>,
    pub aircraft_type: Option<String>,
}

impl From<&FlightContextSnapshot> for FlightContextChangedPayload {
    fn from(snap: &FlightContextSnapshot) -> Self {
        Self {
            phase: snap.phase,
            phase_confidence: snap.phase_confidence,
            power_state: snap.power_state,
            altitude_ft: snap.altitude_ft,
            ias_kts: snap.ias_kts,
            aircraft_type: snap.aircraft_type.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn connectivity_payload_serializes_with_snake_case() {
        let snap = ConnectivitySnapshot {
            dcs_bios: SourceStatusResponse {
                connected: true,
                stale: false,
                epoch: 7,
            },
            vaicom_state: SourceStatusResponse {
                connected: false,
                stale: true,
                epoch: 0,
            },
            vaicom_events: SourceStatusResponse {
                connected: false,
                stale: true,
                epoch: 0,
            },
            dcs_lua: SourceStatusResponse {
                connected: false,
                stale: true,
                epoch: 0,
            },
            rio: SourceStatusResponse {
                connected: false,
                stale: true,
                epoch: 0,
            },
        };
        let payload = ConnectivityChangedPayload::from(&snap);
        let value = serde_json::to_value(&payload).unwrap();
        assert_eq!(value["dcs_bios"]["connected"], true);
        assert_eq!(value["dcs_bios"]["epoch"], 7);
        assert_eq!(value["rio"]["connected"], false);
    }

    #[test]
    fn comms_payload_preserves_value_subtree() {
        let data = CommsResponseData {
            mission: json!({ "theatre": "Caucasus" }),
            player: json!({ "callsign": "Sniper 1-1" }),
            radios: vec![json!({ "name": "UHF", "frequency_mhz": 251.0 })],
            recipients: json!({ "ATC": [{ "id_": 1001, "callsign": "Batumi" }] }),
        };
        let payload = CommsChangedPayload::from(&data);
        let value = serde_json::to_value(&payload).unwrap();
        assert_eq!(value["mission"]["theatre"], "Caucasus");
        assert_eq!(value["player"]["callsign"], "Sniper 1-1");
        assert_eq!(value["radios"][0]["frequency_mhz"], 251.0);
        assert_eq!(value["recipients"]["ATC"][0]["callsign"], "Batumi");
    }

    #[test]
    fn flight_context_payload_emits_pascalcase_phase() {
        // Use an f32-exact value (0.5) so serde_json's f32→f64
        // widening yields a number that compares equal to the f64
        // literal in the assertion below. Values like 0.85 are not
        // representable exactly in f32 and round-trip as
        // 0.8500000238418579 once widened, breaking equality.
        let snap = FlightContextSnapshot {
            phase: kiki_core::context::FlightPhase::Bfm,
            phase_confidence: 0.5,
            power_state: kiki_core::context_v2::PowerState::Running,
            altitude_ft: Some(15_000.0),
            ias_kts: Some(350.0),
            aircraft_type: Some("F-14B".to_string()),
        };
        let payload = FlightContextChangedPayload::from(&snap);
        let value = serde_json::to_value(&payload).unwrap();
        // Critical: BFM must serialize as "Bfm" (PascalCase from
        // serde defaults), matching FlightPhaseName in
        // generated-types.ts. NOT "BFM".
        assert_eq!(value["phase"], "Bfm");
        assert_eq!(value["phase_confidence"], 0.5);
        assert_eq!(value["power_state"], "running");
        assert_eq!(value["altitude_ft"], 15_000.0);
        assert_eq!(value["ias_kts"], 350.0);
        assert_eq!(value["aircraft_type"], "F-14B");
    }
}
