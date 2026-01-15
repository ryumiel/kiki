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
        _snapshot: &ContextSnapshot,
        request: contracts::ToolRequest,
    ) -> contracts::ToolResponse {
        let allowlisted = self.allowlist.contains(request.intent.as_str());

        contracts::ToolResponse {
            version: request.version,
            executed: false,
            blocked_reason: if allowlisted {
                Some("NOT_IMPLEMENTED".to_string())
            } else {
                Some("INTENT_NOT_ALLOWLISTED".to_string())
            },
            trace_id: request.trace_id,
            timestamp: request.timestamp,
        }
    }
}
