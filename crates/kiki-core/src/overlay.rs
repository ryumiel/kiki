use crate::contracts::{
    ChecklistStatus, OverlayPayload, OverlaySeverity, OverlayStatus, CONTRACT_VERSION,
};
use tokio::sync::broadcast;

pub struct Overlay {
    tx: Option<broadcast::Sender<OverlayPayload>>,
}

pub struct OverlayCard {
    recipient: String,
    intent: String,
    status: OverlayStatus,
    corrected_line: Option<String>,
    blocked_reason: Option<String>,
    trace_id: Option<String>,
}

impl Default for Overlay {
    fn default() -> Self {
        Self::new()
    }
}

impl Overlay {
    pub fn new() -> Self {
        Self { tx: None }
    }

    pub fn with_sender(tx: broadcast::Sender<OverlayPayload>) -> Self {
        Self { tx: Some(tx) }
    }

    pub fn render_card(&self, card: OverlayCard) {
        self.emit(card.into_payload());
    }

    pub fn render_subtitle(&self, text: &str, severity: OverlaySeverity, trace_id: Option<&str>) {
        self.emit(OverlayPayload::Subtitle {
            version: CONTRACT_VERSION.to_string(),
            text: text.to_string(),
            severity: Some(severity),
            trace_id: trace_id.map(str::to_string),
        });
    }

    pub fn render_checklist(
        &self,
        title: &str,
        status: ChecklistStatus,
        current_step: &str,
        next_step: Option<&str>,
        trace_id: Option<&str>,
    ) {
        self.emit(OverlayPayload::Checklist {
            version: CONTRACT_VERSION.to_string(),
            title: title.to_string(),
            status,
            current_step: current_step.to_string(),
            next_step: next_step.map(str::to_string),
            trace_id: trace_id.map(str::to_string),
        });
    }

    fn emit(&self, payload: OverlayPayload) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(payload);
        }
    }
}

impl OverlayCard {
    pub fn queued(recipient: &str, intent: &str) -> Self {
        Self {
            status: OverlayStatus::Queued,
            ..Self::executed(recipient, intent)
        }
    }

    pub fn executed(recipient: &str, intent: &str) -> Self {
        Self {
            recipient: recipient.to_string(),
            intent: intent.to_string(),
            status: OverlayStatus::Executed,
            corrected_line: None,
            blocked_reason: None,
            trace_id: None,
        }
    }

    pub fn blocked(recipient: &str, intent: &str, reason: &str) -> Self {
        Self {
            recipient: recipient.to_string(),
            intent: intent.to_string(),
            status: OverlayStatus::Blocked,
            corrected_line: None,
            blocked_reason: Some(reason.to_string()),
            trace_id: None,
        }
    }

    pub fn blocked_with_suggestions(
        recipient: &str,
        intent: &str,
        reason: &str,
        suggestions: Vec<String>,
    ) -> Self {
        let blocked_reason = if suggestions.is_empty() {
            reason.to_string()
        } else {
            format!("{}. Try: {}", reason, suggestions.join(", "))
        };

        Self {
            recipient: recipient.to_string(),
            intent: intent.to_string(),
            status: OverlayStatus::Blocked,
            corrected_line: None,
            blocked_reason: Some(blocked_reason),
            trace_id: None,
        }
    }

    pub fn with_corrected_line(mut self, line: &str) -> Self {
        self.corrected_line = Some(line.to_string());
        self
    }

    pub fn with_trace_id(mut self, trace_id: Option<&str>) -> Self {
        self.trace_id = trace_id.map(str::to_string);
        self
    }

    fn into_payload(self) -> OverlayPayload {
        OverlayPayload::CommsCard {
            version: CONTRACT_VERSION.to_string(),
            recipient: self.recipient,
            intent: self.intent,
            status: self.status,
            corrected_line: self.corrected_line,
            blocked_reason: self.blocked_reason,
            trace_id: self.trace_id,
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::sync::broadcast;

    use super::*;

    #[test]
    fn render_subtitle_includes_trace_id() {
        let (tx, mut rx) = broadcast::channel::<OverlayPayload>(4);
        let overlay = Overlay::with_sender(tx);

        overlay.render_subtitle("test subtitle", OverlaySeverity::Info, Some("abc"));

        let payload = rx.try_recv().expect("payload should have been emitted");
        match payload {
            OverlayPayload::Subtitle { trace_id, text, .. } => {
                assert_eq!(trace_id.as_deref(), Some("abc"));
                assert_eq!(text, "test subtitle");
            }
            other => panic!("expected Subtitle payload, got: {other:?}"),
        }
    }

    #[test]
    fn render_subtitle_none_trace_id_is_absent() {
        let (tx, mut rx) = broadcast::channel::<OverlayPayload>(4);
        let overlay = Overlay::with_sender(tx);

        overlay.render_subtitle("hello", OverlaySeverity::Warning, None);

        let payload = rx.try_recv().expect("payload should have been emitted");
        match payload {
            OverlayPayload::Subtitle { trace_id, .. } => {
                assert!(trace_id.is_none());
            }
            other => panic!("expected Subtitle payload, got: {other:?}"),
        }
    }
}
