use serde_json::{json, Map, Value};

use crate::callsign::{callsigns_equivalent, normalize_callsign, resolve_exact_recipient_callsign};
use crate::command_parser::StructuredCommand;
use crate::RecipientClass;
use crate::RecognitionResult;
use kiki_core::world_model_types::RadioContext;

pub struct StructuredPayloadBuildResult {
    pub payload: Map<String, Value>,
    pub recipient_ambiguous: bool,
    recipient_unavailable: bool,
}

pub fn build_structured_payload(
    context: &RadioContext,
    resolved_class: RecipientClass,
    command: &StructuredCommand,
) -> StructuredPayloadBuildResult {
    let mut payload = Map::new();
    payload.insert(
        "recipient_class".to_string(),
        json!(resolved_class.to_string()),
    );

    if let Some(token) = &command.recipient_token {
        payload.insert("recipient_token".to_string(), json!(token));
    }
    if let Some(suffix) = &command.recipient_suffix {
        payload.insert("recipient_suffix".to_string(), json!(suffix));
    }
    if let Some(sender) = &command.sender_token {
        payload.insert("sender".to_string(), json!(sender));
        payload.insert("sender_token".to_string(), json!(sender));
    }
    if let Some(suffix) = &command.sender_suffix {
        payload.insert("sender_suffix".to_string(), json!(suffix));
    }
    if let Some(cue) = &command.cue {
        payload.insert("cue".to_string(), json!(cue));
    }

    payload.insert("command_phrase".to_string(), json!(command.command_phrase));
    if !command.appendices.is_empty() {
        let appendices: Vec<_> = command
            .appendices
            .iter()
            .map(|a| json!({ "introducer": a.introducer, "value": a.value }))
            .collect();
        payload.insert("appendices".to_string(), json!(appendices));
    }
    payload.insert("raw_text".to_string(), json!(command.raw_text));

    if resolved_class == RecipientClass::Flight {
        if let Some(token) = command.recipient_token.as_deref() {
            let mut members = context
                .recipients_on_frequency
                .iter()
                .filter(|(_, category)| category.eq_ignore_ascii_case("Flight"));
            let player = context.player_callsign.as_deref().map(normalize_callsign);
            let group = command.recipient_suffix.is_none()
                && (token == "flight" || player.as_ref().is_some_and(|p| p.base_token == token));

            if group {
                payload.insert("audience".into(), json!("own_flight"));
                let current_address = std::iter::once("flight")
                    .chain(player.as_ref().map(|p| p.base_token.as_str()))
                    .any(|base| {
                        command
                            .raw_text
                            .strip_prefix(base)
                            .is_some_and(|rest| rest.starts_with(' '))
                    });
                return StructuredPayloadBuildResult {
                    payload,
                    recipient_ambiguous: false,
                    recipient_unavailable: !current_address || members.next().is_none(),
                };
            }
            if let Some(number) = command.recipient_suffix.as_ref() {
                let address = format!("{token} {number}");
                let mut matches = members.filter(|(name, _)| callsigns_equivalent(name, &address));
                let name = matches.next();
                let ambiguous = matches.next().is_some();
                if let Some((name, _)) = name {
                    payload.insert("recipient".into(), json!(name));
                }
                return StructuredPayloadBuildResult {
                    payload,
                    recipient_ambiguous: ambiguous,
                    recipient_unavailable: name.is_none(),
                };
            }
        }
    }

    let recipient_resolution = resolve_exact_recipient_callsign(
        context,
        command.recipient_token.as_deref(),
        command.recipient_suffix.as_deref(),
    );
    let mut recipient_ambiguous = recipient_resolution.is_ambiguous;

    if let Some(recipient) = recipient_resolution.callsign {
        payload.insert("recipient".to_string(), json!(recipient));
    } else if resolved_class == RecipientClass::ATC && command.recipient_token.is_some() {
        // Resolve a generic ATC address from the release context, never its
        // cached first-recipient field. The frequency may have changed mid-PTT.
        match context.recipients_on_frequency.as_slice() {
            [(recipient, category)]
                if RecipientClass::from_category(category) == Some(RecipientClass::ATC) =>
            {
                payload.insert("recipient".to_string(), json!(recipient));
            }
            _ => recipient_ambiguous = true,
        }
    } else if command.recipient_token.is_none() {
        if let Some(recipient) = context.recipient.as_ref() {
            payload.insert("recipient".to_string(), json!(recipient));
        }
    }

    StructuredPayloadBuildResult {
        payload,
        recipient_ambiguous,
        recipient_unavailable: false,
    }
}

