use serde_json::{json, Map, Value};

use crate::core::speech::callsign::{normalize_callsign, normalize_suffix_digits};
use crate::core::speech::command_parser::StructuredCommand;
use crate::core::speech::RecipientClass;
use crate::core::world_model::RadioContext;

pub struct StructuredPayloadBuildResult {
    pub payload: Map<String, Value>,
    pub recipient_ambiguous: bool,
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

    let recipient_resolution = resolve_exact_recipient_callsign(
        context,
        command.recipient_token.as_deref(),
        command.recipient_suffix.as_deref(),
    );
    let recipient_ambiguous = recipient_resolution.is_ambiguous;

    if let Some(recipient) = recipient_resolution.callsign {
        payload.insert("recipient".to_string(), json!(recipient));
    } else if command.recipient_token.is_none() {
        if let Some(recipient) = context.recipient.as_ref() {
            payload.insert("recipient".to_string(), json!(recipient));
        }
    }

    StructuredPayloadBuildResult {
        payload,
        recipient_ambiguous,
    }
}

struct RecipientResolution {
    callsign: Option<String>,
    is_ambiguous: bool,
}

fn resolve_exact_recipient_callsign(
    context: &RadioContext,
    recipient_token: Option<&str>,
    recipient_suffix: Option<&str>,
) -> RecipientResolution {
    let Some(token) = recipient_token else {
        return RecipientResolution {
            callsign: None,
            is_ambiguous: false,
        };
    };

    let token = token.trim().to_lowercase();
    if token.is_empty() {
        return RecipientResolution {
            callsign: None,
            is_ambiguous: false,
        };
    }

    let mut base_matches = Vec::new();
    let mut exact_suffix_matches = Vec::new();

    let requested_suffix_digits = recipient_suffix
        .map(normalize_suffix_digits)
        .filter(|digits| !digits.is_empty());

    for (callsign, _) in &context.recipients_on_frequency {
        let normalized = normalize_callsign(callsign);
        if normalized.base_token != token {
            continue;
        }

        base_matches.push(callsign.clone());

        if let Some(requested_digits) = requested_suffix_digits.as_deref() {
            let candidate_digits = normalized
                .suffix
                .as_deref()
                .map(normalize_suffix_digits)
                .unwrap_or_default();
            if candidate_digits == requested_digits {
                exact_suffix_matches.push(callsign.clone());
            }
        }
    }

    if recipient_suffix.is_some() {
        if exact_suffix_matches.len() == 1 {
            return RecipientResolution {
                callsign: exact_suffix_matches.into_iter().next(),
                is_ambiguous: false,
            };
        }
        return RecipientResolution {
            callsign: None,
            is_ambiguous: false,
        };
    }

    if base_matches.len() == 1 {
        RecipientResolution {
            callsign: base_matches.into_iter().next(),
            is_ambiguous: false,
        }
    } else {
        RecipientResolution {
            callsign: None,
            is_ambiguous: base_matches.len() > 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::core::speech::command_parser::{CommandAppendix, StructuredCommand};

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
            result.payload.get("recipient_suffix").and_then(|v| v.as_str()),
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
        assert_eq!(result.payload.get("recipient").and_then(|v| v.as_str()), Some("Uzi21"));
        assert_eq!(result.payload.get("recipient_suffix").and_then(|v| v.as_str()), Some("2-1"));
    }
}