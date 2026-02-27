use std::collections::{HashMap, HashSet};

use crate::core::speech::addressing_policy::{
    AddressingPolicy, PrefixRequirement, SenderPrefixRule, UtteranceTemplate,
};
use crate::core::speech::callsign::{normalize_callsign, suffix_to_spoken_tokens};
use crate::core::speech::command_parser::CommandParserConfig;
use crate::core::speech::grammar::{build_radio_session_grammar_phrases, GrammarManager};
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

    let classes_to_resolve = if candidate_classes.is_empty() {
        vec![fallback_class]
    } else {
        candidate_classes
    };

    let prefix_class_map = build_prefix_class_map(&context.recipients_on_frequency);

    let (parser_recipient_tokens, grammar_recipient_prefixes) =
        build_recipient_prefixes(context, &classes_to_resolve, &prefix_class_map, resolver);

    let (parser_sender_tokens, grammar_sender_prefixes) =
        build_sender_prefixes(context);

    let mut known_recipients = parser_recipient_tokens;
    known_recipients.extend(known_recipient_tokens.iter().cloned());
    dedupe_preserve_order(&mut known_recipients);

    let parser_config = CommandParserConfig {
        known_recipients,
        known_senders: parser_sender_tokens,
        callsign_number_words: grammar_manager.tokens().number_words.clone(),
        vspx_mode: false,
        cue_words: grammar_manager.tokens().cue_words.clone(),
        slot_introducers: grammar_manager.tokens().slot_introducers.clone(),
    };

    let recipient_count = context.recipients_on_frequency.len();

    let all_grammar_phrases = build_class_grammar_phrases(
        &classes_to_resolve,
        &grammar_recipient_prefixes,
        &grammar_sender_prefixes,
        &prefix_class_map,
        grammar_manager,
        resolver,
        recipient_count,
    );

    let require_explicit_recipient =
        build_require_explicit_recipient(&classes_to_resolve, recipient_count);

    let grammar_json = serde_json::to_string(&all_grammar_phrases)
        .expect("failed to serialize radio session grammar JSON");

    Some(RadioSessionStartConfig {
        fallback_class,
        grammar_json,
        parser_config,
        require_explicit_recipient,
        grammar_phrases: all_grammar_phrases,
    })
}

/// Build a [`RadioSessionStartConfig`] for the legacy per-class grammar path.
///
/// Used when the dynamic structured radio session cannot be built (e.g. no
/// frequency data from the world model). Falls back to the class-level
/// grammar from the [`GrammarManager`] with default parser config.
pub fn build_legacy_radio_session_start_config(
    class: RecipientClass,
    grammar_manager: &GrammarManager,
) -> RadioSessionStartConfig {
    let grammar_json = grammar_manager.get_grammar_json(class).to_string();
    RadioSessionStartConfig {
        fallback_class: class,
        grammar_json,
        grammar_phrases: vec![],
        parser_config: CommandParserConfig::default(),
        require_explicit_recipient: false,
    }
}

/// Build recipient prefix token lists from the on-frequency recipients.
///
/// Returns `(parser_tokens, grammar_prefixes)` where:
/// - `parser_tokens` are the base callsign tokens for the command parser.
/// - `grammar_prefixes` are the expanded spoken prefixes for grammar generation,
///   filtered and augmented with class-appropriate role tokens.
fn build_recipient_prefixes(
    context: &RadioContext,
    classes_to_resolve: &[RecipientClass],
    prefix_class_map: &HashMap<String, RecipientClass>,
    resolver: &RecipientResolver,
) -> (Vec<String>, Vec<String>) {
    let mut parser_tokens: Vec<String> = context
        .recipients_on_frequency
        .iter()
        .map(|(callsign, _)| normalize_callsign(callsign).base_token)
        .filter(|token| !token.is_empty())
        .collect();
    dedupe_preserve_order(&mut parser_tokens);

    // Start with base tokens, then add suffix variants (e.g. "arco one one").
    let mut grammar_prefixes = parser_tokens.clone();
    for (callsign, _) in &context.recipients_on_frequency {
        let parts = normalize_callsign(callsign);
        if parts.base_token.is_empty() {
            continue;
        }
        if let Some(suffix) = parts.suffix {
            let spoken_suffix = suffix_to_spoken_tokens(&suffix).join(" ");
            if !spoken_suffix.is_empty() {
                grammar_prefixes.push(format!("{} {}", parts.base_token, spoken_suffix));
            }
        }
    }

    // Filter: keep only prefixes whose base word resolves to a candidate class.
    // Replace callsign-based prefix tokens with class-appropriate role/nickname
    // tokens from the resolver.  On ICS the world model provides "Jester" as
    // the recipient callsign, but GroundCrew commands must be addressed as
    // "chief"/"sarge".  We filter out any callsign token whose *base word* does
    // not resolve to one of the candidate classes, then inject role/nickname
    // tokens only for classes that have no surviving callsign-derived prefixes.
    grammar_prefixes.retain(|token| {
        resolve_prefix_class(token, prefix_class_map, resolver)
            .is_some_and(|cls| classes_to_resolve.contains(&cls))
    });

    // Inject class-appropriate tokens only for classes that have NO surviving
    // callsign-derived prefixes.  For example, on an ICS GroundCrew session the
    // callsign "Jester" is filtered out above (resolves to Jester, not
    // GroundCrew), so we inject "chief"/"sarge".  But for a Tanker session with
    // "Arco1-1", "arco" survives the filter, so we do NOT inject
    // "shell"/"texaco"/"tanker".
    for class in classes_to_resolve {
        let has_surviving_prefix = grammar_prefixes.iter().any(|token| {
            resolve_prefix_class(token, prefix_class_map, resolver)
                .is_some_and(|cls| cls == *class)
        });
        if !has_surviving_prefix {
            grammar_prefixes.extend(resolver.tokens_for_class(*class));
        }
    }
    dedupe_preserve_order(&mut grammar_prefixes);

    (parser_tokens, grammar_prefixes)
}

