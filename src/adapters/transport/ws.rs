use std::net::TcpStream;
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{connect, Message, WebSocket};
use url::Url;
use uuid::Uuid;

use crate::contracts::{
    OverlayPayload, ToolRequest, ToolResponse, ToolSchemaValidator, CONTRACT_VERSION,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEnvelope {
    Handshake {
        version: String,
        role: String,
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

    pub fn open_session(&self) -> Result<AgentSession, Box<dyn std::error::Error>> {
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
    ) -> Result<(ToolResponse, LatencyReport), Box<dyn std::error::Error>> {
        let mut session = self.open_session()?;
        let request = self.build_tool_request(intent, context_id);
        if let Err(errors) = self.validator.validate_request_struct(&request) {
            return Err(format!("Tool request schema errors: {}", errors.join(", ")).into());
        }

        let start = Instant::now();
        session.send_envelope(AgentEnvelope::ToolRequest { payload: request })?;
        let response = session.read_envelope()?;

        match response {
            AgentEnvelope::ToolResponse { payload } => {
                if let Err(errors) = session.validator.validate_response_struct(&payload) {
                    return Err(
                        format!("Tool response schema errors: {}", errors.join(", ")).into(),
                    );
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
            _ => Err("Unexpected tool response".into()),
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
        write_envelope(&mut socket, &handshake)?;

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

impl AgentSession {
    pub fn send_transcript(&mut self, text: &str) -> Result<(), Box<dyn std::error::Error>> {
        let payload = AgentEnvelope::Transcript {
            text: Some(text.to_string()),
            speaker: None,
            is_final: None,
        };
        self.send_envelope(payload)
    }

    pub fn receive_tool_request(&mut self) -> Result<ToolRequest, Box<dyn std::error::Error>> {
        match self.read_envelope()? {
            AgentEnvelope::ToolRequest { payload } => {
                if let Err(errors) = self.validator.validate_request_struct(&payload) {
                    return Err(format!("Tool request schema errors: {}", errors.join(", ")).into());
                }
                Ok(payload)
            }
            _ => Err("Expected tool request".into()),
        }
    }

    pub fn send_tool_response(
        &mut self,
        response: ToolResponse,
    ) -> Result<(), Box<dyn std::error::Error>> {
        if let Err(errors) = self.validator.validate_response_struct(&response) {
            return Err(format!("Tool response schema errors: {}", errors.join(", ")).into());
        }
        self.send_envelope(AgentEnvelope::ToolResponse { payload: response })
    }

    fn send_envelope(&mut self, envelope: AgentEnvelope) -> Result<(), Box<dyn std::error::Error>> {
        write_envelope(&mut self.socket, &envelope)
    }

    fn read_envelope(&mut self) -> Result<AgentEnvelope, Box<dyn std::error::Error>> {
        read_envelope(&mut self.socket)
    }
}

fn read_envelope(
    socket: &mut WebSocket<MaybeTlsStream<TcpStream>>,
) -> Result<AgentEnvelope, Box<dyn std::error::Error>> {
    let message = socket.read()?;
    let text = match message {
        Message::Text(text) => text,
        _ => return Err("Unexpected websocket message".into()),
    };

    Ok(serde_json::from_str(&text)?)
}

fn write_envelope(
    socket: &mut WebSocket<MaybeTlsStream<TcpStream>>,
    envelope: &AgentEnvelope,
) -> Result<(), Box<dyn std::error::Error>> {
    let payload = serde_json::to_string(envelope)?;
    socket.send(Message::Text(payload))?;
    Ok(())
}

fn now_timestamp() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64().to_string())
        .unwrap_or_else(|_| "0".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::transport::binary_audio::{
        decode, encode, BinaryAudioFrame, MSG_TYPE_AUDIO_DATA,
    };

    #[test]
    #[ignore = "Legacy JSON audio format — replaced by binary in Task 2"]
    fn test_audio_response_serialization() {
        let envelope = AgentEnvelope::AudioResponse {
            audio: "SGVsbG8gV29ybGQ=".to_string(),
            sample_rate: 24000,
            is_final: false,
            trace_id: Some("test-trace-id".to_string()),
        };

        let json = serde_json::to_string(&envelope).expect("Failed to serialize");
        let deserialized: AgentEnvelope =
            serde_json::from_str(&json).expect("Failed to deserialize");

        match deserialized {
            AgentEnvelope::AudioResponse {
                audio,
                sample_rate,
                is_final,
                trace_id,
            } => {
                assert_eq!(audio, "SGVsbG8gV29ybGQ=");
                assert_eq!(sample_rate, 24000);
                assert!(!is_final);
                assert_eq!(trace_id, Some("test-trace-id".to_string()));
            }
            _ => panic!("Expected AudioResponse variant"),
        }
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
    #[ignore = "Legacy JSON audio format — replaced by binary in Task 2"]
    fn test_audio_response_from_ts_json() {
        // Test deserialization of JSON sent by TypeScript with snake_case fields
        let ts_json =
            r#"{"type":"audio_response","audio":"SGVsbG8=","sample_rate":24000,"is_final":false}"#;
        let deserialized: AgentEnvelope =
            serde_json::from_str(ts_json).expect("Failed to deserialize TS JSON");

        match deserialized {
            AgentEnvelope::AudioResponse {
                audio,
                sample_rate,
                is_final,
                trace_id,
            } => {
                assert_eq!(audio, "SGVsbG8=");
                assert_eq!(sample_rate, 24000);
                assert!(!is_final);
                assert_eq!(trace_id, None);
            }
            _ => panic!("Expected AudioResponse variant"),
        }
    }

    #[test]
    fn test_transcript_from_ts_json() {
        // Test deserialization of transcript JSON with is_final field
        let ts_json =
            r#"{"type":"transcript","text":"Copy that","speaker":"Jarvis","is_final":true}"#;
        let deserialized: AgentEnvelope =
            serde_json::from_str(ts_json).expect("Failed to deserialize TS JSON");

        match deserialized {
            AgentEnvelope::Transcript {
                text,
                speaker,
                is_final,
            } => {
                assert_eq!(text, Some("Copy that".to_string()));
                assert_eq!(speaker, Some("Jarvis".to_string()));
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
        let ts_json = r#"{"type":"transcript","speaker":"jarvis","is_final":true}"#;
        let deserialized: AgentEnvelope =
            serde_json::from_str(ts_json).expect("Failed to deserialize TS JSON");

        match deserialized {
            AgentEnvelope::Transcript {
                text,
                speaker,
                is_final,
            } => {
                assert_eq!(text, None);
                assert_eq!(speaker, Some("jarvis".to_string()));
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
