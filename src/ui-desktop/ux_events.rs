// Re-export from jarvis-platform — the real types and helpers live there now.
pub use jarvis_platform::ux_events::*;

use tauri::{AppHandle, Emitter};

/// Newtype wrapper around `AppHandle` to satisfy the orphan rule
/// (can't impl a foreign trait for a foreign type).
pub struct TauriEventSink(pub AppHandle);

impl jarvis_platform::ux_events::UxEventSink for TauriEventSink {
    fn emit_ux_event(&self, channel: &str, payload: serde_json::Value) {
        if let Err(err) = self.0.emit(channel, payload) {
            log::warn!("[UX] Failed to emit '{channel}': {err}");
        }
    }

    fn emit_overlay(&self, message: &str, duration_ms: Option<u64>) {
        crate::overlay_bridge::emit_overlay(&self.0, message, duration_ms);
    }
}