/// Build sender prefix token lists from the player callsign.
///
/// Returns `(parser_tokens, grammar_prefixes)` where:
/// - `parser_tokens` are the base callsign tokens for the command parser.
/// - `grammar_prefixes` include suffix variants (e.g. "colt one one").
fn build_sender_prefixes(context: &RadioContext) -> (Vec<String>, Vec<String>) {
    let player_callsign_parts = context.player_callsign.as_deref().map(normalize_callsign);
    let mut parser_tokens = Vec::new();
    if let Some(parts) = &player_callsign_parts {
        if !parts.base_token.is_empty() {
            parser_tokens.push(parts.base_token.clone());
        }
    }

    let mut grammar_prefixes = parser_tokens.clone();
    if let Some(parts) = player_callsign_parts {
        if let Some(suffix) = parts.suffix {
            let spoken_suffix = suffix_to_spoken_tokens(&suffix).join(" ");
            if !parts.base_token.is_empty() && !spoken_suffix.is_empty() {
                grammar_prefixes.push(format!("{} {}", parts.base_token, spoken_suffix));
            }
        }
    }
    dedupe_preserve_order(&mut grammar_prefixes);

    (parser_tokens, grammar_prefixes)
}

/// Build the combined grammar phrase list across all classes on the frequency.
///
/// Each class gets its own phrases × its own prefixes × its own addressing
/// policy.  This prevents cross-class combinations like "chief track while scan"
/// (GroundCrew prefix + Jester radar phrase).
fn build_class_grammar_phrases(
    classes_to_resolve: &[RecipientClass],
    grammar_recipient_prefixes: &[String],
    grammar_sender_prefixes: &[String],
    prefix_class_map: &HashMap<String, RecipientClass>,
    grammar_manager: &GrammarManager,
    resolver: &RecipientResolver,
    recipient_count: usize,
) -> Vec<String> {
    let mut all_phrases: Vec<String> = Vec::new();

    for class in classes_to_resolve {
        let class_phrases = parse_message_phrases(grammar_manager.get_grammar_json(*class));

        // Partition prefixes: only those whose base word resolves to this class.
        let class_prefixes: Vec<String> = grammar_recipient_prefixes
            .iter()
            .filter(|token| {
                resolve_prefix_class(token, prefix_class_map, resolver)
                    .is_some_and(|cls| cls == *class)
            })
            .cloned()
            .collect();

        let policy = AddressingPolicy::default_for(*class);
        let templates = resolve_templates(&policy, recipient_count);

        let effective_sender = match policy.sender_prefix {
            SenderPrefixRule::Allowed => grammar_sender_prefixes,
            SenderPrefixRule::Forbidden => &[],
        };

        all_phrases.extend(build_radio_session_grammar_phrases(
            &class_phrases,
            &class_prefixes,
            effective_sender,
            &templates,
        ));
    }
    dedupe_preserve_order(&mut all_phrases);

    // Ensure [unk] sentinel is always present.
    if !all_phrases.iter().any(|p| p == "[unk]") {
        all_phrases.push("[unk]".to_string());
    }

    all_phrases
}

