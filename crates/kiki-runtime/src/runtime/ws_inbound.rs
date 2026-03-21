use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use log::{debug, error, info, warn};
use serde_json::Value;
use tokio::sync::{broadcast, mpsc, RwLock};

use kiki_api::world_model::WorldModel;
use kiki_core::contracts::CONTRACT_VERSION;
use kiki_dcs::transport::AgentEnvelope;

use super::{CoreRuntime, TranscriptEvent};

pub(super) const MAX_INBOUND_TEXT_BYTES: usize = 256 * 1024;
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
pub(super) enum InboundTextClassification {
    Envelope(AgentEnvelope),
    UnknownType { envelope_type: String },
    InvalidJson,
    InvalidEnvelope,
}

#[derive(Debug, Default)]
pub(super) struct InboundCounters {
    pub(super) overlay_ignore_count: u64,
    pub(super) unknown_envelope_count: u64,
    pub(super) ignored_capability_from_agent_count: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DispatchOutcome {
    Continue,
    Disconnect,
}

pub(super) struct InboundDispatchCtx<'a> {
    pub(super) runtime: &'a Arc<RwLock<CoreRuntime>>,
    pub(super) world_model: &'a Arc<RwLock<WorldModel>>,
    pub(super) response_tx: &'a mpsc::Sender<String>,
    pub(super) capability_request_tx: &'a mpsc::Sender<String>,
    pub(super) transcript_tx: &'a broadcast::Sender<TranscriptEvent>,
    pub(super) agent_status_tx: &'a broadcast::Sender<String>,
    pub(super) agent_connected: &'a Arc<AtomicBool>,
    pub(super) capability_peer_supported: &'a Arc<AtomicBool>,
    pub(super) counters: &'a mut InboundCounters,
    pub(super) expected_token: &'a Option<Arc<str>>,
    pub(super) authenticated: bool,
}

