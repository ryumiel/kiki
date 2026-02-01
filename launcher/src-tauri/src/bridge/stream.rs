use crate::audio::capture::AudioCapture;
use crate::bridge::context::ContextCache;
use futures_util::SinkExt;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::net::TcpStream;
use tokio::sync::Mutex as TokioMutex;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ContextSnapshot {
    pub aircraft: String,
    pub current_waypoint: Option<u32>,
    pub mission_time: f64,
    pub is_paused: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AudioMessage {
    pub audio_chunk: Vec<i16>,
    pub context: Option<ContextSnapshot>,
    pub timestamp_ms: u64,
}

pub struct BridgeClient {
    pub ws_stream: Option<Arc<TokioMutex<WebSocketStream<MaybeTlsStream<TcpStream>>>>>,
    pub context_cache: Arc<ContextCache>,
    pub audio_capture: Arc<AudioCapture>,
    pub streaming: Arc<AtomicBool>,
}

impl BridgeClient {
    pub fn new(context_cache: Arc<ContextCache>, audio_capture: Arc<AudioCapture>) -> Self {
        Self {
            ws_stream: None,
            context_cache,
            audio_capture,
            streaming: Arc::new(AtomicBool::new(false)),
        }
    }

    pub async fn connect(&mut self, url: &str) -> Result<(), String> {
        let (ws_stream, _) = connect_async(url)
            .await
            .map_err(|e| format!("Failed to connect: {}", e))?;

        self.ws_stream = Some(Arc::new(TokioMutex::new(ws_stream)));
        Ok(())
    }

    pub async fn start_audio_streaming(&mut self) -> Result<(), String> {
        let ws_stream_arc = self.ws_stream.as_ref().ok_or("Not connected")?.clone();

        self.streaming.store(true, Ordering::SeqCst);

        let preroll = self.audio_capture.on_ptt_press();

        let context_data = self.context_cache.get_context().await;
        let context = context_data.map(|c| ContextSnapshot {
            aircraft: c.aircraft,
            current_waypoint: c.current_waypoint,
            mission_time: c.mission_time,
            is_paused: c.is_paused,
        });

        let audio_msg = AudioMessage {
            audio_chunk: preroll,
            context,
            timestamp_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
        };

        {
            let mut ws_stream = ws_stream_arc.lock().await;
            let encoded = bincode::serialize(&audio_msg)
                .map_err(|e| format!("Serialization error: {}", e))?;
            ws_stream
                .send(Message::Binary(encoded))
                .await
                .map_err(|e| format!("Send error: {}", e))?;
        }

        let streaming = self.streaming.clone();
        let audio_capture = self.audio_capture.clone();
        let context_cache = self.context_cache.clone();

        tokio::spawn(async move {
            while streaming.load(Ordering::SeqCst) {
                let chunk = {
                    let mut rx = audio_capture.chunk_rx.lock().await;
                    rx.recv().await
                };

                if let Some(audio_chunk) = chunk {
                    let context_data = context_cache.get_context().await;
                    let context = context_data.map(|c| ContextSnapshot {
                        aircraft: c.aircraft,
                        current_waypoint: c.current_waypoint,
                        mission_time: c.mission_time,
                        is_paused: c.is_paused,
                    });

                    let msg = AudioMessage {
                        audio_chunk,
                        context,
                        timestamp_ms: SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_millis() as u64,
                    };

                    if let Ok(encoded) = bincode::serialize(&msg) {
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

        if !remaining_samples.is_empty() {
            if let Some(ws_stream_arc) = self.ws_stream.as_ref() {
                let context_data = self.context_cache.get_context().await;
                let context = context_data.map(|c| ContextSnapshot {
                    aircraft: c.aircraft,
                    current_waypoint: c.current_waypoint,
                    mission_time: c.mission_time,
                    is_paused: c.is_paused,
                });

                let audio_msg = AudioMessage {
                    audio_chunk: remaining_samples,
                    context,
                    timestamp_ms: SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis() as u64,
                };

                let mut ws_stream = ws_stream_arc.lock().await;
                if let Ok(encoded) = bincode::serialize(&audio_msg) {
                    let _ = ws_stream.send(Message::Binary(encoded)).await;
                }
            }
        }

        if let Some(ws_stream_arc) = self.ws_stream.take() {
            let mut ws_stream = ws_stream_arc.lock().await;
            let _ = ws_stream.close(None).await;
        }
    }
}
