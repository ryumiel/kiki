//! Agent Service fallback channel for speech recognition.
//!
//! When Vosk local recognition fails or is unavailable, this module sends
//! buffered audio to the Agent Service (port 8080) for cloud-based recognition
//! via xAI Grok. The result comes back asynchronously as a `tool_request`
//! on the Core's WebSocket port (7200).
//!
//! Design: fire-and-forget. Each fallback spawns a tokio task that connects,
//! sends audio, and disconnects. No persistent connection is maintained.

use crate::adapters::transport::binary_audio::{
    encode, BinaryAudioFrame, MSG_TYPE_AUDIO_CAPTURE,
};
use crate::core::speech::RecipientClass;
use futures_util::{SinkExt, StreamExt};
use std::fmt;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

/// Default Agent Service WebSocket URL for audio fallback.
pub const DEFAULT_AGENT_URL: &str = "ws://127.0.0.1:8080";

/// Context metadata sent alongside fallback audio.
#[derive(Debug, Clone)]
pub struct FallbackContext {
    /// Unique session identifier for correlating the response.
    pub session_id: String,
    /// Recipient class for intent routing on the Agent side.
    pub recipient_class: RecipientClass,
}

impl fmt::Display for FallbackContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "FallbackContext(session={}, recipient={})",
            self.session_id, self.recipient_class
        )
    }
}

/// Fire-and-forget sender that forwards audio to the Agent Service
/// when local Vosk recognition fails or is unavailable.
///
/// Connection is lazy — no WebSocket connection is established until
/// `send_audio_for_recognition` is called.
pub struct AgentFallbackSender {
    agent_url: String,
}

impl AgentFallbackSender {
    /// Create a new fallback sender targeting the given Agent Service URL.
    ///
    /// No connection is established at construction time.
    pub fn new(agent_url: String) -> Self {
        log::debug!("[Fallback] Created sender targeting {agent_url}");
        Self { agent_url }
    }

    /// Create a fallback sender using the default Agent Service URL.
    pub fn default_url() -> Self {
        Self::new(DEFAULT_AGENT_URL.to_string())
    }

    /// Send buffered 24 kHz PCM16 audio to the Agent Service for recognition.
    ///
    /// This is fire-and-forget: a tokio task is spawned to handle the connection
    /// and transmission. The caller is never blocked. If the connection or send
    /// fails, the error is logged but `Ok(())` is returned.
    ///
    /// The Agent Service will process the audio and send the recognition result
    /// back via a `tool_request` on the Core's WebSocket port (7200).
    pub fn send_audio_for_recognition(
        &self,
        audio_24k: Vec<i16>,
        context: FallbackContext,
    ) -> Result<(), String> {
        let url = self.agent_url.clone();
        let sample_count = audio_24k.len();

        log::info!(
            "[Fallback] Queuing audio for Agent Service: {} samples, {}",
            sample_count,
            context
        );

        tokio::spawn(async move {
            if let Err(e) = send_audio_task(&url, audio_24k, &context).await {
                log::warn!(
                    "[Fallback] Failed to send audio to Agent Service: {e} ({})",
                    context
                );
            }
        });

        Ok(())
    }
}

