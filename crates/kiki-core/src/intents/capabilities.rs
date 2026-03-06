use serde::{Deserialize, Serialize};

use crate::routing::{RecipientClass, RoutingCategory};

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
