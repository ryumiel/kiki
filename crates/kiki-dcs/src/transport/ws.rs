use std::net::TcpStream;
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{connect, Message, WebSocket};
use url::Url;
use uuid::Uuid;

use kiki_core::contracts::{
    OverlayPayload, ToolRequest, ToolResponse, ToolSchemaValidator, CONTRACT_VERSION,
};
use kiki_core::intents::CallabilityEntry;

use crate::error::DcsError;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEnvelope {
    Handshake {
        version: String,
        role: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        capability_stream_v1: Option<bool>,
    },
    ToolRequest {
        payload: ToolRequest,
    },
    ToolResponse {
        payload: ToolResponse,
    },
    Transcript {
        #[serde(default)]
        text: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        speaker: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        is_final: Option<bool>,
    },
    AudioResponse {
        audio: String,
        sample_rate: u32,
        is_final: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        trace_id: Option<String>,
    },
    Health {
        timestamp: String,
    },
    HealthAck {
        timestamp: String,
    },
    Overlay {
        payload: OverlayPayload,
    },
    AgentStatus {
        state: String,
    },
    CapabilitySnapshot {
        seq: u64,
        digest: String,
        entries: Vec<CallabilityEntry>,
    },
    CapabilityDelta {
        seq: u64,
        digest: String,
        changed: Vec<CallabilityEntry>,
    },
    CapabilityRequest {
        reason: String,
    },
}

#[derive(Debug, Clone)]
pub struct LatencyReport {
    pub intent: String,
    pub trace_id: Option<String>,
    pub round_trip_ms: u128,
}

pub struct AgentClient {
    url: Url,
    validator: ToolSchemaValidator,
}

pub struct AgentSession {
    socket: WebSocket<MaybeTlsStream<TcpStream>>,
    validator: ToolSchemaValidator,
}

impl AgentClient {
    pub fn new(url: &str) -> Result<Self, url::ParseError> {
        Ok(Self {
            url: Url::parse(url)?,
            validator: ToolSchemaValidator::new(),
        })
    }

    pub fn open_session(&self) -> Result<AgentSession, DcsError> {
        let socket = self.open_socket()?;
        Ok(AgentSession {
            socket,
            validator: ToolSchemaValidator::new(),
        })
    }

