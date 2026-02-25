use std::collections::HashSet;

use crate::core::speech::addressing_policy::{
    AddressingPolicy, PrefixRequirement, SenderPrefixRule, UtteranceTemplate,
};
use crate::core::speech::callsign::{normalize_callsign, suffix_to_spoken_tokens};
use crate::core::speech::command_parser::CommandParserConfig;
use crate::core::speech::grammar::{build_radio_session_grammar_json, GrammarManager};
use crate::core::speech::recipient_resolver::RecipientResolver;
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
    resolver: &RecipientResolver,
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

    // Replace callsign-based prefix tokens with class-appropriate
    // role/nickname tokens from the resolver.  On ICS the world model
    // provides "Jester" as the recipient callsign, but GroundCrew commands
    // must be addressed as "chief"/"sarge".  We filter out any callsign
    // token whose *base word* does not resolve to one of the candidate
    // classes, then inject role/nickname tokens only for classes that have
    // no surviving callsign-derived prefixes (e.g. GroundCrew).
    let candidate_classes = collect_candidate_classes(context);
    let classes_to_resolve = if candidate_classes.is_empty() {
        vec![fallback_class]
    } else {
        candidate_classes.clone()
    };

    // Filter: keep only prefixes whose base (first) word resolves to a
    // candidate class.  This preserves suffix variants like "arco one one"
    // because the base "arco" resolves to Tanker.
    grammar_recipient_prefixes.retain(|token| {
        let base = token.split_whitespace().next().unwrap_or(token.as_str());
        resolver
            .resolve(base)
            .is_some_and(|cls| classes_to_resolve.contains(&cls))
    });

    // Inject class-appropriate tokens only for classes that have NO
    // surviving callsign-derived prefixes.  For example, on an ICS
    // GroundCrew session the callsign "Jester" is filtered out above
    // (resolves to Jester, not GroundCrew), so we inject "chief"/"sarge".
    // But for a Tanker session with "Arco1-1", "arco" survives the filter,
    // so we do NOT inject "shell"/"texaco"/"tanker".
    for class in &classes_to_resolve {
        let has_surviving_prefix = grammar_recipient_prefixes
            .iter()
            .any(|token| {
                let base = token.split_whitespace().next().unwrap_or(token.as_str());
                resolver.resolve(base).is_some_and(|cls| cls == *class)
            });
        if !has_surviving_prefix {
            grammar_recipient_prefixes.extend(resolver.tokens_for_class(*class));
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

    // Look up addressing policy for the fallback class and resolve templates.
    let policy = AddressingPolicy::default_for(fallback_class);
    let resolved_templates = resolve_templates(&policy, context.recipients_on_frequency.len());

    // If sender prefix is forbidden, pass empty sender tokens to the grammar builder.
    let effective_sender_prefixes = match policy.sender_prefix {
        SenderPrefixRule::Allowed => grammar_sender_prefixes.as_slice(),
        SenderPrefixRule::Forbidden => &[],
    };

    let grammar_json = build_radio_session_grammar_json(
        &message_phrases,
        &grammar_recipient_prefixes,
        effective_sender_prefixes,
        &resolved_templates,
    );
    let grammar_phrases =
        serde_json::from_str::<Vec<String>>(&grammar_json).unwrap_or_else(|_| Vec::new());

    let require_explicit_recipient = match policy.recipient_prefix {
        PrefixRequirement::Required => true,
        PrefixRequirement::Forbidden => false,
        PrefixRequirement::OptionalWhenUnambiguous => {
            context.recipients_on_frequency.len() > 1
        }
    };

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

/// Resolve which utterance templates to generate based on the addressing policy
/// and the number of recipients on the current frequency.
fn resolve_templates(policy: &AddressingPolicy, recipient_count: usize) -> Vec<UtteranceTemplate> {
    let mut templates = policy.allowed_templates.clone();

    // When prefix is optional but multiple recipients exist, the user must
    // address explicitly — remove the bare Message template.
    if policy.recipient_prefix == PrefixRequirement::OptionalWhenUnambiguous && recipient_count > 1
    {
        templates.retain(|t| *t != UtteranceTemplate::Message);
    }

    // When prefix is required, never include bare Message.
    if policy.recipient_prefix == PrefixRequirement::Required {
        templates.retain(|t| *t != UtteranceTemplate::Message);
    }

    // When sender is forbidden, strip RecipientSenderMessage.
    if policy.sender_prefix == SenderPrefixRule::Forbidden {
        templates.retain(|t| *t != UtteranceTemplate::RecipientSenderMessage);
    }

    templates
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

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use super::*;
    use crate::core::intents::catalog::IntentCatalog;
    use crate::core::speech::grammar::GrammarManager;
    use crate::core::speech::recipient_resolver::RecipientResolver;

    fn test_grammar_manager() -> GrammarManager {
        let catalog = Arc::new(
            IntentCatalog::load(Path::new("intent_definitions"))
                .expect("intent catalog should load"),
        );
        GrammarManager::new(catalog)
    }

    fn test_resolver() -> RecipientResolver {
        RecipientResolver::load(Path::new("intent_definitions"))
            .expect("recipient resolver should load")
    }

    /// Simulate an ICS intercom session: freq=0.0, two recipients —
    /// Jester (AI RIO) and Ground Crew — as injected by the world model.
    fn ics_intercom_context() -> RadioContext {
        RadioContext {
            radio_index: 0,
            radio_name: None,
            frequency_mhz: Some(0.0),
            player_callsign: None,
            recipient: None,
            recipient_category: None,
            recipients_on_frequency: vec![
                ("Jester".to_string(), "Jester".to_string()),
                ("Ground Crew".to_string(), "Crew".to_string()),
            ],
            is_intercom: true,
        }
    }

    #[test]
    fn ics_grammar_includes_jester_and_ground_crew() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let context = ics_intercom_context();

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config for ICS intercom");

        // With 2 recipients and Jester first, fallback_class is Jester.
        assert_eq!(config.fallback_class, RecipientClass::Jester);

        // All non-[unk] phrases must start with an allowed prefix.
        // Jester phrases use "jester", GroundCrew phrases use "chief"/"sarge".
        let allowed_prefixes = ["jester ", "chief ", "sarge "];

        let mut has_jester = false;
        let mut has_chief = false;

        for phrase in &config.grammar_phrases {
            if phrase == "[unk]" {
                continue;
            }
            assert!(
                allowed_prefixes.iter().any(|p| phrase.starts_with(p)),
                "ICS grammar phrase '{}' must start with 'jester', 'chief', or 'sarge'",
                phrase
            );
            if phrase.starts_with("jester ") {
                has_jester = true;
            }
            if phrase.starts_with("chief ") {
                has_chief = true;
            }
        }

        assert!(has_jester, "ICS grammar must include Jester-prefixed phrases");
        assert!(has_chief, "ICS grammar must include GroundCrew-prefixed phrases");
    }

    #[test]
    fn ground_crew_grammar_no_bare_message_phrases() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let context = ics_intercom_context();

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config");

        // GroundCrew policy requires explicit recipient (no bare Message template).
        assert!(
            config.require_explicit_recipient,
            "GroundCrew should always require explicit recipient"
        );
    }

    #[test]
    fn ground_crew_grammar_no_sender_patterns() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let mut context = ics_intercom_context();
        context.player_callsign = Some("Colt 1-1".to_string());

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config");

        // GroundCrew policy forbids sender prefix — no "chief colt ..." patterns.
        for phrase in &config.grammar_phrases {
            if phrase == "[unk]" {
                continue;
            }
            assert!(
                !phrase.contains("colt"),
                "GroundCrew grammar should not contain sender callsign, found: '{}'",
                phrase
            );
        }
    }

    /// Simulate a Tanker session: freq=242.000, one recipient "Arco1-1".
    /// Only "arco" (and suffix variant) should appear as prefixes — NOT
    /// "shell", "texaco", or "tanker" (other class-level tokens).
    #[test]
    fn tanker_grammar_only_uses_on_frequency_callsign() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let context = RadioContext {
            radio_index: 1,
            radio_name: None,
            frequency_mhz: Some(242.0),
            player_callsign: Some("Colt 1-1".to_string()),
            recipient: Some("Arco1-1".to_string()),
            recipient_category: Some("Tanker".to_string()),
            recipients_on_frequency: vec![("Arco1-1".to_string(), "Tanker".to_string())],
            is_intercom: false,
        };

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config for Tanker");

        assert_eq!(config.fallback_class, RecipientClass::Tanker);

        // Prefixed phrases should only use "arco" (the on-frequency callsign),
        // never "shell", "texaco", or generic "tanker".
        let forbidden = ["shell ", "texaco ", "tanker "];
        for phrase in &config.grammar_phrases {
            if phrase == "[unk]" {
                continue;
            }
            for bad in &forbidden {
                assert!(
                    !phrase.starts_with(bad),
                    "Tanker grammar should not contain '{}' prefix (only Arco on freq), found: '{}'",
                    bad.trim(),
                    phrase
                );
            }
        }

        // At least some phrases should start with "arco".
        let has_arco = config.grammar_phrases.iter().any(|p| p.starts_with("arco "));
        assert!(has_arco, "Tanker grammar should include 'arco' prefixed phrases");
    }

    /// When multiple recipients are on a frequency, only those callsigns
    /// should appear as prefixes — not all class-level tokens.
    #[test]
    fn awacs_grammar_only_uses_on_frequency_callsigns() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let context = RadioContext {
            radio_index: 1,
            radio_name: None,
            frequency_mhz: Some(251.0),
            player_callsign: Some("Colt 1-1".to_string()),
            recipient: Some("Overlord".to_string()),
            recipient_category: Some("AWACS".to_string()),
            recipients_on_frequency: vec![("Overlord".to_string(), "AWACS".to_string())],
            is_intercom: false,
        };

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config for AWACS");

        assert_eq!(config.fallback_class, RecipientClass::AWACS);

        // Only "overlord" should be a prefix, not "magic", "wizard", etc.
        let forbidden = ["magic ", "wizard ", "focus ", "dark star "];
        for phrase in &config.grammar_phrases {
            if phrase == "[unk]" {
                continue;
            }
            for bad in &forbidden {
                assert!(
                    !phrase.starts_with(bad),
                    "AWACS grammar should not contain '{}' prefix (only Overlord on freq), found: '{}'",
                    bad.trim(),
                    phrase
                );
            }
        }

        let has_overlord = config.grammar_phrases.iter().any(|p| p.starts_with("overlord "));
        assert!(has_overlord, "AWACS grammar should include 'overlord' prefixed phrases");
    }
}
