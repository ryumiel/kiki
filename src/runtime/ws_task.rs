use std::net::SocketAddr;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, RwLock};
use tokio_tungstenite::tungstenite::Message;

use crate::contracts::{OverlayPayload, CONTRACT_VERSION};
use crate::core::intents::capabilities::CallabilityEntry;
use crate::core::world_model::WorldModel;
use crate::transport::AgentEnvelope;

use super::{CoreRuntime, TranscriptEvent, WS_SERVER_PORT};

const MAX_INBOUND_TEXT_BYTES: usize = 256 * 1024;
const MAX_CAPABILITY_REQUEST_REASON_LEN: usize = 128;

fn is_inbound_text_oversized(text_len: usize) -> bool {
    text_len > MAX_INBOUND_TEXT_BYTES
}

fn is_capability_request_reason_valid(reason: &str) -> bool {
    reason.len() <= MAX_CAPABILITY_REQUEST_REASON_LEN
}

fn is_agent_originated_capability_envelope(envelope: &AgentEnvelope) -> bool {
    matches!(
        envelope,
        AgentEnvelope::CapabilitySnapshot { .. } | AgentEnvelope::CapabilityDelta { .. }
    )
}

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

fn capability_stream_enabled() -> bool {
    match std::env::var("CORE_ENABLE_CAPABILITY_STREAM") {
        Ok(value) => matches!(value.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"),
        Err(_) => false,
    }
}

fn compute_capability_digest(entries: &[CallabilityEntry]) -> String {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for entry in entries {
        entry.id.hash(&mut hasher);
        entry.callable.hash(&mut hasher);
        entry.blocked_reason.hash(&mut hasher);
        entry.cooldown_remaining_ms.hash(&mut hasher);
    }

    format!("{:016x}", hasher.finish())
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
        capability_stream_v1: Some(capability_stream_enabled()),
    };
    let handshake_json = serde_json::to_string(&handshake).unwrap();
    if write.send(Message::Text(handshake_json)).await.is_err() {
        return;
    }

    let (response_tx, mut response_rx) = mpsc::channel::<String>(64);
    let (capability_request_tx, mut capability_request_rx) = mpsc::channel::<String>(8);
    let capability_peer_supported = Arc::new(AtomicBool::new(false));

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

    let runtime_for_caps = runtime.clone();
    let world_model_for_caps = world_model.clone();
    let response_tx_for_caps = response_tx.clone();
    let capability_peer_supported_for_task = capability_peer_supported.clone();
    let capability_stream_enabled_for_session = capability_stream_enabled();
    let capability_task = tokio::spawn(async move {
        if !capability_stream_enabled_for_session {
            return;
        }

        let mut seq: u64 = 0;
        let mut last_digest = String::new();
        let mut last_entries: std::collections::HashMap<String, CallabilityEntry> =
            std::collections::HashMap::new();
        let mut force_snapshot = true;
        let mut ticker = tokio::time::interval(Duration::from_millis(500));

        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    if !capability_peer_supported_for_task.load(Ordering::SeqCst) {
                        continue;
                    }

                    while capability_request_rx.try_recv().is_ok() {
                        force_snapshot = true;
                    }

                    let validation_ctx = {
                        let wm = world_model_for_caps.read().await;
                        wm.validation_context()
                    };

                    let entries = {
                        let rt = runtime_for_caps.read().await;
                        rt.resolve_capabilities(&validation_ctx, None)
                    };

                    let digest = compute_capability_digest(&entries);
                    if !force_snapshot && digest == last_digest {
                        continue;
                    }

                    if force_snapshot || last_digest.is_empty() {
                        seq = seq.saturating_add(1);
                        let envelope = AgentEnvelope::CapabilitySnapshot {
                            seq,
                            digest: digest.clone(),
                            entries: entries.clone(),
                        };
                        if let Ok(json) = serde_json::to_string(&envelope) {
                            let _ = response_tx_for_caps.send(json).await;
                        }
                        last_entries = entries
                            .iter()
                            .cloned()
                            .map(|entry| (entry.id.clone(), entry))
                            .collect();
                        last_digest = digest;
                        force_snapshot = false;
                        continue;
                    }

                    let mut changed = Vec::new();
                    let current_map: std::collections::HashMap<String, CallabilityEntry> = entries
                        .iter()
                        .cloned()
                        .map(|entry| (entry.id.clone(), entry))
                        .collect();

                    for entry in &entries {
                        match last_entries.get(&entry.id) {
                            Some(previous) => {
                                if previous.callable != entry.callable
                                    || previous.blocked_reason != entry.blocked_reason
                                    || previous.cooldown_remaining_ms != entry.cooldown_remaining_ms
                                {
                                    changed.push(entry.clone());
                                }
                            }
                            None => changed.push(entry.clone()),
                        }
                    }

                    for removed in last_entries.keys() {
                        if !current_map.contains_key(removed) {
                            changed.push(CallabilityEntry {
                                id: removed.clone(),
                                kind: "comms".to_string(),
                                recipient_class: None,
                                routing_category: None,
                                callable: false,
                                blocked_reason: Some("INTENT_UNKNOWN".to_string()),
                                cooldown_remaining_ms: None,
                            });
                        }
                    }

                    if !changed.is_empty() {
                        seq = seq.saturating_add(1);
                        let envelope = AgentEnvelope::CapabilityDelta {
                            seq,
                            digest: digest.clone(),
                            changed,
                        };
                        if let Ok(json) = serde_json::to_string(&envelope) {
                            let _ = response_tx_for_caps.send(json).await;
                        }
                    }

                    last_entries = current_map;
                    last_digest = digest;
                }
                else => break,
            }
        }
    });

    let mut overlay_ignore_count: u64 = 0;
    let mut unknown_envelope_count: u64 = 0;
    let mut ignored_capability_from_agent_count: u64 = 0;
    loop {
        tokio::select! {
            msg = read.next() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        if is_inbound_text_oversized(text.len()) {
                            eprintln!(
                                "[WS] Closing connection: inbound text frame too large ({} bytes > {} bytes)",
                                text.len(),
                                MAX_INBOUND_TEXT_BYTES
                            );
                            agent_connected.store(false, Ordering::SeqCst);
                            break;
                        }

                        let raw_value: Value = match serde_json::from_str(&text) {
                            Ok(value) => value,
                            Err(e) => {
                                eprintln!("[WS] Failed to deserialize envelope: {} | raw: {}", e, &text[..text.len().min(200)]);
                                continue;
                            }
                        };

                        let envelope_type = raw_value
                            .get("type")
                            .and_then(Value::as_str)
                            .unwrap_or_default();

                        let known_types = [
                            "handshake",
                            "tool_request",
                            "tool_response",
                            "transcript",
                            "audio_response",
                            "health",
                            "health_ack",
                            "overlay",
                            "agent_status",
                            "capability_snapshot",
                            "capability_delta",
                            "capability_request",
                        ];

                        if !known_types.contains(&envelope_type) {
                            unknown_envelope_count = unknown_envelope_count.saturating_add(1);
                            if unknown_envelope_count == 1 || unknown_envelope_count.is_multiple_of(100) {
                                eprintln!("[WS] Ignoring unknown envelope type '{}' (count: {})", envelope_type, unknown_envelope_count);
                            }
                            continue;
                        }

                        match serde_json::from_value::<AgentEnvelope>(raw_value) {
                            Ok(envelope) => {
                                match envelope {
                                    AgentEnvelope::Handshake { version, role, capability_stream_v1 } => {
                                        if version != CONTRACT_VERSION {
                                            println!("[WS] Version mismatch: {} vs {}", version, CONTRACT_VERSION);
                                            agent_connected.store(false, Ordering::SeqCst);
                                            break;
                                        }
                                        println!("[WS] Client handshake: role={}", role);
                                        if role == "agent" {
                                            agent_connected.store(true, Ordering::SeqCst);
                                            capability_peer_supported.store(capability_stream_v1.unwrap_or(false), Ordering::SeqCst);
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
                                    AgentEnvelope::CapabilityRequest { reason } => {
                                        if !is_capability_request_reason_valid(&reason) {
                                            eprintln!(
                                                "[WS] Ignoring capability_request with oversized reason ({} > {})",
                                                reason.len(),
                                                MAX_CAPABILITY_REQUEST_REASON_LEN
                                            );
                                            continue;
                                        }
                                        let _ = capability_request_tx.send("agent-request".to_string()).await;
                                    }
                                    envelope if is_agent_originated_capability_envelope(&envelope) => {
                                        ignored_capability_from_agent_count = ignored_capability_from_agent_count.saturating_add(1);
                                        if ignored_capability_from_agent_count == 1
                                            || ignored_capability_from_agent_count.is_multiple_of(100)
                                        {
                                            eprintln!(
                                                "[WS] Ignoring agent-originated capability snapshot/delta (count: {})",
                                                ignored_capability_from_agent_count
                                            );
                                        }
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
    drop(capability_request_tx);
    capability_task.abort();
    let _ = write_task.await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inbound_text_size_guard_enforces_limit() {
        assert!(!is_inbound_text_oversized(MAX_INBOUND_TEXT_BYTES));
        assert!(is_inbound_text_oversized(MAX_INBOUND_TEXT_BYTES + 1));
    }

    #[test]
    fn capability_request_reason_guard_enforces_limit() {
        let valid = "a".repeat(MAX_CAPABILITY_REQUEST_REASON_LEN);
        let invalid = "a".repeat(MAX_CAPABILITY_REQUEST_REASON_LEN + 1);

        assert!(is_capability_request_reason_valid(&valid));
        assert!(!is_capability_request_reason_valid(&invalid));
    }

    #[test]
    fn detects_agent_originated_capability_envelopes() {
        let snapshot = AgentEnvelope::CapabilitySnapshot {
            seq: 1,
            digest: "abc".to_string(),
            entries: Vec::new(),
        };
        let delta = AgentEnvelope::CapabilityDelta {
            seq: 2,
            digest: "def".to_string(),
            changed: Vec::new(),
        };
        let request = AgentEnvelope::CapabilityRequest {
            reason: "session_start".to_string(),
        };

        assert!(is_agent_originated_capability_envelope(&snapshot));
        assert!(is_agent_originated_capability_envelope(&delta));
        assert!(!is_agent_originated_capability_envelope(&request));
    }
}
