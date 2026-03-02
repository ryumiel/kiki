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
const KNOWN_ENVELOPE_TYPES: &[&str] = &[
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

#[derive(Debug)]
enum InboundTextClassification {
    Envelope(AgentEnvelope),
    UnknownType { envelope_type: String },
    InvalidJson,
    InvalidEnvelope,
}

#[derive(Debug, Default)]
struct InboundCounters {
    overlay_ignore_count: u64,
    unknown_envelope_count: u64,
    ignored_capability_from_agent_count: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DispatchOutcome {
    Continue,
    Disconnect,
}

struct InboundDispatchCtx<'a> {
    runtime: &'a Arc<RwLock<CoreRuntime>>,
    world_model: &'a Arc<RwLock<WorldModel>>,
    response_tx: &'a mpsc::Sender<String>,
    capability_request_tx: &'a mpsc::Sender<String>,
    transcript_tx: &'a broadcast::Sender<TranscriptEvent>,
    agent_status_tx: &'a broadcast::Sender<String>,
    agent_connected: &'a Arc<AtomicBool>,
    capability_peer_supported: &'a Arc<AtomicBool>,
    counters: &'a mut InboundCounters,
}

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

fn should_log_count(count: u64) -> bool {
    count == 1 || count.is_multiple_of(100)
}

fn classify_inbound_text(text: &str) -> InboundTextClassification {
    let raw_value: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(_) => return InboundTextClassification::InvalidJson,
    };

    let envelope_type = match raw_value.get("type") {
        Some(Value::String(value)) => value.as_str(),
        Some(_) | None => return InboundTextClassification::InvalidEnvelope,
    };

    if !KNOWN_ENVELOPE_TYPES.contains(&envelope_type) {
        return InboundTextClassification::UnknownType {
            envelope_type: envelope_type.to_string(),
        };
    }

    match serde_json::from_value::<AgentEnvelope>(raw_value) {
        Ok(envelope) => InboundTextClassification::Envelope(envelope),
        Err(_) => InboundTextClassification::InvalidEnvelope,
    }
}

