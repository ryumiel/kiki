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
pub enum RuntimeEvent<'a> {
    WorldModelChanged(&'a naval_aviation_core::api::UnifiedStateResponse),
    ProcessStatusChanged(&'a [ProcessStatus]),
    AudioHealth(&'a AudioHealthPayload),
    TranscriptEvent(&'a naval_aviation_core::runtime::TranscriptEvent),
    AgentStatus(&'a str),
    PttStateChanged(&'a PttState),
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
            RuntimeEvent::AgentStatus(state) => {
                log::info!("[headless] agent status: {state}");
            }
            // World model polls at 100ms — too noisy; silent drain.
            _ => {}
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
        let wm = naval_aviation_core::world_model::WorldModel::default();
        let unified =
            naval_aviation_core::api::build_unified_state_typed(&wm, false, None);
        bus.on_event(RuntimeEvent::WorldModelChanged(&unified));

        let statuses: Vec<ProcessStatus> = vec![];
        bus.on_event(RuntimeEvent::ProcessStatusChanged(&statuses));

        let health = AudioHealthPayload::default();
        bus.on_event(RuntimeEvent::AudioHealth(&health));

        let transcript = naval_aviation_core::runtime::TranscriptEvent {
            text: "test".into(),
            speaker: None,
            is_final: Some(true),
            timestamp: 0,
        };
        bus.on_event(RuntimeEvent::TranscriptEvent(&transcript));

        bus.on_event(RuntimeEvent::AgentStatus("idle"));

        let ptt = PttState::default();
        bus.on_event(RuntimeEvent::PttStateChanged(&ptt));
    }
}
