use crate::contracts::{
    ChecklistStatus, OverlayPayload, OverlaySeverity, OverlayStatus, CONTRACT_VERSION,
};

pub struct Overlay;

pub struct OverlayCard {
    recipient: String,
    intent: String,
    status: OverlayStatus,
    corrected_line: Option<String>,
    blocked_reason: Option<String>,
    suggestions: Option<Vec<String>>,
}

impl Overlay {
    pub fn new() -> Self {
        Self
    }

    pub fn render_card(&self, card: OverlayCard) {
        self.emit(card.into_payload());
    }

    pub fn render_subtitle(&self, text: &str, severity: OverlaySeverity) {
        self.emit(OverlayPayload::Subtitle {
            version: CONTRACT_VERSION.to_string(),
            text: text.to_string(),
            severity: Some(severity),
            trace_id: None,
        });
    }

    pub fn render_checklist(
        &self,
        title: &str,
        status: ChecklistStatus,
        current_step: &str,
        next_step: Option<&str>,
    ) {
        self.emit(OverlayPayload::Checklist {
            version: CONTRACT_VERSION.to_string(),
            title: title.to_string(),
            status,
            current_step: current_step.to_string(),
            next_step: next_step.map(str::to_string),
            trace_id: None,
        });
    }

    fn emit(&self, payload: OverlayPayload) {
        if let Ok(json) = serde_json::to_string(&payload) {
            println!("OVERLAY {}", json);
        }
    }
}

impl OverlayCard {
    pub fn executed(recipient: &str, intent: &str) -> Self {
        Self {
            recipient: recipient.to_string(),
            intent: intent.to_string(),
            status: OverlayStatus::Executed,
            corrected_line: None,
            blocked_reason: None,
            suggestions: None,
        }
    }

    pub fn blocked(recipient: &str, intent: &str, reason: &str) -> Self {
        Self {
            recipient: recipient.to_string(),
            intent: intent.to_string(),
            status: OverlayStatus::Blocked,
            corrected_line: None,
            blocked_reason: Some(reason.to_string()),
            suggestions: None,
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
            suggestions: Some(suggestions),
        }
    }

    pub fn with_corrected_line(mut self, line: &str) -> Self {
        self.corrected_line = Some(line.to_string());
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
            suggestions: self.suggestions,
            trace_id: None,
        }
    }
}
