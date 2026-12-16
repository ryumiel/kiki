#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn shared_fixtures_use_the_actual_codec() {
        let fixtures: Value = serde_json::from_str(include_str!(
            "../../../contracts/fixtures/native-client.json"
        ))
        .unwrap();
        for fixture in fixtures.as_array().unwrap() {
            let direction = if fixture["direction"] == "client" {
                Direction::Client
            } else {
                Direction::Server
            };
            let message = &fixture["message"];
            let encoded = encode(direction, message);
            let mut seen = Vec::new();
            let mut decoder = Decoder::new(direction).unwrap();
            let wire = format!("{}\n", message);
            let decoded = decoder.push(wire.as_bytes(), &mut |value| seen.push(value));
            assert_eq!(
                encoded.is_ok(),
                fixture["valid"] == true,
                "{}",
                fixture["name"]
            );
            assert_eq!(
                decoded.is_ok(),
                fixture["valid"] == true,
                "{}",
                fixture["name"]
            );
            if fixture["valid"] == true {
                assert_eq!(seen, vec![message.clone()]);
                assert_eq!(encoded.unwrap(), wire.as_bytes());
                decoder.finish().unwrap();
            }
        }
    }

    #[test]
    fn v3_shared_wire_cases_use_the_actual_codec() {
        let vectors: Value = serde_json::from_str(include_str!(
            "../../../contracts/fixtures/rio-voice-v3.json"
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
            let mut decoder = Decoder::new_for(direction, true).unwrap();
            let mut received = Vec::new();
            assert_eq!(
                encode_for(direction, value, true).is_ok(),
                accepted,
                "{}",
                case["id"]
            );
            assert_eq!(
                decoder
                    .push(format!("{value}\n").as_bytes(), &mut |message| received
                        .push(message))
                    .is_ok(),
                accepted,
                "{}",
                case["id"]
            );
            if accepted {
                assert_eq!(received, vec![value.clone()]);
            } else {
                assert!(received.is_empty());
            }
        }
    }

    #[test]
    fn character_signaling_is_shared_only() {
        for (direction, kind) in [
            (Direction::Client, "character_answer"),
            (Direction::Server, "character_offer"),
        ] {
            let mut m = json!({"type":kind,"session_id":"123456789abcdef0123456789abcdef0","sdp":"v=0\r\na=candidate:1\r\n"});
            assert!(encode_stream(direction, &m, true, true).is_ok());
            assert!(encode_stream(direction, &m, true, false).is_err());
            m["sdp"] = json!("v=0");
            assert!(encode_stream(direction, &m, true, true).is_err());
        }
    }

    #[test]
    fn protected_shared_wire_cases_use_the_selected_codec() {
        let fixtures: Value = serde_json::from_str(include_str!(
            "../../../contracts/fixtures/rio-shared-conversation-v1.json"
        ))
        .unwrap();
        for case in fixtures["invalid_feedback_unicode"].as_array().unwrap() {
            let direction = if case["direction"] == "client" {
                Direction::Client
            } else {
                Direction::Server
            };
            let mut decoder = Decoder::new_stream(direction, true, true).unwrap();
            let line = format!("{}\n", case["line"].as_str().unwrap());
            assert!(decoder
                .push(line.as_bytes(), &mut |_| panic!("accepted invalid Unicode"))
                .is_err());
        }
        for case in fixtures["wire_cases"].as_array().unwrap() {
            let direction = if case["direction"] == "client" {
                Direction::Client
            } else {
                Direction::Server
            };
            let mut decoder = Decoder::new_stream(direction, true, true).unwrap();
            let message = &case["message"];
            let mut received = Vec::new();
            let result = decoder.push(format!("{message}\n").as_bytes(), &mut |value| {
                received.push(value)
            });
            assert_eq!(result.is_ok(), case["valid"] == true, "{}", case["id"]);
            if result.is_ok() {
                assert_eq!(received, vec![message.clone()]);
            }
        }
        let explicit_rejection = json!({"type":"hello_reply","request_id":1,"version":4,
            "result":"invalid","reason":"unsupported_version"});
        assert!(encode_stream(Direction::Server, &explicit_rejection, true, true).is_ok());
        assert!(encode_for(Direction::Server, &explicit_rejection, true).is_err());
    }

    #[test]
    fn dedicated_handshake_and_mode_consistency() {
        for mode in ["dcs", "general", "training"] {
            let hello = json!({"type":"hello_reply","request_id":1,"version":2,"result":"ok","mode":mode,"reason":"version_accepted"});
            assert!(encode(Direction::Server, &hello).is_ok());
            let status = json!({"type":"status","mode":mode,"provider":"unavailable","core":if mode == "dcs" { "unavailable" } else { "not_applicable" },"operation_id":null,"input_active":false,"output_active":false,"reason":"connected"});
            assert!(encode(Direction::Server, &status).is_ok());
            for bad_mode in [Value::Null, json!("unknown")] {
                let mut bad = status.clone();
                bad["mode"] = bad_mode;
                assert!(encode(Direction::Server, &bad).is_err());
            }
            let mut bad = status;
            bad["core"] = json!(if mode == "dcs" {
                "not_applicable"
            } else {
                "ready"
            });
            assert!(encode(Direction::Server, &bad).is_err());
        }
    }

    #[test]
    fn fragmented_coalesced_and_terminal_errors() {
        let mut decoder = Decoder::new(Direction::Client).unwrap();
        let mut seen = Vec::new();
        decoder
            .push(b"{\"type\":\"heart", &mut |v| seen.push(v))
            .unwrap();
        assert!(decoder.buffered_bytes() < 65536);
        decoder
            .push(b"beat\"}\n{\"type\":\"heartbeat\"}\n", &mut |v| {
                seen.push(v)
            })
            .unwrap();
        assert_eq!(
            seen,
            vec![json!({"type":"heartbeat"}), json!({"type":"heartbeat"})]
        );
        decoder.finish().unwrap();
        assert!(decoder.push(b"\xff\n", &mut |_| {}).is_err());
        assert!(decoder
            .push(b"{\"type\":\"heartbeat\"}\n", &mut |_| {})
            .is_err());
        assert!(Decoder::new(Direction::Client)
            .unwrap()
            .push(&vec![b'x'; 65536], &mut |_| {})
            .is_err());
    }

    #[test]
    fn bounded_unsupported_hello_and_serialization() {
        assert!(encode(
            Direction::Client,
            &json!({"type":"hello","request_id":1,"version":3})
        )
        .is_ok());
        assert!(encode(
            Direction::Client,
            &json!({"type":"hello","request_id":1,"version":2147483648_i64})
        )
        .is_err());
        let transcript = json!({"type":"transcript","operation_id":"0123456789abcdef0123456789abcdef","speaker":"pilot","text":"😀".repeat(4096),"final":true});
        assert!(encode(Direction::Server, &transcript).is_ok());
        let id = "0123456789abcdef0123456789abcdef";
        let record = json!({"trace_id":"trace-1","operation_id":id,"intent_id":"intent","result":"executed","reason":"ok"});
        let snapshot = json!({"type":"outcomes_snapshot","request_id":1,"operation_id":id,"retention":"retained","records":[record.clone(),record.clone()]});
        assert!(encode(Direction::Server, &snapshot).is_err());
        let mismatch = json!({"type":"outcomes_snapshot","request_id":1,"operation_id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","retention":"retained","records":[record]});
        assert!(encode(Direction::Server, &mismatch).is_err());
        let records: Vec<Value> = (0..128)
            .map(|i| {
                json!({
                    "trace_id": format!("t{i}") + &"x".repeat(128 - format!("t{i}").len()),
                    "operation_id": id,
                    "intent_id": "i".repeat(128),
                    "result": "executed",
                    "reason": "r".repeat(128),
                })
            })
            .collect();
        let maximal = json!({"type":"outcomes_snapshot","request_id":1,"operation_id":id,"retention":"retained","records":records});
        assert_eq!(encode(Direction::Server, &maximal).unwrap().len(), 63745);
        let mut excessive = maximal;
        excessive["records"].as_array_mut().unwrap().push(json!({"trace_id":"another","operation_id":id,"intent_id":"intent","result":"executed","reason":"ok"}));
        assert!(encode(Direction::Server, &excessive).is_err());
    }

    #[test]
    fn accepts_exact_lf_inclusive_cap_and_rejects_excess() {
        let prefix = br#"{"type":"heartbeat"}"#;
        let mut exact = prefix.to_vec();
        exact.resize(65535, b' ');
        exact.push(b'\n');
        let mut seen = Vec::new();
        Decoder::new(Direction::Client)
            .unwrap()
            .push(&exact, &mut |v| seen.push(v))
            .unwrap();
        assert_eq!(seen, vec![json!({"type":"heartbeat"})]);
        exact.insert(exact.len() - 1, b' ');
        assert!(Decoder::new(Direction::Client)
            .unwrap()
            .push(&exact, &mut |_| {})
            .is_err());
    }

    #[test]
    fn accepts_integral_json_numeric_spellings() {
        let mut seen = Vec::new();
        Decoder::new(Direction::Client)
            .unwrap()
            .push(
                br#"{"type":"hello","request_id":1.0,"version":2e0}
"#,
                &mut |v| seen.push(v),
            )
            .unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0]["request_id"].as_f64(), Some(1.0));
        assert_eq!(seen[0]["version"].as_f64(), Some(2.0));
    }

    #[test]
    fn rejects_bom_and_escaped_lone_surrogates_but_accepts_scalar_text() {
        let id = "0123456789abcdef0123456789abcdef";
        for text in [r"\ud800", r"\udc00"] {
            let wire = format!(
                "{{\"type\":\"transcript\",\"operation_id\":\"{id}\",\"speaker\":\"rio\",\"text\":\"{text}\",\"final\":true}}\n"
            );
            let mut decoder = Decoder::new(Direction::Server).unwrap();
            let mut seen = Vec::new();
            assert!(decoder
                .push(wire.as_bytes(), &mut |v| seen.push(v))
                .is_err());
            assert!(seen.is_empty());
            assert_eq!(decoder.buffered_bytes(), 0);
            assert!(decoder
                .push(b"{\"type\":\"heartbeat\"}\n", &mut |_| {})
                .is_err());
        }
        for wire in [
            b"{\"type\":\"\\ud800\",\"type\":\"heartbeat\"}\n".as_slice(),
            b"{\"\\udc00\":0,\"type\":\"heartbeat\"}\n".as_slice(),
        ] {
            let mut decoder = Decoder::new(Direction::Client).unwrap();
            let mut seen = Vec::new();
            assert!(decoder.push(wire, &mut |v| seen.push(v)).is_err());
            assert!(seen.is_empty());
            assert_eq!(decoder.buffered_bytes(), 0);
        }
        let mut decoder = Decoder::new(Direction::Client).unwrap();
        let mut seen = Vec::new();
        assert!(decoder
            .push(b"\xef\xbb\xbf{\"type\":\"heartbeat\"}\n", &mut |v| seen
                .push(v))
            .is_err());
        assert!(seen.is_empty());
        assert_eq!(decoder.buffered_bytes(), 0);
        assert!(decoder
            .push(b"{\"type\":\"heartbeat\"}\n", &mut |_| {})
            .is_err());

        let valid = json!({"type":"transcript","operation_id":id,"speaker":"rio","text":"é😀\u{feff}","final":true});
        let wire = encode(Direction::Server, &valid).unwrap();
        let mut seen = Vec::new();
        Decoder::new(Direction::Server)
            .unwrap()
            .push(&wire, &mut |v| seen.push(v))
            .unwrap();
        assert_eq!(seen, vec![valid]);
    }
}
/// Stateless native-client NDJSON codec. The caller owns I/O and recovery.
use serde_json::Value;
use std::collections::HashSet;

