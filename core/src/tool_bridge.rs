use std::collections::HashSet;

use crate::context::ContextSnapshot;
use crate::contracts;

pub struct ToolBridge {
    allowlist: HashSet<String>,
}

impl ToolBridge {
    pub fn new() -> Self {
        let mut allowlist = HashSet::new();

        for intent in contracts::COMMS_INTENTS {
            allowlist.insert(intent.to_string());
        }
        for intent in contracts::CHECKLIST_INTENTS {
            allowlist.insert(intent.to_string());
        }
        for intent in contracts::SYSTEM_INTENTS {
            allowlist.insert(intent.to_string());
        }

        Self { allowlist }
    }

    pub fn execute(
        &self,
        snapshot: &ContextSnapshot,
        request: contracts::ToolRequest,
    ) -> contracts::ToolResponse {
        let allowlisted = self.allowlist.contains(request.intent.as_str());

        let blocked_reason = if !allowlisted {
            Some("INTENT_NOT_ALLOWLISTED".to_string())
        } else if request.intent.starts_with("COMMS.") {
            self.evaluate_comms(snapshot, &request)
        } else {
            Some("NOT_IMPLEMENTED".to_string())
        };

        let executed = blocked_reason.is_none();

        contracts::ToolResponse {
            version: request.version,
            executed,
            blocked_reason,
            trace_id: request.trace_id,
            timestamp: request.timestamp,
        }
    }

    fn evaluate_comms(
        &self,
        snapshot: &ContextSnapshot,
        request: &contracts::ToolRequest,
    ) -> Option<String> {
        let radio_selected = snapshot
            .radio
            .as_ref()
            .map(|radio| radio.is_selected())
            .unwrap_or(false);

        if !radio_selected {
            return Some("RADIO_NOT_SELECTED".to_string());
        }

        if snapshot.phase_confidence < 0.4 {
            return Some("LOW_CONFIDENCE".to_string());
        }

        if let Some(payload) = request.payload.as_ref() {
            if let Some(missing) = payload
                .get("missingSlots")
                .and_then(|value| value.as_array())
            {
                if !missing.is_empty() {
                    return Some("MISSING_SLOTS".to_string());
                }
            }
        }

        None
    }
}
