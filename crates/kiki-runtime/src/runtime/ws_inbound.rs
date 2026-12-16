use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use log::{debug, error, info, warn};
use serde_json::Value;
use tokio::sync::{broadcast, mpsc, RwLock};

use kiki_api::world_model::WorldModel;
use kiki_core::contracts::CONTRACT_VERSION;
use kiki_dcs::transport::RioEnvelope;

use super::dcs_attachment::DcsAttachmentGrant;
use super::{CoreRuntime, TranscriptEvent};

pub(super) const MAX_INBOUND_TEXT_BYTES: usize = 256 * 1024;
const MAX_CAPABILITY_REQUEST_REASON_LEN: usize = 128;
const KNOWN_ENVELOPE_TYPES: &[&str] = &[
    "handshake",
    "tool_request",
    "tool_response",
    "transcript",
    "health",
    "health_ack",
    "overlay",
    "rio_status",
    "capability_snapshot",
    "capability_delta",
    "capability_request",
];

#[derive(Debug)]
pub(super) enum InboundTextClassification {
    Envelope(RioEnvelope),
    UnknownType { envelope_type: String },
    InvalidJson,
    InvalidEnvelope,
}

#[derive(Debug, Default)]
pub(super) struct InboundCounters {
    pub(super) overlay_ignore_count: u64,
    pub(super) unknown_envelope_count: u64,
    pub(super) ignored_capability_from_rio_count: u64,
}

/// Reason a Rio connection is being dropped by the Core. Serialized into the
/// `reason` field of the outbound `RioEnvelope::Shutdown` envelope immediately
/// before the WebSocket Close frame so Rio can distinguish fatal failures
/// (latch, stop reconnecting) from transient ones (keep retrying). New values
/// must be added to `docs/ipc/core-rio.md` and Rio's `coordinator.ts` shutdown
/// handler — older Rio builds that don't recognize a new value will log-and-
/// ignore, which is the safe default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DisconnectReason {
    /// Client sent a non-handshake envelope before completing authentication.
    /// Indicates a Rio bug or malicious client. Rio should latch (no recovery
    /// without a code change).
    PreHandshakeMessage,
    /// Client's advertised contract version does not match Core's.
    /// Permanent until one side is upgraded — Rio latches.
    VersionMismatch,
    /// Client's auth token was missing or did not verify. Transient (Rio
    /// keeps retrying) because of the startup race where Rio can be launched
    /// before Core writes `<data_dir>/ipc-token`. Rio re-reads the token
    /// file on each reconnect attempt and recovers automatically once the
    /// file is present. Per docs/adr/ipc-authentication.md the Core token is
    /// one-shot per process
    /// lifetime — a statically-wrong token will never self-correct, but the
    /// operator can restart Rio/Core to recover.
    AuthFailed,
    /// Client sent a structurally-invalid frame that the Core could not
    /// process. Covers every malformed-frame disconnect path: oversized text
    /// frames (exceeds `MAX_INBOUND_TEXT_BYTES`), invalid JSON, envelopes
    /// with a valid JSON shape but an unknown `type` received before auth,
    /// envelopes with a known `type` but a schema mismatch, and binary
    /// frames on the control port before auth. All imply a Rio bug — a
    /// compatible Rio build sends none of these. Rio latches so the bug is
    /// visible to operators instead of burning reconnect cycles forever.
    /// The specific cause is logged Core-side (see `log_invalid_inbound_text`
    /// and the oversized/binary warn sites) so the consolidated wire value
    /// does not erase diagnostic detail.
    InvalidFrame,
}

