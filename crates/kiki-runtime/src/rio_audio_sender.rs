//! Rio fallback channel for speech recognition.
//!
//! When Vosk local recognition fails or is unavailable, this module sends
//! buffered audio to Rio (port 8080) for cloud-based recognition
//! via xAI Grok. The result comes back asynchronously as a `tool_request`
//! on the Core's WebSocket port (7200).
//!
//! Design: fire-and-forget. Each fallback spawns a tokio task that connects,
//! sends audio, and disconnects. No persistent connection is maintained.

use futures_util::{SinkExt, StreamExt};
use kiki_dcs::transport::binary_audio::{encode, BinaryAudioFrame, MSG_TYPE_AUDIO_CAPTURE};
use kiki_speech::FallbackContext;
use std::sync::Arc;
use std::time::Duration;
use tokio::runtime::Handle;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

use crate::RuntimeError;

/// Default Rio WebSocket URL for audio fallback.
pub const DEFAULT_RIO_URL: &str = "ws://127.0.0.1:8080/";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
/// Use the existing connection and close budgets as the total headless
/// fallback budget, so backpressure cannot retain a send slot indefinitely.
pub(crate) const TRACKED_SEND_TIMEOUT: Duration = CONNECT_TIMEOUT.saturating_add(CLOSE_TIMEOUT);

/// Fire-and-forget sender that forwards audio to Rio
/// when local Vosk recognition fails or is unavailable.
///
/// Connection is lazy — no WebSocket connection is established until
/// `send_audio_for_recognition` is called.
pub struct RioAudioSender {
    rio_url: String,
    token: Option<Arc<str>>,
}

impl RioAudioSender {
    /// Create a new fallback sender targeting the given Rio URL.
    ///
    /// No connection is established at construction time.
    pub fn new(rio_url: String, token: Option<Arc<str>>) -> Self {
        log::debug!("[RioAudio] Created sender targeting {rio_url}");
        Self { rio_url, token }
    }

    /// Create a fallback sender using the default Rio URL with no auth token.
    pub fn default_url() -> Self {
        Self::new(DEFAULT_RIO_URL.to_string(), None)
    }

    /// Send buffered 24 kHz PCM16 audio to Rio for recognition.
    ///
    /// This is fire-and-forget: a tokio task is spawned to handle the connection
    /// and transmission. The caller is never blocked. If the connection or send
    /// fails, the error is logged but `Ok(())` is returned.
    ///
    /// Rio will process the audio and send the recognition result
    /// back via a `tool_request` on the Core's WebSocket port (7200).
    pub fn send_audio_for_recognition(
        &self,
        audio_24k: Vec<i16>,
        context: FallbackContext,
    ) -> Result<(), RuntimeError> {
        let connect_url =
            kiki_core::ipc_token::append_token_query(&self.rio_url, self.token.as_deref());
        let base_url = self.rio_url.clone();
        let sample_count = audio_24k.len();

        log::info!(
            "[RioAudio] Queuing audio for Rio: {} samples, {}",
            sample_count,
            context
        );

        let handle = Handle::try_current().map_err(|_| RuntimeError::MissingTokioRuntime)?;

        handle.spawn(async move {
            if let Err(e) = send_audio_task(&connect_url, &base_url, audio_24k, &context).await {
                log::warn!("[RioAudio] Failed to send audio to Rio: {e} ({})", context);
            }
        });

        Ok(())
    }

