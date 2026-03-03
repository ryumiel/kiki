//! Shared UX event emission helpers for the Tauri frontend.
//!
//! All UX events emitted to the frontend use the payload types defined here.
//! Payloads mirror the JSON schemas in `contracts/ui-event-*.schema.json`.

use serde::Serialize;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};

/// Abstraction for emitting UX events, enabling unit testing without Tauri AppHandle.
pub(crate) trait UxEventSink: Send + Sync {
    fn emit_ux_event(&self, channel: &str, payload: serde_json::Value);
    fn emit_overlay(&self, message: &str, duration_ms: Option<u64>);
}

impl UxEventSink for AppHandle {
    fn emit_ux_event(&self, channel: &str, payload: serde_json::Value) {
        if let Err(err) = self.emit(channel, payload) {
            log::warn!("[UX] Failed to emit '{channel}': {err}");
        }
    }

    fn emit_overlay(&self, message: &str, duration_ms: Option<u64>) {
        crate::overlay_bridge::emit_overlay(self, message, duration_ms);
    }
}

/// Returns the current UTC time in RFC 3339 format (e.g. `2024-01-15T12:34:56Z`).
pub(crate) fn utc_now_rfc3339() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let day_secs = (secs % 86400) as u32;
    let h = day_secs / 3600;
    let m = (day_secs % 3600) / 60;
    let s = day_secs % 60;

    let z = (secs / 86400) as i64 + 719468;
    let era = (if z >= 0 { z } else { z - 146096 }) / 146097;
    let doe = (z - era * 146097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };

    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        year, month, d, h, m, s
    )
}

// ---------------------------------------------------------------------------
// Payload structs — mirror contracts/ui-event-recognition-partial.schema.json
// ---------------------------------------------------------------------------

#[derive(Serialize, Clone, Debug)]
pub(crate) struct RecognitionPartialPayload {
    pub kind: &'static str,
    #[serde(rename = "observedAt")]
    pub observed_at: String,
    #[serde(rename = "sessionId")]
    pub session_id: String,
    pub text: String,
}

impl RecognitionPartialPayload {
    pub fn new(session_id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            kind: "recognition_partial",
            observed_at: utc_now_rfc3339(),
            session_id: session_id.into(),
            text: text.into(),
        }
    }
}

// ---------------------------------------------------------------------------
// Payload structs — mirror contracts/ui-event-ptt-session.schema.json
// ---------------------------------------------------------------------------

#[derive(Serialize, Clone, Debug)]
pub(crate) struct PttSessionBeginPayload {
    pub kind: &'static str,
    #[serde(rename = "observedAt")]
    pub observed_at: String,
    #[serde(rename = "sessionId")]
    pub session_id: String,
    pub channel: String,
    #[serde(rename = "pttStartMs")]
    pub ptt_start_ms: u64,
}

