use jsonschema::JSONSchema;
use serde_json::Value;

pub struct ToolSchemaValidator {
    request: JSONSchema,
    response: JSONSchema,
}

impl Default for ToolSchemaValidator {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolSchemaValidator {
    pub fn new() -> Self {
        let request_schema = load_schema("tool-request.schema.json");
        let response_schema = load_schema("tool-response.schema.json");

        let request = JSONSchema::options()
            .should_validate_formats(true)
            .compile(&request_schema)
            .expect("invalid tool request schema");
        let response = JSONSchema::options()
            .should_validate_formats(true)
            .compile(&response_schema)
            .expect("invalid tool response schema");

        Self { request, response }
    }

    pub fn validate_request(&self, payload: &Value) -> Result<(), Vec<String>> {
        self.validate(&self.request, payload)
    }

    pub fn validate_response(&self, payload: &Value) -> Result<(), Vec<String>> {
        self.validate(&self.response, payload)
    }

    pub fn validate_request_struct<T: serde::Serialize>(
        &self,
        payload: &T,
    ) -> Result<(), Vec<String>> {
        let value = serde_json::to_value(payload).map_err(|error| vec![error.to_string()])?;
        self.validate(&self.request, &value)
    }

    pub fn validate_response_struct<T: serde::Serialize>(
        &self,
        payload: &T,
    ) -> Result<(), Vec<String>> {
        let value = serde_json::to_value(payload).map_err(|error| vec![error.to_string()])?;
        self.validate(&self.response, &value)
    }

