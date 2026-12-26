#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn v4_shared_wire_cases_use_the_actual_codec() {
        let vectors: Value = serde_json::from_str(include_str!(
            "../../../contracts/fixtures/rio-voice-v4.json"
        ))
        .unwrap();
        for case in vectors["wire_cases"].as_array().unwrap() {
            let direction = if case["direction"] == "client" {
                Direction::Client
            } else {
                Direction::Server
            };
            let value = &case["message"];
            let accepted = case["valid"] == true;
            let decoder = Decoder::new_stream(direction, false).unwrap();
            assert_eq!(
                encode_entry(direction, value, false).is_ok(),
                accepted,
                "{}",
                case["id"]
            );
            assert_eq!(decoder.accepts_control(value), accepted, "{}", case["id"]);
        }
    }

    #[test]
    fn character_signaling_is_shared_only() {
        for (direction, kind) in [
            (Direction::Client, "character_answer"),
            (Direction::Server, "character_offer"),
        ] {
            let mut m = json!({"type":kind,"session_id":"123456789abcdef0123456789abcdef0","sdp":"v=0\r\na=candidate:1\r\n"});
            assert!(encode_entry(direction, &m, true).is_ok());
            assert!(encode_entry(direction, &m, false).is_err());
            m["sdp"] = json!("v=0");
            assert!(encode_entry(direction, &m, true).is_err());
        }
    }

    #[test]
    fn shared_codec_accepts_seventeen_tools_per_list() {
        let fixtures: Value = serde_json::from_str(include_str!(
            "../../../contracts/fixtures/rio-shared-conversation-v1.json"
        ))
        .unwrap();
        let message = |id: &str| {
            fixtures["wire_cases"]
                .as_array()
                .unwrap()
                .iter()
                .find(|case| case["id"] == id)
                .unwrap()["message"]
                .clone()
        };
        let mut availability = message("capability_availability");
        let mut relay = message("core_module_records_metadata");
        let mut registration = message("driven_activity_register");
        let mut tools = Vec::new();
        let mut modules = Vec::new();
        let mut ids = Vec::new();
        for i in 0..17 {
            let mut tool = availability["providers"][0]["capabilities"][0].clone();
            let mut module = relay["module_capabilities"][0].clone();
            let id = json!(format!("read_fixture_{i}"));
            tool["id"] = id.clone();
            tool["tool"]["name"] = id.clone();
            module["capability"]["id"] = json!(format!("module_fixture_{i}"));
            module["capability"]["tool"]["name"] = module["capability"]["id"].clone();
            tools.push(tool);
            modules.push(module);
            ids.push(id);
        }
        let mut device = message("device_mixed_inputs");
        device["capabilities"] = json!(tools);
        encode_entry(Direction::Client, &device, true).unwrap();
        availability["providers"][0]["capabilities"] = json!(tools);
        encode_entry(Direction::Server, &availability, true).unwrap();
        relay["capabilities"] = json!(tools);
        relay["module_capabilities"] = json!(modules);
        encode_entry(Direction::Client, &relay, true).unwrap();
        registration["capability_ids"] = json!(ids);
        encode_entry(Direction::Client, &registration, true).unwrap();
        registration.as_object_mut().unwrap().remove("driven");
        encode_entry(Direction::Client, &registration, true).unwrap();
        registration["capability_ids"][16] = ids[0].clone();
        assert!(encode_entry(Direction::Client, &registration, true).is_err());
    }

    #[test]
    fn protected_shared_wire_cases_use_the_selected_codec() {
        let fixtures: Value = serde_json::from_str(include_str!(
            "../../../contracts/fixtures/rio-shared-conversation-v1.json"
        ))
        .unwrap();
        for case in fixtures["wire_cases"].as_array().unwrap() {
            let direction = if case["direction"] == "client" {
                Direction::Client
            } else {
                Direction::Server
            };
            let decoder = Decoder::new_stream(direction, true).unwrap();
            let message = &case["message"];
            assert_eq!(
                decoder.accepts_control(message),
                case["valid"] == true,
                "{}",
                case["id"]
            );
        }
        let explicit_rejection = json!({"type":"hello_reply","request_id":1,"version":4,
            "result":"invalid","reason":"unsupported_version"});
        assert!(encode_entry(Direction::Server, &explicit_rejection, true).is_ok());
        assert!(encode_entry(Direction::Server, &explicit_rejection, false).is_err());
    }
}
/// Stateless native-client NDJSON codec. The caller owns I/O and recovery.
use serde_json::Value;
use std::collections::HashSet;

