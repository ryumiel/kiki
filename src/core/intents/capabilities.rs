use serde::{Deserialize, Serialize};

use crate::contracts;
use crate::core::intents::catalog::{IntentCatalog, RecipientClass, RoutingCategory};
use crate::core::tool_bridge::ToolBridge;
use crate::core::world_model::ToolValidationContext;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallabilityEntry {
    pub id: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipient_class: Option<RecipientClass>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routing_category: Option<RoutingCategory>,
    pub callable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cooldown_remaining_ms: Option<u64>,
}

pub fn resolve_capabilities(
    catalog: &IntentCatalog,
    validation_ctx: &ToolValidationContext,
    bridge: &ToolBridge,
    recipient_class_filter: Option<RecipientClass>,
) -> Vec<CallabilityEntry> {
    let mut entries = Vec::new();

    for class in catalog.loaded_classes() {
        if recipient_class_filter.is_some() && recipient_class_filter != Some(class) {
            continue;
        }

        for intent in catalog.intents_for_class(class) {
            let blocked_reason = bridge.blocked_reason_for_intent(validation_ctx, &intent.id);
            let kind = if intent.id.starts_with("JESTER.") {
                "jester"
            } else {
                "comms"
            };

            entries.push(CallabilityEntry {
                id: intent.id.clone(),
                kind: kind.to_string(),
                recipient_class: Some(class),
                routing_category: intent.routing_category,
                callable: blocked_reason.is_none(),
                blocked_reason,
                cooldown_remaining_ms: bridge.cooldown_remaining_ms(&intent.id),
            });
        }
    }

    if recipient_class_filter.is_none() {
        for id in contracts::CHECKLIST_INTENTS {
            let blocked_reason = bridge.blocked_reason_for_intent(validation_ctx, id);
            entries.push(CallabilityEntry {
                id: id.to_string(),
                kind: "checklist".to_string(),
                recipient_class: None,
                routing_category: None,
                callable: blocked_reason.is_none(),
                blocked_reason,
                cooldown_remaining_ms: bridge.cooldown_remaining_ms(id),
            });
        }

        for id in contracts::SYSTEM_INTENTS {
            let blocked_reason = bridge.blocked_reason_for_intent(validation_ctx, id);
            entries.push(CallabilityEntry {
                id: id.to_string(),
                kind: "system".to_string(),
                recipient_class: None,
                routing_category: None,
                callable: blocked_reason.is_none(),
                blocked_reason,
                cooldown_remaining_ms: bridge.cooldown_remaining_ms(id),
            });
        }
    }

    entries.sort_by(|a, b| a.id.cmp(&b.id));
    entries
}