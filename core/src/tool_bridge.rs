use crate::context::ContextSnapshot;

pub struct ToolBridge;

pub struct ToolRequest {
    pub intent: String,
}

pub struct ToolResult {
    pub executed: bool,
    pub reason: Option<String>,
}

impl ToolRequest {
    pub fn new(intent: &str) -> Self {
        Self {
            intent: intent.to_string(),
        }
    }
}

impl ToolBridge {
    pub fn new() -> Self {
        Self
    }

    pub fn execute(&self, _snapshot: &ContextSnapshot, _request: ToolRequest) -> ToolResult {
        ToolResult {
            executed: false,
            reason: Some("NOT_IMPLEMENTED".to_string()),
        }
    }
}