const V4_SCHEMA: &str = include_str!("../../../contracts/rio-voice-v4.schema.json");
const V4_PROFILE: &str = include_str!("../../../contracts/rio-voice-v4.json");
const SHARED_SCHEMA: &str =
    include_str!("../../../contracts/rio-shared-conversation-v1.schema.json");
pub(crate) const CONFIRMATION_FEATURE: &str = "command-confirmation-default/1";
const INSTRUCTION_PATH: &str =
    r"^(?:(?![.](?:[.]|[gG][iI][tT])?/)[^/\\:\u0000\r\n]+/)*[^/\\:\u0000\r\n]+[.][mM][dD]$";
const KEYWORDS: &[&str] = &[
    "$schema",
    "$id",
    "title",
    "description",
    "definitions",
    "$ref",
    "oneOf",
    "anyOf",
    "allOf",
    "not",
    "if",
    "then",
    "else",
    "type",
    "properties",
    "required",
    "additionalProperties",
    "maxProperties",
    "propertyNames",
    "const",
    "enum",
    "minimum",
    "maximum",
    "minLength",
    "maxLength",
    "minItems",
    "maxItems",
    "items",
    "format",
    "pattern",
    "uniqueItems",
];

#[derive(Clone, Copy)]
pub(crate) enum Direction {
    Client,
    Server,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum CodecError {
    #[error("invalid native client contract")]
    Contract,
    #[error("invalid native client message")]
    Message,
    #[error("voice control message too long")]
    Length,
}

#[cfg(any(windows, target_os = "macos", target_os = "ios"))]
pub(crate) fn protocol_version() -> Result<u32, CodecError> {
    let profile: Value = serde_json::from_str(V4_PROFILE).map_err(|_| CodecError::Contract)?;
    profile["version"]
        .as_u64()
        .filter(|v| *v > 0 && *v <= i32::MAX as u64)
        .map(|v| v as u32)
        .ok_or(CodecError::Contract)
}

struct Contract {
    schema: Value,
    max_text: usize,
}
impl Contract {
    fn load() -> Result<Self, CodecError> {
        let (schema, profile) = (V4_SCHEMA, V4_PROFILE);
        let schema: Value = serde_json::from_str(schema).map_err(|_| CodecError::Contract)?;
        let profile: Value = serde_json::from_str(profile).map_err(|_| CodecError::Contract)?;
        check_schema(&schema, &schema)?;
        let max_text = profile
            .pointer("/limits/max_text_bytes")
            .and_then(Value::as_u64)
            .ok_or(CodecError::Contract)? as usize;
        let max_frame = profile
            .pointer("/audio/max_frame_samples")
            .and_then(Value::as_u64)
            .ok_or(CodecError::Contract)? as usize;
        let capacity = profile
            .pointer("/limits/outcome_capacity")
            .and_then(Value::as_u64)
            .ok_or(CodecError::Contract)?;
        let max_utterance = profile
            .pointer("/limits/max_utterance_samples")
            .and_then(Value::as_u64)
            .ok_or(CodecError::Contract)?;
        let snapshot = schema
            .pointer("/definitions/server/oneOf")
            .and_then(Value::as_array)
            .ok_or(CodecError::Contract)?
            .iter()
            .find(|r| {
                r.pointer("/properties/type/const")
                    == Some(&Value::String("outcomes_snapshot".into()))
            })
            .ok_or(CodecError::Contract)?;
        let release = schema["definitions"]["client"]["oneOf"]
            .as_array()
            .ok_or(CodecError::Contract)?
            .iter()
            .find(|r| {
                r.pointer("/properties/type/const").and_then(Value::as_str) == Some("utterance_end")
            })
            .ok_or(CodecError::Contract)?;
        if max_text < 2
            || max_frame == 0
            || capacity == 0
            || max_utterance == 0
            || release
                .pointer("/properties/final_samples/maximum")
                .and_then(Value::as_u64)
                != Some(max_utterance)
            || snapshot
                .pointer("/properties/records/maxItems")
                .and_then(Value::as_u64)
                != Some(capacity)
        {
            return Err(CodecError::Contract);
        }
        Ok(Self { schema, max_text })
    }
    fn load_shared() -> Result<Self, CodecError> {
        let mut contract = Self::load()?;
        let mut shared: Value =
            serde_json::from_str(SHARED_SCHEMA).map_err(|_| CodecError::Contract)?;
        let record = shared
            .pointer_mut("/definitions/outcome/properties/record/$ref")
            .ok_or(CodecError::Contract)?;
        if record.as_str()
            != Some(
                "https://kiki.local/contracts/rio-voice-v4.schema.json#/definitions/outcome_record",
            )
        {
            return Err(CodecError::Contract);
        }
        *record = Value::String("#/definitions/outcome_record".into());
        let definitions = contract.schema["definitions"]
            .as_object_mut()
            .ok_or(CodecError::Contract)?;
        for (name, rule) in shared["definitions"]
            .as_object()
            .ok_or(CodecError::Contract)?
        {
            match name.as_str() {
                "client" | "server" => {
                    let base = definitions.get_mut(name).ok_or(CodecError::Contract)?["oneOf"]
                        .as_array_mut()
                        .ok_or(CodecError::Contract)?;
                    base.retain(|rule| {
                        !matches!(
                            rule["properties"]["type"]["const"].as_str(),
                            Some("hello" | "hello_reply")
                        )
                    });
                    for variant in rule["oneOf"].as_array().ok_or(CodecError::Contract)? {
                        let mut variant = variant.clone();
                        if variant
                            .pointer("/properties/reason/const")
                            .and_then(Value::as_str)
                            == Some("unsupported_version")
                        {
                            // Read the reported peer version even when it is newer than this app.
                            variant["properties"]["version"] = serde_json::json!({
                                "type": "integer", "minimum": 1, "maximum": i32::MAX
                            });
                        }
                        base.push(variant);
                    }
                }
                _ => {
                    if definitions.insert(name.clone(), rule.clone()).is_some() {
                        return Err(CodecError::Contract);
                    }
                }
            }
        }
        check_schema(&contract.schema, &contract.schema)?;
        Ok(contract)
    }

