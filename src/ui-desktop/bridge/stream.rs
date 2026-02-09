use crate::audio::capture::AudioCapture;
use crate::ptt::channel::PttChannelContext;
use futures_util::SinkExt;
use naval_aviation_core::context::ContextSnapshot;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::net::TcpStream;
use tokio::sync::Mutex as TokioMutex;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AudioMessage {
    pub audio_chunk: Vec<i16>,
    pub context: Option<ContextSnapshot>,
    pub ptt_channel: Option<PttChannelContext>,
    pub timestamp_ms: u64,
    #[serde(default)]
    pub is_last: bool,
}

pub struct BridgeClient {
    pub ws_stream: Option<Arc<TokioMutex<WebSocketStream<MaybeTlsStream<TcpStream>>>>>,
    pub audio_capture: Arc<AudioCapture>,
    pub streaming: Arc<AtomicBool>,
    channel_context: Option<PttChannelContext>,
}

impl BridgeClient {
    pub fn new(audio_capture: Arc<AudioCapture>) -> Self {
        Self {
            ws_stream: None,
            audio_capture,
            streaming: Arc::new(AtomicBool::new(false)),
            channel_context: None,
        }
    }

    pub async fn connect(&mut self, url: &str) -> Result<(), String> {
        let (ws_stream, _) = connect_async(url)
            .await
            .map_err(|e| format!("Failed to connect: {}", e))?;

        self.ws_stream = Some(Arc::new(TokioMutex::new(ws_stream)));
        Ok(())
    }

    pub async fn start_audio_streaming(
        &mut self,
        channel_context: Option<PttChannelContext>,
    ) -> Result<(), String> {
        let ws_stream_arc = self.ws_stream.as_ref().ok_or("Not connected")?.clone();

        self.streaming.store(true, Ordering::SeqCst);
        self.channel_context = channel_context.clone();

        let preroll = self.audio_capture.on_ptt_press();

        let context: Option<ContextSnapshot> = None;

        let audio_msg = AudioMessage {
            audio_chunk: preroll,
            context,
            ptt_channel: channel_context.clone(),
            timestamp_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            is_last: false,
        };

        {
            let mut ws_stream = ws_stream_arc.lock().await;
            let encoded = serde_json::to_vec(&audio_msg)
                .map_err(|e| format!("Serialization error: {}", e))?;
            ws_stream
                .send(Message::Binary(encoded))
                .await
                .map_err(|e| format!("Send error: {}", e))?;
        }

        let streaming = self.streaming.clone();
        let audio_capture = self.audio_capture.clone();
        let chunk_channel_context = channel_context.clone();

        tokio::spawn(async move {
            while streaming.load(Ordering::SeqCst) {
                let chunk = audio_capture.recv_chunk().await;

                if let Some(audio_chunk) = chunk {
                    let context: Option<ContextSnapshot> = None;

                    let msg = AudioMessage {
                        audio_chunk,
                        context,
                        ptt_channel: chunk_channel_context.clone(),
                        timestamp_ms: SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_millis() as u64,
                        is_last: false,
                    };

                    if let Ok(encoded) = serde_json::to_vec(&msg) {
                        let mut ws_stream = ws_stream_arc.lock().await;
                        if let Err(e) = ws_stream.send(Message::Binary(encoded)).await {
                            eprintln!("Failed to send audio chunk: {}", e);
                            break;
                        }
                    }
                } else {
                    break;
                }
            }
        });

        Ok(())
    }

    pub async fn stop_audio_streaming(&mut self) {
        self.streaming.store(false, Ordering::SeqCst);

        let remaining_samples = self.audio_capture.on_ptt_release();

        if let Some(ws_stream_arc) = self.ws_stream.as_ref() {
            let context: Option<ContextSnapshot> = None;

            let audio_msg = AudioMessage {
                audio_chunk: remaining_samples,
                context,
                ptt_channel: self.channel_context.take(),
                timestamp_ms: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64,
                is_last: true,
            };

            let mut ws_stream = ws_stream_arc.lock().await;
            if let Ok(encoded) = serde_json::to_vec(&audio_msg) {
                let _ = ws_stream.send(Message::Binary(encoded)).await;
            }
        }

        // Keep WebSocket open for reuse across multiple PTT press/release cycles.
        // The spawned task will exit cleanly when streaming flag is false.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_audio_message_serde_with_is_last_true() {
        let msg = AudioMessage {
            audio_chunk: vec![1, 2, 3],
            context: None,
            ptt_channel: None,
            timestamp_ms: 1234567890,
            is_last: true,
        };

        let json = serde_json::to_string(&msg).expect("Serialization failed");
        let deserialized: AudioMessage =
            serde_json::from_str(&json).expect("Deserialization failed");

        assert_eq!(deserialized.audio_chunk, vec![1, 2, 3]);
        assert_eq!(deserialized.timestamp_ms, 1234567890);
        assert!(deserialized.is_last);
    }

    #[test]
    fn test_audio_message_serde_with_is_last_false() {
        let msg = AudioMessage {
            audio_chunk: vec![4, 5, 6],
            context: None,
            ptt_channel: None,
            timestamp_ms: 9876543210,
            is_last: false,
        };

        let json = serde_json::to_string(&msg).expect("Serialization failed");
        let deserialized: AudioMessage =
            serde_json::from_str(&json).expect("Deserialization failed");

        assert_eq!(deserialized.audio_chunk, vec![4, 5, 6]);
        assert_eq!(deserialized.timestamp_ms, 9876543210);
        assert!(!deserialized.is_last);
    }

    #[test]
    fn test_audio_message_serde_backward_compat_missing_is_last() {
        let json = r#"{"audio_chunk":[7,8,9],"context":null,"ptt_channel":null,"timestamp_ms":5555555555}"#;
        let deserialized: AudioMessage =
            serde_json::from_str(json).expect("Deserialization failed");

        assert_eq!(deserialized.audio_chunk, vec![7, 8, 9]);
        assert_eq!(deserialized.timestamp_ms, 5555555555);
        assert!(!deserialized.is_last);
    }

    #[test]
    fn test_is_last_true_with_empty_audio_chunk_is_valid() {
        let msg = AudioMessage {
            audio_chunk: vec![],
            context: None,
            ptt_channel: None,
            timestamp_ms: 1234567890,
            is_last: true,
        };

        let json = serde_json::to_string(&msg).expect("Serialization failed");
        let deserialized: AudioMessage =
            serde_json::from_str(&json).expect("Deserialization failed");

        assert!(deserialized.audio_chunk.is_empty());
        assert!(deserialized.is_last);
    }
}
