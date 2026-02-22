use std::collections::HashSet;

use crate::core::speech::command_parser::CommandParserConfig;
use crate::core::speech::grammar::{build_radio_session_grammar_json, GrammarManager};
use crate::core::speech::RecipientClass;
use crate::core::world_model::RadioContext;

pub struct RadioSessionStartConfig {
    pub fallback_class: RecipientClass,
    pub grammar_json: String,
    pub parser_config: CommandParserConfig,
    pub require_explicit_recipient: bool,
    pub grammar_phrases: Vec<String>,
}

pub fn build_radio_session_start_config(
    context: &RadioContext,
    grammar_manager: &GrammarManager,
    known_recipient_tokens: &[String],
) -> Option<RadioSessionStartConfig> {
    context.frequency_mhz?;

    let candidate_classes = collect_candidate_classes(context);
    let fallback_class = context
        .recipient_class()
        .or_else(|| candidate_classes.first().copied())
        .unwrap_or(RecipientClass::ATC);

    let mut message_phrases = Vec::new();
    if candidate_classes.is_empty() {
        message_phrases.extend(parse_message_phrases(
            grammar_manager.get_grammar_json(fallback_class),
        ));
    } else {
        for class in candidate_classes {
            message_phrases.extend(parse_message_phrases(grammar_manager.get_grammar_json(class)));
        }
    }
    dedupe_preserve_order(&mut message_phrases);

    let mut recipient_tokens: Vec<String> = context
        .recipients_on_frequency
        .iter()
        .map(|(callsign, _)| derive_callsign_token(callsign))
        .filter(|token| !token.is_empty())
        .collect();
    dedupe_preserve_order(&mut recipient_tokens);

    let mut known_recipients = recipient_tokens.clone();
    known_recipients.extend(known_recipient_tokens.iter().cloned());
    dedupe_preserve_order(&mut known_recipients);

    let sender_tokens = context
        .player_callsign
        .as_deref()
        .map(derive_callsign_token)
        .filter(|token| !token.is_empty())
        .map(|token| vec![token])
        .unwrap_or_default();

    let parser_config = CommandParserConfig {
        known_recipients,
        known_senders: sender_tokens.clone(),
        vspx_mode: false,
    };

    let grammar_json =
        build_radio_session_grammar_json(&message_phrases, &recipient_tokens, &sender_tokens);
    let grammar_phrases =
        serde_json::from_str::<Vec<String>>(&grammar_json).unwrap_or_else(|_| Vec::new());

    let require_explicit_recipient = context.recipients_on_frequency.len() > 1;

    Some(RadioSessionStartConfig {
        fallback_class,
        grammar_json,
        parser_config,
        require_explicit_recipient,
        grammar_phrases,
    })
}

fn parse_message_phrases(grammar_json: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(grammar_json)
        .unwrap_or_default()
        .into_iter()
        .filter(|phrase| !phrase.trim().is_empty() && phrase != "[unk]")
        .collect()
}

fn derive_callsign_token(callsign: &str) -> String {
    let cleaned = callsign
        .to_lowercase()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch.is_whitespace() {
                ch
            } else {
                ' '
            }
        })
        .collect::<String>();

    let mut tokens = Vec::new();
    for part in cleaned.split_whitespace() {
        if part.chars().all(|ch| ch.is_ascii_digit()) {
            break;
        }

        let prefix: String = part.chars().take_while(|ch| !ch.is_ascii_digit()).collect();
        if prefix.is_empty() {
            break;
        }

        let has_digit = prefix.len() != part.len();
        tokens.push(prefix);
        if has_digit {
            break;
        }
    }

    tokens.join(" ")
}

fn collect_candidate_classes(context: &RadioContext) -> Vec<RecipientClass> {
    let mut classes: Vec<RecipientClass> = context
        .recipients_on_frequency
        .iter()
        .filter_map(|(_, category)| RecipientClass::from_category(category))
        .collect();
    dedupe_preserve_order(&mut classes);
    classes
}

fn dedupe_preserve_order<T>(items: &mut Vec<T>)
where
    T: Clone + Eq + std::hash::Hash,
{
    let mut seen = HashSet::new();
    let mut deduped = Vec::with_capacity(items.len());
    for item in items.iter() {
        if seen.insert(item.clone()) {
            deduped.push(item.clone());
        }
    }
    *items = deduped;
}
