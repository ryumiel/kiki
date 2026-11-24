//! Internal snapshot structs and trigger predicates for the three
//! domain-scoped Tauri event channels (`connectivity-changed`,
//! `comms-changed`, `flight-context-changed`). The watcher tasks in
//! `wiring.rs` build these snapshots from the `WorldModel`; the
//! `RuntimeEvent` variants in `event_bus.rs` carry borrowed
//! references; `kiki-desktop`'s `TauriEventBus` converts to owned
//! ts-rs-derived payload structs at emit time.
//!
//! ts-rs derives are deliberately absent — see docs/adr/contract-source-of-truth.md.
//! Wire-format
//! types live in `kiki-desktop`.

use kiki_api::world_model::WorldModel;
use kiki_api::{CommsResponseData, SourceStatusResponse};
use serde_json::json;

/// Builds a connectivity snapshot from the current world model.
pub fn build_connectivity_snapshot(
    world_model: &WorldModel,
    rio_connected: bool,
) -> ConnectivitySnapshot {
    use kiki_api::world_model::{
        SOURCE_DCS_BIOS, SOURCE_DCS_LUA, SOURCE_VAICOM_EVENTS, SOURCE_VAICOM_STATE,
    };
    let to_response = kiki_api::source_status_to_response;
    ConnectivitySnapshot {
        dcs_bios: to_response(world_model.sources.get(SOURCE_DCS_BIOS)),
        vaicom_state: to_response(world_model.sources.get(SOURCE_VAICOM_STATE)),
        vaicom_events: to_response(world_model.sources.get(SOURCE_VAICOM_EVENTS)),
        dcs_lua: to_response(world_model.sources.get(SOURCE_DCS_LUA)),
        rio: SourceStatusResponse {
            connected: rio_connected,
            stale: !rio_connected,
            epoch: 0,
        },
    }
}

/// Builds a CommsResponseData snapshot from the current world model.
/// Returns None when comms have never been populated (matches the
/// HTTP /v1/state semantics and preserves watcher behavior).
pub fn build_comms_snapshot(world_model: &WorldModel) -> Option<CommsResponseData> {
    world_model
        .comms
        .as_ref()
        .map(kiki_api::comms_response_data)
}

/// Empty same-shaped comms data for command hydration.
pub fn empty_comms_response_data() -> CommsResponseData {
    CommsResponseData {
        mission: json!({}),
        player: json!({}),
        radios: Vec::new(),
        recipients: json!({}),
        roster_observed: false,
    }
}

/// Builds a FlightContextSnapshot from the current world model. The
/// f32 -> f64 cast widens lua kinematics fields to match the public
/// payload shape (which uses f64 for HTTP /v1/state parity).
pub fn build_flight_context_snapshot(world_model: &WorldModel) -> FlightContextSnapshot {
    let snap = &world_model.snapshot_v2;
    FlightContextSnapshot {
        phase: snap.derived.phase,
        phase_confidence: snap.derived.phase_confidence,
        power_state: snap.derived.power_state,
        altitude_ft: snap.lua.altitude_ft.map(|v| v as f64),
        ias_kts: snap.lua.ias_kts.map(|v| v as f64),
        aircraft_type: snap.lua.aircraft_type.clone(),
    }
}

/// Snapshot of all five source connection statuses. Equivalent for
/// change-detection via the derived `PartialEq` (which compares all
/// three fields per source, including `epoch`); the
/// `connectivity_trigger_fires` predicate restricts to `connected`/
/// `stale` flips so epoch-only changes (every BIOS packet bumps
/// epoch) do not refire the event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectivitySnapshot {
    pub dcs_bios: SourceStatusResponse,
    pub vaicom_state: SourceStatusResponse,
    pub vaicom_events: SourceStatusResponse,
    pub dcs_lua: SourceStatusResponse,
    pub rio: SourceStatusResponse,
}

/// True when any `connected` or `stale` boolean flips across the 5
/// sources. Ignores `epoch` — it is data-flow heartbeat (every BIOS
/// packet increments it), not connectivity.
pub fn connectivity_trigger_fires(
    last: Option<&ConnectivitySnapshot>,
    current: &ConnectivitySnapshot,
) -> bool {
    let Some(last) = last else {
        return true;
    };
    let cmp = |a: &SourceStatusResponse, b: &SourceStatusResponse| {
        a.connected != b.connected || a.stale != b.stale
    };
    cmp(&last.dcs_bios, &current.dcs_bios)
        || cmp(&last.vaicom_state, &current.vaicom_state)
        || cmp(&last.vaicom_events, &current.vaicom_events)
        || cmp(&last.dcs_lua, &current.dcs_lua)
        || cmp(&last.rio, &current.rio)
}

