//! Internal snapshot structs and trigger predicates for the three
//! domain-scoped Tauri event channels (`connectivity-changed`,
//! `comms-changed`, `flight-context-changed`). The watcher tasks in
//! `wiring.rs` build these snapshots from the `WorldModel`; the
//! `RuntimeEvent` variants in `event_bus.rs` carry borrowed
//! references; `kiki-desktop`'s `TauriEventBus` converts to owned
//! ts-rs-derived payload structs at emit time.
//!
//! ts-rs derives are deliberately absent — see ADR-020. Wire-format
//! types live in `kiki-desktop`.

use kiki_api::SourceStatusResponse;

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
    fn connectivity_trigger_fires_on_no_change_returns_false() {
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
