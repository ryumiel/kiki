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

        let request = JSONSchema::compile(&request_schema).expect("invalid tool request schema");
        let response = JSONSchema::compile(&response_schema).expect("invalid tool response schema");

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