    /// The caller owns this socket future and can cancel it by dropping it.
    pub(crate) async fn send_tracked(
        &self,
        audio_24k: Vec<i16>,
        context: &FallbackContext,
    ) -> Result<(), RuntimeError> {
        let connect_url =
            kiki_core::ipc_token::append_token_query(&self.rio_url, self.token.as_deref());
        log::info!(
            "[RioAudio] Queuing audio for Rio: {} samples, {}",
            audio_24k.len(),
            context
        );
        send_audio_task(&connect_url, &self.rio_url, audio_24k, context).await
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
    connect_url: &str,
    base_url: &str,
    audio_24k: Vec<i16>,
    context: &FallbackContext,
) -> Result<(), RuntimeError> {
    let connect_result = tokio::time::timeout(CONNECT_TIMEOUT, connect_async(connect_url))
        .await
        .map_err(|_| {
            RuntimeError::RioAudio(format!("connection timeout after 5s to {base_url}"))
        })?;

    let (ws_stream, _) = connect_result
        .map_err(|_| RuntimeError::RioAudio(format!("WebSocket connect to {base_url} failed")))?;
    let (mut sink, _read) = ws_stream.split();

    let metadata = build_metadata_json(context);
    sink.send(Message::Text(metadata))
        .await
        .map_err(|error| RuntimeError::RioAudio(format!("failed to send metadata: {error}")))?;

    // Frame 1: audio data with is_final=false — triggers setup (updateChannelContext) on rio side
    let payload = pcm16_to_bytes(&audio_24k);
    let data_frame = BinaryAudioFrame {
        msg_type: MSG_TYPE_AUDIO_CAPTURE,
        sample_rate: 24000,
        is_final: false,
        payload,
    };
    sink.send(Message::Binary(encode(&data_frame)))
        .await
        .map_err(|error| {
            RuntimeError::RioAudio(format!("failed to send audio data frame: {error}"))
        })?;

    // Frame 2: empty sentinel with is_final=true — triggers teardown (commitAndRespond) on rio side
    let sentinel_frame = BinaryAudioFrame {
        msg_type: MSG_TYPE_AUDIO_CAPTURE,
        sample_rate: 24000,
        is_final: true,
        payload: vec![],
    };
    sink.send(Message::Binary(encode(&sentinel_frame)))
        .await
        .map_err(|error| {
            RuntimeError::RioAudio(format!("failed to send sentinel frame: {error}"))
        })?;

    let _ = tokio::time::timeout(CLOSE_TIMEOUT, sink.close()).await;

    log::info!(
        "[RioAudio] Audio sent successfully: {} samples to {} ({})",
        audio_24k.len(),
        base_url,
        context
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_dcs::transport::binary_audio::decode;
    use kiki_speech::RecipientClass;
    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_async;

    #[test]
    fn test_new_does_not_connect() {
        let sender = RioAudioSender::new("ws://127.0.0.1:9999".to_string(), None);
        assert_eq!(sender.rio_url, "ws://127.0.0.1:9999");
    }

    #[test]
    fn test_default_url() {
        let sender = RioAudioSender::default_url();
        assert_eq!(sender.rio_url, DEFAULT_RIO_URL);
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
            .as_chunks::<2>()
            .0
            .iter()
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

    #[test]
    fn test_send_audio_without_runtime_returns_error() {
        let sender = RioAudioSender::new("ws://127.0.0.1:1".to_string(), None);
        let ctx = FallbackContext {
            session_id: "no-runtime".to_string(),
            recipient_class: RecipientClass::ATC,
        };

        let result = sender.send_audio_for_recognition(vec![], ctx);
        assert!(matches!(result, Err(RuntimeError::MissingTokioRuntime)));
    }

    #[tokio::test]
    async fn test_send_audio_empty_does_not_panic() {
        let sender = RioAudioSender::new("ws://127.0.0.1:1".to_string(), None);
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
        let sender = RioAudioSender::new("ws://127.0.0.1:1".to_string(), None);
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
    async fn fallback_integration_rio_fallback_sender_constructs_without_connecting() {
        let sender = RioAudioSender::new("ws://127.0.0.1:19999".to_string(), None);
        let context = FallbackContext {
            session_id: "no-server".to_string(),
            recipient_class: RecipientClass::ATC,
        };

        let result = sender.send_audio_for_recognition(vec![0i16; 100], context);
        assert!(
            result.is_ok(),
            "fire-and-forget API should not fail on send"
        );

        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    #[tokio::test]
    async fn fallback_integration_rio_fallback_sender_sends_audio_to_mock_ws() {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("listener should bind");
        let addr = listener
            .local_addr()
            .expect("listener should have local addr");

        let server = tokio::spawn(async move {
            let (stream, _) = listener
                .accept()
                .await
                .expect("server should accept client");
            let mut ws = accept_async(stream)
                .await
                .expect("server should upgrade websocket");

            let metadata = ws
                .next()
                .await
                .expect("metadata frame should exist")
                .expect("metadata frame should be valid");
            let data_frame = ws
                .next()
                .await
                .expect("data frame should exist")
                .expect("data frame should be valid");
            let sentinel_frame = ws
                .next()
                .await
                .expect("sentinel frame should exist")
                .expect("sentinel frame should be valid");

            (metadata, data_frame, sentinel_frame)
        });

        let sender = RioAudioSender::new(format!("ws://{addr}"), None);
        let samples = vec![123i16, -456, 789, -1024];
        let expected_payload = pcm16_to_bytes(&samples);
        let context = FallbackContext {
            session_id: "fallback-session-1".to_string(),
            recipient_class: RecipientClass::Carrier,
        };

        sender
            .send_audio_for_recognition(samples, context)
            .expect("fire-and-forget send should return Ok");

        let (metadata_msg, data_msg, sentinel_msg) =
            tokio::time::timeout(std::time::Duration::from_secs(2), server)
                .await
                .expect("server should receive frames in time")
                .expect("server task should succeed");

        // Verify metadata text frame
        let metadata_json = metadata_msg
            .into_text()
            .expect("first frame should be metadata text");
        let parsed: serde_json::Value =
            serde_json::from_str(&metadata_json).expect("metadata must be valid JSON");
        assert_eq!(parsed["type"], "fallback_audio");
        assert_eq!(parsed["session_id"], "fallback-session-1");
        assert_eq!(parsed["recipient_class"], "Carrier");

        // Verify data frame (is_final=false, with audio payload)
        let data_binary = data_msg.into_data();
        let data = decode(&data_binary).expect("data frame should decode");
        assert_eq!(data.msg_type, MSG_TYPE_AUDIO_CAPTURE);
        assert_eq!(data.sample_rate, 24000);
        assert!(!data.is_final, "data frame should have is_final=false");
        assert_eq!(data.payload, expected_payload);

        // Verify sentinel frame (is_final=true, empty payload)
        let sentinel_binary = sentinel_msg.into_data();
        let sentinel = decode(&sentinel_binary).expect("sentinel frame should decode");
        assert_eq!(sentinel.msg_type, MSG_TYPE_AUDIO_CAPTURE);
        assert_eq!(sentinel.sample_rate, 24000);
        assert!(
            sentinel.is_final,
            "sentinel frame should have is_final=true"
        );
        assert!(
            sentinel.payload.is_empty(),
            "sentinel frame should have empty payload"
        );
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

    #[test]
    fn fallback_authenticated_request_has_root_path() {
        use tokio_tungstenite::tungstenite::{
            client::IntoClientRequest, handshake::client::generate_request,
        };
        let url =
            kiki_core::ipc_token::append_token_query(DEFAULT_RIO_URL, Some("fallback-test-token"));
        let (bytes, _) = generate_request(url.into_client_request().unwrap()).unwrap();
        let request = String::from_utf8(bytes).unwrap();
        assert!(
            request.starts_with("GET /?token=fallback-test-token HTTP/1.1\r\n"),
            "{request}"
        );
    }

    #[tokio::test]
    #[ignore = "requires Node and root npm ci; run explicitly with --ignored"]
    async fn fallback_authenticated_sender_reaches_real_rio_transport() {
        use std::process::Stdio;
        use tokio::io::{AsyncBufReadExt, BufReader};

        let rio = std::env::current_dir()
            .expect("test package directory")
            .join("../../rio");
        let mut child = tokio::process::Command::new("node")
            .args([
                "-r",
                "tsx/cjs",
                "-e",
                "require('./tests/fixtures/fallback-audio-server.ts')",
            ])
            .current_dir(rio)
            .env("CORE_BIND_ADDR", "127.0.0.1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .expect("Rio regression requires node and root npm ci");
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let ready = tokio::time::timeout(std::time::Duration::from_secs(15), async {
            while let Some(line) = lines.next_line().await.unwrap() {
                if let Some(json) = line.strip_prefix("KIKI_TEST ") {
                    let value: serde_json::Value = serde_json::from_str(json).unwrap();
                    if value["kind"] == "ready" {
                        return value;
                    }
                }
            }
            panic!("Rio fixture exited before listening");
        })
        .await
        .expect("Rio fixture must start in time");
        // Preserve the production default URL shape, changing only the port.
        let url =
            DEFAULT_RIO_URL.replace(":8080", &format!(":{}", ready["port"].as_u64().unwrap()));
        let sender = RioAudioSender::new(url, Some(Arc::from("fallback-test-token")));
        sender
            .send_audio_for_recognition(
                vec![123, -456, 789, -1024],
                FallbackContext {
                    session_id: "f14-fallback".into(),
                    recipient_class: RecipientClass::ATC,
                },
            )
            .unwrap();
        let (metadata, audio) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let mut metadata = None;
            let mut audio = None;
            while let Some(line) = lines.next_line().await.unwrap() {
                let Some(json) = line.strip_prefix("KIKI_TEST ") else {
                    continue;
                };
                let value: serde_json::Value = serde_json::from_str(json).unwrap();
                match value["kind"].as_str() {
                    Some("metadata") => metadata = Some(value["value"].clone()),
                    Some("audio") => audio = Some(value),
                    _ => {}
                }
                if metadata.is_some() && audio.is_some() {
                    break;
                }
            }
            (metadata.unwrap(), audio.unwrap())
        })
        .await
        .expect("authenticated production fallback must deliver its frames to Rio");
        assert_eq!(metadata["type"], "fallback_audio");
        assert_eq!(metadata["session_id"], "f14-fallback");
        assert_eq!(metadata["recipient_class"], "ATC");
        assert_eq!(audio["hex"], "7b0038fe150300fc");
        assert_eq!(audio["final"], true);
        assert_eq!(audio["context"]["is_fallback"], true);
        assert_eq!(audio["context"]["recipient_category"], "ATC");
        drop(child.stdin.take());
        let status = tokio::time::timeout(std::time::Duration::from_secs(5), child.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(status.success());
    }
}