async fn handle_inbound_binary(runtime: &Arc<RwLock<CoreRuntime>>, data: &[u8]) {
    use crate::adapters::transport::binary_audio::{decode, MSG_TYPE_AUDIO_DATA};

    match decode(data) {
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

async fn handle_inbound_envelope(
    ctx: &mut InboundDispatchCtx<'_>,
    envelope: AgentEnvelope,
) -> DispatchOutcome {
    match envelope {
        AgentEnvelope::Handshake {
            version,
            role,
            capability_stream_v1,
        } => {
            if version != CONTRACT_VERSION {
                println!("[WS] Version mismatch: {} vs {}", version, CONTRACT_VERSION);
                ctx.agent_connected.store(false, Ordering::SeqCst);
                return DispatchOutcome::Disconnect;
            }

            println!("[WS] Client handshake: role={}", role);
            if role == "agent" {
                ctx.agent_connected.store(true, Ordering::SeqCst);
                ctx.capability_peer_supported
                    .store(capability_stream_v1.unwrap_or(false), Ordering::SeqCst);
            }
        }
        AgentEnvelope::ToolRequest { payload } => {
            let validation_ctx = {
                let wm = ctx.world_model.read().await;
                wm.validation_context()
            };
            let mut rt = ctx.runtime.write().await;
            let response = rt.process_tool_request(&validation_ctx, payload);
            let response_envelope = AgentEnvelope::ToolResponse { payload: response };
            match serde_json::to_string(&response_envelope) {
                Ok(response_json) => {
                    let _ = ctx.response_tx.send(response_json).await;
                }
                Err(error) => {
                    eprintln!("[WS] Failed to serialize tool_response envelope: {}", error);
                }
            }
        }
        AgentEnvelope::Health { timestamp } => {
            let ack = AgentEnvelope::HealthAck { timestamp };
            match serde_json::to_string(&ack) {
                Ok(ack_json) => {
                    let _ = ctx.response_tx.send(ack_json).await;
                }
                Err(error) => {
                    eprintln!("[WS] Failed to serialize health_ack envelope: {}", error);
                }
            }
        }
        AgentEnvelope::AudioResponse {
            audio,
            sample_rate,
            is_final,
            trace_id,
        } => {
            use base64::engine::general_purpose::STANDARD;
            use base64::Engine;

            let playback = {
                let rt = ctx.runtime.read().await;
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
        AgentEnvelope::Transcript {
            text,
            speaker,
            is_final,
        } => {
            let text_str = text.clone().unwrap_or_default();
            println!(
                "[Runtime] Received transcript: speaker={:?}, final={:?}, text={}",
                speaker, is_final, text_str
            );

            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;

            {
                use crate::core::transcript::{TranscriptCategory, TranscriptEntry};
                let mut wm = ctx.world_model.write().await;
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

            let _ = ctx.transcript_tx.send(event);
        }
        AgentEnvelope::AgentStatus { state } => {
            println!("[Runtime] Agent status: {}", state);
            let _ = ctx.agent_status_tx.send(state);
        }
        AgentEnvelope::CapabilityRequest { reason } => {
            if !is_capability_request_reason_valid(&reason) {
                eprintln!(
                    "[WS] Ignoring capability_request with oversized reason ({} > {})",
                    reason.len(),
                    MAX_CAPABILITY_REQUEST_REASON_LEN
                );
                return DispatchOutcome::Continue;
            }
            let _ = ctx
                .capability_request_tx
                .send("agent-request".to_string())
                .await;
        }
        envelope if is_agent_originated_capability_envelope(&envelope) => {
            ctx.counters.ignored_capability_from_agent_count = ctx
                .counters
                .ignored_capability_from_agent_count
                .saturating_add(1);
            if should_log_count(ctx.counters.ignored_capability_from_agent_count) {
                eprintln!(
                    "[WS] Ignoring agent-originated capability snapshot/delta (count: {})",
                    ctx.counters.ignored_capability_from_agent_count
                );
            }
        }
        AgentEnvelope::Overlay { payload: _ } => {
            ctx.counters.overlay_ignore_count = ctx.counters.overlay_ignore_count.saturating_add(1);
            if should_log_count(ctx.counters.overlay_ignore_count) {
                eprintln!(
                    "[WS] Agent-initiated overlay ignored (count: {})",
                    ctx.counters.overlay_ignore_count
                );
            }
        }
        _ => {}
    }

    DispatchOutcome::Continue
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

    let mut inbound_counters = InboundCounters::default();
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

                        match classify_inbound_text(&text) {
                            InboundTextClassification::Envelope(envelope) => {
                                let mut dispatch_ctx = InboundDispatchCtx {
                                    runtime: &runtime,
                                    world_model: &world_model,
                                    response_tx: &response_tx,
                                    capability_request_tx: &capability_request_tx,
                                    transcript_tx: &transcript_tx,
                                    agent_status_tx: &agent_status_tx,
                                    agent_connected: &agent_connected,
                                    capability_peer_supported: &capability_peer_supported,
                                    counters: &mut inbound_counters,
                                };

                                if handle_inbound_envelope(&mut dispatch_ctx, envelope).await
                                    == DispatchOutcome::Disconnect
                                {
                                    break;
                                }
                            }
                            InboundTextClassification::UnknownType { envelope_type } => {
                                inbound_counters.unknown_envelope_count =
                                    inbound_counters.unknown_envelope_count.saturating_add(1);
                                if should_log_count(inbound_counters.unknown_envelope_count) {
                                    eprintln!(
                                        "[WS] Ignoring unknown envelope type '{}' (count: {})",
                                        envelope_type,
                                        inbound_counters.unknown_envelope_count
                                    );
                                }
                            }
                            InboundTextClassification::InvalidJson
                            | InboundTextClassification::InvalidEnvelope => {
                                eprintln!(
                                    "[WS] Failed to deserialize envelope | raw: {}",
                                    &text[..text.len().min(200)]
                                );
                            }
                        }
                    }
                    Some(Ok(Message::Binary(data))) => {
                        handle_inbound_binary(&runtime, &data).await;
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
    use crate::contracts::{OverlayPayload, ToolRequest, ToolResponse};
    use crate::core::world_model::CommsState;

    fn test_runtime_and_world_model() -> (Arc<RwLock<CoreRuntime>>, Arc<RwLock<WorldModel>>) {
        let (command_tx, _command_rx) = mpsc::channel(8);
        let (overlay_tx, _overlay_rx) = broadcast::channel(8);
        let runtime = Arc::new(RwLock::new(CoreRuntime::new(command_tx, false, overlay_tx)));
        let world_model = Arc::new(RwLock::new(WorldModel::default()));
        (runtime, world_model)
    }

    fn sample_envelope_type(envelope: &AgentEnvelope) -> String {
        serde_json::to_value(envelope)
            .expect("sample envelope must serialize in tests")
            .get("type")
            .and_then(Value::as_str)
            .expect("sample envelope JSON must include type in tests")
            .to_string()
    }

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

    #[test]
    fn classify_inbound_text_known_envelope() {
        let text = format!(
            r#"{{"type":"handshake","version":"{}","role":"agent","capability_stream_v1":true}}"#,
            CONTRACT_VERSION
        );

        match classify_inbound_text(&text) {
            InboundTextClassification::Envelope(AgentEnvelope::Handshake {
                version,
                role,
                capability_stream_v1,
            }) => {
                assert_eq!(version, CONTRACT_VERSION);
                assert_eq!(role, "agent");
                assert_eq!(capability_stream_v1, Some(true));
            }
            other => panic!("unexpected classification: {other:?}"),
        }
    }

    #[test]
    fn classify_inbound_text_unknown_type() {
        let text = r#"{"type":"mystery_event","payload":{}}"#;

        match classify_inbound_text(text) {
            InboundTextClassification::UnknownType { envelope_type } => {
                assert_eq!(envelope_type, "mystery_event");
            }
            other => panic!("unexpected classification: {other:?}"),
        }
    }

    #[test]
    fn classify_inbound_text_invalid_json() {
        let text = r#"{"type":"handshake""#;
        assert!(matches!(
            classify_inbound_text(text),
            InboundTextClassification::InvalidJson
        ));
    }

    #[test]
    fn classify_inbound_text_invalid_envelope() {
        let text = r#"{"type":"handshake","version":123}"#;
        assert!(matches!(
            classify_inbound_text(text),
            InboundTextClassification::InvalidEnvelope
        ));
    }

    #[test]
    fn classify_inbound_text_missing_type_is_invalid_envelope() {
        let text = r#"{"payload":{}}"#;
        assert!(matches!(
            classify_inbound_text(text),
            InboundTextClassification::InvalidEnvelope
        ));
    }

    #[test]
    fn known_envelope_types_align_with_agent_envelope_serialization() {
        let tool_request = ToolRequest {
            version: CONTRACT_VERSION.to_string(),
            intent: "COMMS.TEST".to_string(),
            payload: None,
            context_id: "ctx-test".to_string(),
            trace_id: None,
            timestamp: None,
        };
        let tool_response = ToolResponse {
            version: CONTRACT_VERSION.to_string(),
            executed: true,
            blocked_reason: None,
            trace_id: None,
            timestamp: None,
        };

        let samples = vec![
            AgentEnvelope::Handshake {
                version: CONTRACT_VERSION.to_string(),
                role: "agent".to_string(),
                capability_stream_v1: Some(true),
            },
            AgentEnvelope::ToolRequest {
                payload: tool_request,
            },
            AgentEnvelope::ToolResponse {
                payload: tool_response,
            },
            AgentEnvelope::Transcript {
                text: Some("hello".to_string()),
                speaker: Some("agent".to_string()),
                is_final: Some(true),
            },
            AgentEnvelope::AudioResponse {
                audio: "".to_string(),
                sample_rate: 16000,
                is_final: true,
                trace_id: None,
            },
            AgentEnvelope::Health {
                timestamp: "now".to_string(),
            },
            AgentEnvelope::HealthAck {
                timestamp: "now".to_string(),
            },
            AgentEnvelope::Overlay {
                payload: OverlayPayload::Subtitle {
                    version: CONTRACT_VERSION.to_string(),
                    text: "hello".to_string(),
                    severity: None,
                    trace_id: None,
                },
            },
            AgentEnvelope::AgentStatus {
                state: "ready".to_string(),
            },
            AgentEnvelope::CapabilitySnapshot {
                seq: 1,
                digest: "abc".to_string(),
                entries: Vec::new(),
            },
            AgentEnvelope::CapabilityDelta {
                seq: 2,
                digest: "def".to_string(),
                changed: Vec::new(),
            },
            AgentEnvelope::CapabilityRequest {
                reason: "session_start".to_string(),
            },
        ];

        let mut actual = samples
            .iter()
            .map(sample_envelope_type)
            .collect::<Vec<_>>();
        actual.sort_unstable();

        let mut expected = KNOWN_ENVELOPE_TYPES
            .iter()
            .map(|item| (*item).to_string())
            .collect::<Vec<_>>();
        expected.sort_unstable();

        assert_eq!(actual, expected);
    }

    #[tokio::test]
    async fn handshake_version_mismatch_disconnects() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (response_tx, _response_rx) = mpsc::channel(8);
        let (capability_request_tx, _capability_request_rx) = mpsc::channel(8);
        let (transcript_tx, _transcript_rx) = broadcast::channel(8);
        let (agent_status_tx, _agent_status_rx) = broadcast::channel(8);
        let agent_connected = Arc::new(AtomicBool::new(true));
        let capability_peer_supported = Arc::new(AtomicBool::new(false));
        let mut counters = InboundCounters::default();

        let mut ctx = InboundDispatchCtx {
            runtime: &runtime,
            world_model: &world_model,
            response_tx: &response_tx,
            capability_request_tx: &capability_request_tx,
            transcript_tx: &transcript_tx,
            agent_status_tx: &agent_status_tx,
            agent_connected: &agent_connected,
            capability_peer_supported: &capability_peer_supported,
            counters: &mut counters,
        };

        let outcome = handle_inbound_envelope(
            &mut ctx,
            AgentEnvelope::Handshake {
                version: "999.0.0".to_string(),
                role: "agent".to_string(),
                capability_stream_v1: Some(true),
            },
        )
        .await;

        assert_eq!(outcome, DispatchOutcome::Disconnect);
        assert!(!agent_connected.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn capability_request_oversized_reason_is_ignored() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (response_tx, _response_rx) = mpsc::channel(8);
        let (capability_request_tx, mut capability_request_rx) = mpsc::channel(8);
        let (transcript_tx, _transcript_rx) = broadcast::channel(8);
        let (agent_status_tx, _agent_status_rx) = broadcast::channel(8);
        let agent_connected = Arc::new(AtomicBool::new(true));
        let capability_peer_supported = Arc::new(AtomicBool::new(false));
        let mut counters = InboundCounters::default();

        let mut ctx = InboundDispatchCtx {
            runtime: &runtime,
            world_model: &world_model,
            response_tx: &response_tx,
            capability_request_tx: &capability_request_tx,
            transcript_tx: &transcript_tx,
            agent_status_tx: &agent_status_tx,
            agent_connected: &agent_connected,
            capability_peer_supported: &capability_peer_supported,
            counters: &mut counters,
        };

        let outcome = handle_inbound_envelope(
            &mut ctx,
            AgentEnvelope::CapabilityRequest {
                reason: "a".repeat(MAX_CAPABILITY_REQUEST_REASON_LEN + 1),
            },
        )
        .await;

        assert_eq!(outcome, DispatchOutcome::Continue);
        assert!(matches!(
            capability_request_rx.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
    }

    #[tokio::test]
    async fn capability_request_send_failure_is_non_fatal() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (response_tx, _response_rx) = mpsc::channel(8);
        let (capability_request_tx, capability_request_rx) = mpsc::channel::<String>(1);
        drop(capability_request_rx);
        let (transcript_tx, _transcript_rx) = broadcast::channel(8);
        let (agent_status_tx, _agent_status_rx) = broadcast::channel(8);
        let agent_connected = Arc::new(AtomicBool::new(true));
        let capability_peer_supported = Arc::new(AtomicBool::new(false));
        let mut counters = InboundCounters::default();

        let mut ctx = InboundDispatchCtx {
            runtime: &runtime,
            world_model: &world_model,
            response_tx: &response_tx,
            capability_request_tx: &capability_request_tx,
            transcript_tx: &transcript_tx,
            agent_status_tx: &agent_status_tx,
            agent_connected: &agent_connected,
            capability_peer_supported: &capability_peer_supported,
            counters: &mut counters,
        };

        let outcome = handle_inbound_envelope(
            &mut ctx,
            AgentEnvelope::CapabilityRequest {
                reason: "session_start".to_string(),
            },
        )
        .await;

        assert_eq!(outcome, DispatchOutcome::Continue);
        assert!(agent_connected.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn transcript_updates_world_model_and_emits_event() {
        let (runtime, world_model) = test_runtime_and_world_model();
        {
            let mut wm = world_model.write().await;
            wm.comms = Some(CommsState::default());
        }

        let (response_tx, _response_rx) = mpsc::channel(8);
        let (capability_request_tx, _capability_request_rx) = mpsc::channel(8);
        let (transcript_tx, mut transcript_rx) = broadcast::channel(8);
        let (agent_status_tx, _agent_status_rx) = broadcast::channel(8);
        let agent_connected = Arc::new(AtomicBool::new(true));
        let capability_peer_supported = Arc::new(AtomicBool::new(false));
        let mut counters = InboundCounters::default();

        let mut ctx = InboundDispatchCtx {
            runtime: &runtime,
            world_model: &world_model,
            response_tx: &response_tx,
            capability_request_tx: &capability_request_tx,
            transcript_tx: &transcript_tx,
            agent_status_tx: &agent_status_tx,
            agent_connected: &agent_connected,
            capability_peer_supported: &capability_peer_supported,
            counters: &mut counters,
        };

        let outcome = handle_inbound_envelope(
            &mut ctx,
            AgentEnvelope::Transcript {
                text: Some("marshal, 10 miles".to_string()),
                speaker: Some("Marshal".to_string()),
                is_final: Some(true),
            },
        )
        .await;

        assert_eq!(outcome, DispatchOutcome::Continue);

        let event = transcript_rx.recv().await.unwrap();
        assert_eq!(event.text, "marshal, 10 miles");
        assert_eq!(event.speaker.as_deref(), Some("Marshal"));
        assert_eq!(event.is_final, Some(true));

        let wm = world_model.read().await;
        let comms = wm.comms.as_ref().expect("comms state should be present");
        assert_eq!(comms.transcripts.len(), 1);
        assert_eq!(
            comms.transcripts.entries()[0].text,
            "marshal, 10 miles".to_string()
        );
    }

    #[tokio::test]
    async fn agent_originated_overlay_counter_increments() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (response_tx, _response_rx) = mpsc::channel(8);
        let (capability_request_tx, _capability_request_rx) = mpsc::channel(8);
        let (transcript_tx, _transcript_rx) = broadcast::channel(8);
        let (agent_status_tx, _agent_status_rx) = broadcast::channel(8);
        let agent_connected = Arc::new(AtomicBool::new(true));
        let capability_peer_supported = Arc::new(AtomicBool::new(false));
        let mut counters = InboundCounters::default();

        let mut ctx = InboundDispatchCtx {
            runtime: &runtime,
            world_model: &world_model,
            response_tx: &response_tx,
            capability_request_tx: &capability_request_tx,
            transcript_tx: &transcript_tx,
            agent_status_tx: &agent_status_tx,
            agent_connected: &agent_connected,
            capability_peer_supported: &capability_peer_supported,
            counters: &mut counters,
        };

        let _ = handle_inbound_envelope(
            &mut ctx,
            AgentEnvelope::Overlay {
                payload: OverlayPayload::Subtitle {
                    version: CONTRACT_VERSION.to_string(),
                    text: "ignored".to_string(),
                    severity: None,
                    trace_id: None,
                },
            },
        )
        .await;

        assert_eq!(ctx.counters.overlay_ignore_count, 1);
    }

    #[test]
    fn should_log_count_thresholds_are_preserved() {
        assert!(should_log_count(1));
        assert!(!should_log_count(2));
        assert!(should_log_count(100));
        assert!(should_log_count(200));
    }
}