    pub fn send_tool_request_with_latency(
        &self,
        intent: &str,
        context_id: &str,
    ) -> Result<(ToolResponse, LatencyReport), DcsError> {
        let mut session = self.open_session()?;
        let request = self.build_tool_request(intent, context_id);
        if let Err(errors) = self.validator.validate_request_struct(&request) {
            return Err(DcsError::SchemaValidation { errors });
        }

        let start = Instant::now();
        session.send_envelope(AgentEnvelope::ToolRequest { payload: request })?;
        let response = session.read_envelope()?;

        match response {
            AgentEnvelope::ToolResponse { payload } => {
                if let Err(errors) = session.validator.validate_response_struct(&payload) {
                    return Err(DcsError::SchemaValidation { errors });
                }
                let report = LatencyReport {
                    intent: intent.to_string(),
                    trace_id: payload.trace_id.clone(),
                    round_trip_ms: start.elapsed().as_millis(),
                };
                println!(
                    "IPC latency_ms={} intent={} trace_id={}",
                    report.round_trip_ms,
                    report.intent,
                    report.trace_id.as_deref().unwrap_or("none")
                );
                Ok((payload, report))
            }
            _ => Err(DcsError::UnexpectedMessage {
                expected: "tool_response",
            }),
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

    fn open_socket(&self) -> Result<WebSocket<MaybeTlsStream<TcpStream>>, DcsError> {
        let mut socket = self.connect_with_retry(3)?;
        let server_handshake = read_envelope(&mut socket)?;

        match server_handshake {
            AgentEnvelope::Handshake {
                version,
                role,
                capability_stream_v1: _,
            } => {
                if version != CONTRACT_VERSION {
                    return Err(DcsError::HandshakeVersionMismatch);
                }
                if role != "agent" {
                    return Err(DcsError::HandshakeRoleMismatch);
                }
            }
            _ => {
                return Err(DcsError::UnexpectedMessage {
                    expected: "handshake",
                })
            }
        }

        let handshake = AgentEnvelope::Handshake {
            version: CONTRACT_VERSION.to_string(),
            role: "core".to_string(),
            capability_stream_v1: Some(false),
        };
        write_envelope(&mut socket, &handshake)?;

        Ok(socket)
    }

    fn connect_with_retry(
        &self,
        attempts: u8,
    ) -> Result<WebSocket<MaybeTlsStream<TcpStream>>, DcsError> {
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

        match last_error {
            Some(err) => Err(DcsError::ConnectionFailed {
                attempts,
                source: Box::new(err),
            }),
            None => Err(DcsError::ConnectionFailed {
                attempts: 0,
                source: Box::new(tungstenite::Error::Io(std::io::Error::other(
                    "no connection attempts made",
                ))),
            }),
        }
    }
}

impl AgentSession {
    pub fn send_transcript(&mut self, text: &str) -> Result<(), DcsError> {
        let payload = AgentEnvelope::Transcript {
            text: Some(text.to_string()),
            speaker: None,
            is_final: None,
        };
        self.send_envelope(payload)
    }

    pub fn receive_tool_request(&mut self) -> Result<ToolRequest, DcsError> {
        match self.read_envelope()? {
            AgentEnvelope::ToolRequest { payload } => {
                if let Err(errors) = self.validator.validate_request_struct(&payload) {
                    return Err(DcsError::SchemaValidation { errors });
                }
                Ok(payload)
            }
            _ => Err(DcsError::UnexpectedMessage {
                expected: "tool_request",
            }),
        }
    }

    pub fn send_tool_response(&mut self, response: ToolResponse) -> Result<(), DcsError> {
        if let Err(errors) = self.validator.validate_response_struct(&response) {
            return Err(DcsError::SchemaValidation { errors });
        }
        self.send_envelope(AgentEnvelope::ToolResponse { payload: response })
    }

    fn send_envelope(&mut self, envelope: AgentEnvelope) -> Result<(), DcsError> {
        write_envelope(&mut self.socket, &envelope)
    }

    fn read_envelope(&mut self) -> Result<AgentEnvelope, DcsError> {
        read_envelope(&mut self.socket)
    }
}

fn read_envelope(
    socket: &mut WebSocket<MaybeTlsStream<TcpStream>>,
) -> Result<AgentEnvelope, DcsError> {
    let message = socket.read()?;
    let text = match message {
        Message::Text(text) => text,
        _ => {
            return Err(DcsError::UnexpectedMessage {
                expected: "text message",
            })
        }
    };

    Ok(serde_json::from_str(&text)?)
}

fn write_envelope(
    socket: &mut WebSocket<MaybeTlsStream<TcpStream>>,
    envelope: &AgentEnvelope,
) -> Result<(), DcsError> {
    let payload = serde_json::to_string(envelope)?;
    socket.send(Message::Text(payload))?;
    Ok(())
}

fn now_timestamp() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::binary_audio::{decode, encode, BinaryAudioFrame, MSG_TYPE_AUDIO_DATA};
    use kiki_core::routing::{RecipientClass, RoutingCategory};

    fn load_contract_schema(file: &str) -> serde_json::Value {
        let path = format!("{}/../../contracts/{}", env!("CARGO_MANIFEST_DIR"), file);
        let content =
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("Failed to read {path}: {e}"));
        serde_json::from_str(&content).unwrap_or_else(|e| panic!("Failed to parse {path}: {e}"))
    }