impl DisconnectReason {
    pub(crate) fn as_wire_str(self) -> &'static str {
        match self {
            Self::PreHandshakeMessage => "pre_handshake_message",
            Self::VersionMismatch => "version_mismatch",
            Self::AuthFailed => "auth_failed",
            Self::InvalidFrame => "invalid_frame",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DispatchOutcome {
    Continue,
    /// Server-side delivery failure: close without a fatal client-fault envelope.
    Close,
    Disconnect {
        reason: DisconnectReason,
    },
}

pub(super) struct InboundDispatchCtx<'a> {
    pub(super) runtime: &'a Arc<RwLock<CoreRuntime>>,
    pub(super) world_model: &'a Arc<RwLock<WorldModel>>,
    pub(super) response_tx: &'a mpsc::Sender<String>,
    pub(super) capability_request_tx: &'a mpsc::Sender<String>,
    pub(super) transcript_tx: &'a broadcast::Sender<TranscriptEvent>,
    pub(super) rio_status_tx: &'a broadcast::Sender<String>,
    pub(super) rio_connected: &'a Arc<AtomicBool>,
    pub(super) capability_peer_supported: &'a Arc<AtomicBool>,
    pub(super) counters: &'a mut InboundCounters,
    pub(super) expected_token: &'a Option<Arc<str>>,
    pub(super) authenticated: bool,
    pub(super) dcs_attachment: Option<Arc<DcsAttachmentGrant>>,
    pub(super) control_socket: Option<(std::net::SocketAddr, std::net::SocketAddr)>,
}

pub(super) fn is_inbound_text_oversized(text_len: usize) -> bool {
    text_len > MAX_INBOUND_TEXT_BYTES
}

fn is_capability_request_reason_valid(reason: &str) -> bool {
    reason.len() <= MAX_CAPABILITY_REQUEST_REASON_LEN
}

fn is_rio_originated_capability_envelope(envelope: &RioEnvelope) -> bool {
    matches!(
        envelope,
        RioEnvelope::CapabilitySnapshot { .. } | RioEnvelope::CapabilityDelta { .. }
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

    match serde_json::from_value::<RioEnvelope>(raw_value) {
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
    envelope: RioEnvelope,
) -> DispatchOutcome {
    if let Some(grant) = &ctx.dcs_attachment {
        if !matches!(
            &envelope,
            RioEnvelope::ToolRequest { .. } | RioEnvelope::Health { .. }
        ) || grant.admit(|| ()).is_err()
        {
            return DispatchOutcome::Close;
        }
    }
    // Reject all non-handshake messages until the client has authenticated.
    if !ctx.authenticated && !matches!(envelope, RioEnvelope::Handshake { .. }) {
        warn!("Rejecting message before handshake authentication");
        return DispatchOutcome::Disconnect {
            reason: DisconnectReason::PreHandshakeMessage,
        };
    }

    match envelope {
        RioEnvelope::Handshake {
            version,
            role,
            capability_stream_v1,
            auth_token,
            audio_ws_port: _,
        } => {
            if version != CONTRACT_VERSION {
                warn!("Version mismatch: {} vs {}", version, CONTRACT_VERSION);
                ctx.rio_connected.store(false, Ordering::SeqCst);
                return DispatchOutcome::Disconnect {
                    reason: DisconnectReason::VersionMismatch,
                };
            }

            let token = auth_token.as_deref().unwrap_or("");
            let legacy_authenticated = ctx
                .expected_token
                .as_ref()
                .is_some_and(|expected| kiki_core::ipc_token::verify_token(expected, token));
            if !legacy_authenticated && token.starts_with(super::dcs_attachment::TOKEN_PREFIX) {
                let runtime = ctx.runtime.read().await;
                ctx.dcs_attachment = ctx
                    .control_socket
                    .and_then(|socket| runtime.dcs_attachments.authenticate(token, socket));
                if role != "rio" || ctx.dcs_attachment.is_none() {
                    return DispatchOutcome::Disconnect {
                        reason: DisconnectReason::AuthFailed,
                    };
                }
                ctx.authenticated = true;
                return DispatchOutcome::Continue;
            }
            if ctx.expected_token.is_some() {
                if !legacy_authenticated {
                    let role_display: String = role.chars().take(32).collect();
                    warn!("IPC auth failed: invalid token from {}", role_display);
                    return DispatchOutcome::Disconnect {
                        reason: DisconnectReason::AuthFailed,
                    };
                }
                debug!("IPC auth succeeded for {}", role);
            }

            ctx.authenticated = true;
            info!("Client handshake: role={}", role);
            if role == "rio" {
                ctx.rio_connected.store(true, Ordering::SeqCst);
                ctx.capability_peer_supported
                    .store(capability_stream_v1.unwrap_or(false), Ordering::SeqCst);
            }
        }
        RioEnvelope::ToolRequest { payload } => {
            let validation_ctx = {
                let wm = ctx.world_model.read().await;
                let mut validation = wm.validation_context();
                // Simulation feeds the same Core-owned freshness calculation.
                // Stale comms must not retain executable recipient authority.
                if ctx.runtime.read().await.simulation.is_some()
                    && wm
                        .sources
                        .get(kiki_core::world_model_types::SOURCE_VAICOM_STATE)
                        .is_none_or(|source| source.realtime_stale())
                {
                    validation.all_recipients.clear();
                    validation.recipients_on_active_freq.clear();
                }
                validation
            };
            let mut rt = ctx.runtime.write().await;
            let response = match &ctx.dcs_attachment {
                Some(grant) if ctx.control_socket.is_some_and(|socket| grant.owns(socket)) => {
                    match grant.admit(|| {
                        if let Some(reason) = super::dcs_attachment::rejection_reason(&payload) {
                            return rt.finish_response(
                                &payload.intent,
                                kiki_core::contracts::ToolResponse {
                                    outcome: Some(kiki_core::contracts::ToolOutcome::Blocked),
                                    version: CONTRACT_VERSION.into(),
                                    executed: false,
                                    blocked_reason: Some(reason.into()),
                                    suggestions: None,
                                    trace_id: payload.trace_id,
                                    timestamp: payload.timestamp,
                                },
                            );
                        }
                        rt.process_tool_request(&validation_ctx, payload)
                    }) {
                        Ok(response) => response,
                        Err(_) => return DispatchOutcome::Close,
                    }
                }
                Some(_) => return DispatchOutcome::Close,
                None => rt.process_tool_request(&validation_ctx, payload),
            };
            drop(rt);
            if ctx
                .dcs_attachment
                .as_ref()
                .is_some_and(|grant| grant.admit(|| ()).is_err())
            {
                return DispatchOutcome::Close;
            }
            let response_envelope = RioEnvelope::ToolResponse { payload: response };
            match serde_json::to_string(&response_envelope) {
                Ok(response_json) => {
                    return send_tool_response(ctx.response_tx, response_json).await;
                }
                Err(error) => {
                    error!("Failed to serialize tool_response envelope: {}", error);
                }
            }
        }
        RioEnvelope::Health { timestamp } => {
            let ack = RioEnvelope::HealthAck { timestamp };
            match serde_json::to_string(&ack) {
                Ok(ack_json) => {
                    let _ = ctx.response_tx.try_send(ack_json);
                }
                Err(error) => {
                    error!("Failed to serialize health_ack envelope: {}", error);
                }
            }
        }
        RioEnvelope::Transcript {
            text,
            speaker,
            is_final,
        } => {
            let mut world = ctx.world_model.write().await;
            publish_rio_transcript(
                &mut world,
                ctx.transcript_tx,
                text.unwrap_or_default(),
                speaker,
                is_final,
            );
        }
        RioEnvelope::RioStatus { state } => {
            info!("Rio status: {}", state);
            let _ = ctx.rio_status_tx.send(state);
        }
        RioEnvelope::CapabilityRequest { reason } => {
            if !is_capability_request_reason_valid(&reason) {
                warn!(
                    "Ignoring capability_request with oversized reason ({} > {})",
                    reason.len(),
                    MAX_CAPABILITY_REQUEST_REASON_LEN
                );
                return DispatchOutcome::Continue;
            }
            // Requests are coalesced into one snapshot by the capability worker.
            // A full or inactive queue must never hold up connection shutdown.
            let _ = ctx
                .capability_request_tx
                .try_send("agent-request".to_string());
        }
        envelope if is_rio_originated_capability_envelope(&envelope) => {
            ctx.counters.ignored_capability_from_rio_count = ctx
                .counters
                .ignored_capability_from_rio_count
                .saturating_add(1);
            if should_log_count(ctx.counters.ignored_capability_from_rio_count) {
                warn!(
                    "Ignoring agent-originated capability snapshot/delta (count: {})",
                    ctx.counters.ignored_capability_from_rio_count
                );
            }
        }
        RioEnvelope::Overlay { payload: _ } => {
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

pub(super) fn publish_rio_transcript(
    world: &mut WorldModel,
    events: &broadcast::Sender<TranscriptEvent>,
    text: String,
    speaker: Option<String>,
    is_final: Option<bool>,
) {
    use kiki_core::transcript::{TranscriptCategory, TranscriptEntry};
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    if let Some(comms) = &mut world.comms {
        comms.transcripts.push(TranscriptEntry {
            text: text.clone(),
            speaker: speaker.clone(),
            category: TranscriptCategory::Rio,
            timestamp,
            is_final,
            confidence: None,
            recipient_class: None,
            session_id: None,
            intent_id: None,
        });
    }
    let _ = events.send(TranscriptEvent {
        text,
        speaker,
        is_final,
        timestamp,
    });
}

async fn send_tool_response(tx: &mpsc::Sender<String>, response: String) -> DispatchOutcome {
    match tokio::time::timeout(std::time::Duration::from_secs(2), tx.send(response)).await {
        Ok(Ok(())) => DispatchOutcome::Continue,
        // Execution may already have happened. Rio must treat the lost response
        // as uncertain and reconnect, never latch a fabricated client fault.
        Ok(Err(_)) | Err(_) => DispatchOutcome::Close,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_api::world_model::CommsState;
    use kiki_core::contracts::{OverlayPayload, ToolRequest, ToolResponse};

    #[tokio::test]
    async fn response_backpressure_closes_without_a_fatal_shutdown_reason() {
        let (tx, mut rx) = mpsc::channel(1);
        tx.send("occupied".into()).await.unwrap();
        assert_eq!(
            send_tool_response(&tx, "result".into()).await,
            DispatchOutcome::Close
        );
        assert_eq!(rx.recv().await.as_deref(), Some("occupied"));
        assert!(rx.try_recv().is_err());
        drop(rx);
        assert_eq!(
            send_tool_response(&tx, "result".into()).await,
            DispatchOutcome::Close
        );
    }

    fn test_runtime_and_world_model() -> (Arc<RwLock<CoreRuntime>>, Arc<RwLock<WorldModel>>) {
        let (command_tx, _command_rx) = mpsc::channel(8);
        let (overlay_tx, _overlay_rx) = broadcast::channel(8);
        let runtime = Arc::new(RwLock::new(CoreRuntime::new(
            command_tx, false, overlay_tx, None, None, None,
        )));
        let world_model = Arc::new(RwLock::new(WorldModel::default()));
        (runtime, world_model)
    }

    fn sample_envelope_type(envelope: &RioEnvelope) -> String {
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
        let snapshot = RioEnvelope::CapabilitySnapshot {
            seq: 1,
            digest: "abc".to_string(),
            entries: Vec::new(),
        };
        let delta = RioEnvelope::CapabilityDelta {
            seq: 2,
            digest: "def".to_string(),
            changed: Vec::new(),
        };
        let request = RioEnvelope::CapabilityRequest {
            reason: "session_start".to_string(),
        };

        assert!(is_rio_originated_capability_envelope(&snapshot));
        assert!(is_rio_originated_capability_envelope(&delta));
        assert!(!is_rio_originated_capability_envelope(&request));
    }

    #[test]
    fn classify_inbound_text_known_envelope() {
        let text = format!(
            r#"{{"type":"handshake","version":"{}","role":"agent","capability_stream_v1":true}}"#,
            CONTRACT_VERSION
        );

        match classify_inbound_text(&text) {
            InboundTextClassification::Envelope(RioEnvelope::Handshake {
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
            expected_context: None,
            version: CONTRACT_VERSION.to_string(),
            intent: "COMMS.TEST".to_string(),
            payload: None,
            context_id: "ctx-test".to_string(),
            trace_id: None,
            timestamp: None,
        };
        let tool_response = ToolResponse {
            outcome: None,
            version: CONTRACT_VERSION.to_string(),
            executed: true,
            blocked_reason: None,
            suggestions: None,
            trace_id: None,
            timestamp: None,
        };

        let samples = vec![
            RioEnvelope::Handshake {
                version: CONTRACT_VERSION.to_string(),
                role: "rio".to_string(),
                capability_stream_v1: Some(true),
                auth_token: None,
                audio_ws_port: None,
            },
            RioEnvelope::ToolRequest {
                payload: tool_request,
            },
            RioEnvelope::ToolResponse {
                payload: tool_response,
            },
            RioEnvelope::Transcript {
                text: Some("hello".to_string()),
                speaker: Some("agent".to_string()),
                is_final: Some(true),
            },
            RioEnvelope::Health {
                timestamp: "now".to_string(),
            },
            RioEnvelope::HealthAck {
                timestamp: "now".to_string(),
            },
            RioEnvelope::Overlay {
                payload: OverlayPayload::Subtitle {
                    version: CONTRACT_VERSION.to_string(),
                    text: "hello".to_string(),
                    severity: None,
                    trace_id: None,
                },
            },
            RioEnvelope::RioStatus {
                state: "ready".to_string(),
            },
            RioEnvelope::CapabilitySnapshot {
                seq: 1,
                digest: "abc".to_string(),
                entries: Vec::new(),
            },
            RioEnvelope::CapabilityDelta {
                seq: 2,
                digest: "def".to_string(),
                changed: Vec::new(),
            },
            RioEnvelope::CapabilityRequest {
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
        let (rio_status_tx, _rio_status_rx) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(true));
        let capability_peer_supported = Arc::new(AtomicBool::new(false));
        let mut counters = InboundCounters::default();

        let mut ctx = InboundDispatchCtx {
            runtime: &runtime,
            world_model: &world_model,
            response_tx: &response_tx,
            capability_request_tx: &capability_request_tx,
            transcript_tx: &transcript_tx,
            rio_status_tx: &rio_status_tx,
            rio_connected: &rio_connected,
            capability_peer_supported: &capability_peer_supported,
            counters: &mut counters,
            expected_token: &None,
            authenticated: true,
            dcs_attachment: None,
            control_socket: None,
        };

        let outcome = handle_inbound_envelope(
            &mut ctx,
            RioEnvelope::Handshake {
                version: "999.0.0".to_string(),
                role: "rio".to_string(),
                capability_stream_v1: Some(true),
                auth_token: None,
                audio_ws_port: None,
            },
        )
        .await;

        assert_eq!(
            outcome,
            DispatchOutcome::Disconnect {
                reason: DisconnectReason::VersionMismatch
            }
        );
        assert!(!rio_connected.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn capability_request_oversized_reason_is_ignored() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (response_tx, _response_rx) = mpsc::channel(8);
        let (capability_request_tx, mut capability_request_rx) = mpsc::channel(8);
        let (transcript_tx, _transcript_rx) = broadcast::channel(8);
        let (rio_status_tx, _rio_status_rx) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(true));
        let capability_peer_supported = Arc::new(AtomicBool::new(false));
        let mut counters = InboundCounters::default();

        let mut ctx = InboundDispatchCtx {
            runtime: &runtime,
            world_model: &world_model,
            response_tx: &response_tx,
            capability_request_tx: &capability_request_tx,
            transcript_tx: &transcript_tx,
            rio_status_tx: &rio_status_tx,
            rio_connected: &rio_connected,
            capability_peer_supported: &capability_peer_supported,
            counters: &mut counters,
            expected_token: &None,
            authenticated: true,
            dcs_attachment: None,
            control_socket: None,
        };

        let outcome = handle_inbound_envelope(
            &mut ctx,
            RioEnvelope::CapabilityRequest {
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
        let (rio_status_tx, _rio_status_rx) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(true));
        let capability_peer_supported = Arc::new(AtomicBool::new(false));
        let mut counters = InboundCounters::default();

        let mut ctx = InboundDispatchCtx {
            runtime: &runtime,
            world_model: &world_model,
            response_tx: &response_tx,
            capability_request_tx: &capability_request_tx,
            transcript_tx: &transcript_tx,
            rio_status_tx: &rio_status_tx,
            rio_connected: &rio_connected,
            capability_peer_supported: &capability_peer_supported,
            counters: &mut counters,
            expected_token: &None,
            authenticated: true,
            dcs_attachment: None,
            control_socket: None,
        };

        let outcome = handle_inbound_envelope(
            &mut ctx,
            RioEnvelope::CapabilityRequest {
                reason: "session_start".to_string(),
            },
        )
        .await;

        assert_eq!(outcome, DispatchOutcome::Continue);
        assert!(rio_connected.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn application_optional_capability_notification_does_not_block() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (response_tx, _response_rx) = mpsc::channel(8);
        let (capability_request_tx, capability_request_rx) = mpsc::channel::<String>(1);
        let _capability_request_rx = capability_request_rx;
        capability_request_tx.try_send("pending".into()).unwrap();
        let (transcript_tx, _transcript_rx) = broadcast::channel(8);
        let (rio_status_tx, _rio_status_rx) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(true));
        let capability_peer_supported = Arc::new(AtomicBool::new(false));
        let mut counters = InboundCounters::default();

        let mut ctx = InboundDispatchCtx {
            runtime: &runtime,
            world_model: &world_model,
            response_tx: &response_tx,
            capability_request_tx: &capability_request_tx,
            transcript_tx: &transcript_tx,
            rio_status_tx: &rio_status_tx,
            rio_connected: &rio_connected,
            capability_peer_supported: &capability_peer_supported,
            counters: &mut counters,
            expected_token: &None,
            authenticated: true,
            dcs_attachment: None,
            control_socket: None,
        };

        let outcome = tokio::time::timeout(
            std::time::Duration::from_millis(100),
            handle_inbound_envelope(
                &mut ctx,
                RioEnvelope::CapabilityRequest {
                    reason: "session_start".to_string(),
                },
            ),
        )
        .await
        .expect("optional notification must not block control dispatch");

        assert_eq!(outcome, DispatchOutcome::Continue);
        assert!(rio_connected.load(Ordering::SeqCst));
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
        let (rio_status_tx, _rio_status_rx) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(true));
        let capability_peer_supported = Arc::new(AtomicBool::new(false));
        let mut counters = InboundCounters::default();

        let mut ctx = InboundDispatchCtx {
            runtime: &runtime,
            world_model: &world_model,
            response_tx: &response_tx,
            capability_request_tx: &capability_request_tx,
            transcript_tx: &transcript_tx,
            rio_status_tx: &rio_status_tx,
            rio_connected: &rio_connected,
            capability_peer_supported: &capability_peer_supported,
            counters: &mut counters,
            expected_token: &None,
            authenticated: true,
            dcs_attachment: None,
            control_socket: None,
        };

        let outcome = handle_inbound_envelope(
            &mut ctx,
            RioEnvelope::Transcript {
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
    async fn rio_originated_overlay_counter_increments() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (response_tx, _response_rx) = mpsc::channel(8);
        let (capability_request_tx, _capability_request_rx) = mpsc::channel(8);
        let (transcript_tx, _transcript_rx) = broadcast::channel(8);
        let (rio_status_tx, _rio_status_rx) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(true));
        let capability_peer_supported = Arc::new(AtomicBool::new(false));
        let mut counters = InboundCounters::default();

        let mut ctx = InboundDispatchCtx {
            runtime: &runtime,
            world_model: &world_model,
            response_tx: &response_tx,
            capability_request_tx: &capability_request_tx,
            transcript_tx: &transcript_tx,
            rio_status_tx: &rio_status_tx,
            rio_connected: &rio_connected,
            capability_peer_supported: &capability_peer_supported,
            counters: &mut counters,
            expected_token: &None,
            authenticated: true,
            dcs_attachment: None,
            control_socket: None,
        };

        let _ = handle_inbound_envelope(
            &mut ctx,
            RioEnvelope::Overlay {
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
        rio_status_tx: &'a broadcast::Sender<String>,
        rio_connected: &'a Arc<AtomicBool>,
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
            rio_status_tx,
            rio_connected,
            capability_peer_supported,
            counters,
            expected_token,
            authenticated,
            dcs_attachment: None,
            control_socket: None,
        }
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    #[tokio::test]
    async fn live_feedback_precedes_failed_send_but_requires_admission() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (response_tx, _): (mpsc::Sender<String>, _) = mpsc::channel(8);
        let (capability_request_tx, _) = mpsc::channel(8);
        let (transcript_tx, _) = broadcast::channel(8);
        let (rio_status_tx, _) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(false));
        let capability_peer_supported = Arc::new(AtomicBool::new(false));
        let mut counters = InboundCounters::default();
        let token: Option<Arc<str>> = None;

        let mut ctx = make_ctx(
            &runtime,
            &world_model,
            &response_tx,
            &capability_request_tx,
            &transcript_tx,
            &rio_status_tx,
            &rio_connected,
            &capability_peer_supported,
            &mut counters,
            &token,
            true,
        );

        let mut core = runtime.write().await;
        let (output, mut cards) = broadcast::channel(8);
        core.live_feedback = crate::live_feedback::LiveFeedback::new(output);
        let plays = crate::live_feedback::record(&mut core, true);
        let lease = core
            .dcs_attachments
            .issue(
                crate::supervisor::RioLaunchRetirement::attachment_fixture(),
                |_, _, _| true,
            )
            .unwrap();
        drop(core);
        let addr = "127.0.0.1:7201".parse().unwrap();
        ctx.control_socket = Some((addr, addr));
        ctx.dcs_attachment = lease.weak_grant().upgrade();
        let request = || RioEnvelope::ToolRequest {
            payload: ToolRequest {
                version: CONTRACT_VERSION.into(),
                trace_id: None,
                expected_context: None,
                intent: "TEST.OUT_OF_SCOPE".into(),
                context_id: "test".into(),
                payload: None,
                timestamp: None,
            },
        };
        // The response receiver was dropped. Scope rejection still belongs to the host.
        assert_eq!(
            handle_inbound_envelope(&mut ctx, request()).await,
            DispatchOutcome::Close
        );
        assert_eq!(*plays.lock(), [crate::audio::SfxId::EarconBlocked]);
        assert!(matches!(cards.try_recv(), Ok(OverlayPayload::CommsCard {
            status: kiki_core::contracts::OverlayStatus::Blocked,
            blocked_reason: Some(reason), trace_id: None, ..
        }) if reason == "INTENT_UNKNOWN"));
        drop(lease);
        assert_eq!(
            handle_inbound_envelope(&mut ctx, request()).await,
            DispatchOutcome::Close
        );
        assert_eq!(plays.lock().len(), 1);
        assert!(cards.try_recv().is_err());
        ctx.dcs_attachment = None;
        let mut validation = world_model.write().await;
        validation.snapshot_v2.derived.phase = kiki_core::context::FlightPhase::Approach;
        drop(validation);
        let start = RioEnvelope::ToolRequest {
            payload: ToolRequest {
                version: CONTRACT_VERSION.into(),
                trace_id: None,
                expected_context: None,
                intent: "CHK.LANDING".into(),
                context_id: "test".into(),
                payload: Some(serde_json::json!({"action":"start"})),
                timestamp: None,
            },
        };
        assert_eq!(
            handle_inbound_envelope(&mut ctx, start).await,
            DispatchOutcome::Close
        );
        assert_eq!(
            plays.lock().last(),
            Some(&crate::audio::SfxId::EarconConfirmed)
        );
        assert_eq!(plays.lock().len(), 2);
    }

    #[tokio::test]
    async fn auth_handshake_with_correct_token_succeeds() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (response_tx, _): (mpsc::Sender<String>, _) = mpsc::channel(8);
        let (capability_request_tx, _) = mpsc::channel(8);
        let (transcript_tx, _) = broadcast::channel(8);
        let (rio_status_tx, _) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(false));
        let capability_peer_supported = Arc::new(AtomicBool::new(false));
        let mut counters = InboundCounters::default();
        let token: Option<Arc<str>> = Some(Arc::from("correct-token"));

        let mut ctx = make_ctx(
            &runtime,
            &world_model,
            &response_tx,
            &capability_request_tx,
            &transcript_tx,
            &rio_status_tx,
            &rio_connected,
            &capability_peer_supported,
            &mut counters,
            &token,
            false,
        );

        let outcome = handle_inbound_envelope(
            &mut ctx,
            RioEnvelope::Handshake {
                version: CONTRACT_VERSION.to_string(),
                role: "rio".to_string(),
                capability_stream_v1: None,
                auth_token: Some("correct-token".to_string()),
                audio_ws_port: None,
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
        let (rio_status_tx, _) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(false));
        let capability_peer_supported = Arc::new(AtomicBool::new(false));
        let mut counters = InboundCounters::default();
        let token: Option<Arc<str>> = Some(Arc::from("correct-token"));

        let mut ctx = make_ctx(
            &runtime,
            &world_model,
            &response_tx,
            &capability_request_tx,
            &transcript_tx,
            &rio_status_tx,
            &rio_connected,
            &capability_peer_supported,
            &mut counters,
            &token,
            false,
        );

        let outcome = handle_inbound_envelope(
            &mut ctx,
            RioEnvelope::Handshake {
                version: CONTRACT_VERSION.to_string(),
                role: "rio".to_string(),
                capability_stream_v1: None,
                auth_token: Some("wrong-token".to_string()),
                audio_ws_port: None,
            },
        )
        .await;

        assert_eq!(
            outcome,
            DispatchOutcome::Disconnect {
                reason: DisconnectReason::AuthFailed
            }
        );
        assert!(!ctx.authenticated);
    }

    #[tokio::test]
    async fn auth_handshake_with_missing_token_disconnects() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (response_tx, _): (mpsc::Sender<String>, _) = mpsc::channel(8);
        let (capability_request_tx, _) = mpsc::channel(8);
        let (transcript_tx, _) = broadcast::channel(8);
        let (rio_status_tx, _) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(false));
        let capability_peer_supported = Arc::new(AtomicBool::new(false));
        let mut counters = InboundCounters::default();
        let token: Option<Arc<str>> = Some(Arc::from("correct-token"));

        let mut ctx = make_ctx(
            &runtime,
            &world_model,
            &response_tx,
            &capability_request_tx,
            &transcript_tx,
            &rio_status_tx,
            &rio_connected,
            &capability_peer_supported,
            &mut counters,
            &token,
            false,
        );

        let outcome = handle_inbound_envelope(
            &mut ctx,
            RioEnvelope::Handshake {
                version: CONTRACT_VERSION.to_string(),
                role: "rio".to_string(),
                capability_stream_v1: None,
                auth_token: None,
                audio_ws_port: None,
            },
        )
        .await;

        assert_eq!(
            outcome,
            DispatchOutcome::Disconnect {
                reason: DisconnectReason::AuthFailed
            }
        );
        assert!(!ctx.authenticated);
    }

    #[tokio::test]
    async fn non_handshake_before_auth_disconnects() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (response_tx, _): (mpsc::Sender<String>, _) = mpsc::channel(8);
        let (capability_request_tx, _) = mpsc::channel(8);
        let (transcript_tx, _) = broadcast::channel(8);
        let (rio_status_tx, _) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(false));
        let capability_peer_supported = Arc::new(AtomicBool::new(false));
        let mut counters = InboundCounters::default();
        let token: Option<Arc<str>> = Some(Arc::from("correct-token"));

        let mut ctx = make_ctx(
            &runtime,
            &world_model,
            &response_tx,
            &capability_request_tx,
            &transcript_tx,
            &rio_status_tx,
            &rio_connected,
            &capability_peer_supported,
            &mut counters,
            &token,
            false,
        );

        let outcome = handle_inbound_envelope(
            &mut ctx,
            RioEnvelope::Health {
                timestamp: "now".to_string(),
            },
        )
        .await;

        assert_eq!(
            outcome,
            DispatchOutcome::Disconnect {
                reason: DisconnectReason::PreHandshakeMessage
            }
        );
    }

    #[tokio::test]
    async fn no_token_configured_skips_auth_check() {
        let (runtime, world_model) = test_runtime_and_world_model();
        let (response_tx, _): (mpsc::Sender<String>, _) = mpsc::channel(8);
        let (capability_request_tx, _) = mpsc::channel(8);
        let (transcript_tx, _) = broadcast::channel(8);
        let (rio_status_tx, _) = broadcast::channel(8);
        let rio_connected = Arc::new(AtomicBool::new(false));
        let capability_peer_supported = Arc::new(AtomicBool::new(false));
        let mut counters = InboundCounters::default();
        let no_token: Option<Arc<str>> = None;

        let mut ctx = make_ctx(
            &runtime,
            &world_model,
            &response_tx,
            &capability_request_tx,
            &transcript_tx,
            &rio_status_tx,
            &rio_connected,
            &capability_peer_supported,
            &mut counters,
            &no_token,
            true, // pre-authenticated when no token configured
        );

        let outcome = handle_inbound_envelope(
            &mut ctx,
            RioEnvelope::Handshake {
                version: CONTRACT_VERSION.to_string(),
                role: "rio".to_string(),
                capability_stream_v1: None,
                auth_token: None,
                audio_ws_port: None,
            },
        )
        .await;

        assert_eq!(outcome, DispatchOutcome::Continue);
    }
}
