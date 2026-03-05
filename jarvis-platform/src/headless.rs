//! Headless mode utilities — null implementations for UI-facing traits.

use crate::ux_events::UxEventSink;

/// No-op UX event sink for headless mode.
///
/// All events are silently discarded. Significant runtime events
/// (transcripts, agent status) are logged via `LoggingEventBus` instead.
pub struct NullUxEventSink;

impl UxEventSink for NullUxEventSink {
    fn emit_ux_event(&self, _channel: &str, _payload: serde_json::Value) {}
    fn emit_overlay(&self, _message: &str, _duration_ms: Option<u64>) {}
}
