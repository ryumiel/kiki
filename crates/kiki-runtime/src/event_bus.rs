//! Runtime event bus — abstraction for consuming broadcast channel events.
//!
//! **Not to be confused with `UxEventSink`:**
//! - `UxEventSink`: imperative push — called by PTT event loop and recognition
//!   pipeline to fire UI-bound events (partial transcripts, overlay messages).
//! - `RuntimeEventBus`: reactive drain — subscribes to broadcast channels and
//!   consumes runtime state changes (world model, process status, audio health).

use crate::audio::AudioHealthPayload;
use crate::ptt::PttState;
use crate::supervisor::ProcessStatus;

/// Runtime events consumed from broadcast channels.
///
/// **Lifetime invariant:** variants carry borrowed references. The
/// consumer pattern in `wiring.rs::spawn_event_bus_consumers` awaits
/// `rx.recv()`, explicitly matches `Ok`/`Lagged`/`Closed`, logs and
/// continues after lag, and calls `bus.on_event(RuntimeEvent::X(&snap))`
/// synchronously in the `Ok` arm. The borrow ends within that match arm,
/// and `TauriEventBus` converts to an owned payload before calling
/// `app.emit`. `RuntimeEventBus::on_event` MUST stay synchronous; an
/// async-await across the borrow would hold the reference across the
/// snapshot's `Drop`. Lifetime regressions break compilation.
pub enum RuntimeEvent<'a> {
    WorldModelChanged(&'a kiki_api::UnifiedStateResponse),
    ProcessStatusChanged(&'a [ProcessStatus]),
    AudioHealth(&'a AudioHealthPayload),
    TranscriptEvent(&'a crate::runtime::TranscriptEvent),
    RioStatus(&'a str),
    PttStateChanged(&'a PttState),
    ConnectivityChanged(&'a crate::events::ConnectivitySnapshot),
    CommsChanged(&'a kiki_api::CommsResponseData),
    FlightContextChanged(&'a crate::events::FlightContextSnapshot),
}

/// Strategy for consuming runtime event broadcasts.
///
/// Tauri launcher implements this with `app.emit()`.
/// Headless mode implements this with logging or null drain.
pub trait RuntimeEventBus: Send + Sync + 'static {
    fn on_event(&self, event: RuntimeEvent<'_>);
}

/// Headless implementation: logs significant events, drains the rest.
pub struct LoggingEventBus;

impl RuntimeEventBus for LoggingEventBus {
    fn on_event(&self, event: RuntimeEvent<'_>) {
        match event {
            RuntimeEvent::TranscriptEvent(e) => {
                log::info!("[headless] transcript: {}", e.text);
            }
            RuntimeEvent::RioStatus(state) => {
                log::info!("[headless] rio status: {state}");
            }
            // High-frequency state updates intentionally silent in headless mode.
            // Listed explicitly so a future RuntimeEvent variant forces a
            // deliberate routing choice at compile time.
            RuntimeEvent::WorldModelChanged(_)
            | RuntimeEvent::ProcessStatusChanged(_)
            | RuntimeEvent::AudioHealth(_)
            | RuntimeEvent::PttStateChanged(_)
            | RuntimeEvent::ConnectivityChanged(_)
            | RuntimeEvent::CommsChanged(_)
            | RuntimeEvent::FlightContextChanged(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verify LoggingEventBus handles all RuntimeEvent variants without panic.
    #[test]
    fn logging_event_bus_handles_all_variants() {
        let bus = LoggingEventBus;

        // UnifiedStateResponse is Serialize-only — build via the public constructor.
        let wm = kiki_api::world_model::WorldModel::default();
        let unified = kiki_api::build_unified_state_typed(&wm, false, None);
        bus.on_event(RuntimeEvent::WorldModelChanged(&unified));

        let statuses: Vec<ProcessStatus> = vec![];
        bus.on_event(RuntimeEvent::ProcessStatusChanged(&statuses));

        let health = AudioHealthPayload::default();
        bus.on_event(RuntimeEvent::AudioHealth(&health));

        let transcript = crate::runtime::TranscriptEvent {
            text: "test".into(),
            speaker: None,
            is_final: Some(true),
            timestamp: 0,
        };
        bus.on_event(RuntimeEvent::TranscriptEvent(&transcript));

        bus.on_event(RuntimeEvent::RioStatus("idle"));

        let ptt = PttState::default();
        bus.on_event(RuntimeEvent::PttStateChanged(&ptt));

        let connectivity = crate::events::ConnectivitySnapshot {
            dcs_bios: kiki_api::SourceStatusResponse {
                connected: false,
                stale: true,
                epoch: 0,
            },
            vaicom_state: kiki_api::SourceStatusResponse {
                connected: false,
                stale: true,
                epoch: 0,
            },
            vaicom_events: kiki_api::SourceStatusResponse {
                connected: false,
                stale: true,
                epoch: 0,
            },
            dcs_lua: kiki_api::SourceStatusResponse {
                connected: false,
                stale: true,
                epoch: 0,
            },
            rio: kiki_api::SourceStatusResponse {
                connected: false,
                stale: true,
                epoch: 0,
            },
        };
        bus.on_event(RuntimeEvent::ConnectivityChanged(&connectivity));

        let comms = kiki_api::CommsResponseData {
            mission: serde_json::Value::Null,
            player: serde_json::Value::Null,
            radios: vec![],
            recipients: serde_json::Value::Object(serde_json::Map::new()),
            roster_observed: false,
        };
        bus.on_event(RuntimeEvent::CommsChanged(&comms));

        let flight = crate::events::FlightContextSnapshot {
            phase: kiki_core::context::FlightPhase::Startup,
            phase_confidence: 0.0,
            power_state: kiki_core::context_v2::PowerState::Unknown,
            altitude_ft: None,
            ias_kts: None,
            aircraft_type: None,
        };
        bus.on_event(RuntimeEvent::FlightContextChanged(&flight));
    }
}