impl PttSessionBeginPayload {
    pub fn new(
        session_id: impl Into<String>,
        channel: impl Into<String>,
        ptt_start_ms: u64,
    ) -> Self {
        Self {
            kind: "ptt_session_begin",
            observed_at: utc_now_rfc3339(),
            session_id: session_id.into(),
            channel: channel.into(),
            ptt_start_ms,
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub(crate) struct PttSessionEndPayload {
    pub kind: &'static str,
    #[serde(rename = "observedAt")]
    pub observed_at: String,
    #[serde(rename = "sessionId")]
    pub session_id: String,
    pub channel: String,
    #[serde(rename = "pttEndMs")]
    pub ptt_end_ms: u64,
    #[serde(rename = "timedOut")]
    pub timed_out: bool,
    /// Total 24 kHz audio chunks dropped during this PTT session.
    #[serde(rename = "droppedChunks", skip_serializing_if = "Option::is_none")]
    pub dropped_chunks: Option<u32>,
    /// Total 16 kHz (Vosk) audio chunks dropped during this PTT session.
    #[serde(rename = "dropped16kChunks", skip_serializing_if = "Option::is_none")]
    pub dropped_16k_chunks: Option<u32>,
    /// Monotonic milliseconds from PTT release to dispatch+UX completion.
    /// Measures pilot-perceived delay (excludes speaking time while PTT held).
    #[serde(rename = "releaseToCompletionMs", skip_serializing_if = "Option::is_none")]
    pub release_to_completion_ms: Option<u64>,
    /// True when `release_to_completion_ms` exceeds the latency budget
    /// (`LATENCY_BUDGET_MS` = 200 ms).
    #[serde(rename = "latencyBudgetExceeded", skip_serializing_if = "Option::is_none")]
    pub latency_budget_exceeded: Option<bool>,
}

impl PttSessionEndPayload {
    pub fn new(
        session_id: impl Into<String>,
        channel: impl Into<String>,
        ptt_end_ms: u64,
        timed_out: bool,
        dropped_chunks: Option<u32>,
        dropped_16k_chunks: Option<u32>,
    ) -> Self {
        Self {
            kind: "ptt_session_end",
            observed_at: utc_now_rfc3339(),
            session_id: session_id.into(),
            channel: channel.into(),
            ptt_end_ms,
            timed_out,
            dropped_chunks,
            dropped_16k_chunks,
            release_to_completion_ms: None,
            latency_budget_exceeded: None,
        }
    }

    /// Set latency fields. Computes `latencyBudgetExceeded` automatically
    /// from the `LATENCY_BUDGET_MS` threshold.
    pub fn with_latency(mut self, release_to_completion_ms: u64) -> Self {
        use naval_aviation_core::speech::metrics::LATENCY_BUDGET_MS;
        self.latency_budget_exceeded = Some(release_to_completion_ms > LATENCY_BUDGET_MS);
        self.release_to_completion_ms = Some(release_to_completion_ms);
        self
    }
}

// ---------------------------------------------------------------------------
// PTT session state — tracks active session for begin/end event correlation
// ---------------------------------------------------------------------------

/// Transient state for a single PTT session, held between press and release.
///
/// Created when `ptt_session_begin` is emitted (on PTT press) and consumed
/// when `ptt_session_end` is emitted (on PTT release).
#[derive(Debug, Clone)]
pub(crate) struct PttSessionState {
    pub session_id: String,
    pub channel: String,
}

impl PttSessionState {
    pub fn new(session_id: impl Into<String>, channel: impl Into<String>) -> Self {
        Self {
            session_id: session_id.into(),
            channel: channel.into(),
        }
    }
}

// ---------------------------------------------------------------------------
// Payload structs — mirror contracts/ui-event-ux.schema.json
// ---------------------------------------------------------------------------

#[derive(Serialize, Clone, Debug)]
pub(crate) struct RecognitionFinalPayload {
    pub kind: &'static str,
    #[serde(rename = "observedAt")]
    pub observed_at: String,
    #[serde(rename = "sessionId")]
    pub session_id: String,
    #[serde(rename = "rawTranscript")]
    pub raw_transcript: String,
    #[serde(rename = "recipientClass")]
    pub recipient_class: String,
    #[serde(rename = "intentId", skip_serializing_if = "Option::is_none")]
    pub intent_id: Option<String>,
}

impl RecognitionFinalPayload {
    pub fn new(
        session_id: impl Into<String>,
        raw_transcript: impl Into<String>,
        recipient_class: impl Into<String>,
        intent_id: Option<String>,
    ) -> Self {
        Self {
            kind: "recognition_final",
            observed_at: utc_now_rfc3339(),
            session_id: session_id.into(),
            raw_transcript: raw_transcript.into(),
            recipient_class: recipient_class.into(),
            intent_id,
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub(crate) struct FallbackEngagedPayload {
    pub kind: &'static str,
    #[serde(rename = "observedAt")]
    pub observed_at: String,
    #[serde(rename = "sessionId")]
    pub session_id: String,
    #[serde(rename = "recipientClass")]
    pub recipient_class: String,
    pub reason: String,
}

impl FallbackEngagedPayload {
    pub fn new(
        session_id: impl Into<String>,
        recipient_class: impl Into<String>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            kind: "fallback_engaged",
            observed_at: utc_now_rfc3339(),
            session_id: session_id.into(),
            recipient_class: recipient_class.into(),
            reason: reason.into(),
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub(crate) struct AmbiguousRecipientPayload {
    pub kind: &'static str,
    #[serde(rename = "observedAt")]
    pub observed_at: String,
    #[serde(rename = "sessionId")]
    pub session_id: String,
    #[serde(rename = "recipientClass")]
    pub recipient_class: String,
    pub candidates: Vec<String>,
}

impl AmbiguousRecipientPayload {
    pub fn new(
        session_id: impl Into<String>,
        recipient_class: impl Into<String>,
        candidates: Vec<String>,
    ) -> Self {
        Self {
            kind: "ambiguous_recipient",
            observed_at: utc_now_rfc3339(),
            session_id: session_id.into(),
            recipient_class: recipient_class.into(),
            candidates,
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub(crate) struct ToolDispatchedPayload {
    pub kind: &'static str,
    #[serde(rename = "observedAt")]
    pub observed_at: String,
    #[serde(rename = "traceId")]
    pub trace_id: String,
    #[serde(rename = "intentId")]
    pub intent_id: String,
}

impl ToolDispatchedPayload {
    pub fn new(trace_id: impl Into<String>, intent_id: impl Into<String>) -> Self {
        Self {
            kind: "tool_dispatched",
            observed_at: utc_now_rfc3339(),
            trace_id: trace_id.into(),
            intent_id: intent_id.into(),
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub(crate) struct ToolBlockedPayload {
    pub kind: &'static str,
    #[serde(rename = "observedAt")]
    pub observed_at: String,
    #[serde(rename = "traceId")]
    pub trace_id: String,
    #[serde(rename = "intentId")]
    pub intent_id: String,
    #[serde(rename = "blockedReason")]
    pub blocked_reason: String,
}

impl ToolBlockedPayload {
    pub fn new(
        trace_id: impl Into<String>,
        intent_id: impl Into<String>,
        blocked_reason: impl Into<String>,
    ) -> Self {
        Self {
            kind: "tool_blocked",
            observed_at: utc_now_rfc3339(),
            trace_id: trace_id.into(),
            intent_id: intent_id.into(),
            blocked_reason: blocked_reason.into(),
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub(crate) struct ToolCompletedPayload {
    pub kind: &'static str,
    #[serde(rename = "observedAt")]
    pub observed_at: String,
    #[serde(rename = "traceId")]
    pub trace_id: String,
    #[serde(rename = "intentId")]
    pub intent_id: String,
}

impl ToolCompletedPayload {
    pub fn new(trace_id: impl Into<String>, intent_id: impl Into<String>) -> Self {
        Self {
            kind: "tool_completed",
            observed_at: utc_now_rfc3339(),
            trace_id: trace_id.into(),
            intent_id: intent_id.into(),
        }
    }
}

// ---------------------------------------------------------------------------
// Payload struct — audio capture failure
// ---------------------------------------------------------------------------

#[derive(Serialize, Clone, Debug)]
pub(crate) struct AudioCaptureFailedPayload {
    pub kind: &'static str,
    #[serde(rename = "observedAt")]
    pub observed_at: String,
    pub error: String,
}

impl AudioCaptureFailedPayload {
    pub fn new(error: impl Into<String>) -> Self {
        Self {
            kind: "audio_capture_failed",
            observed_at: utc_now_rfc3339(),
            error: error.into(),
        }
    }
}

// ---------------------------------------------------------------------------
// Payload struct — audio backpressure warning (delta-primary)
// ---------------------------------------------------------------------------

#[derive(Serialize, Clone, Debug)]
pub(crate) struct AudioBackpressurePayload {
    pub kind: &'static str,
    #[serde(rename = "observedAt")]
    pub observed_at: String,
    #[serde(rename = "sessionId")]
    pub session_id: String,
    /// Chunks dropped on the 24 kHz channel in this polling interval.
    #[serde(rename = "deltaDroppedChunks")]
    pub delta_dropped_chunks: u32,
    /// Chunks dropped on the 16 kHz (Vosk) channel in this polling interval.
    #[serde(rename = "deltaDropped16kChunks")]
    pub delta_dropped_16k_chunks: u32,
    /// Recognition-relevant audio loss in milliseconds (delta_16k × 20 ms).
    /// Uses the 16 kHz channel because Vosk quality is the pilot-facing concern.
    #[serde(rename = "deltaDroppedMs")]
    pub delta_dropped_ms: u32,
    /// Total 24 kHz chunks dropped since session start (cumulative).
    #[serde(rename = "cumulativeDroppedChunks")]
    pub cumulative_dropped_chunks: u32,
    /// Total 16 kHz chunks dropped since session start (cumulative).
    #[serde(rename = "cumulativeDropped16kChunks")]
    pub cumulative_dropped_16k_chunks: u32,
}

impl AudioBackpressurePayload {
    pub fn new(
        session_id: impl Into<String>,
        delta_dropped_chunks: u32,
        delta_dropped_16k_chunks: u32,
        cumulative_dropped_chunks: u32,
        cumulative_dropped_16k_chunks: u32,
    ) -> Self {
        // Each chunk is 20 ms; use 16 kHz delta for pilot-facing ms since
        // Vosk recognition quality is the pilot-facing concern.
        let delta_dropped_ms = delta_dropped_16k_chunks * 20;
        Self {
            kind: "audio_backpressure",
            observed_at: utc_now_rfc3339(),
            session_id: session_id.into(),
            delta_dropped_chunks,
            delta_dropped_16k_chunks,
            delta_dropped_ms,
            cumulative_dropped_chunks,
            cumulative_dropped_16k_chunks,
        }
    }
}

// ---------------------------------------------------------------------------
// High-level emission helper — maps RecognitionResult + DispatchOutcome to UX
// events emitted via Tauri IPC.
// ---------------------------------------------------------------------------

/// Emit the appropriate UX events after PTT release based on recognition and
/// dispatch outcomes.
///
/// Event mapping per task 2.4 spec:
/// - `Dispatched`  → recognition_final + tool_dispatched + tool_completed
/// - `Blocked`     → recognition_final + tool_dispatched + tool_blocked
/// - `NoMatch`/`Fallback` → fallback_engaged
/// - `AmbiguousRecipient` → ambiguous_recipient (with candidates)
/// - `Error`       → fallback_engaged (reason = error message)
pub(crate) fn emit_recognition_ux_events(
    sink: &dyn UxEventSink,
    result: &naval_aviation_core::speech::RecognitionResult,
    outcome: &naval_aviation_core::speech::ptt_dispatcher::DispatchOutcome,
    radio_ctx: &naval_aviation_core::world_model::RadioContext,
) {
    use naval_aviation_core::speech::ptt_dispatcher::DispatchOutcome;
    use naval_aviation_core::speech::RecognitionResult;

    let session_id = match result {
        RecognitionResult::Dispatched { session_id, .. }
        | RecognitionResult::DispatchedWithParameter { session_id, .. }
        | RecognitionResult::DispatchedStructured { session_id, .. } => {
            session_id.clone().unwrap_or_default()
        }
        RecognitionResult::Fallback | RecognitionResult::Error(_) => String::new(),
    };

    let raw_transcript = match result {
        RecognitionResult::Dispatched { raw_transcript, .. } => raw_transcript.clone(),
        RecognitionResult::DispatchedWithParameter { parameter, .. } => parameter.clone(),
        RecognitionResult::DispatchedStructured { command, .. } => command.raw_text.clone(),
        RecognitionResult::Fallback | RecognitionResult::Error(_) => String::new(),
    };

    let recipient_class = radio_ctx
        .recipient_category
        .clone()
        .unwrap_or_else(|| "unknown".to_string());

    match outcome {
        DispatchOutcome::Dispatched { intent_id } => {
            let trace_id = session_id.clone();
            sink.emit_ux_event(
                "ux-event",
                serde_json::to_value(RecognitionFinalPayload::new(
                    &session_id,
                    &raw_transcript,
                    &recipient_class,
                    Some(intent_id.clone()),
                )).unwrap(),
            );
            sink.emit_ux_event(
                "ux-event",
                serde_json::to_value(ToolDispatchedPayload::new(&trace_id, intent_id)).unwrap(),
            );
            sink.emit_ux_event(
                "ux-event",
                serde_json::to_value(ToolCompletedPayload::new(&trace_id, intent_id)).unwrap(),
            );
        }
        DispatchOutcome::Blocked { intent_id, blocked_reason } => {
            let trace_id = session_id.clone();
            sink.emit_ux_event(
                "ux-event",
                serde_json::to_value(RecognitionFinalPayload::new(
                    &session_id,
                    &raw_transcript,
                    &recipient_class,
                    Some(intent_id.clone()),
                )).unwrap(),
            );
            sink.emit_ux_event(
                "ux-event",
                serde_json::to_value(ToolDispatchedPayload::new(&trace_id, intent_id)).unwrap(),
            );
            sink.emit_ux_event(
                "ux-event",
                serde_json::to_value(ToolBlockedPayload::new(&trace_id, intent_id, blocked_reason)).unwrap(),
            );
        }
        DispatchOutcome::NoMatch => {
            sink.emit_ux_event(
                "ux-event",
                serde_json::to_value(FallbackEngagedPayload::new(&session_id, &recipient_class, "no_match")).unwrap(),
            );
        }
        DispatchOutcome::AmbiguousRecipient { candidates } => {
            sink.emit_ux_event(
                "ux-event",
                serde_json::to_value(AmbiguousRecipientPayload::new(
                    &session_id,
                    &recipient_class,
                    candidates.clone(),
                )).unwrap(),
            );
        }
        DispatchOutcome::Error(msg) => {
            sink.emit_ux_event(
                "ux-event",
                serde_json::to_value(FallbackEngagedPayload::new(&session_id, &recipient_class, msg.as_str())).unwrap(),
            );
        }
    }
}

#[cfg(test)]
pub(crate) struct CollectingEventSink {
    pub events: std::sync::Mutex<Vec<(String, serde_json::Value)>>,
}

#[cfg(test)]
impl CollectingEventSink {
    pub fn new() -> Self {
        Self {
            events: std::sync::Mutex::new(Vec::new()),
        }
    }

    pub fn events(&self) -> Vec<(String, serde_json::Value)> {
        self.events.lock().unwrap().clone()
    }
}

#[cfg(test)]
impl UxEventSink for CollectingEventSink {
    fn emit_ux_event(&self, channel: &str, payload: serde_json::Value) {
        self.events
            .lock()
            .unwrap()
            .push((channel.to_string(), payload));
    }

    fn emit_overlay(&self, message: &str, duration_ms: Option<u64>) {
        let payload = serde_json::json!({
            "kind": "overlay",
            "message": message,
            "duration_ms": duration_ms,
        });
        self.events
            .lock()
            .unwrap()
            .push(("overlay-trigger".to_string(), payload));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_now_rfc3339_has_correct_format() {
        let ts = utc_now_rfc3339();
        // Must be yyyy-mm-ddThh:mm:ssZ (20 chars)
        assert_eq!(ts.len(), 20, "timestamp should be 20 chars: {ts}");
        assert!(ts.ends_with('Z'), "timestamp should end with Z: {ts}");
        assert_eq!(&ts[4..5], "-", "year-month separator missing: {ts}");
        assert_eq!(&ts[7..8], "-", "month-day separator missing: {ts}");
        assert_eq!(&ts[10..11], "T", "date-time separator missing: {ts}");
    }

    #[test]
    fn recognition_partial_payload_has_correct_kind() {
        let p = RecognitionPartialPayload::new("sess-1", "tower traffic");
        assert_eq!(p.kind, "recognition_partial");
        assert_eq!(p.session_id, "sess-1");
        assert_eq!(p.text, "tower traffic");
    }

    #[test]
    fn ptt_session_begin_payload_has_correct_kind() {
        let p = PttSessionBeginPayload::new("sess-2", "TX1", 1234);
        assert_eq!(p.kind, "ptt_session_begin");
        assert_eq!(p.ptt_start_ms, 1234);
    }

    #[test]
    fn ptt_session_end_payload_has_correct_kind() {
        let p = PttSessionEndPayload::new("sess-3", "TX1", 9999, false, None, None);
        assert_eq!(p.kind, "ptt_session_end");
        assert!(!p.timed_out);
    }

    #[test]
    fn recognition_final_payload_serializes_intent_id_as_absent_when_none() {
        let p = RecognitionFinalPayload::new("sess-4", "request landing", "ATC", None);
        let json = serde_json::to_value(&p).unwrap();
        assert!(!json.as_object().unwrap().contains_key("intentId"));
    }

    #[test]
    fn audio_backpressure_payload_delta_ms() {
        let p = AudioBackpressurePayload::new("sess-1", 10, 8, 50, 40);
        assert_eq!(p.kind, "audio_backpressure");
        // Delta fields
        assert_eq!(p.delta_dropped_chunks, 10);
        assert_eq!(p.delta_dropped_16k_chunks, 8);
        // delta_dropped_ms = delta_16k * 20 = 160
        assert_eq!(p.delta_dropped_ms, 160);
        // Cumulative fields
        assert_eq!(p.cumulative_dropped_chunks, 50);
        assert_eq!(p.cumulative_dropped_16k_chunks, 40);
    }

    #[test]
    fn audio_backpressure_payload_schema_fields() {
        let p = AudioBackpressurePayload::new("sess-1", 10, 8, 50, 40);
        let json = serde_json::to_value(&p)
            .expect("AudioBackpressurePayload must serialize");
        assert_eq!(json["kind"], "audio_backpressure");
        assert!(json["observedAt"].is_string());
        assert_eq!(json["sessionId"], "sess-1");
        // Delta fields
        assert_eq!(json["deltaDroppedChunks"], 10);
        assert_eq!(json["deltaDropped16kChunks"], 8);
        assert_eq!(json["deltaDroppedMs"], 160);
        // Cumulative fields
        assert_eq!(json["cumulativeDroppedChunks"], 50);
        assert_eq!(json["cumulativeDropped16kChunks"], 40);
    }

    #[test]
    fn ptt_session_end_payload_with_drop_counts() {
        let p = PttSessionEndPayload::new("sess-5", "TX1", 5000, false, Some(12), Some(8));
        let json = serde_json::to_value(&p).unwrap();
        assert_eq!(json["droppedChunks"], 12);
        assert_eq!(json["dropped16kChunks"], 8);
    }

    #[test]
    fn ptt_session_end_payload_omits_drop_counts_when_none() {
        let p = PttSessionEndPayload::new("sess-6", "TX1", 5000, false, None, None);
        let json = serde_json::to_value(&p).unwrap();
        assert!(!json.as_object().unwrap().contains_key("droppedChunks"));
        assert!(!json.as_object().unwrap().contains_key("dropped16kChunks"));
    }

    #[test]
    fn ptt_session_end_serialization_with_latency() {
        let p = PttSessionEndPayload::new("sess-7", "TX1", 9999, false, None, None)
            .with_latency(150);
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(v["releaseToCompletionMs"], 150);
        assert_eq!(v["latencyBudgetExceeded"], false); // 150 < 200
    }

    #[test]
    fn ptt_session_end_budget_exceeded() {
        let p = PttSessionEndPayload::new("sess-8", "TX1", 9999, false, None, None)
            .with_latency(350);
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(v["releaseToCompletionMs"], 350);
        assert_eq!(v["latencyBudgetExceeded"], true); // 350 > 200
    }

    #[test]
    fn ptt_session_end_no_latency() {
        let p = PttSessionEndPayload::new("sess-9", "TX1", 9999, false, None, None);
        let v = serde_json::to_value(&p).unwrap();
        assert!(v.get("releaseToCompletionMs").is_none());
        assert!(v.get("latencyBudgetExceeded").is_none());
    }

    #[test]
    fn emit_ambiguous_recipient_emits_correct_event() {
        use naval_aviation_core::speech::ptt_dispatcher::DispatchOutcome;
        use naval_aviation_core::speech::RecognitionResult;
        use naval_aviation_core::world_model::RadioContext;

        let sink = CollectingEventSink::new();
        let result = RecognitionResult::Fallback;
        let outcome = DispatchOutcome::AmbiguousRecipient {
            candidates: vec!["Arco 1-1".to_string(), "Arco 1-2".to_string()],
        };
        let radio_ctx = RadioContext {
            radio_index: 0,
            radio_name: None,
            frequency_mhz: None,
            player_callsign: None,
            recipient: None,
            recipient_category: Some("Tanker".to_string()),
            recipients_on_frequency: vec![],
            is_intercom: false,
        };

        emit_recognition_ux_events(&sink, &result, &outcome, &radio_ctx);

        let events = sink.events.lock().unwrap();
        assert_eq!(events.len(), 1, "should emit exactly one event");
        let (channel, payload) = &events[0];
        assert_eq!(channel, "ux-event");
        assert_eq!(payload["kind"], "ambiguous_recipient");
        assert_eq!(payload["recipientClass"], "Tanker");
        let candidates = payload["candidates"].as_array().expect("candidates array");
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0], "Arco 1-1");
        assert_eq!(candidates[1], "Arco 1-2");
    }

    #[test]
    fn ambiguous_recipient_payload_has_correct_kind() {
        let p = AmbiguousRecipientPayload::new(
            "sess-10",
            "Tanker",
            vec!["Arco 1-1".to_string(), "Arco 1-2".to_string()],
        );
        assert_eq!(p.kind, "ambiguous_recipient");
        assert_eq!(p.session_id, "sess-10");
        assert_eq!(p.recipient_class, "Tanker");
        assert_eq!(p.candidates, vec!["Arco 1-1", "Arco 1-2"]);
    }

    #[test]
    fn ambiguous_recipient_payload_schema_fields() {
        let p = AmbiguousRecipientPayload::new(
            "sess-10",
            "Tanker",
            vec!["Arco 1-1".to_string(), "Arco 1-2".to_string()],
        );
        let json = serde_json::to_value(&p).expect("must serialize");
        assert_eq!(json["kind"], "ambiguous_recipient");
        assert!(json["observedAt"].is_string());
        assert_eq!(json["sessionId"], "sess-10");
        assert_eq!(json["recipientClass"], "Tanker");
        let candidates = json["candidates"].as_array().expect("candidates must be array");
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0], "Arco 1-1");
        assert_eq!(candidates[1], "Arco 1-2");
    }
}