/// Determine whether an explicit recipient prefix is required for this session.
///
/// Returns `true` if ANY class on the frequency demands explicit addressing.
fn build_require_explicit_recipient(
    classes_to_resolve: &[RecipientClass],
    recipient_count: usize,
) -> bool {
    classes_to_resolve.iter().any(|class| {
        let policy = AddressingPolicy::default_for(*class);
        match policy.recipient_prefix {
            PrefixRequirement::Required => true,
            PrefixRequirement::Forbidden => false,
            PrefixRequirement::OptionalWhenUnambiguous => recipient_count > 1,
        }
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

/// Build a base_token → RecipientClass map from the on-frequency recipients.
/// Used as the primary source for prefix→class resolution (instead of the
/// static RecipientResolver).  GroundCrew entries are excluded because their
/// callsign tokens ("ground crew") are not natural spoken prefixes — the
/// resolver injects "chief"/"sarge" instead.
fn build_prefix_class_map(
    recipients: &[(String, String)],
) -> HashMap<String, RecipientClass> {
    let mut map = HashMap::new();
    for (callsign, category) in recipients {
        let Some(class) = RecipientClass::from_category(category) else {
            continue;
        };
        // GroundCrew callsign tokens are not spoken prefixes.
        if class == RecipientClass::GroundCrew {
            continue;
        }
        let parts = normalize_callsign(callsign);
        if !parts.base_token.is_empty() {
            // last-writer-wins: if two recipients share the same base token
            // (extremely rare in DCS), the second one's class takes precedence.
            map.insert(parts.base_token.clone(), class);
            // Also map the first word for multi-word callsigns so the
            // first-word extraction in resolve_prefix_class can find it.
            // Example: "batumi tower" → also insert "batumi" → ATC.
            // or_insert: if a single-word callsign already occupies this
            // key, do not overwrite it with this multi-word recipient's
            // first-word shortcut.
            if let Some(first_word) = parts.base_token.split_whitespace().next() {
                if first_word != parts.base_token {
                    map.entry(first_word.to_string()).or_insert(class);
                }
            }
        }
    }
    map
}

/// Resolve the RecipientClass for a grammar prefix token.
/// Primary: context-derived map from on-frequency recipients.
/// Fallback: static resolver for injected tokens (e.g. "chief"/"sarge").
fn resolve_prefix_class(
    token: &str,
    prefix_class_map: &HashMap<String, RecipientClass>,
    resolver: &RecipientResolver,
) -> Option<RecipientClass> {
    let base = token.split_whitespace().next().unwrap_or(token);
    if let Some(&cls) = prefix_class_map.get(base) {
        return Some(cls);
    }
    resolver.resolve(base)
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

        // Verify correct prefix-phrase correlation: class-specific phrases must
        // only appear with their own class's prefix.
        let jester_only = ["track while scan", "tws", "phoenix", "sparrow", "break lock"];
        let gc_only = ["place chock", "ground power on", "request rearming", "salute"];

        for phrase in &config.grammar_phrases {
            if phrase == "[unk]" {
                continue;
            }
            for marker in &jester_only {
                if phrase.ends_with(marker) {
                    assert!(
                        phrase.starts_with("jester "),
                        "Jester phrase '{}' must have 'jester' prefix, found: '{}'",
                        marker, phrase
                    );
                }
            }
            for marker in &gc_only {
                if phrase.ends_with(marker) {
                    assert!(
                        phrase.starts_with("chief ") || phrase.starts_with("sarge "),
                        "GroundCrew phrase '{}' must have 'chief'/'sarge' prefix, found: '{}'",
                        marker, phrase
                    );
                }
            }
        }
    }

    /// Normalize a phrase the same way the grammar builder does: lowercase,
    /// replace non-alphanumeric/non-whitespace with space, collapse whitespace.
    /// Needed because raw catalog phrases contain hyphens (e.g. "aim-54")
    /// which become spaces in the grammar output ("aim 54").
    fn normalize_phrase(s: &str) -> String {
        s.to_lowercase()
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || ch.is_whitespace() {
                    ch
                } else {
                    ' '
                }
            })
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Verify zero cross-class contamination: every prefixed phrase body must
    /// belong to the class that owns the prefix token.
    #[test]
    fn ics_grammar_no_cross_class_combinations() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let context = ics_intercom_context();

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config");

        // Build per-class phrase sets, normalized the same way the grammar
        // builder normalizes (hyphens → spaces, etc.).
        let jester_phrases: HashSet<String> =
            parse_message_phrases(gm.get_grammar_json(RecipientClass::Jester))
                .into_iter()
                .map(|p| normalize_phrase(&p))
                .collect();
        let gc_phrases: HashSet<String> =
            parse_message_phrases(gm.get_grammar_json(RecipientClass::GroundCrew))
                .into_iter()
                .map(|p| normalize_phrase(&p))
                .collect();

        for phrase in &config.grammar_phrases {
            if phrase == "[unk]" {
                continue;
            }
            if let Some(body) = phrase.strip_prefix("jester ") {
                assert!(
                    jester_phrases.contains(body),
                    "'jester {}' uses a non-Jester phrase body",
                    body
                );
            } else if let Some(body) = phrase.strip_prefix("chief ") {
                assert!(
                    gc_phrases.contains(body),
                    "'chief {}' uses a non-GroundCrew phrase body",
                    body
                );
            } else if let Some(body) = phrase.strip_prefix("sarge ") {
                assert!(
                    gc_phrases.contains(body),
                    "'sarge {}' uses a non-GroundCrew phrase body",
                    body
                );
            }
        }
    }

    /// Regression guard: ICS phrase count should be ~180 (not ~340 from
    /// cross-class Cartesian product).
    #[test]
    fn ics_grammar_phrase_count_within_expected_range() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let context = ics_intercom_context();

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config");

        assert!(
            config.grammar_phrases.len() < 250,
            "ICS grammar should have < 250 phrases (got {}), likely cross-class contamination",
            config.grammar_phrases.len()
        );
        assert!(
            config.grammar_phrases.len() > 50,
            "ICS grammar should have > 50 phrases (got {}), too few — missing a class?",
            config.grammar_phrases.len()
        );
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

    /// Flight wingman with dynamic callsign: "Dodge2-1" must survive as a
    /// prefix — not be replaced by generic "wingman"/"lead" role tokens.
    /// Two Flight recipients force explicit addressing so only prefixed phrases
    /// are generated, making it unambiguous that "wingman"/"lead" are not injected
    /// as prefix tokens.
    #[test]
    fn flight_dynamic_callsign_preserved_as_prefix() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let context = RadioContext {
            radio_index: 1,
            radio_name: None,
            frequency_mhz: Some(270.0),
            player_callsign: Some("Colt 1-1".to_string()),
            recipient: Some("Dodge2-1".to_string()),
            recipient_category: Some("Flight".to_string()),
            // Two recipients → OptionalWhenUnambiguous becomes Required → no bare phrases.
            // This ensures every phrase has an explicit prefix, so forbidden-word checks
            // are unambiguous: any "wingman "-prefixed phrase means injection happened.
            recipients_on_frequency: vec![
                ("Dodge2-1".to_string(), "Flight".to_string()),
                ("Viper1-1".to_string(), "Flight".to_string()),
            ],
            is_intercom: false,
        };

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config for Flight");

        assert_eq!(config.fallback_class, RecipientClass::Flight);

        // Dynamic callsign "dodge" must appear as a prefix.
        let has_dodge = config.grammar_phrases.iter().any(|p| p.starts_with("dodge "));
        assert!(has_dodge, "Flight grammar must include dynamic callsign 'dodge' as prefix");

        // Generic role tokens must NOT appear as prefixes (callsigns survived, no injection).
        // With 2 recipients all phrases are prefixed, so starts_with checks are unambiguous.
        let forbidden = ["wingman ", "lead ", "two ", "tree ", "fore ", "element "];
        for phrase in &config.grammar_phrases {
            if phrase == "[unk]" { continue; }
            for bad in &forbidden {
                assert!(
                    !phrase.starts_with(bad),
                    "Flight grammar should use 'dodge'/'viper' not generic '{}', found: '{}'",
                    bad.trim(), phrase
                );
            }
        }
    }

    /// JTAC with tactical callsign: "Axe" must survive as a prefix.
    /// Two JTAC recipients force explicit addressing so only prefixed phrases
    /// are generated, making forbidden-word checks unambiguous.
    #[test]
    fn jtac_tactical_callsign_preserved_as_prefix() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let context = RadioContext {
            radio_index: 1,
            radio_name: None,
            frequency_mhz: Some(119.0),
            player_callsign: Some("Colt 1-1".to_string()),
            recipient: Some("Axe".to_string()),
            recipient_category: Some("JTAC".to_string()),
            // Two recipients → OptionalWhenUnambiguous becomes Required → no bare phrases.
            recipients_on_frequency: vec![
                ("Axe".to_string(), "JTAC".to_string()),
                ("Spartan".to_string(), "JTAC".to_string()),
            ],
            is_intercom: false,
        };

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config for JTAC");

        assert_eq!(config.fallback_class, RecipientClass::JTAC);

        let has_axe = config.grammar_phrases.iter().any(|p| p.starts_with("axe "));
        assert!(has_axe, "JTAC grammar must include tactical callsign 'axe' as prefix");

        // Generic role tokens must NOT appear as prefixes (callsigns survived, no injection).
        let forbidden = ["jtac ", "fac ", "forward "];
        for phrase in &config.grammar_phrases {
            if phrase == "[unk]" { continue; }
            for bad in &forbidden {
                assert!(
                    !phrase.starts_with(bad),
                    "JTAC grammar should use 'axe'/'spartan' not generic '{}', found: '{}'",
                    bad.trim(), phrase
                );
            }
        }
    }

    /// Two classes on the same radio frequency: Tanker (Arco1-1) + Flight
    /// (Dodge2-1).  Each callsign must appear as a prefix; no cross-class
    /// injection of generic role tokens.
    #[test]
    fn multi_class_radio_tanker_and_flight_no_cross_class() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let context = RadioContext {
            radio_index: 1,
            radio_name: None,
            frequency_mhz: Some(251.0),
            player_callsign: Some("Colt 1-1".to_string()),
            recipient: None,
            recipient_category: None,
            recipients_on_frequency: vec![
                ("Arco1-1".to_string(), "Tanker".to_string()),
                ("Dodge2-1".to_string(), "Flight".to_string()),
            ],
            is_intercom: false,
        };

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config");

        // Both callsign prefixes must be present.
        let has_arco = config.grammar_phrases.iter().any(|p| p.starts_with("arco "));
        let has_dodge = config.grammar_phrases.iter().any(|p| p.starts_with("dodge "));
        assert!(has_arco, "must have arco-prefixed phrases (Tanker)");
        assert!(has_dodge, "must have dodge-prefixed phrases (Flight)");

        // Generic role tokens for Tanker and Flight must not appear as prefixes
        // (callsigns survived, so injection should be skipped).
        // With 2 recipients, recipient_count > 1 removes bare Message phrases,
        // so any phrase starting with a forbidden word is definitely a bad injection.
        let forbidden = ["shell ", "texaco ", "tanker ", "wingman ", "lead ", "element "];
        for phrase in &config.grammar_phrases {
            if phrase == "[unk]" { continue; }
            for bad in &forbidden {
                assert!(
                    !phrase.starts_with(bad),
                    "should use callsign prefixes not generic '{}', found: '{}'",
                    bad.trim(), phrase
                );
            }
        }
    }

    /// ATC with multi-word callsign: "Batumi Tower" → "batumi tower" prefix.
    #[test]
    fn atc_multi_word_callsign_works_with_context_map() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let context = RadioContext {
            radio_index: 0,
            radio_name: None,
            frequency_mhz: Some(132.55),
            player_callsign: Some("Colt 1-1".to_string()),
            recipient: Some("Batumi Tower".to_string()),
            recipient_category: Some("ATC".to_string()),
            recipients_on_frequency: vec![("Batumi Tower".to_string(), "ATC".to_string())],
            is_intercom: false,
        };

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config for ATC");

        assert_eq!(config.fallback_class, RecipientClass::ATC);

        let has_batumi = config.grammar_phrases.iter().any(|p| p.starts_with("batumi tower "));
        assert!(has_batumi, "ATC grammar must include 'batumi tower' prefix");
    }

    #[test]
    fn test_build_legacy_radio_session_start_config() {
        let gm = test_grammar_manager();
        let config = build_legacy_radio_session_start_config(RecipientClass::ATC, &gm);
        assert_eq!(config.fallback_class, RecipientClass::ATC);
        assert!(!config.grammar_json.is_empty(), "grammar JSON must be non-empty");
        // Validate it's parseable JSON
        let parsed: Vec<String> = serde_json::from_str(&config.grammar_json)
            .expect("grammar JSON must be valid");
        assert!(!parsed.is_empty(), "grammar must have phrases");
        assert!(!config.require_explicit_recipient);
        assert!(config.grammar_phrases.is_empty());
    }

    /// Verify "ground crew" callsign token never appears as a grammar prefix.
    #[test]
    fn ground_crew_callsign_never_used_as_prefix() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let context = ics_intercom_context();

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config");

        for phrase in &config.grammar_phrases {
            if phrase == "[unk]" { continue; }
            assert!(
                !phrase.starts_with("ground crew ") && !phrase.starts_with("ground "),
                "GroundCrew callsign 'ground crew' must not be a prefix, found: '{}'",
                phrase
            );
        }
    }
}
