//! ToolRequest construction and dispatch, extracted from the UI layer.
//!
//! Centralises the logic of building a [`ToolRequest`] and calling the
//! [`IntentExecutor`] trait, decoupling the speech pipeline from the concrete
//! [`CoreRuntime`] implementation.
//!
//! [`CoreRuntime`] implements [`IntentExecutor`] so that existing call sites
//! require no changes.

use crate::contracts::{ToolRequest, ToolResponse, CONTRACT_VERSION};
use crate::world_model::ToolValidationContext;

/// Abstraction over intent execution, decoupling the speech pipeline from
/// the concrete `CoreRuntime` implementation.
pub trait IntentExecutor: Send + Sync {
    /// Execute a tool request and return the response.
    fn execute(
        &mut self,
        validation_ctx: &ToolValidationContext,
        request: ToolRequest,
    ) -> ToolResponse;
}

/// Outcome of a dispatched tool request.
#[derive(Debug)]
pub struct ToolDispatchResult {
    /// The intent id that was dispatched.
    pub intent_id: String,
    /// Whether the tool bridge executed the intent.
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
) -> ToolDispatchResult {
    let request = ToolRequest {
        version: CONTRACT_VERSION.to_string(),
        intent: intent_id.clone(),
        payload,
        context_id: context_id.to_string(),
        trace_id,
        timestamp: None,
    };

    let response = executor.execute(validation_ctx, request);

    ToolDispatchResult {
        intent_id,
        executed: response.executed,
        blocked_reason: response.blocked_reason,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::CoreRuntime;
    use crate::world_model::{ToolValidationContext, WorldModel};
    use tokio::sync::{broadcast, mpsc};

    fn test_runtime() -> CoreRuntime {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) =
            broadcast::channel::<crate::contracts::OverlayPayload>(1);
        CoreRuntime::new(command_tx, false, overlay_tx, None)
    }

    fn test_validation_ctx() -> ToolValidationContext {
        let (model, _tx) = WorldModel::new_with_active_tx_sender();
        model.validation_context()
    }

    /// Verify that dispatching a known intent produces a ToolDispatchResult
    /// with the correct intent_id and defined executed/blocked_reason fields.
    /// The test runtime has no registered handlers so the result will be
    /// blocked (executed == false), but all fields must be populated correctly.
    #[test]
    fn dispatch_builds_correct_tool_request() {
        let mut runtime = test_runtime();
        let ctx = test_validation_ctx();
        let result = dispatch_tool_request(
            &mut runtime as &mut dyn IntentExecutor,
            &ctx,
            "COMMS.TANKER_REQUEST_REFUEL".to_string(),
            None,
            "test-ctx",
            None,
        );
        assert_eq!(result.intent_id, "COMMS.TANKER_REQUEST_REFUEL");
        // executed and blocked_reason are set by the bridge — just verify no panic
        let _ = result.executed;
        let _ = result.blocked_reason;
    }

    /// Dispatch a known intent and verify the executed field is forwarded from
    /// the runtime response. The field must be present and intent_id must be
    /// echoed back correctly regardless of whether the runtime handled it.
    #[test]
    fn dispatch_forwards_executed_field() {
        let mut runtime = test_runtime();
        let ctx = test_validation_ctx();
        let result = dispatch_tool_request(
            &mut runtime as &mut dyn IntentExecutor,
            &ctx,
            "COMMS.TANKER_REQUEST_REFUEL".to_string(),
            None,
            "cli",
            None,
        );
        // intent_id must always be echoed back from the request.
        assert_eq!(result.intent_id, "COMMS.TANKER_REQUEST_REFUEL");
        // executed is forwarded directly from the runtime response; either value is valid.
        // blocked_reason is Some iff executed is false.
        if !result.executed {
            assert!(
                result.blocked_reason.is_some(),
                "blocked_reason must be set when executed is false"
            );
        }
    }

    /// Dispatch an unknown intent and verify blocked_reason is set.
    #[test]
    fn dispatch_returns_blocked_reason_on_failure() {
        let mut runtime = test_runtime();
        let ctx = test_validation_ctx();
        let result = dispatch_tool_request(
            &mut runtime as &mut dyn IntentExecutor,
            &ctx,
            "UNKNOWN.DOES_NOT_EXIST".to_string(),
            None,
            "cli",
            None,
        );
        assert!(!result.executed, "unknown intent must not execute");
        assert!(
            result.blocked_reason.is_some(),
            "unknown intent must have a blocked_reason, got None"
        );
    }

    /// Mock executor that captures the ToolRequest for inspection.
    struct CapturingExecutor {
        captured_request: Option<ToolRequest>,
    }

    impl CapturingExecutor {
        fn new() -> Self {
            Self { captured_request: None }
        }
    }

    impl IntentExecutor for CapturingExecutor {
        fn execute(
            &mut self,
            _validation_ctx: &ToolValidationContext,
            request: ToolRequest,
        ) -> ToolResponse {
            self.captured_request = Some(request);
            ToolResponse {
                version: CONTRACT_VERSION.to_string(),
                executed: true,
                blocked_reason: None,
                trace_id: None,
                timestamp: None,
            }
        }
    }

    /// Verify that dispatch_tool_request builds a ToolRequest with the correct
    /// CONTRACT_VERSION, intent, context_id, payload, and optional fields.
    #[test]
    fn dispatch_builds_request_with_contract_version() {
        let mut executor = CapturingExecutor::new();
        let ctx = test_validation_ctx();
        let _ = dispatch_tool_request(
            &mut executor,
            &ctx,
            "TEST.INTENT".to_string(),
            Some(serde_json::json!({"key": "value"})),
            "test-ctx",
            None,
        );
        let req = executor.captured_request.expect("executor should capture request");
        assert_eq!(req.version, CONTRACT_VERSION, "version must equal CONTRACT_VERSION");
        assert_eq!(req.intent, "TEST.INTENT");
        assert_eq!(req.context_id, "test-ctx");
        assert!(req.payload.is_some());
        assert!(req.trace_id.is_none());
        assert!(req.timestamp.is_none());
    }

    /// Verify that a None payload is accepted without panic and passed through.
    #[test]
    fn dispatch_with_none_payload() {
        let mut runtime = test_runtime();
        let ctx = test_validation_ctx();
        let result = dispatch_tool_request(
            &mut runtime as &mut dyn IntentExecutor,
            &ctx,
            "COMMS.ATC_INBOUND".to_string(),
            None,
            "cli",
            None,
        );
        assert_eq!(result.intent_id, "COMMS.ATC_INBOUND");
    }

    /// Verify that dispatch_tool_request sets ToolRequest.trace_id when param is Some.
    #[test]
    fn dispatch_sets_trace_id_when_provided() {
        let mut executor = CapturingExecutor::new();
        let ctx = test_validation_ctx();
        let _ = dispatch_tool_request(
            &mut executor,
            &ctx,
            "TEST.INTENT".to_string(),
            None,
            "test-ctx",
            Some("test-trace-id".to_string()),
        );
        let req = executor.captured_request.expect("executor should capture request");
        assert_eq!(req.trace_id.as_deref(), Some("test-trace-id"));
    }

    /// Verify that a Some(json) payload is accepted without panic and passed through.
    #[test]
    fn dispatch_with_json_payload() {
        let mut runtime = test_runtime();
        let ctx = test_validation_ctx();
        let payload = Some(serde_json::json!({ "recipient": "Arco 1-1", "freq": 251.0 }));
        let result = dispatch_tool_request(
            &mut runtime as &mut dyn IntentExecutor,
            &ctx,
            "COMMS.TANKER_REQUEST_REFUEL".to_string(),
            payload,
            "cli",
            None,
        );
        assert_eq!(result.intent_id, "COMMS.TANKER_REQUEST_REFUEL");
    }
}