    #[test]
    fn test_capability_snapshot_matches_contract_schema() {
        let sub_schema = load_contract_schema("schemas/callability-entry.schema.json");
        let envelope_schema_val = load_contract_schema("capability-snapshot.schema.json");
        let compiled = jsonschema::JSONSchema::options()
            .with_document("urn:kiki:callability-entry".to_string(), sub_schema)
            .compile(&envelope_schema_val)
            .expect("Failed to compile schema");

        let envelope = AgentEnvelope::CapabilitySnapshot {
            seq: 1,
            digest: "abc123".to_string(),
            entries: vec![
                CallabilityEntry {
                    id: "COMMS.TANKER_REQUEST_REFUEL".to_string(),
                    kind: "comms".to_string(),
                    recipient_class: Some(RecipientClass::Tanker),
                    routing_category: Some(RoutingCategory::Tanker),
                    callable: true,
                    blocked_reason: None,
                    cooldown_remaining_ms: None,
                },
                CallabilityEntry {
                    id: "COMMS.WINGMAN_REJOIN".to_string(),
                    kind: "comms".to_string(),
                    recipient_class: None,
                    routing_category: None,
                    callable: false,
                    blocked_reason: Some("no_recipient".to_string()),
                    cooldown_remaining_ms: Some(5000),
                },
            ],
        };

        let value = serde_json::to_value(&envelope).expect("Failed to serialize");
        let result = compiled.validate(&value);
        if let Err(errors) = result {
            let msgs: Vec<String> = errors.map(|e| e.to_string()).collect();
            panic!("Schema validation failed: {}", msgs.join(", "));
        }
    }

    #[test]
    fn test_capability_delta_matches_contract_schema() {
        let sub_schema = load_contract_schema("schemas/callability-entry.schema.json");
        let envelope_schema_val = load_contract_schema("capability-delta.schema.json");
        let compiled = jsonschema::JSONSchema::options()
            .with_document("urn:kiki:callability-entry".to_string(), sub_schema)
            .compile(&envelope_schema_val)
            .expect("Failed to compile schema");

        let envelope = AgentEnvelope::CapabilityDelta {
            seq: 2,
            digest: "def456".to_string(),
            changed: vec![CallabilityEntry {
                id: "COMMS.ATC_REQUEST_LANDING".to_string(),
                kind: "comms".to_string(),
                recipient_class: Some(RecipientClass::ATC),
                routing_category: Some(RoutingCategory::Atc),
                callable: true,
                blocked_reason: None,
                cooldown_remaining_ms: None,
            }],
        };

        let value = serde_json::to_value(&envelope).expect("Failed to serialize");
        let result = compiled.validate(&value);
        if let Err(errors) = result {
            let msgs: Vec<String> = errors.map(|e| e.to_string()).collect();
            panic!("Schema validation failed: {}", msgs.join(", "));
        }
    }

    #[test]
    fn test_capability_request_matches_contract_schema() {
        let envelope_schema_val = load_contract_schema("capability-request.schema.json");
        let compiled = jsonschema::JSONSchema::options()
            .compile(&envelope_schema_val)
            .expect("Failed to compile schema");

        let envelope = AgentEnvelope::CapabilityRequest {
            reason: "session_start".to_string(),
        };

        let value = serde_json::to_value(&envelope).expect("Failed to serialize");
        let result = compiled.validate(&value);
        if let Err(errors) = result {
            let msgs: Vec<String> = errors.map(|e| e.to_string()).collect();
            panic!("Schema validation failed: {}", msgs.join(", "));
        }
    }

    #[test]
    fn test_capability_snapshot_rejects_invalid_seq() {
        let sub_schema = load_contract_schema("schemas/callability-entry.schema.json");
        let envelope_schema_val = load_contract_schema("capability-snapshot.schema.json");
        let compiled = jsonschema::JSONSchema::options()
            .with_document("urn:kiki:callability-entry".to_string(), sub_schema)
            .compile(&envelope_schema_val)
            .expect("Failed to compile schema");

        // seq: 0 violates minimum: 1
        let invalid = serde_json::json!({
            "type": "capability_snapshot",
            "seq": 0,
            "digest": "abc",
            "entries": []
        });
        assert!(
            compiled.validate(&invalid).is_err(),
            "seq: 0 should be rejected (minimum: 1)"
        );
    }