pub(super) fn is_inbound_text_oversized(text_len: usize) -> bool {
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

pub(super) fn should_log_count(count: u64) -> bool {
    count == 1 || count.is_multiple_of(100)
}

pub(super) fn classify_inbound_text(text: &str) -> InboundTextClassification {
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

pub(super) fn invalid_inbound_branch_label(
    classification: &InboundTextClassification,
) -> Option<&'static str> {
    match classification {
        InboundTextClassification::InvalidJson => Some("invalid_json"),
        InboundTextClassification::InvalidEnvelope => Some("invalid_envelope"),
        _ => None,
    }
}

pub(super) async fn handle_inbound_envelope(
    ctx: &mut InboundDispatchCtx<'_>,
    envelope: AgentEnvelope,
) -> DispatchOutcome {
    // Reject all non-handshake messages until the client has authenticated.
    if !ctx.authenticated && !matches!(envelope, AgentEnvelope::Handshake { .. }) {
        warn!("Rejecting message before handshake authentication");
        return DispatchOutcome::Disconnect;
    }

    match envelope {
        AgentEnvelope::Handshake {
            version,
            role,
            capability_stream_v1,
            auth_token,
        } => {
            if version != CONTRACT_VERSION {
                warn!("Version mismatch: {} vs {}", version, CONTRACT_VERSION);
                ctx.agent_connected.store(false, Ordering::SeqCst);
                return DispatchOutcome::Disconnect;
            }

            if let Some(expected) = ctx.expected_token.as_ref() {
                let provided = auth_token.as_deref().unwrap_or("");
                if !kiki_core::ipc_token::verify_token(expected, provided) {
                    let role_display: String = role.chars().take(32).collect();
                    warn!("IPC auth failed: invalid token from {}", role_display);
                    return DispatchOutcome::Disconnect;
                }
                debug!("IPC auth succeeded for {}", role);
            }

            ctx.authenticated = true;
            info!("Client handshake: role={}", role);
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
                    error!("Failed to serialize tool_response envelope: {}", error);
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
                    error!("Failed to serialize health_ack envelope: {}", error);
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
                            error!(
                                "Audio playback failed: trace_id={}, error={}",
                                trace_id.as_deref().unwrap_or("none"),
                                error
                            );
                        }
                    }
                    Err(error) => {
                        error!(
                            "Base64 decode failed: trace_id={}, error={}",
                            trace_id.as_deref().unwrap_or("none"),
                            error
                        );
                    }
                }
                if is_final {
                    playback.finish();
                }
            } else {
                debug!(
                    "Audio response received but no playback configured: {} bytes, {}Hz, final={}",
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
            debug!(
                "Received transcript: speaker={:?}, final={:?}, text={}",
                speaker, is_final, text_str
            );

            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;

            {
                use kiki_core::transcript::{TranscriptCategory, TranscriptEntry};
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
            info!("Agent status: {}", state);
            let _ = ctx.agent_status_tx.send(state);
        }
        AgentEnvelope::CapabilityRequest { reason } => {
            if !is_capability_request_reason_valid(&reason) {
                warn!(
                    "Ignoring capability_request with oversized reason ({} > {})",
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
                warn!(
                    "Ignoring agent-originated capability snapshot/delta (count: {})",
                    ctx.counters.ignored_capability_from_agent_count
                );
            }
        }
        AgentEnvelope::Overlay { payload: _ } => {
            ctx.counters.overlay_ignore_count = ctx.counters.overlay_ignore_count.saturating_add(1);
            if should_log_count(ctx.counters.overlay_ignore_count) {
                warn!(
                    "Agent-initiated overlay ignored (count: {})",
                    ctx.counters.overlay_ignore_count
                );
            }
        }
        _ => {}
    }

    DispatchOutcome::Continue
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_api::world_model::CommsState;
    use kiki_core::contracts::{OverlayPayload, ToolRequest, ToolResponse};

    fn test_runtime_and_world_model() -> (Arc<RwLock<CoreRuntime>>, Arc<RwLock<WorldModel>>) {
        let (command_tx, _command_rx) = mpsc::channel(8);
        let (overlay_tx, _overlay_rx) = broadcast::channel(8);
        let runtime = Arc::new(RwLock::new(CoreRuntime::new(
            command_tx, false, overlay_tx, None,
        )));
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
                ..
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
            suggestions: None,
            trace_id: None,
            timestamp: None,
        };

        let samples = vec![
            AgentEnvelope::Handshake {
                version: CONTRACT_VERSION.to_string(),
                role: "agent".to_string(),
                capability_stream_v1: Some(true),
                auth_token: None,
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

        let mut actual = samples.iter().map(sample_envelope_type).collect::<Vec<_>>();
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
            expected_token: &None,
            authenticated: true,
        };

        let outcome = handle_inbound_envelope(
            &mut ctx,
            AgentEnvelope::Handshake {
                version: "999.0.0".to_string(),
                role: "agent".to_string(),
                capability_stream_v1: Some(true),
                auth_token: None,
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
            expected_token: &None,
            authenticated: true,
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
            expected_token: &None,
            authenticated: true,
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
            expected_token: &None,
            authenticated: true,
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
            expected_token: &None,
            authenticated: true,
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

    // Test helper mirrors InboundDispatchCtx fields 1:1; argument count is unavoidable.
    #[allow(clippy::too_many_arguments)]
    fn make_ctx<'a>(
        runtime: &'a Arc<RwLock<CoreRuntime>>,
        world_model: &'a Arc<RwLock<WorldModel>>,
        response_tx: &'a mpsc::Sender<String>,
        capability_request_tx: &'a mpsc::Sender<String>,
        transcript_tx: &'a broadcast::Sender<TranscriptEvent>,
        agent_status_tx: &'a broadcast::Sender<String>,
        agent_connected: &'a Arc<AtomicBool>,
        capability_peer_supported: &'a Arc<AtomicBool>,
        counters: &'a mut InboundCounters,
        expected_token: &'a Option<Arc<str>>,
        authenticated: bool,
    ) -> InboundDispatchCtx<'a> {
        InboundDispatchCtx {
            runtime,
            world_model,
            response_tx,
            capability_request_tx,
            transcript_tx,
            agent_status_tx,
            agent_connected,
            capability_peer_supported,
            counters,
            expected_token,
            authenticated,
        }
    }

    #[tokio::test]
    async fn auth_handshake_with_correct_token_succeeds() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (response_tx, _): (mpsc::Sender<String>, _) = mpsc::channel(8);
        let (capability_request_tx, _) = mpsc::channel(8);
        let (transcript_tx, _) = broadcast::channel(8);
        let (agent_status_tx, _) = broadcast::channel(8);
        let agent_connected = Arc::new(AtomicBool::new(false));
        let capability_peer_supported = Arc::new(AtomicBool::new(false));
        let mut counters = InboundCounters::default();
        let token: Option<Arc<str>> = Some(Arc::from("correct-token"));

        let mut ctx = make_ctx(
            &runtime,
            &world_model,
            &response_tx,
            &capability_request_tx,
            &transcript_tx,
            &agent_status_tx,
            &agent_connected,
            &capability_peer_supported,
            &mut counters,
            &token,
            false,
        );

        let outcome = handle_inbound_envelope(
            &mut ctx,
            AgentEnvelope::Handshake {
                version: CONTRACT_VERSION.to_string(),
                role: "agent".to_string(),
                capability_stream_v1: None,
                auth_token: Some("correct-token".to_string()),
            },
        )
        .await;

        assert_eq!(outcome, DispatchOutcome::Continue);
        assert!(ctx.authenticated);
    }

    #[tokio::test]
    async fn auth_handshake_with_wrong_token_disconnects() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (response_tx, _): (mpsc::Sender<String>, _) = mpsc::channel(8);
        let (capability_request_tx, _) = mpsc::channel(8);
        let (transcript_tx, _) = broadcast::channel(8);
        let (agent_status_tx, _) = broadcast::channel(8);
        let agent_connected = Arc::new(AtomicBool::new(false));
        let capability_peer_supported = Arc::new(AtomicBool::new(false));
        let mut counters = InboundCounters::default();
        let token: Option<Arc<str>> = Some(Arc::from("correct-token"));

        let mut ctx = make_ctx(
            &runtime,
            &world_model,
            &response_tx,
            &capability_request_tx,
            &transcript_tx,
            &agent_status_tx,
            &agent_connected,
            &capability_peer_supported,
            &mut counters,
            &token,
            false,
        );

        let outcome = handle_inbound_envelope(
            &mut ctx,
            AgentEnvelope::Handshake {
                version: CONTRACT_VERSION.to_string(),
                role: "agent".to_string(),
                capability_stream_v1: None,
                auth_token: Some("wrong-token".to_string()),
            },
        )
        .await;

        assert_eq!(outcome, DispatchOutcome::Disconnect);
        assert!(!ctx.authenticated);
    }

    #[tokio::test]
    async fn auth_handshake_with_missing_token_disconnects() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (response_tx, _): (mpsc::Sender<String>, _) = mpsc::channel(8);
        let (capability_request_tx, _) = mpsc::channel(8);
        let (transcript_tx, _) = broadcast::channel(8);
        let (agent_status_tx, _) = broadcast::channel(8);
        let agent_connected = Arc::new(AtomicBool::new(false));
        let capability_peer_supported = Arc::new(AtomicBool::new(false));
        let mut counters = InboundCounters::default();
        let token: Option<Arc<str>> = Some(Arc::from("correct-token"));

        let mut ctx = make_ctx(
            &runtime,
            &world_model,
            &response_tx,
            &capability_request_tx,
            &transcript_tx,
            &agent_status_tx,
            &agent_connected,
            &capability_peer_supported,
            &mut counters,
            &token,
            false,
        );

        let outcome = handle_inbound_envelope(
            &mut ctx,
            AgentEnvelope::Handshake {
                version: CONTRACT_VERSION.to_string(),
                role: "agent".to_string(),
                capability_stream_v1: None,
                auth_token: None,
            },
        )
        .await;

        assert_eq!(outcome, DispatchOutcome::Disconnect);
        assert!(!ctx.authenticated);
    }

    #[tokio::test]
    async fn non_handshake_before_auth_disconnects() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (response_tx, _): (mpsc::Sender<String>, _) = mpsc::channel(8);
        let (capability_request_tx, _) = mpsc::channel(8);
        let (transcript_tx, _) = broadcast::channel(8);
        let (agent_status_tx, _) = broadcast::channel(8);
        let agent_connected = Arc::new(AtomicBool::new(false));
        let capability_peer_supported = Arc::new(AtomicBool::new(false));
        let mut counters = InboundCounters::default();
        let token: Option<Arc<str>> = Some(Arc::from("correct-token"));

        let mut ctx = make_ctx(
            &runtime,
            &world_model,
            &response_tx,
            &capability_request_tx,
            &transcript_tx,
            &agent_status_tx,
            &agent_connected,
            &capability_peer_supported,
            &mut counters,
            &token,
            false,
        );

        let outcome = handle_inbound_envelope(
            &mut ctx,
            AgentEnvelope::Health {
                timestamp: "now".to_string(),
            },
        )
        .await;

        assert_eq!(outcome, DispatchOutcome::Disconnect);
    }

    #[tokio::test]
    async fn no_token_configured_skips_auth_check() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (response_tx, _): (mpsc::Sender<String>, _) = mpsc::channel(8);
        let (capability_request_tx, _) = mpsc::channel(8);
        let (transcript_tx, _) = broadcast::channel(8);
        let (agent_status_tx, _) = broadcast::channel(8);
        let agent_connected = Arc::new(AtomicBool::new(false));
        let capability_peer_supported = Arc::new(AtomicBool::new(false));
        let mut counters = InboundCounters::default();
        let no_token: Option<Arc<str>> = None;

        let mut ctx = make_ctx(
            &runtime,
            &world_model,
            &response_tx,
            &capability_request_tx,
            &transcript_tx,
            &agent_status_tx,
            &agent_connected,
            &capability_peer_supported,
            &mut counters,
            &no_token,
            true, // pre-authenticated when no token configured
        );

        let outcome = handle_inbound_envelope(
            &mut ctx,
            AgentEnvelope::Handshake {
                version: CONTRACT_VERSION.to_string(),
                role: "agent".to_string(),
                capability_stream_v1: None,
                auth_token: None,
            },
        )
        .await;

        assert_eq!(outcome, DispatchOutcome::Continue);
    }
}
