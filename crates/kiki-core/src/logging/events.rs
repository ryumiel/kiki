use serde::Serialize;

#[derive(Serialize)]
pub struct ToolLog<'a> {
    pub intent: &'a str,
    pub executed: bool,
    pub outcome: Option<crate::contracts::ToolOutcome>,
    pub blocked_reason: Option<&'a str>,
    pub trace_id: Option<&'a str>,
}

pub fn format_tool_log(log: ToolLog<'_>) -> String {
    serde_json::to_string(&log).unwrap_or_else(|_| "{}".to_string())
}

/// A session event serialized as a flat JSON object.
///
/// The `kind` tag and all variant fields are merged with `timestamp_ms` into a
/// single top-level object. For example, a `ToolExecuted` event serializes as:
///
/// ```json
/// {
///   "timestamp_ms": 1700000000000,
///   "kind": "ToolExecuted",
///   "intent": "some.intent",
///   "executed": true,
///   "trace_id": null
/// }
/// ```
///
/// And an `Error` event serializes as:
///
/// ```json
/// {
///   "timestamp_ms": 1700000000000,
///   "kind": "Error",
///   "message": "something went wrong"
/// }
/// ```
pub struct SessionEvent {
    pub timestamp_ms: u64,
    pub kind: SessionEventKind,
}

#[derive(Serialize)]
#[serde(tag = "kind")]
pub enum SessionEventKind {
    ToolExecuted {
        intent: String,
        executed: bool,
        outcome: Option<crate::contracts::ToolOutcome>,
        blocked_reason: Option<String>,
        trace_id: Option<String>,
    },
    Error {
        message: String,
    },
}

impl Serialize for SessionEvent {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        // Serialize kind to a Value so we can inspect its fields
        let kind_val = serde_json::to_value(&self.kind).map_err(serde::ser::Error::custom)?;
        // kind_val is {"kind": "ToolExecuted", "payload": {...}}
        // We merge timestamp_ms into the same flat object
        let map = kind_val.as_object().ok_or_else(|| {
            serde::ser::Error::custom("SessionEventKind did not serialize to an object")
        })?;
        let mut s = serializer.serialize_map(Some(1 + map.len()))?;
        s.serialize_entry("timestamp_ms", &self.timestamp_ms)?;
        for (k, v) in map {
            s.serialize_entry(k, v)?;
        }
        s.end()
    }
}

impl SessionEvent {
    pub fn now(kind: SessionEventKind) -> Self {
        use std::time::{SystemTime, UNIX_EPOCH};
        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        Self { timestamp_ms, kind }
    }
}
