use std::net::TcpStream;
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{connect, Message, WebSocket};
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
    pub ack_at: Option<String>,
    pub round_trip_ms: Option<u128>,
}

pub struct AgentClient {
    url: Url,
}

impl AgentClient {
    pub fn new(url: &str) -> Result<Self, url::ParseError> {
        Ok(Self {
            url: Url::parse(url)?,
        })
    }

    pub fn connect_and_handshake(&self) -> Result<(), Box<dyn std::error::Error>> {
        let _socket = self.open_socket()?;
        Ok(())
    }

    pub fn send_health_check(&self) -> Result<HealthStatus, Box<dyn std::error::Error>> {
        let mut socket = self.open_socket()?;
        let sent_at = now_timestamp();
        let start = Instant::now();
        let health = AgentEnvelope::Health {
            timestamp: sent_at.clone(),
        };

        socket.send(Message::Text(serde_json::to_string(&health)?))?;
        let response = read_envelope(&mut socket)?;

        match response {
            AgentEnvelope::HealthAck { timestamp } => Ok(HealthStatus {
                sent_at,
                ack_at: Some(timestamp),
                round_trip_ms: Some(start.elapsed().as_millis()),
            }),
            _ => Err("Unexpected health response".into()),
        }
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

    fn open_socket(
        &self,
    ) -> Result<WebSocket<MaybeTlsStream<TcpStream>>, Box<dyn std::error::Error>> {
        let mut socket = self.connect_with_retry(3)?;
        let server_handshake = read_envelope(&mut socket)?;

        match server_handshake {
            AgentEnvelope::Handshake { version, role } => {
                if version != CONTRACT_VERSION {
                    return Err("Agent version mismatch".into());
                }
                if role != "agent" {
                    return Err("Unexpected agent role".into());
                }
            }
            _ => return Err("Expected handshake from agent".into()),
        }

        let handshake = AgentEnvelope::Handshake {
            version: CONTRACT_VERSION.to_string(),
            role: "core".to_string(),
        };
        socket.send(Message::Text(serde_json::to_string(&handshake)?))?;

        Ok(socket)
    }

    fn connect_with_retry(
        &self,
        attempts: u8,
    ) -> Result<WebSocket<MaybeTlsStream<TcpStream>>, Box<dyn std::error::Error>> {
        let mut last_error = None;

        for attempt in 0..attempts {
            match connect(self.url.clone()) {
                Ok((socket, _)) => return Ok(socket),
                Err(error) => {
                    last_error = Some(error);
                    if attempt + 1 < attempts {
                        sleep(Duration::from_millis(200));
                    }
                }
            }
        }

        Err(format!(
            "Failed to connect after {} attempts: {:?}",
            attempts, last_error
        )
        .into())
    }
}

fn read_envelope(
    socket: &mut WebSocket<MaybeTlsStream<TcpStream>>,
) -> Result<AgentEnvelope, Box<dyn std::error::Error>> {
    let message = socket.read_message()?;
    let text = match message {
        Message::Text(text) => text,
        _ => return Err("Unexpected websocket message".into()),
    };

    Ok(serde_json::from_str(&text)?)
}

fn now_timestamp() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64().to_string())
        .unwrap_or_else(|_| "0".to_string())
}