/// Snapshot of the six flight-context fields the UI cares about.
///
/// Do not derive `PartialEq` — use `equivalent()` instead. f32/f64
/// `PartialEq` returns `false` for NaN vs NaN, which would re-fire the
/// event every tick once any telemetry source produces NaN.
#[derive(Debug, Clone)]
pub struct FlightContextSnapshot {
    pub phase: kiki_core::context::FlightPhase,
    pub phase_confidence: f32,
    pub power_state: kiki_core::context_v2::PowerState,
    pub altitude_ft: Option<f64>,
    pub ias_kts: Option<f64>,
    pub aircraft_type: Option<String>,
}

impl FlightContextSnapshot {
    /// NaN-safe equivalence for change-detection. Bitwise float
    /// comparison: `NaN == NaN`; `+0.0 != -0.0` (acceptable — both
    /// outcomes are correct for "changed?").
    pub fn equivalent(&self, other: &Self) -> bool {
        self.phase == other.phase
            && self.power_state == other.power_state
            && self.aircraft_type == other.aircraft_type
            && f32_bits_eq(self.phase_confidence, other.phase_confidence)
            && opt_f64_bits_eq(self.altitude_ft, other.altitude_ft)
            && opt_f64_bits_eq(self.ias_kts, other.ias_kts)
    }
}

fn f32_bits_eq(a: f32, b: f32) -> bool {
    a.to_bits() == b.to_bits()
}

