//! ToolRequest construction and dispatch, extracted from the UI layer.
//!
//! Centralises the logic of building a [`ToolRequest`] and calling the
//! [`IntentExecutor`] trait, decoupling the speech pipeline from the concrete
//! [`CoreRuntime`] implementation.
//!
//! [`CoreRuntime`] implements [`IntentExecutor`] so that existing call sites
//! require no changes.

use kiki_core::contracts::{ToolOutcome, ToolRequest, ToolResponse, CONTRACT_VERSION};
use kiki_core::routing::CommAudience;
use kiki_core::world_model_types::ToolValidationContext;

/// Abstraction over intent execution, decoupling the speech pipeline from
/// the concrete `CoreRuntime` implementation.
pub trait IntentExecutor: Send + Sync {
    /// Execute a tool request and return the response.
    fn execute(
        &mut self,
        validation_ctx: &ToolValidationContext,
        request: ToolRequest,
        audience: Option<CommAudience>,
    ) -> ToolResponse;
}

/// Outcome of a dispatched tool request.
#[derive(Debug)]
pub struct ToolDispatchResult {
    /// The intent id that was dispatched.
    pub intent_id: String,
    /// Core result, falling back to the legacy flag only for older responses.
    pub outcome: ToolOutcome,
    /// Legacy success flag: true for queue admission or synchronous completion.
    pub executed: bool,
    /// Reason the request was blocked, if it was not executed.
    pub blocked_reason: Option<String>,
}

/// Build a [`ToolRequest`] and dispatch it through the given [`IntentExecutor`].
///
/// This is the single place that couples the speech pipeline to the tool bridge.
/// Callers (e.g. the PTT event loop) are responsible for acquiring the write
/// lock on the executor before calling this function.
pub fn dispatch_tool_request(
    executor: &mut dyn IntentExecutor,
    validation_ctx: &ToolValidationContext,
    intent_id: String,
    payload: Option<serde_json::Value>,
    context_id: &str,
    trace_id: Option<String>,
    audience: Option<CommAudience>,
) -> ToolDispatchResult {
    let request = ToolRequest {
        expected_context: None,
        version: CONTRACT_VERSION.to_string(),
        intent: intent_id.clone(),
        payload,
        context_id: context_id.to_string(),
        trace_id,
        timestamp: None,
    };

    let response = executor.execute(validation_ctx, request, audience);

    ToolDispatchResult {
        intent_id,
        outcome: response.outcome.unwrap_or(if response.executed {
            ToolOutcome::Executed
        } else {
            ToolOutcome::Blocked
        }),
        executed: response.executed,
        blocked_reason: response.blocked_reason,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_core::context::FlightPhase;
    use kiki_core::world_model_types::ActiveTx;

    fn mock_validation_ctx() -> ToolValidationContext {
        ToolValidationContext {
            active_tx: ActiveTx::None,
            radio_freqs_khz: vec![],
            recipients_on_active_freq: vec![],
            all_recipients: vec![],
            weight_on_wheels: None,
            active_radio_is_intercom: false,
            current_phase: FlightPhase::Startup,
            phase_confidence: 0.0,
            phase_gate_has_finite_lua_ias: false,
        }
    }

    /// Mock executor that captures the ToolRequest for inspection.
    struct CapturingExecutor {
        captured_request: Option<ToolRequest>,
    }

    impl CapturingExecutor {
        fn new() -> Self {
            Self {
                captured_request: None,
            }
        }
    }

    impl IntentExecutor for CapturingExecutor {
        fn execute(
            &mut self,
            _validation_ctx: &ToolValidationContext,
            request: ToolRequest,
            _audience: Option<CommAudience>,
        ) -> ToolResponse {
            self.captured_request = Some(request);
            ToolResponse {
                outcome: None,
                version: CONTRACT_VERSION.to_string(),
                executed: true,
                blocked_reason: None,
                suggestions: None,
                trace_id: None,
                timestamp: None,
            }
        }
    }

    #[test]
    fn dispatch_builds_request_with_contract_version() {
        let mut executor = CapturingExecutor::new();
        let ctx = mock_validation_ctx();
        let _ = dispatch_tool_request(
            &mut executor,
            &ctx,
            "TEST.INTENT".to_string(),
            Some(serde_json::json!({"key": "value"})),
            "test-ctx",
            None,
            None,
        );
        let req = executor
            .captured_request
            .expect("executor should capture request");
        assert_eq!(
            req.version, CONTRACT_VERSION,
            "version must equal CONTRACT_VERSION"
        );
        assert_eq!(req.intent, "TEST.INTENT");
        assert_eq!(req.context_id, "test-ctx");
        assert!(req.payload.is_some());
        assert!(req.trace_id.is_none());
        assert!(req.timestamp.is_none());
    }

    #[test]
    fn dispatch_sets_trace_id_when_provided() {
        let mut executor = CapturingExecutor::new();
        let ctx = mock_validation_ctx();
        let _ = dispatch_tool_request(
            &mut executor,
            &ctx,
            "TEST.INTENT".to_string(),
            None,
            "test-ctx",
            Some("test-trace-id".to_string()),
            None,
        );
        let req = executor
            .captured_request
            .expect("executor should capture request");
        assert_eq!(req.trace_id.as_deref(), Some("test-trace-id"));
    }

    #[test]
    fn dispatch_with_none_payload_passes_through() {
        let mut executor = CapturingExecutor::new();
        let ctx = mock_validation_ctx();
        let result = dispatch_tool_request(
            &mut executor,
            &ctx,
            "COMMS.ATC_INBOUND".to_string(),
            None,
            "cli",
            None,
            None,
        );
        assert_eq!(result.intent_id, "COMMS.ATC_INBOUND");
        assert!(result.executed);
        let req = executor
            .captured_request
            .expect("executor should capture request");
        assert!(req.payload.is_none());
    }

    #[test]
    fn dispatch_with_json_payload_passes_through() {
        let mut executor = CapturingExecutor::new();
        let ctx = mock_validation_ctx();
        let payload = Some(serde_json::json!({ "recipient": "Arco 1-1", "freq": 251.0 }));
        let result = dispatch_tool_request(
            &mut executor,
            &ctx,
            "COMMS.TANKER_REQUEST_REFUEL".to_string(),
            payload,
            "cli",
            None,
            None,
        );
        assert_eq!(result.intent_id, "COMMS.TANKER_REQUEST_REFUEL");
        assert!(result.executed);
    }
}
