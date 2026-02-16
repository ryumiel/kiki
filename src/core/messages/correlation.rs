use regex::Regex;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::InterceptedMessage;

#[derive(Debug, Clone)]
pub struct PendingRequest {
    pub id: String,
    pub intent_id: String,
    pub recipient: String,
    pub created_at: Instant,
    pub expected_patterns: Vec<ResponsePattern>,
}

#[derive(Debug, Clone)]
pub struct ResponsePattern {
    pub pattern: Regex,
    pub description: String,
}

impl ResponsePattern {
    pub fn new(pattern: &str, description: &str) -> Option<Self> {
        Regex::new(pattern).ok().map(|p| Self {
            pattern: p,
            description: description.to_string(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Direction {
    Outbound,
    Inbound,
}

#[derive(Debug, Clone)]
pub struct ConversationEntry {
    pub id: String,
    pub direction: Direction,
    pub text: String,
    pub sender: String,
    pub timestamp_sim: f64,
    pub correlation_id: Option<String>,
}

pub struct MessageCorrelator {
    pending_requests: Vec<PendingRequest>,
    conversation: Vec<ConversationEntry>,
    request_timeout: Duration,
}

impl Default for MessageCorrelator {
    fn default() -> Self {
        Self::new()
    }
}

impl MessageCorrelator {
    pub fn new() -> Self {
        Self {
            pending_requests: Vec::new(),
            conversation: Vec::new(),
            request_timeout: Duration::from_secs(60),
        }
    }

    pub fn track_outbound_request(
        &mut self,
        request_id: &str,
        intent_id: &str,
        recipient: &str,
        rendered_text: &str,
        patterns: Vec<ResponsePattern>,
    ) {
        self.pending_requests.push(PendingRequest {
            id: request_id.to_string(),
            intent_id: intent_id.to_string(),
            recipient: recipient.to_string(),
            created_at: Instant::now(),
            expected_patterns: patterns,
        });

        self.conversation.push(ConversationEntry {
            id: uuid::Uuid::new_v4().to_string(),
            direction: Direction::Outbound,
            text: rendered_text.to_string(),
            sender: "Player".to_string(),
            timestamp_sim: 0.0,
            correlation_id: Some(request_id.to_string()),
        });
    }

    pub fn correlate_message(&mut self, message: &mut InterceptedMessage) -> Option<String> {
        self.cleanup_expired();

        let sender = message.sender.as_deref().unwrap_or("");

        for request in &self.pending_requests {
            if sender
                .to_lowercase()
                .contains(&request.recipient.to_lowercase())
                || request
                    .recipient
                    .to_lowercase()
                    .contains(&sender.to_lowercase())
            {
                for pattern in &request.expected_patterns {
                    if pattern.pattern.is_match(&message.text) {
                        message.correlation_id = Some(request.id.clone());
                        return Some(request.id.clone());
                    }
                }

                message.correlation_id = Some(request.id.clone());
                return Some(request.id.clone());
            }
        }

        None
    }

    pub fn record_inbound(&mut self, message: &InterceptedMessage) {
        self.conversation.push(ConversationEntry {
            id: uuid::Uuid::new_v4().to_string(),
            direction: Direction::Inbound,
            text: message.text.clone(),
            sender: message
                .sender
                .clone()
                .unwrap_or_else(|| "Unknown".to_string()),
            timestamp_sim: message.timestamp,
            correlation_id: message.correlation_id.clone(),
        });
    }

    pub fn get_recent_conversation(&self, count: usize) -> Vec<&ConversationEntry> {
        self.conversation.iter().rev().take(count).collect()
    }

    pub fn complete_request(&mut self, request_id: &str) {
        self.pending_requests.retain(|r| r.id != request_id);
    }

    fn cleanup_expired(&mut self) {
        let now = Instant::now();
        self.pending_requests
            .retain(|r| now.duration_since(r.created_at) < self.request_timeout);
    }
}

#[allow(dead_code)]
pub fn get_response_patterns(intent_id: &str) -> Vec<ResponsePattern> {
    let patterns: HashMap<&str, Vec<(&str, &str)>> = [
        (
            "COMMS.TANKER_REQUEST_REFUEL",
            vec![
                (r"(?i)cleared to rejoin", "cleared to rejoin"),
                (r"(?i)negative", "negative response"),
                (r"(?i)stand by", "standby"),
            ],
        ),
        (
            "COMMS.TANKER_READY_PRECONTACT",
            vec![
                (r"(?i)cleared.*precontact", "cleared to precontact"),
                (r"(?i)hold your position", "hold position"),
            ],
        ),
        (
            "COMMS.BALL_CALL",
            vec![
                (r"(?i)roger ball", "roger ball"),
                (r"(?i)clara", "clara"),
                (r"(?i)wave off", "wave off"),
                (r"(?i)bolter", "bolter"),
            ],
        ),
        (
            "COMMS.ATC_REQUEST_LANDING",
            vec![
                (r"(?i)cleared to land", "cleared to land"),
                (r"(?i)hold short", "hold short"),
                (r"(?i)negative", "negative"),
            ],
        ),
        (
            "COMMS.AWACS_DECLARE",
            vec![
                (r"(?i)friendly", "friendly declaration"),
                (r"(?i)hostile", "hostile declaration"),
                (r"(?i)bogey", "bogey"),
            ],
        ),
        (
            "COMMS.AWACS_PICTURE",
            vec![
                (r"(?i)picture", "picture"),
                (r"(?i)group", "group info"),
                (r"(?i)bullseye", "bullseye reference"),
            ],
        ),
    ]
    .into_iter()
    .collect();

    patterns
        .get(intent_id)
        .map(|p| {
            p.iter()
                .filter_map(|(pat, desc)| ResponsePattern::new(pat, desc))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn correlate_by_sender() {
        let mut correlator = MessageCorrelator::new();

        correlator.track_outbound_request(
            "req_001",
            "COMMS.TANKER_REQUEST_REFUEL",
            "Texaco",
            "Texaco, Sniper 3-1, request refuel",
            vec![],
        );

        let mut message = InterceptedMessage {
            text: "Sniper 3-1, cleared to rejoin".to_string(),
            sender: Some("Texaco 1-1".to_string()),
            recipient: None,
            timestamp: 100.0,
            message_type: super::super::MessageType::Radio,
            frequency_hz: None,
            correlation_id: None,
        };

        let result = correlator.correlate_message(&mut message);
        assert_eq!(result, Some("req_001".to_string()));
        assert_eq!(message.correlation_id, Some("req_001".to_string()));
    }

    #[test]
    fn correlate_by_pattern() {
        let mut correlator = MessageCorrelator::new();

        let patterns = get_response_patterns("COMMS.BALL_CALL");
        correlator.track_outbound_request(
            "req_002",
            "COMMS.BALL_CALL",
            "Stennis",
            "Stennis, Sniper 3-1, ball",
            patterns,
        );

        let mut message = InterceptedMessage {
            text: "Roger ball, Sniper".to_string(),
            sender: Some("Stennis LSO".to_string()),
            recipient: None,
            timestamp: 100.0,
            message_type: super::super::MessageType::Radio,
            frequency_hz: None,
            correlation_id: None,
        };

        let result = correlator.correlate_message(&mut message);
        assert_eq!(result, Some("req_002".to_string()));
    }

    #[test]
    fn get_patterns_for_intent() {
        let patterns = get_response_patterns("COMMS.TANKER_REQUEST_REFUEL");
        assert!(!patterns.is_empty());
        assert!(patterns
            .iter()
            .any(|p| p.pattern.is_match("cleared to rejoin")));
    }
}