fn pcm16_to_bytes(samples: &[i16]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

fn build_metadata_json(context: &FallbackContext) -> String {
    format!(
        r#"{{"type":"fallback_audio","session_id":"{}","recipient_class":"{}"}}"#,
        context.session_id, context.recipient_class
    )
}

async fn send_audio_task(
    url: &str,
    audio_24k: Vec<i16>,
    context: &FallbackContext,
) -> Result<(), String> {
    let connect_result =
        tokio::time::timeout(std::time::Duration::from_secs(5), connect_async(url))
            .await
            .map_err(|_| format!("connection timeout after 5s to {url}"))?;

    let (ws_stream, _) = connect_result.map_err(|e| format!("WebSocket connect failed: {e}"))?;
    let (mut sink, _read) = ws_stream.split();

    let metadata = build_metadata_json(context);
    sink.send(Message::Text(metadata))
        .await
        .map_err(|e| format!("failed to send metadata: {e}"))?;

    let payload = pcm16_to_bytes(&audio_24k);
    let frame = BinaryAudioFrame {
        msg_type: MSG_TYPE_AUDIO_CAPTURE,
        sample_rate: 24000,
        is_final: true,
        payload,
    };
    let encoded = encode(&frame);

    sink.send(Message::Binary(encoded))
        .await
        .map_err(|e| format!("failed to send audio frame: {e}"))?;

    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), sink.close()).await;

    log::info!(
        "[Fallback] Audio sent successfully: {} samples to {} ({})",
        audio_24k.len(),
        url,
        context
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::transport::binary_audio::decode;
    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_async;

    #[test]
    fn test_new_does_not_connect() {
        let sender = AgentFallbackSender::new("ws://127.0.0.1:9999".to_string());
        assert_eq!(sender.agent_url, "ws://127.0.0.1:9999");
    }

    #[test]
    fn test_default_url() {
        let sender = AgentFallbackSender::default_url();
        assert_eq!(sender.agent_url, DEFAULT_AGENT_URL);
    }

    #[test]
    fn test_fallback_context_display() {
        let ctx = FallbackContext {
            session_id: "sess-123".to_string(),
            recipient_class: RecipientClass::ATC,
        };
        let display = format!("{ctx}");
        assert!(display.contains("sess-123"));
        assert!(display.contains("ATC"));
    }

    #[test]
    fn test_pcm16_to_bytes_empty() {
        let bytes = pcm16_to_bytes(&[]);
        assert!(bytes.is_empty());
    }

    #[test]
    fn test_pcm16_to_bytes_roundtrip() {
        let samples: Vec<i16> = vec![i16::MIN, 0, i16::MAX, 42, -42];
        let bytes = pcm16_to_bytes(&samples);
        assert_eq!(bytes.len(), samples.len() * 2);

        let recovered: Vec<i16> = bytes
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .collect();
        assert_eq!(recovered, samples);
    }

    #[test]
    fn test_build_metadata_json() {
        let ctx = FallbackContext {
            session_id: "test-session-42".to_string(),
            recipient_class: RecipientClass::Tanker,
        };
        let json = build_metadata_json(&ctx);
        let parsed: serde_json::Value =
            serde_json::from_str(&json).expect("metadata should be valid JSON");

        assert_eq!(parsed["type"], "fallback_audio");
        assert_eq!(parsed["session_id"], "test-session-42");
        assert_eq!(parsed["recipient_class"], "Tanker");
    }

    #[tokio::test]
    async fn test_send_audio_empty_does_not_panic() {
        let sender = AgentFallbackSender::new("ws://127.0.0.1:1".to_string());
        let ctx = FallbackContext {
            session_id: "test".to_string(),
            recipient_class: RecipientClass::ATC,
        };

        let result = sender.send_audio_for_recognition(vec![], ctx);
        assert!(result.is_ok(), "fire-and-forget should always return Ok");

        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    #[tokio::test]
    async fn test_send_audio_with_samples_does_not_panic() {
        let sender = AgentFallbackSender::new("ws://127.0.0.1:1".to_string());
        let ctx = FallbackContext {
            session_id: "test-with-audio".to_string(),
            recipient_class: RecipientClass::Carrier,
        };

        let audio: Vec<i16> = vec![0i16; 24000];
        let result = sender.send_audio_for_recognition(audio, ctx);
        assert!(result.is_ok(), "fire-and-forget should always return Ok");

        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    #[tokio::test]
    async fn fallback_integration_agent_fallback_sender_constructs_without_connecting() {
        let sender = AgentFallbackSender::new("ws://127.0.0.1:19999".to_string());
        let context = FallbackContext {
            session_id: "no-server".to_string(),
            recipient_class: RecipientClass::ATC,
        };

        let result = sender.send_audio_for_recognition(vec![0i16; 100], context);
        assert!(result.is_ok(), "fire-and-forget API should not fail on send");

        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    #[tokio::test]
    async fn fallback_integration_agent_fallback_sender_sends_audio_to_mock_ws() {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("listener should bind");
        let addr = listener.local_addr().expect("listener should have local addr");

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("server should accept client");
            let mut ws = accept_async(stream)
                .await
                .expect("server should upgrade websocket");

            let metadata = ws
                .next()
                .await
                .expect("metadata frame should exist")
                .expect("metadata frame should be valid");
            let audio = ws
                .next()
                .await
                .expect("audio frame should exist")
                .expect("audio frame should be valid");

            (metadata, audio)
        });

        let sender = AgentFallbackSender::new(format!("ws://{addr}"));
        let samples = vec![123i16, -456, 789, -1024];
        let expected_payload = pcm16_to_bytes(&samples);
        let context = FallbackContext {
            session_id: "fallback-session-1".to_string(),
            recipient_class: RecipientClass::Carrier,
        };

        sender
            .send_audio_for_recognition(samples, context)
            .expect("fire-and-forget send should return Ok");

        let (metadata_msg, audio_msg) = tokio::time::timeout(std::time::Duration::from_secs(2), server)
            .await
            .expect("server should receive frames in time")
            .expect("server task should succeed");

        let metadata_json = metadata_msg
            .into_text()
            .expect("first frame should be metadata text");
        let parsed: serde_json::Value =
            serde_json::from_str(&metadata_json).expect("metadata must be valid JSON");
        assert_eq!(parsed["type"], "fallback_audio");
        assert_eq!(parsed["session_id"], "fallback-session-1");
        assert_eq!(parsed["recipient_class"], "Carrier");

        let binary = audio_msg.into_data();
        let frame = decode(&binary).expect("audio frame should decode");
        assert_eq!(frame.msg_type, MSG_TYPE_AUDIO_CAPTURE);
        assert_eq!(frame.sample_rate, 24000);
        assert!(frame.is_final);
        assert_eq!(frame.payload, expected_payload);
    }

    #[test]
    fn test_binary_frame_encoding_uses_correct_format() {
        let samples: Vec<i16> = vec![100, -200, 300];
        let payload = pcm16_to_bytes(&samples);

        let frame = BinaryAudioFrame {
            msg_type: MSG_TYPE_AUDIO_CAPTURE,
            sample_rate: 24000,
            is_final: true,
            payload: payload.clone(),
        };

        let encoded = encode(&frame);

        assert_eq!(encoded.len(), 6 + payload.len());
        assert_eq!(encoded[0], 0x02);
        assert_eq!(&encoded[1..5], &24000u32.to_le_bytes());
        assert_eq!(encoded[5], 0x01);
        assert_eq!(&encoded[6..], &payload);
    }
}