/// Result of building a dispatch payload from a [`RecognitionResult`] variant.
pub struct DispatchPayloadResult {
    /// The JSON payload to send with the tool request, or `None` if empty.
    pub payload: Option<Value>,
    /// When `true`, dispatch should be skipped (ambiguous recipient).
    pub skip_dispatch: bool,
    /// The list of ambiguous candidates when `skip_dispatch` is `true`.
    pub ambiguous_candidates: Option<Vec<String>>,
}

/// Build the dispatch payload from a dispatched recognition result variant.
///
/// Handles `Dispatched` (no extra fields), `DispatchedWithParameter` (adds parameter),
/// and `DispatchedStructured` (delegates to `build_structured_payload` and checks ambiguity).
///
/// Returns `None` for non-dispatch variants (`Fallback`, `Error`).
pub fn build_dispatch_payload(
    result: &RecognitionResult,
    radio_context: &RadioContext,
) -> Option<DispatchPayloadResult> {
    match result {
        RecognitionResult::Dispatched { .. }
        | RecognitionResult::DispatchedWithParameter { .. }
        | RecognitionResult::DispatchedStructured { .. } => {}
        _ => return None,
    }

    let mut payload = Map::new();
    let mut skip_dispatch = false;
    let mut ambiguous_candidates = None;

    if let Some(recipient) = radio_context.recipient.as_ref() {
        payload.insert("recipient".to_string(), json!(recipient));
    }

    match result {
        RecognitionResult::DispatchedWithParameter { parameter, .. } => {
            payload.insert("parameter".to_string(), json!(parameter));
        }
        RecognitionResult::DispatchedStructured {
            resolved_class,
            command,
            ..
        } => {
            let structured = build_structured_payload(radio_context, *resolved_class, command);
            skip_dispatch = structured.recipient_unavailable;
            if structured.recipient_ambiguous {
                skip_dispatch = true;
                ambiguous_candidates = Some(
                    radio_context
                        .recipients_on_frequency
                        .iter()
                        .map(|(name, _)| name.clone())
                        .collect(),
                );
            }
            if structured.payload.contains_key("audience") {
                payload.remove("recipient");
            }
            payload.extend(structured.payload);
        }
        _ => {}
    }

    let final_payload = if payload.is_empty() {
        None
    } else {
        Some(Value::Object(payload))
    };

    Some(DispatchPayloadResult {
        payload: final_payload,
        skip_dispatch,
        ambiguous_candidates,
    })
}

#[cfg(test)]
mod tests {
    use crate::command_parser::{CommandAppendix, StructuredCommand};

    use super::*;

    fn base_command() -> StructuredCommand {
        StructuredCommand {
            recipient_token: Some("arco".to_string()),
            recipient_suffix: None,
            sender_token: Some("colt".to_string()),
            sender_suffix: Some("1".to_string()),
            cue: None,
            command_phrase: "approaching for refuel".to_string(),
            appendices: vec![CommandAppendix {
                introducer: "from".to_string(),
                value: "the north".to_string(),
            }],
            raw_text: "arco colt one approaching for refuel".to_string(),
        }
    }

    fn radio_context() -> RadioContext {
        RadioContext {
            radio_index: 0,
            radio_name: Some("UHF".to_string()),
            frequency_mhz: Some(251.0),
            player_callsign: Some("Colt 1".to_string()),
            recipient: Some("Arco 1-1".to_string()),
            recipient_category: Some("Tanker".to_string()),
            recipients_on_frequency: vec![
                ("Arco 1-1".to_string(), "Tanker".to_string()),
                ("Arco 1-2".to_string(), "Tanker".to_string()),
            ],
            is_intercom: false,
        }
    }

    #[test]
    fn payload_contains_recipient_class_and_debug_fields() {
        let mut command = base_command();
        command.recipient_suffix = Some("11".to_string());
        let result = build_structured_payload(&radio_context(), RecipientClass::Tanker, &command);

        assert_eq!(
            result
                .payload
                .get("recipient_class")
                .and_then(|v| v.as_str()),
            Some("Tanker")
        );
        assert_eq!(
            result.payload.get("recipient").and_then(|v| v.as_str()),
            Some("Arco 1-1")
        );
        assert_eq!(
            result
                .payload
                .get("recipient_suffix")
                .and_then(|v| v.as_str()),
            Some("11")
        );
        assert_eq!(
            result.payload.get("sender_suffix").and_then(|v| v.as_str()),
            Some("1")
        );
    }

