use std::collections::HashSet;

use crate::core::speech::callsign::{normalize_callsign, suffix_to_spoken_tokens};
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

    let mut parser_recipient_tokens: Vec<String> = context
        .recipients_on_frequency
        .iter()
        .map(|(callsign, _)| normalize_callsign(callsign).base_token)
        .filter(|token| !token.is_empty())
        .collect();
    dedupe_preserve_order(&mut parser_recipient_tokens);

    let mut grammar_recipient_prefixes = parser_recipient_tokens.clone();
    for (callsign, _) in &context.recipients_on_frequency {
        let parts = normalize_callsign(callsign);
        if parts.base_token.is_empty() {
            continue;
        }
        if let Some(suffix) = parts.suffix {
            let spoken_suffix = suffix_to_spoken_tokens(&suffix).join(" ");
            if !spoken_suffix.is_empty() {
                grammar_recipient_prefixes.push(format!("{} {}", parts.base_token, spoken_suffix));
            }
        }
    }
    dedupe_preserve_order(&mut grammar_recipient_prefixes);

    let mut known_recipients = parser_recipient_tokens;
    known_recipients.extend(known_recipient_tokens.iter().cloned());
    dedupe_preserve_order(&mut known_recipients);

    let player_callsign_parts = context.player_callsign.as_deref().map(normalize_callsign);
    let mut parser_sender_tokens = Vec::new();
    if let Some(parts) = &player_callsign_parts {
        if !parts.base_token.is_empty() {
            parser_sender_tokens.push(parts.base_token.clone());
        }
    }

    let mut grammar_sender_prefixes = parser_sender_tokens.clone();
    if let Some(parts) = player_callsign_parts {
        if let Some(suffix) = parts.suffix {
            let spoken_suffix = suffix_to_spoken_tokens(&suffix).join(" ");
            if !parts.base_token.is_empty() && !spoken_suffix.is_empty() {
                grammar_sender_prefixes.push(format!("{} {}", parts.base_token, spoken_suffix));
            }
        }
    }
    dedupe_preserve_order(&mut grammar_sender_prefixes);

    let parser_config = CommandParserConfig {
        known_recipients,
        known_senders: parser_sender_tokens,
        callsign_number_words: grammar_manager.tokens().number_words.clone(),
        vspx_mode: false,
    };

    let grammar_json = build_radio_session_grammar_json(
        &message_phrases,
        &grammar_recipient_prefixes,
        &grammar_sender_prefixes,
    );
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
