use serde::Serialize;

#[derive(Serialize)]
pub struct ToolLog<'a> {
    pub intent: &'a str,
    pub executed: bool,
    pub blocked_reason: Option<&'a str>,
    pub trace_id: Option<&'a str>,
}

pub fn format_tool_log(log: ToolLog<'_>) -> String {
    serde_json::to_string(&log).unwrap_or_else(|_| "{}".to_string())
}