    #[test]
    fn test_capability_snapshot_rejects_invalid_kind() {
        let sub_schema = load_contract_schema("schemas/callability-entry.schema.json");
        let envelope_schema_val = load_contract_schema("capability-snapshot.schema.json");
        let compiled = jsonschema::JSONSchema::options()
            .with_document("urn:kiki:callability-entry".to_string(), sub_schema)
            .compile(&envelope_schema_val)
            .expect("Failed to compile schema");

        // kind: "unknown" is not in the enum
        let invalid = serde_json::json!({
            "type": "capability_snapshot",
            "seq": 1,
            "digest": "abc",
            "entries": [{
                "id": "test",
                "kind": "unknown",
                "callable": true
            }]
        });
        assert!(
            compiled.validate(&invalid).is_err(),
            "kind: 'unknown' should be rejected by enum constraint"
        );
    }

    #[test]
    fn test_capability_request_rejects_empty_reason() {
        let envelope_schema_val = load_contract_schema("capability-request.schema.json");
        let compiled = jsonschema::JSONSchema::options()
            .compile(&envelope_schema_val)
            .expect("Failed to compile schema");

        // empty reason violates minLength: 1
        let invalid = serde_json::json!({
            "type": "capability_request",
            "reason": ""
        });
        assert!(
            compiled.validate(&invalid).is_err(),
            "empty reason should be rejected (minLength: 1)"
        );
    }

    #[test]
    fn test_transcript_with_speaker_and_is_final() {
        let envelope = AgentEnvelope::Transcript {
            text: Some("Texaco, Viper 1, request refuel".to_string()),
            speaker: Some("pilot".to_string()),
            is_final: Some(true),
        };

        let json = serde_json::to_string(&envelope).expect("Failed to serialize");
        let deserialized: AgentEnvelope =
            serde_json::from_str(&json).expect("Failed to deserialize");

        match deserialized {
            AgentEnvelope::Transcript {
                text,
                speaker,
                is_final,
            } => {
                assert_eq!(text, Some("Texaco, Viper 1, request refuel".to_string()));
                assert_eq!(speaker, Some("pilot".to_string()));
                assert_eq!(is_final, Some(true));
            }
            _ => panic!("Expected Transcript variant"),
        }
    }

    #[test]
    fn test_transcript_without_optional_fields() {
        let envelope = AgentEnvelope::Transcript {
            text: Some("Simple transcript".to_string()),
            speaker: None,
            is_final: None,
        };

        let json = serde_json::to_string(&envelope).expect("Failed to serialize");
        let deserialized: AgentEnvelope =
            serde_json::from_str(&json).expect("Failed to deserialize");

        match deserialized {
            AgentEnvelope::Transcript {
                text,
                speaker,
                is_final,
            } => {
                assert_eq!(text, Some("Simple transcript".to_string()));
                assert_eq!(speaker, None);
                assert_eq!(is_final, None);
            }
            _ => panic!("Expected Transcript variant"),
        }
    }

    #[test]
    fn test_agent_status_serialization_roundtrip() {
        let envelope = AgentEnvelope::AgentStatus {
            state: "listening".to_string(),
        };

        let json = serde_json::to_string(&envelope).expect("Failed to serialize");
        let deserialized: AgentEnvelope =
            serde_json::from_str(&json).expect("Failed to deserialize");

        match deserialized {
            AgentEnvelope::AgentStatus { state } => {
                assert_eq!(state, "listening");
            }
            _ => panic!("Expected AgentStatus variant"),
        }
    }

    #[test]
    fn test_agent_status_all_states() {
        for state_str in &["idle", "listening", "processing", "responding"] {
            let envelope = AgentEnvelope::AgentStatus {
                state: state_str.to_string(),
            };

            let json = serde_json::to_string(&envelope).expect("Failed to serialize");
            let deserialized: AgentEnvelope =
                serde_json::from_str(&json).expect("Failed to deserialize");

            match deserialized {
                AgentEnvelope::AgentStatus { state } => {
                    assert_eq!(state, *state_str);
                }
                _ => panic!("Expected AgentStatus variant for state {}", state_str),
            }
        }
    }

