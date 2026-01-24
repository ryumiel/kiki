mod correlation;

pub use correlation::{
    ConversationEntry, Direction, MessageCorrelator, PendingRequest, ResponsePattern,
};

use crate::dcs_lua::protocol::MessagePayload;

#[derive(Debug, Clone)]
pub struct InterceptedMessage {
    pub text: String,
    pub sender: Option<String>,
    pub recipient: Option<String>,
    pub timestamp: f64,
    pub message_type: MessageType,
    pub frequency_hz: Option<u64>,
    pub correlation_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageType {
    Radio,
    Text,
    Notification,
}

impl From<MessagePayload> for InterceptedMessage {
    fn from(payload: MessagePayload) -> Self {
        let message_type = match payload.message_type.as_deref() {
            Some("text") => MessageType::Text,
            Some("notification") => MessageType::Notification,
            _ => MessageType::Radio,
        };

        Self {
            text: payload.text,
            sender: payload.sender,
            recipient: payload.recipient,
            timestamp: payload.timestamp.unwrap_or(0.0),
            message_type,
            frequency_hz: payload.frequency_hz,
            correlation_id: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn convert_message_payload() {
        let payload = MessagePayload {
            text: "Test message".to_string(),
            sender: Some("ATC".to_string()),
            recipient: None,
            timestamp: Some(100.0),
            message_type: Some("radio".to_string()),
            frequency_hz: Some(251_000_000),
        };

        let msg: InterceptedMessage = payload.into();
        assert_eq!(msg.text, "Test message");
        assert_eq!(msg.sender.as_deref(), Some("ATC"));
        assert_eq!(msg.message_type, MessageType::Radio);
    }
}
