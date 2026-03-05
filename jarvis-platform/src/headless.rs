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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_ux_event_sink_emit_ux_event_no_panic() {
        let sink = NullUxEventSink;
        sink.emit_ux_event("ux-event", serde_json::json!({"kind": "test"}));
        sink.emit_ux_event("recognition-partial", serde_json::Value::Null);
        sink.emit_ux_event("", serde_json::json!({}));
    }

    #[test]
    fn null_ux_event_sink_emit_overlay_no_panic() {
        let sink = NullUxEventSink;
        sink.emit_overlay("test message", Some(5000));
        sink.emit_overlay("no duration", None);
        sink.emit_overlay("", Some(0));
    }

    #[test]
    fn null_ux_event_sink_is_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<NullUxEventSink>();
    }
}
