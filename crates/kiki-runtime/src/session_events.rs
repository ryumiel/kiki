use crate::ux_events::{utc_now_rfc3339, UxEventSink};
use parking_lot::Mutex;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Arc;

pub const VOICE_SESSION_CHANNEL: &str = "voice-session";
pub const ACTION_OUTCOME_CHANNEL: &str = "action-outcome";

#[derive(Serialize, Clone, Debug)]
pub struct VoiceSessionRecognitionFinalPayload {
    pub kind: &'static str,
    pub observed_at: String,
    pub session_id: String,
    pub raw_transcript: String,
    pub recipient_class: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub intent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
}

impl VoiceSessionRecognitionFinalPayload {
    pub fn new(
        session_id: impl Into<String>,
        raw_transcript: impl Into<String>,
        recipient_class: impl Into<String>,
        intent_id: Option<String>,
        trace_id: Option<String>,
    ) -> Self {
        Self {
            kind: "recognition_final",
            observed_at: utc_now_rfc3339(),
            session_id: session_id.into(),
            raw_transcript: raw_transcript.into(),
            recipient_class: recipient_class.into(),
            intent_id,
            trace_id,
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct VoiceSessionRecognitionPartialPayload {
    pub kind: &'static str,
    pub observed_at: String,
    pub session_id: String,
    pub text: String,
}

impl VoiceSessionRecognitionPartialPayload {
    pub fn new(session_id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            kind: "recognition_partial",
            observed_at: utc_now_rfc3339(),
            session_id: session_id.into(),
            text: text.into(),
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct VoiceSessionBeginPayload {
    pub kind: &'static str,
    pub observed_at: String,
    pub session_id: String,
    pub channel: String,
    pub ptt_start_ms: u64,
}

impl VoiceSessionBeginPayload {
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
pub struct VoiceSessionEndPayload {
    pub kind: &'static str,
    pub observed_at: String,
    pub session_id: String,
    pub channel: String,
    pub ptt_end_ms: u64,
    pub timed_out: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dropped_chunks: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dropped_16k_chunks: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_to_completion_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latency_budget_exceeded: Option<bool>,
}

impl VoiceSessionEndPayload {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        session_id: impl Into<String>,
        channel: impl Into<String>,
        ptt_end_ms: u64,
        timed_out: bool,
        dropped_chunks: Option<u32>,
        dropped_16k_chunks: Option<u32>,
        release_to_completion_ms: Option<u64>,
        latency_budget_exceeded: Option<bool>,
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
            release_to_completion_ms,
            latency_budget_exceeded,
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct VoiceSessionFallbackPayload {
    pub kind: &'static str,
    pub observed_at: String,
    pub session_id: String,
    pub recipient_class: String,
    pub reason: String,
}

impl VoiceSessionFallbackPayload {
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
pub struct VoiceSessionAmbiguousRecipientPayload {
    pub kind: &'static str,
    pub observed_at: String,
    pub session_id: String,
    pub recipient_class: String,
    pub candidates: Vec<String>,
}

impl VoiceSessionAmbiguousRecipientPayload {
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
pub struct ActionOutcomeDispatchedPayload {
    pub kind: &'static str,
    pub observed_at: String,
    pub trace_id: String,
    pub intent_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

impl ActionOutcomeDispatchedPayload {
    pub fn new(
        trace_id: impl Into<String>,
        session_id: Option<String>,
        intent_id: impl Into<String>,
    ) -> Self {
        Self {
            kind: "tool_dispatched",
            observed_at: utc_now_rfc3339(),
            trace_id: trace_id.into(),
            intent_id: intent_id.into(),
            session_id,
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct ActionOutcomeBlockedPayload {
    pub kind: &'static str,
    pub observed_at: String,
    pub trace_id: String,
    pub intent_id: String,
    pub blocked_reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

impl ActionOutcomeBlockedPayload {
    pub fn new(
        trace_id: impl Into<String>,
        session_id: Option<String>,
        intent_id: impl Into<String>,
        blocked_reason: impl Into<String>,
    ) -> Self {
        Self {
            kind: "tool_blocked",
            observed_at: utc_now_rfc3339(),
            trace_id: trace_id.into(),
            intent_id: intent_id.into(),
            blocked_reason: blocked_reason.into(),
            session_id,
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct ActionOutcomeCompletedPayload {
    pub kind: &'static str,
    pub observed_at: String,
    pub trace_id: String,
    pub intent_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

impl ActionOutcomeCompletedPayload {
    pub fn new(
        trace_id: impl Into<String>,
        session_id: Option<String>,
        intent_id: impl Into<String>,
    ) -> Self {
        Self {
            kind: "tool_completed",
            observed_at: utc_now_rfc3339(),
            trace_id: trace_id.into(),
            intent_id: intent_id.into(),
            session_id,
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct ActionOutcomeQueuedPayload {
    pub kind: &'static str,
    pub observed_at: String,
    pub trace_id: String,
    pub intent_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

impl ActionOutcomeQueuedPayload {
    pub fn new(
        trace_id: impl Into<String>,
        session_id: Option<String>,
        intent_id: impl Into<String>,
    ) -> Self {
        Self {
            kind: "tool_queued",
            observed_at: utc_now_rfc3339(),
            trace_id: trace_id.into(),
            intent_id: intent_id.into(),
            session_id,
        }
    }
}

#[derive(Clone, Debug)]
enum PendingActionOutcome {
    Dispatched {
        intent_id: String,
    },
    Blocked {
        intent_id: String,
        blocked_reason: String,
    },
    Queued {
        intent_id: String,
    },
    Completed {
        intent_id: String,
    },
}

#[derive(Clone)]
pub struct SessionEventCoordinator {
    sink: Arc<dyn UxEventSink>,
    voice_correlation: Arc<Mutex<HashMap<String, String>>>,
    pending_action_outcomes: Arc<Mutex<HashMap<String, Vec<PendingActionOutcome>>>>,
}

impl SessionEventCoordinator {
    pub fn new(sink: Arc<dyn UxEventSink>) -> Self {
        Self {
            sink,
            voice_correlation: Arc::new(Mutex::new(HashMap::new())),
            pending_action_outcomes: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn register_voice_trace(&self, trace_id: impl Into<String>, session_id: impl Into<String>) {
        self.voice_correlation
            .lock()
            .insert(trace_id.into(), session_id.into());
    }

    fn correlated_session_id(&self, trace_id: &str) -> Option<String> {
        self.voice_correlation.lock().get(trace_id).cloned()
    }

    pub fn has_voice_correlation(&self, trace_id: &str) -> bool {
        self.correlated_session_id(trace_id).is_some()
    }

    pub fn emit_voice_session_begin(
        &self,
        session_id: impl Into<String>,
        channel: impl Into<String>,
        ptt_start_ms: u64,
    ) {
        let payload = VoiceSessionBeginPayload::new(session_id, channel, ptt_start_ms);
        self.sink.emit_ux_event(
            VOICE_SESSION_CHANNEL,
            serde_json::to_value(payload).unwrap(),
        );
    }

    pub fn emit_voice_session_partial(
        &self,
        session_id: impl Into<String>,
        text: impl Into<String>,
    ) {
        let payload = VoiceSessionRecognitionPartialPayload::new(session_id, text);
        self.sink.emit_ux_event(
            VOICE_SESSION_CHANNEL,
            serde_json::to_value(payload).unwrap(),
        );
    }

    pub fn emit_voice_session_final(
        &self,
        session_id: impl Into<String>,
        raw_transcript: impl Into<String>,
        recipient_class: impl Into<String>,
        intent_id: Option<String>,
        trace_id: Option<String>,
    ) {
        let payload = VoiceSessionRecognitionFinalPayload::new(
            session_id,
            raw_transcript,
            recipient_class,
            intent_id,
            trace_id,
        );
        self.sink.emit_ux_event(
            VOICE_SESSION_CHANNEL,
            serde_json::to_value(payload).unwrap(),
        );
    }

    pub fn emit_voice_session_fallback(
        &self,
        session_id: impl Into<String>,
        recipient_class: impl Into<String>,
        reason: impl Into<String>,
    ) {
        let payload = VoiceSessionFallbackPayload::new(session_id, recipient_class, reason);
        self.sink.emit_ux_event(
            VOICE_SESSION_CHANNEL,
            serde_json::to_value(payload).unwrap(),
        );
    }

    pub fn emit_voice_session_ambiguous(
        &self,
        session_id: impl Into<String>,
        recipient_class: impl Into<String>,
        candidates: Vec<String>,
    ) {
        let payload =
            VoiceSessionAmbiguousRecipientPayload::new(session_id, recipient_class, candidates);
        self.sink.emit_ux_event(
            VOICE_SESSION_CHANNEL,
            serde_json::to_value(payload).unwrap(),
        );
    }

    pub fn emit_voice_session_end(&self, payload: VoiceSessionEndPayload) {
        self.sink.emit_ux_event(
            VOICE_SESSION_CHANNEL,
            serde_json::to_value(payload).unwrap(),
        );
    }

    pub fn queue_action_dispatched(&self, trace_id: &str, intent_id: &str) {
        self.pending_action_outcomes
            .lock()
            .entry(trace_id.to_string())
            .or_default()
            .push(PendingActionOutcome::Dispatched {
                intent_id: intent_id.to_string(),
            });
    }

    pub fn queue_action_blocked(&self, trace_id: &str, intent_id: &str, blocked_reason: &str) {
        self.pending_action_outcomes
            .lock()
            .entry(trace_id.to_string())
            .or_default()
            .push(PendingActionOutcome::Blocked {
                intent_id: intent_id.to_string(),
                blocked_reason: blocked_reason.to_string(),
            });
    }

    pub fn queue_action_queued(&self, trace_id: &str, intent_id: &str) {
        self.pending_action_outcomes
            .lock()
            .entry(trace_id.to_string())
            .or_default()
            .push(PendingActionOutcome::Queued {
                intent_id: intent_id.to_string(),
            });
    }

    pub fn queue_action_completed(&self, trace_id: &str, intent_id: &str) {
        self.pending_action_outcomes
            .lock()
            .entry(trace_id.to_string())
            .or_default()
            .push(PendingActionOutcome::Completed {
                intent_id: intent_id.to_string(),
            });
    }

    pub fn emit_action_completed(&self, trace_id: &str, intent_id: &str) {
        self.queue_action_completed(trace_id, intent_id);
        self.flush_action_outcomes(trace_id);
    }

    pub fn flush_action_outcomes(&self, trace_id: &str) {
        let session_id = self.correlated_session_id(trace_id);
        let Some(events) = self.pending_action_outcomes.lock().remove(trace_id) else {
            return;
        };

        for event in events {
            match event {
                PendingActionOutcome::Dispatched { intent_id } => {
                    self.sink.emit_ux_event(
                        ACTION_OUTCOME_CHANNEL,
                        serde_json::to_value(ActionOutcomeDispatchedPayload::new(
                            trace_id,
                            session_id.clone(),
                            intent_id,
                        ))
                        .unwrap(),
                    );
                }
                PendingActionOutcome::Blocked {
                    intent_id,
                    blocked_reason,
                } => {
                    self.sink.emit_ux_event(
                        ACTION_OUTCOME_CHANNEL,
                        serde_json::to_value(ActionOutcomeBlockedPayload::new(
                            trace_id,
                            session_id.clone(),
                            intent_id,
                            blocked_reason,
                        ))
                        .unwrap(),
                    );
                }
                PendingActionOutcome::Queued { intent_id } => {
                    self.sink.emit_ux_event(
                        ACTION_OUTCOME_CHANNEL,
                        serde_json::to_value(ActionOutcomeQueuedPayload::new(
                            trace_id,
                            session_id.clone(),
                            intent_id,
                        ))
                        .unwrap(),
                    );
                }
                PendingActionOutcome::Completed { intent_id } => {
                    self.sink.emit_ux_event(
                        ACTION_OUTCOME_CHANNEL,
                        serde_json::to_value(ActionOutcomeCompletedPayload::new(
                            trace_id,
                            session_id.clone(),
                            intent_id,
                        ))
                        .unwrap(),
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ux_events::CollectingEventSink;

    #[test]
    fn voice_session_recognition_final_serializes_trace_id_when_present() {
        let payload = VoiceSessionRecognitionFinalPayload::new(
            "sess-1",
            "request landing",
            "ATC",
            Some("COMMS.REQUEST_LANDING".to_string()),
            Some("trace-1".to_string()),
        );

        let value = serde_json::to_value(&payload).unwrap();
        assert_eq!(value["kind"], "recognition_final");
        assert_eq!(value["session_id"], "sess-1");
        assert_eq!(value["trace_id"], "trace-1");
    }

    #[test]
    fn flushes_traced_action_outcomes_without_voice_correlation() {
        let sink = Arc::new(CollectingEventSink::new());
        let coordinator = SessionEventCoordinator::new(sink.clone());

        coordinator.queue_action_dispatched("trace-external", "COMMS.TEST");
        coordinator.emit_action_completed("trace-external", "COMMS.TEST");

        let events: Vec<_> = sink
            .events()
            .into_iter()
            .filter(|(channel, _)| channel == ACTION_OUTCOME_CHANNEL)
            .collect();

        assert_eq!(events.len(), 2);
        assert_eq!(events[0].1["kind"], "tool_dispatched");
        assert_eq!(events[0].1["trace_id"], "trace-external");
        assert!(events[0].1.get("session_id").is_none());
        assert_eq!(events[1].1["kind"], "tool_completed");
        assert!(events[1].1.get("session_id").is_none());
    }

    #[test]
    fn flushes_queued_action_outcomes_when_voice_trace_registered() {
        let sink = Arc::new(CollectingEventSink::new());
        let coordinator = SessionEventCoordinator::new(sink.clone());

        coordinator.register_voice_trace("trace-1", "sess-1");
        coordinator.queue_action_dispatched("trace-1", "COMMS.TEST");
        coordinator.queue_action_blocked("trace-1", "COMMS.TEST", "NOT_READY");
        coordinator.flush_action_outcomes("trace-1");

        let events = sink.events();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].0, ACTION_OUTCOME_CHANNEL);
        assert_eq!(events[0].1["kind"], "tool_dispatched");
        assert_eq!(events[0].1["session_id"], "sess-1");
        assert_eq!(events[1].1["kind"], "tool_blocked");
        assert_eq!(events[1].1["blocked_reason"], "NOT_READY");
    }
}
