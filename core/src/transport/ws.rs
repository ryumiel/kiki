use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tungstenite::{connect, Message};
use url::Url;
use uuid::Uuid;

use crate::contracts::{ToolRequest, ToolResponse, CONTRACT_VERSION};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEnvelope {
    Handshake { version: String, role: String },
    ToolRequest { payload: ToolRequest },
    ToolResponse { payload: ToolResponse },
    Health { timestamp: String },
    HealthAck { timestamp: String },
}

#[derive(Debug, Clone)]
pub struct HealthStatus {
    pub sent_at: String,
}

pub struct AgentClient {
    url: Url,
}

impl AgentClient {
    pub fn new(url: &str) -> Result<Self, url::ParseError> {
        Ok(Self { url: Url::parse(url)? })
    }

    pub fn connect_and_handshake(&self) -> Result<(), Box<dyn std::error::Error>> {
        let (mut socket, _) = connect(self.url.clone())?;
        let handshake = AgentEnvelope::Handshake {
            version: CONTRACT_VERSION.to_string(),
            role: "core".to_string(),
        };

        socket.write_message(Message::Text(serde_json::to_string(&handshake)?))?;
        Ok(())
    }

    pub fn send_health_check(&self) -> Result<HealthStatus, Box<dyn std::error::Error>> {
        let (mut socket, _) = connect(self.url.clone())?;
        let handshake = AgentEnvelope::Handshake {
            version: CONTRACT_VERSION.to_string(),
            role: "core".to_string(),
        };

        socket.write_message(Message::Text(serde_json::to_string(&handshake)?))?;

        let timestamp = now_timestamp();
        let health = AgentEnvelope::Health {
            timestamp: timestamp.clone(),
        };

        socket.write_message(Message::Text(serde_json::to_string(&health)?))?;
        Ok(HealthStatus { sent_at: timestamp })
    }

    pub fn build_tool_request(&self, intent: &str, context_id: &str) -> ToolRequest {
        ToolRequest {
            version: CONTRACT_VERSION.to_string(),
            intent: intent.to_string(),
            payload: None,
            context_id: context_id.to_string(),
            trace_id: Some(Uuid::new_v4().to_string()),
            timestamp: Some(now_timestamp()),
        }
    }
}

fn now_timestamp() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64().to_string())
        .unwrap_or_else(|_| "0".to_string())
}