fn opt_f64_bits_eq(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => x.to_bits() == y.to_bits(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_api::world_model::{
        CommsRadio, CommsState, MissionContext, PlayerInfo, SourceStatus, WorldModel,
        SOURCE_DCS_BIOS, SOURCE_DCS_LUA, SOURCE_VAICOM_EVENTS, SOURCE_VAICOM_STATE,
    };
    use std::collections::HashMap;
    use std::time::Instant;

    fn src(connected: bool, stale: bool, epoch: u64) -> SourceStatusResponse {
        SourceStatusResponse {
            connected,
            stale,
            epoch,
        }
    }

    fn snap(
        dcs_bios: SourceStatusResponse,
        vaicom_state: SourceStatusResponse,
        vaicom_events: SourceStatusResponse,
        dcs_lua: SourceStatusResponse,
        rio: SourceStatusResponse,
    ) -> ConnectivitySnapshot {
        ConnectivitySnapshot {
            dcs_bios,
            vaicom_state,
            vaicom_events,
            dcs_lua,
            rio,
        }
    }

    #[test]
    fn connectivity_trigger_fires_on_initial_none() {
        let current = snap(
            src(false, true, 0),
            src(false, true, 0),
            src(false, true, 0),
            src(false, true, 0),
            src(false, true, 0),
        );
        assert!(connectivity_trigger_fires(None, &current));
    }

    #[test]
    fn connectivity_trigger_ignores_epoch_only_change() {
        let last = snap(
            src(true, false, 1),
            src(true, false, 1),
            src(true, false, 1),
            src(true, false, 1),
            src(true, false, 1),
        );
        // Same connected/stale, only epoch differs.
        let current = snap(
            src(true, false, 999),
            src(true, false, 999),
            src(true, false, 999),
            src(true, false, 999),
            src(true, false, 999),
        );
        assert!(!connectivity_trigger_fires(Some(&last), &current));
    }

    #[test]
    fn connectivity_trigger_fires_on_connected_flip() {
        let last = snap(
            src(false, true, 0),
            src(true, false, 1),
            src(true, false, 1),
            src(true, false, 1),
            src(true, false, 1),
        );
        let current = snap(
            src(true, false, 1), // dcs_bios connected: false -> true
            src(true, false, 1),
            src(true, false, 1),
            src(true, false, 1),
            src(true, false, 1),
        );
        assert!(connectivity_trigger_fires(Some(&last), &current));
    }

    #[test]
    fn connectivity_trigger_fires_on_stale_flip() {
        let last = snap(
            src(true, false, 1),
            src(true, false, 1),
            src(true, false, 1),
            src(true, false, 1),
            src(true, false, 1),
        );
        let current = snap(
            src(true, true, 1), // dcs_bios stale: false -> true
            src(true, false, 1),
            src(true, false, 1),
            src(true, false, 1),
            src(true, false, 1),
        );
        assert!(connectivity_trigger_fires(Some(&last), &current));
    }

    #[test]
    fn connectivity_trigger_fires_on_vaicom_state_connected_flip() {
        let last = snap(
            src(true, false, 1),
            src(false, true, 0),
            src(true, false, 1),
            src(true, false, 1),
            src(true, false, 1),
        );
        let current = snap(
            src(true, false, 1),
            src(true, false, 1), // vaicom_state connected: false -> true
            src(true, false, 1),
            src(true, false, 1),
            src(true, false, 1),
        );
        assert!(connectivity_trigger_fires(Some(&last), &current));
    }

    #[test]
    fn connectivity_trigger_silent_on_no_change() {
        let last = snap(
            src(true, false, 1),
            src(true, false, 1),
            src(true, false, 1),
            src(true, false, 1),
            src(true, false, 1),
        );
        let current = last.clone();
        assert!(!connectivity_trigger_fires(Some(&last), &current));
    }

    fn source_status(connected: bool, stale: bool, epoch: u64) -> SourceStatus {
        SourceStatus {
            connected,
            stale,
            epoch,
            last_seen_at: connected.then(Instant::now),
            stale_threshold: None,
        }
    }

    #[test]
    fn build_connectivity_snapshot_maps_all_five_sources() {
        let mut model = WorldModel::default();
        model
            .sources
            .insert(SOURCE_DCS_BIOS.to_string(), source_status(true, false, 11));
        model.sources.insert(
            SOURCE_VAICOM_STATE.to_string(),
            source_status(true, false, 12),
        );
        model.sources.insert(
            SOURCE_VAICOM_EVENTS.to_string(),
            source_status(false, true, 13),
        );
        model
            .sources
            .insert(SOURCE_DCS_LUA.to_string(), source_status(true, false, 14));

        let snapshot = build_connectivity_snapshot(&model, true);

        assert_eq!(snapshot.dcs_bios, src(true, false, 11));
        assert_eq!(snapshot.vaicom_state, src(true, false, 12));
        assert_eq!(snapshot.vaicom_events, src(false, true, 13));
        assert_eq!(snapshot.dcs_lua, src(true, false, 14));
        assert_eq!(snapshot.rio, src(true, false, 0));
    }

    #[test]
    fn build_connectivity_snapshot_defaults_missing_sources() {
        let mut model = WorldModel::default();
        model.sources.clear();

        let snapshot = build_connectivity_snapshot(&model, false);

        assert_eq!(snapshot.dcs_bios, src(false, true, 0));
        assert_eq!(snapshot.vaicom_state, src(false, true, 0));
        assert_eq!(snapshot.vaicom_events, src(false, true, 0));
        assert_eq!(snapshot.dcs_lua, src(false, true, 0));
        assert_eq!(snapshot.rio, src(false, true, 0));
    }

    #[test]
    fn build_comms_snapshot_returns_none_when_comms_absent() {
        let model = WorldModel::default();

        assert!(build_comms_snapshot(&model).is_none());
    }

    #[test]
    fn build_comms_snapshot_serializes_present_comms() {
        let mut model = WorldModel::default();
        model.comms = Some(CommsState {
            mission: MissionContext {
                theatre: Some("Caucasus".to_string()),
                ..Default::default()
            },
            player: PlayerInfo {
                callsign: Some("Viper 1-1".to_string()),
                ..Default::default()
            },
            radios: vec![CommsRadio {
                name: "UHF".to_string(),
                frequency_mhz: 251.0,
                modulation: Some("AM".to_string()),
                volume: Some(1.0),
                guard: Some(false),
                intercom: None,
                device_id: Some(3),
            }],
            recipients: HashMap::new(),
            ..Default::default()
        });

        let snapshot = build_comms_snapshot(&model).expect("comms should serialize");

        assert_eq!(snapshot.mission["theatre"], "Caucasus");
        assert_eq!(snapshot.player["callsign"], "Viper 1-1");
        assert_eq!(snapshot.radios.len(), 1);
        assert_eq!(snapshot.radios[0]["name"], "UHF");
        assert_eq!(snapshot.recipients, json!({}));
    }

    #[test]
    fn empty_comms_response_data_returns_empty_event_shape() {
        let data = empty_comms_response_data();

        assert_eq!(data.mission, json!({}));
        assert_eq!(data.player, json!({}));
        assert!(data.radios.is_empty());
        assert_eq!(data.recipients, json!({}));
        assert!(!data.roster_observed);
    }

    fn flight_ctx(
        phase: kiki_core::context::FlightPhase,
        confidence: f32,
        power: kiki_core::context_v2::PowerState,
        altitude_ft: Option<f64>,
        ias_kts: Option<f64>,
        aircraft_type: Option<&str>,
    ) -> FlightContextSnapshot {
        FlightContextSnapshot {
            phase,
            phase_confidence: confidence,
            power_state: power,
            altitude_ft,
            ias_kts,
            aircraft_type: aircraft_type.map(String::from),
        }
    }

    #[test]
    fn flight_context_equivalent_nan_vs_nan_is_true() {
        let a = flight_ctx(
            kiki_core::context::FlightPhase::Enroute,
            f32::NAN,
            kiki_core::context_v2::PowerState::Running,
            Some(f64::NAN),
            Some(f64::NAN),
            Some("F-14B"),
        );
        let b = a.clone();
        assert!(a.equivalent(&b));
    }

    #[test]
    fn build_flight_context_snapshot_maps_snapshot_v2_fields() {
        let mut model = WorldModel::default();
        model.snapshot_v2.derived.phase = kiki_core::context::FlightPhase::Enroute;
        model.snapshot_v2.derived.phase_confidence = 0.95;
        model.snapshot_v2.derived.power_state = kiki_core::context_v2::PowerState::Running;
        model.snapshot_v2.lua.altitude_ft = Some(15_000.5);
        model.snapshot_v2.lua.ias_kts = Some(350.25);
        model.snapshot_v2.lua.aircraft_type = Some("F-14B".to_string());

        let snapshot = build_flight_context_snapshot(&model);

        assert_eq!(snapshot.phase, kiki_core::context::FlightPhase::Enroute);
        assert_eq!(snapshot.phase_confidence, 0.95);
        assert_eq!(
            snapshot.power_state,
            kiki_core::context_v2::PowerState::Running
        );
        assert_eq!(snapshot.altitude_ft, Some(15_000.5_f32 as f64));
        assert_eq!(snapshot.ias_kts, Some(350.25_f32 as f64));
        assert_eq!(snapshot.aircraft_type.as_deref(), Some("F-14B"));
    }

    #[test]
    fn flight_context_equivalent_nan_vs_real_is_false() {
        let a = flight_ctx(
            kiki_core::context::FlightPhase::Enroute,
            0.5,
            kiki_core::context_v2::PowerState::Running,
            Some(f64::NAN),
            Some(350.0),
            Some("F-14B"),
        );
        let b = flight_ctx(
            kiki_core::context::FlightPhase::Enroute,
            0.5,
            kiki_core::context_v2::PowerState::Running,
            Some(15_000.0),
            Some(350.0),
            Some("F-14B"),
        );
        assert!(!a.equivalent(&b));
    }

    #[test]
    fn flight_context_equivalent_phase_change_is_false() {
        let a = flight_ctx(
            kiki_core::context::FlightPhase::Enroute,
            0.9,
            kiki_core::context_v2::PowerState::Running,
            Some(15_000.0),
            Some(350.0),
            Some("F-14B"),
        );
        let mut b = a.clone();
        b.phase = kiki_core::context::FlightPhase::Approach;
        assert!(!a.equivalent(&b));
    }

    #[test]
    fn flight_context_equivalent_power_change_is_false() {
        let a = flight_ctx(
            kiki_core::context::FlightPhase::Enroute,
            0.9,
            kiki_core::context_v2::PowerState::Running,
            Some(15_000.0),
            Some(350.0),
            Some("F-14B"),
        );
        let mut b = a.clone();
        b.power_state = kiki_core::context_v2::PowerState::Unpowered;
        assert!(!a.equivalent(&b));
    }

    #[test]
    fn flight_context_equivalent_aircraft_type_change_is_false() {
        let a = flight_ctx(
            kiki_core::context::FlightPhase::Enroute,
            0.9,
            kiki_core::context_v2::PowerState::Running,
            Some(15_000.0),
            Some(350.0),
            Some("F-14B"),
        );
        let mut b = a.clone();
        b.aircraft_type = Some("F/A-18C".to_string());
        assert!(!a.equivalent(&b));
    }

    #[test]
    fn flight_context_equivalent_altitude_some_vs_none_is_false() {
        let a = flight_ctx(
            kiki_core::context::FlightPhase::Enroute,
            0.9,
            kiki_core::context_v2::PowerState::Running,
            Some(15_000.0),
            Some(350.0),
            Some("F-14B"),
        );
        let mut b = a.clone();
        b.altitude_ft = None;
        assert!(!a.equivalent(&b));
    }

    #[test]
    fn flight_context_equivalent_ias_some_vs_none_is_false() {
        let a = flight_ctx(
            kiki_core::context::FlightPhase::Enroute,
            0.9,
            kiki_core::context_v2::PowerState::Running,
            Some(15_000.0),
            Some(350.0),
            Some("F-14B"),
        );
        let mut b = a.clone();
        b.ias_kts = None;
        assert!(!a.equivalent(&b));
    }

    #[test]
    fn flight_context_equivalent_same_real_values_is_true() {
        let a = flight_ctx(
            kiki_core::context::FlightPhase::Enroute,
            0.9,
            kiki_core::context_v2::PowerState::Running,
            Some(15_000.0),
            Some(350.0),
            Some("F-14B"),
        );
        let b = a.clone();
        assert!(a.equivalent(&b));
    }
}
