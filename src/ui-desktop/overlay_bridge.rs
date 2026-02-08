//! Tauri overlay bridge for emitting overlay notifications to the frontend.
//!
//! Provides utilities to emit overlay events that the frontend (App.tsx) listens for.

use tauri::{AppHandle, Emitter};

/// Emit an overlay notification to the Tauri frontend.
///
/// The frontend listens for 'overlay-trigger' events with payload:
/// ```json
/// {
///   "message": "string",
///   "duration": number (optional, milliseconds)
/// }
/// ```
///
/// # Arguments
/// * `app_handle` - Tauri app handle for emitting events
/// * `message` - The message to display in the overlay
/// * `duration_ms` - Optional duration in milliseconds (frontend default: 3000ms)
///
/// # Example
/// ```no_run
/// emit_overlay(&app, "No listener on this frequency", Some(5000));
/// ```
pub fn emit_overlay(app_handle: &AppHandle, message: &str, duration_ms: Option<u64>) {
    #[derive(Clone, serde::Serialize)]
    struct OverlayPayload {
        message: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        duration: Option<u64>,
    }

    let payload = OverlayPayload {
        message: message.to_string(),
        duration: duration_ms,
    };

    if let Err(e) = app_handle.emit("overlay-trigger", payload) {
        eprintln!("[OverlayBridge] Failed to emit overlay event: {}", e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_overlay_payload_serialization() {
        #[derive(serde::Serialize)]
        struct OverlayPayload {
            message: String,
            #[serde(skip_serializing_if = "Option::is_none")]
            duration: Option<u64>,
        }

        // With duration
        let payload = OverlayPayload {
            message: "Test message".to_string(),
            duration: Some(5000),
        };
        let json = serde_json::to_string(&payload).unwrap();
        assert!(json.contains("\"message\":\"Test message\""));
        assert!(json.contains("\"duration\":5000"));

        // Without duration
        let payload = OverlayPayload {
            message: "Test message".to_string(),
            duration: None,
        };
        let json = serde_json::to_string(&payload).unwrap();
        assert!(json.contains("\"message\":\"Test message\""));
        assert!(!json.contains("duration"));
    }
}
