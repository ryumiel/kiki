use kiki_core::contracts::{ToolRequest, ToolResponse};
use kiki_core::intents::capabilities::CallabilityEntry;
use kiki_core::intents::catalog::RecipientClass;
use kiki_core::world_model_types::ToolValidationContext;

/// Trait abstracting the runtime operations needed by the HTTP API.
///
/// Implemented by `CoreRuntime` in the root crate to decouple the API
/// layer from the concrete runtime.
pub trait ApiRuntime: Send + Sync {
    /// Catalog and invocation for the locally authenticated Core tool interface.
    fn local_tool_catalog(&self, _world: &crate::world_model::WorldModel) -> serde_json::Value {
        serde_json::json!({"tools": [], "binding": null})
    }

    fn call_local_read(
        &self,
        _world: &crate::world_model::WorldModel,
        _name: &str,
        _arguments: &serde_json::Value,
        _binding: &serde_json::Value,
    ) -> Option<serde_json::Value> {
        None
    }

    fn call_local_observed_read(
        &self,
        _world: &crate::world_model::WorldModel,
        _name: &str,
        _arguments: &serde_json::Value,
        _binding: &serde_json::Value,
    ) -> Option<serde_json::Value> {
        None
    }

    fn call_local_tool(
        &mut self,
        _world: &crate::world_model::WorldModel,
        _name: &str,
        _arguments: &serde_json::Value,
        _binding: &serde_json::Value,
        _trace_id: Option<&str>,
    ) -> Option<serde_json::Value> {
        None
    }

    fn process_tool_request(
        &mut self,
        validation_ctx: &ToolValidationContext,
        request: ToolRequest,
    ) -> ToolResponse;

    fn resolve_capabilities(
        &self,
        validation_ctx: &ToolValidationContext,
        recipient_class_filter: Option<RecipientClass>,
    ) -> Vec<CallabilityEntry>;
}