    fn rule(&self, direction: Direction) -> &Value {
        match direction {
            Direction::Client => &self.schema["definitions"]["client"],
            Direction::Server => &self.schema["definitions"]["server"],
        }
    }
}

fn check_schema(rule: &Value, root: &Value) -> Result<(), CodecError> {
    if rule.is_boolean() {
        return Ok(());
    }
    let object = rule.as_object().ok_or(CodecError::Contract)?;
    for (key, value) in object {
        if !KEYWORDS.contains(&key.as_str()) {
            return Err(CodecError::Contract);
        }
        match key.as_str() {
            "pattern"
                if !matches!(
                    value.as_str(),
                    Some(
                        r"^v=0[\s\S]*a=candidate:"
                            | "^[0-9a-f]{32}$"
                            | "^[0-9a-f]{64}$"
                            | "^(0|[1-9][0-9]{0,19})$"
                            | "^[a-z0-9][a-z0-9._/-]*$"
                            | INSTRUCTION_PATH
                            | "^[A-Za-z0-9_-]{1,64}$"
                            | "^[1-9][0-9]{0,18}$"
                            | "^[1-9][0-9]{0,19}$"
                            | "^[a-z][a-z0-9_]{0,63}$"
                            | "^[^.\\u0000]+$"
                            | "^[^\\u0000]+$"
                            | "^[^\\u0000]*$"
                            | r"^[^\u0000-\u001f\u007f-\u009f]+$"
                            | "^0{16}(?!0{16}$)[0-9a-f]{16}$"
                    )
                ) =>
            {
                return Err(CodecError::Contract);
            }
            "format"
                if !["kiki-hex-id", "kiki-safe-text", "kiki-prompt-utf8"]
                    .contains(&value.as_str().ok_or(CodecError::Contract)?) =>
            {
                return Err(CodecError::Contract)
            }
            "$ref"
                if value
                    .as_str()
                    .and_then(|path| path.strip_prefix("#/definitions/"))
                    .is_none_or(|key| {
                        root["definitions"].pointer(&format!("/{key}")).is_none()
                    }) =>
            {
                return Err(CodecError::Contract)
            }
            "definitions" | "properties" => {
                for child in value.as_object().ok_or(CodecError::Contract)?.values() {
                    check_schema(child, root)?;
                }
            }
            "items" if value.is_array() => {
                for child in value.as_array().ok_or(CodecError::Contract)? {
                    check_schema(child, root)?;
                }
            }
            "oneOf" | "anyOf" | "allOf" => {
                for child in value.as_array().ok_or(CodecError::Contract)? {
                    check_schema(child, root)?;
                }
            }
            "if" | "then" | "else" | "items" | "not" | "propertyNames" | "additionalProperties" => {
                check_schema(value, root)?
            }
            _ => {}
        }
    }
    Ok(())
}

fn lowercase_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn format_valid(name: &str, text: &str) -> bool {
    match name {
        "kiki-hex-id" => lowercase_hex(text, 32),
        "kiki-safe-text" => text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.: /-".contains(&b)),
        "kiki-prompt-utf8" => text.len() <= 2048,
        _ => false,
    }
}

fn pattern_valid(pattern: &str, text: &str) -> bool {
    match pattern {
        INSTRUCTION_PATH => {
            text.rsplit('/').next().is_some_and(|name| name.len() > 3)
                && text.to_ascii_lowercase().ends_with(".md")
                && !text.contains(['\\', ':', '\r', '\n', '\0'])
                && !text
                    .split('/')
                    .any(|p| matches!(p, "" | "." | "..") || p.eq_ignore_ascii_case(".git"))
        }
        "^[^.\\u0000]+$" => !text.is_empty() && !text.contains(['.', '\0']),
        r"^v=0[\s\S]*a=candidate:" => text.starts_with("v=0") && text.contains("a=candidate:"),
        "^[0-9a-f]{32}$" => format_valid("kiki-hex-id", text),
        "^[0-9a-f]{64}$" => lowercase_hex(text, 64),
        "^(0|[1-9][0-9]{0,19})$" => {
            text == "0"
                || (!text.starts_with('0')
                    && text.bytes().all(|b| b.is_ascii_digit())
                    && text.parse::<u64>().is_ok())
        }
        "^[a-z0-9][a-z0-9._/-]*$" => {
            let word = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
            text.bytes().next().is_some_and(word)
                && text.bytes().all(|b| word(b) || b"._/-".contains(&b))
        }
        "^[A-Za-z0-9_-]{1,64}$" => {
            (1..=64).contains(&text.len())
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        }
        "^[1-9][0-9]{0,18}$" => {
            (1..=19).contains(&text.len())
                && !text.starts_with('0')
                && text.bytes().all(|b| b.is_ascii_digit())
        }
        "^[1-9][0-9]{0,19}$" => {
            !text.starts_with('0')
                && text.parse::<u64>().is_ok()
                && text.bytes().all(|b| b.is_ascii_digit())
        }
        "^[a-z][a-z0-9_]{0,63}$" => {
            (1..=64).contains(&text.len())
                && text.as_bytes()[0].is_ascii_lowercase()
                && text
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        }
        r"^[^\u0000-\u001f\u007f-\u009f]+$" => {
            !text.is_empty() && !text.chars().any(char::is_control)
        }
        "^[^\\u0000]+$" => !text.is_empty() && !text.contains('\0'),
        "^[^\\u0000]*$" => !text.contains('\0'),
        "^0{16}(?!0{16}$)[0-9a-f]{16}$" => {
            format_valid("kiki-hex-id", text)
                && text.starts_with("0000000000000000")
                && text.bytes().any(|byte| byte != b'0')
        }
        _ => false,
    }
}

fn equal_json(expected: &Value, value: &Value) -> bool {
    if expected.is_number() && value.is_number() {
        return expected.as_f64() == value.as_f64();
    }
    expected == value
}

fn valid(rule: &Value, value: &Value, contract: &Contract) -> bool {
    if let Some(valid) = rule.as_bool() {
        return valid;
    }
    if let Some(reference) = rule["$ref"].as_str() {
        return reference
            .strip_prefix('#')
            .and_then(|path| contract.schema.pointer(path))
            .is_some_and(|target| valid(target, value, contract));
    }
    if let Some(choices) = rule["oneOf"].as_array() {
        if choices.iter().filter(|r| valid(r, value, contract)).count() != 1 {
            return false;
        }
    }
    if let Some(choices) = rule["anyOf"].as_array() {
        if !choices.iter().any(|r| valid(r, value, contract)) {
            return false;
        }
    }
    if let Some(choices) = rule["allOf"].as_array() {
        if !choices.iter().all(|r| valid(r, value, contract)) {
            return false;
        }
    }
    if rule
        .get("not")
        .is_some_and(|negated| valid(negated, value, contract))
    {
        return false;
    }
    if !rule["if"].is_null() {
        let branch = if valid(&rule["if"], value, contract) {
            &rule["then"]
        } else {
            &rule["else"]
        };
        if !branch.is_null() && !valid(branch, value, contract) {
            return false;
        }
    }
    if let Some(kind) = rule["type"].as_str() {
        let matches = match kind {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "null" => value.is_null(),
            "boolean" => value.is_boolean(),
            "number" => value.is_number(),
            "integer" => value
                .as_f64()
                .is_some_and(|n| n.is_finite() && n.fract() == 0.0),
            _ => false,
        };
        if !matches {
            return false;
        }
    }
    if !rule["const"].is_null() && !equal_json(&rule["const"], value) {
        return false;
    }
    if let Some(variants) = rule["enum"].as_array() {
        if !variants.iter().any(|variant| equal_json(variant, value)) {
            return false;
        }
    }
    if let Some(min) = rule["minimum"].as_f64() {
        if value.as_f64().is_none_or(|n| n < min) {
            return false;
        }
    }
    if let Some(max) = rule["maximum"].as_f64() {
        if value.as_f64().is_none_or(|n| n > max) {
            return false;
        }
    }
    if let Some(min) = rule["minLength"].as_u64() {
        if value
            .as_str()
            .is_none_or(|s| s.chars().count() < min as usize)
        {
            return false;
        }
    }
    if let Some(max) = rule["maxLength"].as_u64() {
        if value
            .as_str()
            .is_none_or(|s| s.chars().count() > max as usize)
        {
            return false;
        }
    }
    if let Some(name) = rule["format"].as_str() {
        if value.as_str().is_none_or(|s| !format_valid(name, s)) {
            return false;
        }
    }
    if let Some(pattern) = rule["pattern"].as_str() {
        if !value
            .as_str()
            .is_some_and(|text| pattern_valid(pattern, text))
        {
            return false;
        }
    }
    if let Some(min) = rule["minItems"].as_u64() {
        if value.as_array().is_none_or(|a| a.len() < min as usize) {
            return false;
        }
    }
    if let Some(max) = rule["maxItems"].as_u64() {
        if value.as_array().is_none_or(|a| a.len() > max as usize) {
            return false;
        }
    }
    if rule["uniqueItems"] == true
        && value.as_array().is_some_and(|items| {
            items
                .iter()
                .enumerate()
                .any(|(i, item)| items[..i].contains(item))
        })
    {
        return false;
    }
    if let Some(tuple) = rule["items"].as_array() {
        if value.as_array().is_none_or(|items| {
            !tuple
                .iter()
                .zip(items)
                .all(|(schema, item)| valid(schema, item, contract))
        }) {
            return false;
        }
    } else if !rule["items"].is_null()
        && value
            .as_array()
            .is_none_or(|a| !a.iter().all(|item| valid(&rule["items"], item, contract)))
    {
        return false;
    }
    if !rule["properties"].is_null()
        || !rule["required"].is_null()
        || !rule["additionalProperties"].is_null()
        || !rule["propertyNames"].is_null()
        || !rule["maxProperties"].is_null()
    {
        let Some(object) = value.as_object() else {
            return false;
        };
        if let Some(required) = rule["required"].as_array() {
            if required
                .iter()
                .any(|key| key.as_str().is_none_or(|key| !object.contains_key(key)))
            {
                return false;
            }
        }
        if rule["maxProperties"]
            .as_u64()
            .is_some_and(|limit| object.len() > limit as usize)
        {
            return false;
        }
        for (key, val) in object {
            if let Some(names) = rule.get("propertyNames") {
                if !valid(names, &Value::String(key.clone()), contract) {
                    return false;
                }
            }
            if let Some(child) = rule["properties"]
                .get(key)
                .or_else(|| rule.get("additionalProperties"))
            {
                if !valid(child, val, contract) {
                    return false;
                }
            }
        }
    }
    true
}

fn valid_message(direction: Direction, value: &Value, contract: &Contract) -> bool {
    if !valid(contract.rule(direction), value, contract) {
        return false;
    }
    let private_text = |field: &str, max: usize| {
        value[field]
            .as_str()
            .is_some_and(|text| text.len() <= max && !text.contains('\0'))
    };
    if value["type"] == "session_private_task_request" && value["op"] == "submit" {
        return private_text("instructions", 8_000) && private_text("input", 16_000);
    }
    if value["type"] == "session_private_task_reply" && value["status"] == "completed" {
        return private_text("text", 16_000);
    }
    if value["type"] == "base_definition_request" {
        let mut names = HashSet::new();
        return value["definition"]["tools"]
            .as_array()
            .is_none_or(|tools| tools.iter().all(|tool| names.insert(tool["name"].as_str())));
    }
    if value["type"] != "outcomes_snapshot" {
        return true;
    }
    let mut traces = HashSet::new();
    value["records"].as_array().is_some_and(|records| {
        records.iter().all(|record| {
            record["operation_id"] == value["operation_id"]
                && record["trace_id"]
                    .as_str()
                    .is_some_and(|trace| traces.insert(trace))
        })
    })
}

static SHARED_CONTRACT: std::sync::OnceLock<Result<Contract, CodecError>> =
    std::sync::OnceLock::new();

#[cfg(any(windows, target_os = "macos"))]
pub(crate) struct SharedServerContract(&'static Contract);

#[cfg(any(windows, target_os = "macos"))]
impl SharedServerContract {
    pub(crate) fn load() -> Result<Self, CodecError> {
        SHARED_CONTRACT
            .get_or_init(Contract::load_shared)
            .as_ref()
            .map(Self)
            .map_err(|_| CodecError::Contract)
    }

    pub(crate) fn validate(&self, frame: &Value) -> Result<(), CodecError> {
        if valid_message(Direction::Server, frame, self.0) {
            Ok(())
        } else {
            Err(CodecError::Message)
        }
    }
}

pub(crate) fn encode_entry(
    direction: Direction,
    message: &Value,
    shared: bool,
) -> Result<Vec<u8>, CodecError> {
    static V4: std::sync::OnceLock<Result<Contract, CodecError>> = std::sync::OnceLock::new();
    let contract = if shared {
        SHARED_CONTRACT.get_or_init(Contract::load_shared)
    } else {
        V4.get_or_init(Contract::load)
    }
    .as_ref()
    .map_err(|_| CodecError::Contract)?;
    if !valid_message(direction, message, contract) {
        return Err(CodecError::Message);
    }
    let encoded = serde_json::to_vec(message).map_err(|_| CodecError::Message)?;
    if encoded.len() > contract.max_text {
        return Err(CodecError::Length);
    }
    Ok(encoded)
}

pub(crate) struct Decoder {
    direction: Direction,
    contract: Contract,
}
impl Decoder {
    pub(crate) fn accepts_control(&self, value: &Value) -> bool {
        valid_message(self.direction, value, &self.contract)
    }
    pub(crate) fn new_stream(direction: Direction, shared: bool) -> Result<Self, CodecError> {
        Ok(Self {
            direction,
            contract: if shared {
                Contract::load_shared()?
            } else {
                Contract::load()?
            },
        })
    }
}
