use crate::audio::capture::AudioCapture;
use crate::ptt::channel::PttChannelContext;
use futures_util::SinkExt;
use naval_aviation_core::transport::binary_audio::{
    encode, BinaryAudioFrame, MSG_TYPE_AUDIO_CAPTURE,
};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::net::TcpStream;
use tokio::sync::Mutex as TokioMutex;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

#[derive(Serialize)]
struct PttStartMessage {
    #[serde(rename = "type")]
    msg_type: String,
    ptt_channel: Option<PttChannelContext>,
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

        let ptt_start = PttStartMessage {
            msg_type: "ptt_start".to_string(),
            ptt_channel: channel_context,
        };
        let ptt_start_json =
            serde_json::to_string(&ptt_start).map_err(|e| format!("Serialization error: {}", e))?;

        {
            let mut ws_stream = ws_stream_arc.lock().await;
            ws_stream
                .send(Message::Text(ptt_start_json))
                .await
                .map_err(|e| format!("Send error: {}", e))?;
        }

        let preroll_bytes: Vec<u8> = preroll.iter().flat_map(|s| s.to_le_bytes()).collect();
        let preroll_frame = BinaryAudioFrame {
            msg_type: MSG_TYPE_AUDIO_CAPTURE,
            sample_rate: 24000,
            is_final: false,
            payload: preroll_bytes,
        };
        let preroll_binary = encode(&preroll_frame);

        {
            let mut ws_stream = ws_stream_arc.lock().await;
            ws_stream
                .send(Message::Binary(preroll_binary))
                .await
                .map_err(|e| format!("Send error: {}", e))?;
        }

        let streaming = self.streaming.clone();
        let audio_capture = self.audio_capture.clone();

        tokio::spawn(async move {
            while streaming.load(Ordering::SeqCst) {
                let chunk = audio_capture.recv_chunk().await;

                if let Some(audio_chunk) = chunk {
                    let audio_bytes: Vec<u8> =
                        audio_chunk.iter().flat_map(|s| s.to_le_bytes()).collect();
                    let frame = BinaryAudioFrame {
                        msg_type: MSG_TYPE_AUDIO_CAPTURE,
                        sample_rate: 24000,
                        is_final: false,
                        payload: audio_bytes,
                    };
                    let binary = encode(&frame);

                    let mut ws_stream = ws_stream_arc.lock().await;
                    if let Err(e) = ws_stream.send(Message::Binary(binary)).await {
                        eprintln!("Failed to send audio chunk: {}", e);
                        break;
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
        self.channel_context = None;

        let remaining_samples = self.audio_capture.on_ptt_release();

        if let Some(ws_stream_arc) = self.ws_stream.as_ref() {
            let remaining_bytes: Vec<u8> = remaining_samples
                .iter()
                .flat_map(|s| s.to_le_bytes())
                .collect();
            let final_frame = BinaryAudioFrame {
                msg_type: MSG_TYPE_AUDIO_CAPTURE,
                sample_rate: 24000,
                is_final: true,
                payload: remaining_bytes,
            };
            let final_binary = encode(&final_frame);

            let mut ws_stream = ws_stream_arc.lock().await;
            let _ = ws_stream.send(Message::Binary(final_binary)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use naval_aviation_core::transport::binary_audio::{decode, MSG_TYPE_AUDIO_CAPTURE};

    #[test]
    fn test_ptt_start_message_is_json() {
        let ptt_start = PttStartMessage {
            msg_type: "ptt_start".to_string(),
            ptt_channel: None,
        };

        let json = serde_json::to_string(&ptt_start).expect("Serialization failed");
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed["type"], "ptt_start");
        assert!(parsed["ptt_channel"].is_null());
    }

    #[test]
    fn test_ptt_start_message_with_channel_context() {
        let ctx = PttChannelContext {
            channel: crate::ptt::PttChannel::Radio1,
            radio_name: Some("UHF".to_string()),
            frequency_mhz: Some(265.0),
            recipient: Some("Texaco".to_string()),
            recipient_type: crate::ptt::channel::RecipientType::Radio,
        };

        let ptt_start = PttStartMessage {
            msg_type: "ptt_start".to_string(),
            ptt_channel: Some(ctx),
        };

        let json = serde_json::to_string(&ptt_start).expect("Serialization failed");
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed["type"], "ptt_start");
        assert!(parsed["ptt_channel"].is_object());
    }

    #[test]
    fn test_audio_chunks_are_binary_frames() {
        let samples: Vec<i16> = vec![100, -200, 300];
        let audio_bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();

        let frame = naval_aviation_core::transport::binary_audio::BinaryAudioFrame {
            msg_type: MSG_TYPE_AUDIO_CAPTURE,
            sample_rate: 24000,
            is_final: false,
            payload: audio_bytes.clone(),
        };

        let encoded = naval_aviation_core::transport::binary_audio::encode(&frame);

        assert_eq!(encoded[0], 0x02);
        assert_eq!(&encoded[1..5], &24000u32.to_le_bytes());
        assert_eq!(encoded[5], 0x00);

        let decoded = decode(&encoded).expect("decode should succeed");
        assert_eq!(decoded.payload, audio_bytes);
        assert!(!decoded.is_final);
    }

    #[test]
    fn test_ptt_release_sends_binary_final() {
        let samples: Vec<i16> = vec![42, -42];
        let audio_bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();

        let frame = naval_aviation_core::transport::binary_audio::BinaryAudioFrame {
            msg_type: MSG_TYPE_AUDIO_CAPTURE,
            sample_rate: 24000,
            is_final: true,
            payload: audio_bytes.clone(),
        };

        let encoded = naval_aviation_core::transport::binary_audio::encode(&frame);

        assert_eq!(encoded[5], 0x01);

        let decoded = decode(&encoded).expect("decode should succeed");
        assert!(decoded.is_final);
        assert_eq!(decoded.msg_type, MSG_TYPE_AUDIO_CAPTURE);
        assert_eq!(decoded.payload, audio_bytes);
    }

    #[test]
    fn test_ptt_release_empty_payload_is_valid() {
        let frame = naval_aviation_core::transport::binary_audio::BinaryAudioFrame {
            msg_type: MSG_TYPE_AUDIO_CAPTURE,
            sample_rate: 24000,
            is_final: true,
            payload: vec![],
        };

        let encoded = naval_aviation_core::transport::binary_audio::encode(&frame);

        assert_eq!(encoded.len(), 6);
        assert_eq!(encoded[0], 0x02);
        assert_eq!(encoded[5], 0x01);

        let decoded = decode(&encoded).expect("decode should succeed");
        assert!(decoded.is_final);
        assert!(decoded.payload.is_empty());
    }

    #[test]
    fn test_i16_to_le_bytes_conversion() {
        let samples: Vec<i16> = vec![i16::MIN, 0, i16::MAX];
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();

        assert_eq!(&bytes[0..2], &[0x00, 0x80]); // i16::MIN LE
        assert_eq!(&bytes[2..4], &[0x00, 0x00]);
        assert_eq!(&bytes[4..6], &[0xFF, 0x7F]); // i16::MAX LE
    }
}