const SCHEMA: &str = include_str!("../../../contracts/native-client.schema.json");
const PROFILE: &str = include_str!("../../../contracts/native-client-v2.json");
const V3_SCHEMA: &str = include_str!("../../../contracts/rio-voice-v3.schema.json");
const V3_PROFILE: &str = include_str!("../../../contracts/rio-voice-v3.json");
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
    #[error("native client line too long")]
    Length,
    #[error("invalid native client line")]
    Line,
    #[error("native client decoder failed")]
    Terminal,
}

#[cfg(any(windows, target_os = "macos", target_os = "ios"))]
pub(crate) fn protocol_version(v3: bool) -> Result<u32, CodecError> {
    let profile: Value = serde_json::from_str(if v3 { V3_PROFILE } else { PROFILE })
        .map_err(|_| CodecError::Contract)?;
    profile["version"]
        .as_u64()
        .filter(|v| *v > 0 && *v <= i32::MAX as u64)
        .map(|v| v as u32)
        .ok_or(CodecError::Contract)
}

struct Contract {
    schema: Value,
    max_line: usize,
    max_frame: usize,
}
impl Contract {
    fn load(v3: bool) -> Result<Self, CodecError> {
        let (schema, profile) = if v3 {
            (V3_SCHEMA, V3_PROFILE)
        } else {
            (SCHEMA, PROFILE)
        };
        let schema: Value = serde_json::from_str(schema).map_err(|_| CodecError::Contract)?;
        let profile: Value = serde_json::from_str(profile).map_err(|_| CodecError::Contract)?;
        check_schema(&schema, &schema)?;
        let max_line = profile
            .pointer("/limits/max_line_bytes")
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
                r.pointer("/properties/type/const").and_then(Value::as_str)
                    == Some(if v3 { "utterance_end" } else { "ptt_release" })
            })
            .ok_or(CodecError::Contract)?;
        let encoded_frame_max = max_frame
            .checked_mul(2)
            .and_then(|n| n.checked_add(2))
            .ok_or(CodecError::Contract)?
            / 3
            * 4;
        let pcm_max_matches = ["client", "server"]
            .iter()
            .zip(["input_audio", "output_audio"])
            .all(|(direction, name)| {
                schema["definitions"][direction]["oneOf"]
                    .as_array()
                    .and_then(|variants| {
                        variants.iter().find(|r| {
                            r.pointer("/properties/type/const").and_then(Value::as_str)
                                == Some(name)
                        })
                    })
                    .and_then(|r| r.pointer("/properties/pcm_base64/maxLength"))
                    .and_then(Value::as_u64)
                    == Some(encoded_frame_max as u64)
            });
        if max_line < 2
            || max_frame == 0
            || capacity == 0
            || max_utterance == 0
            || !pcm_max_matches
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
        Ok(Self {
            schema,
            max_line,
            max_frame,
        })
    }
    fn load_shared() -> Result<Self, CodecError> {
        let mut contract = Self::load(true)?;
        let mut shared: Value =
            serde_json::from_str(SHARED_SCHEMA).map_err(|_| CodecError::Contract)?;
        let record = shared
            .pointer_mut("/definitions/outcome/properties/record/$ref")
            .ok_or(CodecError::Contract)?;
        if record.as_str()
            != Some(
                "https://kiki.local/contracts/rio-voice-v3.schema.json#/definitions/outcome_record",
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
                if ![
                    "kiki-feedback-title",
                    "kiki-feedback-text",
                    "kiki-feedback-bytes",
                    "kiki-feedback-time",
                    "kiki-feedback-cursor",
                    "kiki-hex-id",
                    "kiki-pcm-base64",
                    "kiki-safe-text",
                    "kiki-prompt-utf8",
                ]
                .contains(&value.as_str().ok_or(CodecError::Contract)?) =>
            {
                return Err(CodecError::Contract)
            }
            "$ref"
                if value
                    .as_str()
                    .and_then(|path| path.strip_prefix("#/definitions/"))
                    .is_none_or(|key| root["definitions"].get(key).is_none()) =>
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

fn format_valid(name: &str, text: &str, max_frame: usize) -> bool {
    match name {
        "kiki-feedback-bytes" => text.len() <= 16_384,
        "kiki-feedback-cursor" => {
            (1..=256).contains(&text.len()) && text.bytes().all(|b| (32..=126).contains(&b))
        }
        "kiki-feedback-time" => {
            let shape = b"0000-00-00T00:00:00Z";
            text.len() == shape.len()
                && text.bytes().zip(shape).all(|(b, &expected)| {
                    if expected == b'0' {
                        b.is_ascii_digit()
                    } else {
                        b == expected
                    }
                })
        }
        "kiki-feedback-title" | "kiki-feedback-text" => {
            !text.trim().is_empty()
                && text.bytes().all(|b| b >= 32 || b"\t\r\n".contains(&b))
                && (name != "kiki-feedback-title"
                    || (text.len() <= 256 && !text.contains(['\r', '\n'])))
        }
        "kiki-hex-id" => lowercase_hex(text, 32),
        "kiki-safe-text" => text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.: /-".contains(&b)),
        "kiki-prompt-utf8" => text.len() <= 2048,
        "kiki-pcm-base64" => {
            use base64::{engine::general_purpose::STANDARD, Engine as _};
            match STANDARD.decode(text) {
                Ok(bytes) => {
                    !bytes.is_empty()
                        && bytes.len() % 2 == 0
                        && bytes.len() <= max_frame * 2
                        && STANDARD.encode(bytes) == text
                }
                Err(_) => false,
            }
        }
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
        "^[0-9a-f]{32}$" => format_valid("kiki-hex-id", text, 0),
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
            format_valid("kiki-hex-id", text, 0)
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
        let key = reference.rsplit('/').next().unwrap_or("");
        return valid(&contract.schema["definitions"][key], value, contract);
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
        if value
            .as_str()
            .is_none_or(|s| !format_valid(name, s, contract.max_frame))
        {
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

#[cfg(test)]
pub(crate) fn encode(direction: Direction, message: &Value) -> Result<Vec<u8>, CodecError> {
    encode_for(direction, message, false)
}

#[cfg(test)]
pub(crate) fn encode_for(
    direction: Direction,
    message: &Value,
    v3: bool,
) -> Result<Vec<u8>, CodecError> {
    encode_stream(direction, message, v3, false)
}

pub(crate) fn encode_stream(
    direction: Direction,
    message: &Value,
    v3: bool,
    shared: bool,
) -> Result<Vec<u8>, CodecError> {
    static V2: std::sync::OnceLock<Result<Contract, CodecError>> = std::sync::OnceLock::new();
    static V3: std::sync::OnceLock<Result<Contract, CodecError>> = std::sync::OnceLock::new();
    let contract = if shared {
        SHARED_CONTRACT.get_or_init(Contract::load_shared)
    } else {
        (if v3 { &V3 } else { &V2 }).get_or_init(|| Contract::load(v3))
    }
    .as_ref()
    .map_err(|_| CodecError::Contract)?;
    if !valid_message(direction, message, contract) {
        return Err(CodecError::Message);
    }
    let mut encoded = serde_json::to_vec(message).map_err(|_| CodecError::Message)?;
    if encoded.len() + 1 > contract.max_line {
        return Err(CodecError::Length);
    }
    encoded.push(b'\n');
    Ok(encoded)
}

pub(crate) struct Decoder {
    direction: Direction,
    contract: Contract,
    partial: Vec<u8>,
    failed: bool,
}
impl Decoder {
    #[cfg(test)]
    pub(crate) fn new(direction: Direction) -> Result<Self, CodecError> {
        Self::new_for(direction, false)
    }
    #[cfg(test)]
    pub(crate) fn new_for(direction: Direction, v3: bool) -> Result<Self, CodecError> {
        Self::new_stream(direction, v3, false)
    }

    pub(crate) fn new_stream(
        direction: Direction,
        v3: bool,
        shared: bool,
    ) -> Result<Self, CodecError> {
        Ok(Self {
            direction,
            contract: if shared {
                Contract::load_shared()?
            } else {
                Contract::load(v3)?
            },
            partial: Vec::new(),
            failed: false,
        })
    }
    pub(crate) fn buffered_bytes(&self) -> usize {
        self.partial.len()
    }
    pub(crate) fn push(
        &mut self,
        chunk: &[u8],
        deliver: &mut impl FnMut(Value),
    ) -> Result<(), CodecError> {
        if self.failed {
            return Err(CodecError::Terminal);
        }
        let result = self.push_inner(chunk, deliver);
        if result.is_err() {
            self.failed = true;
            self.partial.clear();
        }
        result
    }
    fn push_inner(
        &mut self,
        chunk: &[u8],
        deliver: &mut impl FnMut(Value),
    ) -> Result<(), CodecError> {
        let contract = &self.contract;
        let mut start = 0;
        for (index, byte) in chunk.iter().enumerate() {
            if *byte != b'\n' {
                continue;
            }
            let length = self.partial.len() + index - start + 1;
            if length < 2 || length > contract.max_line {
                return Err(CodecError::Length);
            }
            self.partial.extend_from_slice(&chunk[start..index]);
            let message: Value =
                serde_json::from_slice(&self.partial).map_err(|_| CodecError::Line)?;
            if !valid_message(self.direction, &message, contract) {
                return Err(CodecError::Message);
            }
            self.partial.clear();
            deliver(message);
            start = index + 1;
        }
        if self.partial.len() + chunk.len() - start >= contract.max_line {
            return Err(CodecError::Length);
        }
        self.partial.extend_from_slice(&chunk[start..]);
        Ok(())
    }
    pub(crate) fn finish(&mut self) -> Result<(), CodecError> {
        if self.failed {
            return Err(CodecError::Terminal);
        }
        if !self.partial.is_empty() {
            self.failed = true;
            self.partial.clear();
            return Err(CodecError::Line);
        }
        Ok(())
    }
}