    fn validate(&self, schema: &JSONSchema, payload: &Value) -> Result<(), Vec<String>> {
        match schema.validate(payload) {
            Ok(_) => Ok(()),
            Err(errors) => Err(errors.map(|error| error.to_string()).collect()),
        }
    }
}

fn load_schema(file: &str) -> Value {
    let path = format!("{}/../../contracts/{}", env!("CARGO_MANIFEST_DIR"), file);
    let payload = std::fs::read_to_string(path).expect("missing schema file");
    serde_json::from_str(&payload).expect("invalid schema JSON")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::{ToolRequest, ToolResponse, CONTRACT_VERSION};
    use serde_json::json;

    // -- Positive: validate_request (raw JSON) --

    #[test]
    fn test_valid_request_minimal() {
        let v = ToolSchemaValidator::new();
        let payload = json!({
            "version": CONTRACT_VERSION,
            "intent": "COMMS.ATC_INBOUND",
            "contextId": "ctx-1"
        });
        assert!(v.validate_request(&payload).is_ok());
    }

    #[test]
    fn test_valid_request_full() {
        let v = ToolSchemaValidator::new();
        let payload = json!({
            "version": CONTRACT_VERSION,
            "intent": "COMMS.ATC_INBOUND",
            "contextId": "ctx-1",
            "payload": { "frequency": 251.0 },
            "traceId": "trace-abc",
            "timestamp": "2026-03-18T12:00:00Z"
        });
        assert!(v.validate_request(&payload).is_ok());
    }

    #[test]
    fn test_valid_request_null_optionals() {
        let v = ToolSchemaValidator::new();
        let payload = json!({
            "version": CONTRACT_VERSION,
            "intent": "COMMS.ATC_INBOUND",
            "contextId": "ctx-1",
            "payload": null,
            "traceId": null,
            "timestamp": null
        });
        assert!(v.validate_request(&payload).is_ok());
    }

    // -- Positive: validate_response (raw JSON) --

    #[test]
    fn test_valid_response_minimal() {
        let v = ToolSchemaValidator::new();
        let payload = json!({
            "version": CONTRACT_VERSION,
            "executed": true
        });
        assert!(v.validate_response(&payload).is_ok());
    }

    #[test]
    fn test_valid_response_full() {
        let v = ToolSchemaValidator::new();
        let payload = json!({
            "version": CONTRACT_VERSION,
            "executed": false,
            "blockedReason": "RADIO_NOT_ACTIVE",
            "suggestions": ["Try tuning the radio first"],
            "traceId": "trace-abc",
            "timestamp": "2026-03-18T12:00:00Z"
        });
        assert!(v.validate_response(&payload).is_ok());
    }

    #[test]
    fn test_valid_response_null_optionals() {
        let v = ToolSchemaValidator::new();
        let payload = json!({
            "version": CONTRACT_VERSION,
            "executed": true,
            "blockedReason": null,
            "suggestions": null,
            "traceId": null,
            "timestamp": null
        });
        assert!(v.validate_response(&payload).is_ok());
    }

    // -- Negative: validate_request --

    #[test]
    fn test_request_missing_required_field() {
        let v = ToolSchemaValidator::new();
        let payload = json!({
            "version": CONTRACT_VERSION,
            "contextId": "ctx-1"
            // missing "intent"
        });
        let err = v.validate_request(&payload).unwrap_err();
        assert!(!err.is_empty());
    }

    #[test]
    fn test_request_wrong_type() {
        let v = ToolSchemaValidator::new();
        let payload = json!({
            "version": CONTRACT_VERSION,
            "intent": "COMMS.ATC_INBOUND",
            "contextId": 42  // should be string
        });
        let err = v.validate_request(&payload).unwrap_err();
        assert!(!err.is_empty());
    }

    #[test]
    fn test_request_extra_property() {
        let v = ToolSchemaValidator::new();
        let payload = json!({
            "version": CONTRACT_VERSION,
            "intent": "COMMS.ATC_INBOUND",
            "contextId": "ctx-1",
            "unknownField": "should be rejected"
        });
        let err = v.validate_request(&payload).unwrap_err();
        assert!(!err.is_empty());
    }

    #[test]
    fn test_request_invalid_timestamp() {
        let v = ToolSchemaValidator::new();
        let payload = json!({
            "version": CONTRACT_VERSION,
            "intent": "COMMS.ATC_INBOUND",
            "contextId": "ctx-1",
            "timestamp": "not-a-date"
        });
        let err = v.validate_request(&payload).unwrap_err();
        assert!(!err.is_empty());
    }

    // -- Negative: validate_response --

    #[test]
    fn test_response_missing_required_field() {
        let v = ToolSchemaValidator::new();
        let payload = json!({
            "version": CONTRACT_VERSION
            // missing "executed"
        });
        let err = v.validate_response(&payload).unwrap_err();
        assert!(!err.is_empty());
    }

    #[test]
    fn test_response_wrong_type() {
        let v = ToolSchemaValidator::new();
        let payload = json!({
            "version": CONTRACT_VERSION,
            "executed": "yes"  // should be boolean
        });
        let err = v.validate_response(&payload).unwrap_err();
        assert!(!err.is_empty());
    }

    #[test]
    fn test_response_extra_property() {
        let v = ToolSchemaValidator::new();
        let payload = json!({
            "version": CONTRACT_VERSION,
            "executed": true,
            "unknownField": "should be rejected"
        });
        let err = v.validate_response(&payload).unwrap_err();
        assert!(!err.is_empty());
    }

    #[test]
    fn test_response_invalid_timestamp() {
        let v = ToolSchemaValidator::new();
        let payload = json!({
            "version": CONTRACT_VERSION,
            "executed": true,
            "timestamp": "not-a-date"
        });
        let err = v.validate_response(&payload).unwrap_err();
        assert!(!err.is_empty());
    }

    // -- Struct round-trip: validate_request_struct --

    #[test]
    fn test_tool_request_struct_minimal() {
        let v = ToolSchemaValidator::new();
        let req = ToolRequest {
            version: CONTRACT_VERSION.into(),
            intent: "COMMS.ATC_INBOUND".into(),
            payload: None,
            context_id: "ctx-1".into(),
            trace_id: None,
            timestamp: None,
        };
        assert!(v.validate_request_struct(&req).is_ok());
    }

    #[test]
    fn test_tool_request_struct_full() {
        let v = ToolSchemaValidator::new();
        let req = ToolRequest {
            version: CONTRACT_VERSION.into(),
            intent: "COMMS.ATC_INBOUND".into(),
            payload: Some(json!({ "frequency": 251.0 })),
            context_id: "ctx-1".into(),
            trace_id: Some("trace-abc".into()),
            timestamp: Some("2026-03-18T12:00:00Z".into()),
        };
        assert!(v.validate_request_struct(&req).is_ok());
    }

    // -- Struct round-trip: validate_response_struct --

    #[test]
    fn test_tool_response_struct_minimal() {
        let v = ToolSchemaValidator::new();
        let resp = ToolResponse {
            version: CONTRACT_VERSION.into(),
            executed: true,
            blocked_reason: None,
            suggestions: None,
            trace_id: None,
            timestamp: None,
        };
        assert!(v.validate_response_struct(&resp).is_ok());
    }

    #[test]
    fn test_tool_response_struct_full() {
        let v = ToolSchemaValidator::new();
        let resp = ToolResponse {
            version: CONTRACT_VERSION.into(),
            executed: false,
            blocked_reason: Some("RADIO_NOT_ACTIVE".into()),
            suggestions: Some(vec!["Try tuning the radio first".into()]),
            trace_id: Some("trace-abc".into()),
            timestamp: Some("2026-03-18T12:00:00Z".into()),
        };
        assert!(v.validate_response_struct(&resp).is_ok());
    }
}