    #[test]
    fn base_only_recipient_is_marked_ambiguous() {
        let command = base_command();
        let result = build_structured_payload(&radio_context(), RecipientClass::Tanker, &command);
        assert!(result.recipient_ambiguous);
        assert!(result.payload.get("recipient").is_none());
    }

    // --- Tests for build_dispatch_payload ---

    fn dispatched_result() -> RecognitionResult {
        RecognitionResult::Dispatched {
            intent_id: "COMMS.TANKER_REQUEST_REFUEL".to_string(),
            raw_transcript: "request refuel".to_string(),
            session_id: None,
        }
    }

    fn empty_radio_ctx() -> RadioContext {
        RadioContext {
            radio_index: 0,
            radio_name: None,
            frequency_mhz: None,
            player_callsign: None,
            recipient: None,
            recipient_category: None,
            recipients_on_frequency: vec![],
            is_intercom: false,
        }
    }

    #[test]
    fn build_dispatch_payload_dispatched_no_recipient_returns_none_payload() {
        let result = dispatched_result();
        let ctx = empty_radio_ctx();
        let out = build_dispatch_payload(&result, &ctx).expect("dispatch variant must return Some");
        assert!(!out.skip_dispatch);
        assert!(
            out.payload.is_none(),
            "no recipient => empty payload => None"
        );
    }

    #[test]
    fn build_dispatch_payload_dispatched_with_recipient_includes_it() {
        let result = dispatched_result();
        let mut ctx = empty_radio_ctx();
        ctx.recipient = Some("Arco 1-1".to_string());
        let out = build_dispatch_payload(&result, &ctx).expect("dispatch variant must return Some");
        assert!(!out.skip_dispatch);
        let payload = out.payload.expect("recipient present => non-empty payload");
        assert_eq!(
            payload.get("recipient").and_then(|v| v.as_str()),
            Some("Arco 1-1")
        );
    }

    #[test]
    fn build_dispatch_payload_fallback_returns_none() {
        let result = RecognitionResult::Fallback;
        let ctx = empty_radio_ctx();
        assert!(
            build_dispatch_payload(&result, &ctx).is_none(),
            "Fallback variant must return None"
        );
    }

    #[test]
    fn build_dispatch_payload_error_returns_none() {
        let result = RecognitionResult::Error("mic failure".to_string());
        let ctx = empty_radio_ctx();
        assert!(
            build_dispatch_payload(&result, &ctx).is_none(),
            "Error variant must return None"
        );
    }

    #[test]
    fn build_dispatch_payload_with_parameter_includes_parameter() {
        let result = RecognitionResult::DispatchedWithParameter {
            intent_id: "COMMS.SET_FREQUENCY".to_string(),
            parameter: "251.0".to_string(),
            session_id: None,
        };
        let ctx = empty_radio_ctx();
        let out = build_dispatch_payload(&result, &ctx).expect("dispatch variant must return Some");
        let payload = out.payload.expect("parameter present => non-empty payload");
        assert_eq!(
            payload.get("parameter").and_then(|v| v.as_str()),
            Some("251.0")
        );
    }

    #[test]
    fn suffix_format_variant_still_resolves_real_callsign() {
        let command = StructuredCommand {
            recipient_token: Some("uzi".to_string()),
            recipient_suffix: Some("2-1".to_string()),
            sender_token: None,
            sender_suffix: None,
            cue: None,
            command_phrase: "close formation".to_string(),
            appendices: Vec::new(),
            raw_text: "uzi 2-1 close formation".to_string(),
        };

        let ctx = RadioContext {
            radio_index: 0,
            radio_name: Some("UHF".to_string()),
            frequency_mhz: Some(251.0),
            player_callsign: None,
            recipient: None,
            recipient_category: None,
            recipients_on_frequency: vec![("Uzi21".to_string(), "Flight".to_string())],
            is_intercom: false,
        };

        let result = build_structured_payload(&ctx, RecipientClass::Flight, &command);
        assert!(!result.recipient_ambiguous);
        assert_eq!(
            result.payload.get("recipient").and_then(|v| v.as_str()),
            Some("Uzi21")
        );
        assert_eq!(
            result
                .payload
                .get("recipient_suffix")
                .and_then(|v| v.as_str()),
            Some("2-1")
        );
    }
}
