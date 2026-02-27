//! ToolRequest construction and dispatch, extracted from the UI layer.
//!
//! Centralises the logic of building a [`ToolRequest`] and calling
//! [`CoreRuntime::process_tool_request`] so that the PTT event loop and any
//! other callers do not need to know about `CONTRACT_VERSION` or the request
//! struct fields.

use crate::contracts::{ToolRequest, CONTRACT_VERSION};
use crate::runtime::CoreRuntime;
use crate::world_model::ToolValidationContext;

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

/// Build a [`ToolRequest`] and dispatch it through the given [`CoreRuntime`].
///
/// This is the single place that couples the speech pipeline to the tool bridge.
/// Callers (e.g. the PTT event loop) are responsible for acquiring the write
/// lock on the runtime before calling this function.
pub fn dispatch_tool_request(
    runtime: &mut CoreRuntime,
    validation_ctx: &ToolValidationContext,
    intent_id: String,
    payload: Option<serde_json::Value>,
    context_id: &str,
) -> ToolDispatchResult {
    let request = ToolRequest {
        version: CONTRACT_VERSION.to_string(),
        intent: intent_id.clone(),
        payload,
        context_id: context_id.to_string(),
        trace_id: None,
        timestamp: None,
    };

    let response = runtime.process_tool_request(validation_ctx, request);

    ToolDispatchResult {
        intent_id,
        executed: response.executed,
        blocked_reason: response.blocked_reason,
    }
}
