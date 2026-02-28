use std::net::SocketAddr;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, RwLock};
use tokio_tungstenite::tungstenite::Message;

use crate::contracts::{OverlayPayload, CONTRACT_VERSION};
use crate::core::world_model::WorldModel;
use crate::transport::AgentEnvelope;

use super::{CoreRuntime, TranscriptEvent, WS_SERVER_PORT};

pub async fn run_ws_server(
    runtime: Arc<RwLock<CoreRuntime>>,
    world_model: Arc<RwLock<WorldModel>>,
    mut shutdown: broadcast::Receiver<()>,
    overlay_tx: broadcast::Sender<OverlayPayload>,
    transcript_tx: broadcast::Sender<TranscriptEvent>,
    agent_status_tx: broadcast::Sender<String>,
    agent_connected: Arc<AtomicBool>,
) {
    let bind_host = std::env::var("CORE_BIND_ADDR").unwrap_or_else(|_| "127.0.0.1".into());
    let addr: SocketAddr = format!("{}:{}", bind_host, WS_SERVER_PORT).parse().unwrap();

    let listener = match TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            println!("[WS] Failed to bind: {}. Agent IPC disabled.", e);
            return;
        }
    };

    println!("[WS] Server listening on ws://{}", addr);

    loop {
        tokio::select! {
            result = listener.accept() => {
                match result {
                    Ok((stream, peer)) => {
                        println!("[WS] Client connected from {}", peer);
                        let conn_runtime = runtime.clone();
                        let conn_world_model = world_model.clone();
                        let conn_shutdown = shutdown.resubscribe();
                        let conn_overlay_rx = overlay_tx.subscribe();
                        let conn_overlay_tx = overlay_tx.clone();
                        let conn_transcript_tx = transcript_tx.clone();
                        let conn_agent_status_tx = agent_status_tx.clone();
                        let conn_agent_connected = agent_connected.clone();
                        tokio::spawn(handle_agent_connection(
                            stream,
                            conn_runtime,
                            conn_world_model,
                            conn_shutdown,
                            conn_overlay_rx,
                            conn_overlay_tx,
                            conn_transcript_tx,
                            conn_agent_status_tx,
                            conn_agent_connected,
                        ));
                    }
                    Err(e) => {
                        println!("[WS] Accept error: {}", e);
                    }
                }
            }
            _ = shutdown.recv() => {
                println!("[WS] Shutting down server.");
                break;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_agent_connection(
    stream: tokio::net::TcpStream,
    runtime: Arc<RwLock<CoreRuntime>>,
    world_model: Arc<RwLock<WorldModel>>,
    mut shutdown: broadcast::Receiver<()>,
    mut overlay_rx: broadcast::Receiver<OverlayPayload>,
    _overlay_tx: broadcast::Sender<OverlayPayload>,
    transcript_tx: broadcast::Sender<TranscriptEvent>,
    agent_status_tx: broadcast::Sender<String>,
    agent_connected: Arc<AtomicBool>,
) {
    let ws_stream = match tokio_tungstenite::accept_async(stream).await {
        Ok(ws) => ws,
        Err(e) => {
            println!("[WS] Handshake failed: {}", e);
            return;
        }
    };

    let (mut write, mut read) = ws_stream.split();

    let handshake = AgentEnvelope::Handshake {
        version: CONTRACT_VERSION.to_string(),
        role: "core".to_string(),
    };
    let handshake_json = serde_json::to_string(&handshake).unwrap();
    if write.send(Message::Text(handshake_json)).await.is_err() {
        return;
    }

    let (response_tx, mut response_rx) = mpsc::channel::<String>(32);

    let write_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                Some(msg) = response_rx.recv() => {
                    if write.send(Message::Text(msg)).await.is_err() {
                        break;
                    }
                }
                Ok(overlay_payload) = overlay_rx.recv() => {
                    let envelope = AgentEnvelope::Overlay { payload: overlay_payload };
                    if let Ok(json) = serde_json::to_string(&envelope) {
                        if write.send(Message::Text(json)).await.is_err() {
                            break;
                        }
                    }
                }
                else => break,
            }
        }
    });

    let mut overlay_ignore_count: u64 = 0;
    loop {
        tokio::select! {
            msg = read.next() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        match serde_json::from_str::<AgentEnvelope>(&text) {
                            Ok(envelope) => {
                                match envelope {
                                    AgentEnvelope::Handshake { version, role } => {
                                        if version != CONTRACT_VERSION {
                                            println!("[WS] Version mismatch: {} vs {}", version, CONTRACT_VERSION);
                                            agent_connected.store(false, Ordering::SeqCst);
                                            break;
                                        }
                                        println!("[WS] Client handshake: role={}", role);
                                        if role == "agent" {
                                            agent_connected.store(true, Ordering::SeqCst);
                                        }
                                    }
                                    AgentEnvelope::ToolRequest { payload } => {
                                        let validation_ctx = {
                                            let wm = world_model.read().await;
                                            wm.validation_context()
                                        };
                                        let mut rt = runtime.write().await;
                                        let response = rt.process_tool_request(&validation_ctx, payload);
                                        let response_envelope = AgentEnvelope::ToolResponse { payload: response };
                                        let response_json = serde_json::to_string(&response_envelope).unwrap();
                                        let _ = response_tx.send(response_json).await;
                                    }
                                    AgentEnvelope::Health { timestamp } => {
                                        let ack = AgentEnvelope::HealthAck { timestamp };
                                        let ack_json = serde_json::to_string(&ack).unwrap();
                                        let _ = response_tx.send(ack_json).await;
                                    }
                                    AgentEnvelope::AudioResponse { audio, sample_rate, is_final, trace_id } => {
                                        use base64::engine::general_purpose::STANDARD;
                                        use base64::Engine;

                                        let playback = {
                                            let rt = runtime.read().await;
                                            rt.audio_playback()
                                        };

                                        if let Some(playback) = playback {
                                            match STANDARD.decode(&audio) {
                                                Ok(pcm_bytes) => {
                                                    if let Err(error) = playback.write_samples(&pcm_bytes) {
                                                        eprintln!(
                                                            "[Runtime] Audio playback failed: trace_id={}, error={}",
                                                            trace_id.as_deref().unwrap_or("none"),
                                                            error
                                                        );
                                                    }
                                                }
                                                Err(error) => {
                                                    eprintln!(
                                                        "[Runtime] Base64 decode failed: trace_id={}, error={}",
                                                        trace_id.as_deref().unwrap_or("none"),
                                                        error
                                                    );
                                                }
                                            }
                                            if is_final {
                                                playback.finish();
                                            }
                                        } else {
                                            println!(
                                                "[Runtime] Audio response received but no playback configured: {} bytes, {}Hz, final={}",
                                                audio.len(),
                                                sample_rate,
                                                is_final
                                            );
                                        }
                                    }
                                    AgentEnvelope::Transcript { text, speaker, is_final } => {
                                        let text_str = text.clone().unwrap_or_default();
                                        println!("[Runtime] Received transcript: speaker={:?}, final={:?}, text={}", speaker, is_final, text_str);

                                        let ts = std::time::SystemTime::now()
                                            .duration_since(std::time::UNIX_EPOCH)
                                            .unwrap_or_default()
                                            .as_millis() as u64;

                                        {
                                            use crate::core::transcript::{TranscriptCategory, TranscriptEntry};
                                            let mut wm = world_model.write().await;
                                            if let Some(comms) = &mut wm.comms {
                                                comms.transcripts.push(TranscriptEntry {
                                                    text: text_str.clone(),
                                                    speaker: speaker.clone(),
                                                    category: TranscriptCategory::Agent,
                                                    timestamp: ts,
                                                    is_final,
                                                    confidence: None,
                                                    recipient_class: None,
                                                    session_id: None,
                                                    intent_id: None,
                                                });
                                            }
                                        }

                                        let event = TranscriptEvent {
                                            text: text_str,
                                            speaker: speaker.clone(),
                                            is_final,
                                            timestamp: ts,
                                        };

                                        let _ = transcript_tx.send(event);
                                    }
                                    AgentEnvelope::AgentStatus { state } => {
                                        println!("[Runtime] Agent status: {}", state);
                                        let _ = agent_status_tx.send(state);
                                    }
                                    AgentEnvelope::Overlay { payload: _ } => {
                                        overlay_ignore_count += 1;
                                        if overlay_ignore_count == 1 || overlay_ignore_count.is_multiple_of(100) {
                                            eprintln!("[WS] Agent-initiated overlay ignored (count: {})", overlay_ignore_count);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            Err(e) => {
                                eprintln!("[WS] Failed to deserialize envelope: {} | raw: {}", e, &text[..text.len().min(200)]);
                            }
                        }
                    }
                    Some(Ok(Message::Binary(data))) => {
                        use crate::adapters::transport::binary_audio::{decode, MSG_TYPE_AUDIO_DATA};

                        match decode(&data) {
                            Ok(frame) if frame.msg_type == MSG_TYPE_AUDIO_DATA => {
                                let playback = {
                                    let rt = runtime.read().await;
                                    rt.audio_playback()
                                };

                                if let Some(playback) = playback {
                                    if let Err(error) = playback.write_samples(&frame.payload) {
                                        eprintln!("[Runtime] Audio playback failed: error={}", error);
                                    }
                                    if frame.is_final {
                                        playback.finish();
                                    }
                                } else {
                                    println!("[Runtime] Binary audio frame received but no playback configured");
                                }
                            }
                            Ok(frame) => {
                                eprintln!("[Runtime] Unknown binary audio msg_type: 0x{:02X}", frame.msg_type);
                            }
                            Err(error) => {
                                eprintln!("[Runtime] Failed to parse binary audio frame: {}", error);
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        println!("[WS] Client disconnected.");
                        agent_connected.store(false, Ordering::SeqCst);
                        break;
                    }
                    Some(Err(e)) => {
                        println!("[WS] Read error: {}", e);
                        agent_connected.store(false, Ordering::SeqCst);
                        break;
                    }
                    _ => {}
                }
            }
            _ = shutdown.recv() => {
                println!("[WS] Connection shutdown.");
                agent_connected.store(false, Ordering::SeqCst);
                break;
            }
        }
    }

    drop(response_tx);
    let _ = write_task.await;
}