    #[test]
    fn test_agent_status_json_format() {
        let envelope = AgentEnvelope::AgentStatus {
            state: "processing".to_string(),
        };

        let json = serde_json::to_string(&envelope).expect("Failed to serialize");
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed["type"], "agent_status");
        assert_eq!(parsed["state"], "processing");
    }

    #[test]
    fn test_agent_status_deserialization_from_raw_json() {
        let raw = r#"{"type":"agent_status","state":"responding"}"#;
        let deserialized: AgentEnvelope = serde_json::from_str(raw).expect("Failed to deserialize");

        match deserialized {
            AgentEnvelope::AgentStatus { state } => {
                assert_eq!(state, "responding");
            }
            _ => panic!("Expected AgentStatus variant"),
        }
    }

    #[test]
    fn test_transcript_from_ts_json() {
        // Test deserialization of transcript JSON with is_final field
        let ts_json =
            r#"{"type":"transcript","text":"Copy that","speaker":"Kiki","is_final":true}"#;
        let deserialized: AgentEnvelope =
            serde_json::from_str(ts_json).expect("Failed to deserialize TS JSON");

        match deserialized {
            AgentEnvelope::Transcript {
                text,
                speaker,
                is_final,
            } => {
                assert_eq!(text, Some("Copy that".to_string()));
                assert_eq!(speaker, Some("Kiki".to_string()));
                assert_eq!(is_final, Some(true));
            }
            _ => panic!("Expected Transcript variant"),
        }
    }

    #[test]
    fn test_transcript_from_ts_json_no_final() {
        // Test deserialization of transcript JSON without is_final field
        let ts_json = r#"{"type":"transcript","text":"Partial text","speaker":"Pilot"}"#;
        let deserialized: AgentEnvelope =
            serde_json::from_str(ts_json).expect("Failed to deserialize TS JSON");

        match deserialized {
            AgentEnvelope::Transcript {
                text,
                speaker,
                is_final,
            } => {
                assert_eq!(text, Some("Partial text".to_string()));
                assert_eq!(speaker, Some("Pilot".to_string()));
                assert_eq!(is_final, None);
            }
            _ => panic!("Expected Transcript variant"),
        }
    }

    #[test]
    fn test_transcript_from_ts_json_no_text() {
        // Test deserialization of final transcript with no text field (xAI done event)
        let ts_json = r#"{"type":"transcript","speaker":"kiki","is_final":true}"#;
        let deserialized: AgentEnvelope =
            serde_json::from_str(ts_json).expect("Failed to deserialize TS JSON");

        match deserialized {
            AgentEnvelope::Transcript {
                text,
                speaker,
                is_final,
            } => {
                assert_eq!(text, None);
                assert_eq!(speaker, Some("kiki".to_string()));
                assert_eq!(is_final, Some(true));
            }
            _ => panic!("Expected Transcript variant"),
        }
    }

    #[test]
    fn test_read_binary_audio_frame() {
        // Simulate a Message::Binary containing a valid audio_data frame
        // Wire format: [msg_type, sample_rate(4 LE), flags, payload...]
        let pcm_payload = vec![0x00, 0x80, 0xFF, 0x7F]; // i16::MIN, i16::MAX LE
        let frame = BinaryAudioFrame {
            msg_type: MSG_TYPE_AUDIO_DATA,
            sample_rate: 24000,
            is_final: false,
            payload: pcm_payload.clone(),
        };

        let binary_data = encode(&frame);

        // Parse binary data as if received from WS Message::Binary
        let decoded = decode(&binary_data).expect("should decode valid binary audio frame");

        assert_eq!(decoded.msg_type, MSG_TYPE_AUDIO_DATA);
        assert_eq!(decoded.sample_rate, 24000);
        assert!(!decoded.is_final);
        assert_eq!(decoded.payload, pcm_payload);

        // Verify PCM16 sample recovery
        let samples: Vec<i16> = decoded
            .payload
            .chunks_exact(2)
            .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        assert_eq!(samples, vec![i16::MIN, i16::MAX]);
    }
}
