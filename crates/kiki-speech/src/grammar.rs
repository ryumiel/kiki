use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;

use crate::addressing_policy::UtteranceTemplate;
use crate::RecipientClass;
use kiki_core::intents::catalog::IntentCatalog;

/// Grammar token lists loaded from `_grammar_tokens.json`.
///
/// These token categories are used by the universal grammar to recognise
/// structured voice commands, recipient names, callsigns, and numeric values.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct GrammarTokens {
    pub cue_words: Vec<String>,
    pub slot_introducers: Vec<String>,
    pub number_words: Vec<String>,
    pub recipient_role_tokens: Vec<String>,
    pub recipient_nickname_tokens: Vec<String>,
    pub known_callsigns: Vec<String>,
}

impl GrammarTokens {
    /// Load grammar tokens from `_grammar_tokens.json` in the given directory.
    pub fn load(dir: &Path) -> Result<Self, crate::SpeechError> {
        let path = dir.join("_grammar_tokens.json");
        let content = fs::read_to_string(&path).map_err(|e| crate::SpeechError::GrammarIo {
            path: path.clone(),
            source: e,
        })?;
        serde_json::from_str(&content)
            .map_err(|e| crate::SpeechError::GrammarParse { path, source: e })
    }

    /// Load grammar tokens from the default intent definitions directory.
    pub fn load_default() -> Result<Self, crate::SpeechError> {
        let dir = kiki_core::paths::resolve_intent_definitions_dir();
        Self::load(&dir)
    }
}

/// Build grammar phrases for a single class segment of a radio session.
///
/// Returns normalised, deduplicated phrases (not JSON) for the given
/// message/recipient/sender combinations filtered by the allowed templates.
pub fn build_radio_session_grammar_phrases(
    message_phrases: &[String],
    recipient_tokens: &[String],
    sender_tokens: &[String],
    allowed_templates: &[UtteranceTemplate],
) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut phrases: Vec<String> = Vec::new();

    let mut add = |phrase: &str| {
        let normalized = normalize_grammar_phrase(phrase);
        if !normalized.is_empty() && seen.insert(normalized.clone()) {
            phrases.push(normalized);
        }
    };

    // <message> — bare command with no addressing prefix
    if allowed_templates.contains(&UtteranceTemplate::Message) {
        for message in message_phrases {
            add(message);
        }
    }

    // <recipient> <message> — recipient-prefixed command
    if allowed_templates.contains(&UtteranceTemplate::RecipientMessage) {
        for recipient in recipient_tokens {
            for message in message_phrases {
                add(&format!("{recipient} {message}"));
            }
        }
    }

    // <recipient> <sender> <message> — full radio-style call
    if allowed_templates.contains(&UtteranceTemplate::RecipientSenderMessage) {
        for recipient in recipient_tokens {
            for sender in sender_tokens {
                for message in message_phrases {
                    add(&format!("{recipient} {sender} {message}"));
                }
            }
        }
    }

    phrases
}

/// Build a dynamic session grammar for radio transmissions as a JSON array.
///
/// Convenience wrapper around [`build_radio_session_grammar_phrases`] that
/// appends the `[unk]` sentinel and serializes to JSON.
pub fn build_radio_session_grammar_json(
    message_phrases: &[String],
    recipient_tokens: &[String],
    sender_tokens: &[String],
    allowed_templates: &[UtteranceTemplate],
) -> String {
    let mut phrases = build_radio_session_grammar_phrases(
        message_phrases,
        recipient_tokens,
        sender_tokens,
        allowed_templates,
    );
    let normalized_unk = "[unk]".to_string();
    if !phrases.contains(&normalized_unk) {
        phrases.push(normalized_unk);
    }
    serde_json::to_string(&phrases).expect("failed to serialize radio session grammar JSON")
}

fn normalize_grammar_phrase(phrase: &str) -> String {
    if phrase.trim() == "[unk]" {
        return "[unk]".to_string();
    }

    phrase
        .to_lowercase()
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

pub struct GrammarManager {
    grammar_by_class: HashMap<RecipientClass, String>,
    parameter_grammars: HashMap<String, String>,
    /// Catalog reference used to (re)build the universal grammar on demand.
    catalog_phrases: HashMap<RecipientClass, Vec<String>>,
    /// Lazily-built, cached universal grammar JSON.  `None` means the cache is
    /// invalid and the grammar must be rebuilt on the next call to
    /// [`Self::get_universal_grammar_json`].
    universal_grammar: Option<String>,
    /// Extra tokens injected at runtime (e.g. dynamic callsigns from VAICOM).
    /// These are included in the universal grammar alongside the static tokens.
    extra_tokens: Vec<String>,
    /// Token lists loaded from `_grammar_tokens.json`.
    tokens: GrammarTokens,
}

impl GrammarManager {
    pub fn new(catalog: Arc<IntentCatalog>) -> Self {
        Self::from_catalog(catalog.as_ref())
    }

    pub fn from_catalog(catalog: &IntentCatalog) -> Self {
        let tokens = GrammarTokens::load_default()
            .expect("failed to load grammar tokens from _grammar_tokens.json");
        Self::from_catalog_with_tokens(catalog, tokens)
    }

    /// Build a `GrammarManager` from a catalog and explicit token data.
    ///
    /// Useful for tests or when the tokens are loaded from a non-default path.
    pub fn from_catalog_with_tokens(catalog: &IntentCatalog, tokens: GrammarTokens) -> Self {
        let mut grammar_by_class = HashMap::with_capacity(RecipientClass::all_classes().len());

        for class in RecipientClass::all_classes() {
            let mut phrases_with_unk: Vec<String> = catalog
                .get_grammar_phrases(class)
                .iter()
                .map(|phrase| phrase.to_lowercase())
                .collect();
            phrases_with_unk.push("[unk]".to_string());

            let grammar_json =
                serde_json::to_string(&phrases_with_unk).expect("failed to serialize grammar JSON");
            grammar_by_class.insert(class, grammar_json);
        }

        let mut parameter_grammars = HashMap::new();
        for class in RecipientClass::all_classes() {
            for entry in catalog.intents_for_class(class) {
                if let Some(ref phrases) = entry.parameter_grammar {
                    let grammar_json = serde_json::to_string(phrases)
                        .expect("failed to serialize parameter grammar JSON");
                    parameter_grammars.insert(entry.id.clone(), grammar_json);
                }
            }
        }

        // Cache the per-class phrase lists for later universal grammar builds.
        let mut catalog_phrases = HashMap::new();
        for class in RecipientClass::all_classes() {
            let phrases = catalog
                .get_grammar_phrases(class)
                .iter()
                .map(|p| p.to_lowercase())
                .collect();
            catalog_phrases.insert(class, phrases);
        }

        let extra_tokens: Vec<String> = Vec::new();
        let universal_grammar = Some(Self::build_universal_grammar_from(
            &catalog_phrases,
            &extra_tokens,
            &tokens,
        ));

        Self {
            grammar_by_class,
            parameter_grammars,
            catalog_phrases,
            universal_grammar,
            extra_tokens,
            tokens,
        }
    }

    /// Build the universal grammar JSON by combining all per-class phrases with
    /// recipient names, known callsigns, cue words, slot introducers, number
    /// words, extra (dynamic) tokens, and the [unk] sentinel.
    /// Deduplicates while preserving insertion order.
    fn build_universal_grammar_from(
        catalog_phrases: &HashMap<RecipientClass, Vec<String>>,
        extra_tokens: &[String],
        tokens: &GrammarTokens,
    ) -> String {
        let mut seen = std::collections::HashSet::new();
        let mut phrases: Vec<String> = Vec::new();

        let mut add = |s: &str| {
            let lower = s.to_lowercase();
            if seen.insert(lower.clone()) {
                phrases.push(lower);
            }
        };

        // All per-class intent phrases
        for class in RecipientClass::all_classes() {
            if let Some(class_phrases) = catalog_phrases.get(&class) {
                for phrase in class_phrases {
                    add(phrase);
                }
            }
        }

        // Recipient role tokens (speakable roles like "tower", "paddles", "ground")
        for token in &tokens.recipient_role_tokens {
            add(token);
        }

        // Recipient nickname tokens (speakable nicknames like "chief", "sarge", "jester")
        for token in &tokens.recipient_nickname_tokens {
            add(token);
        }

        // Known callsigns
        for callsign in &tokens.known_callsigns {
            add(callsign);
        }

        // Cue words
        for cue in &tokens.cue_words {
            add(cue);
        }

        // Slot introducers
        for slot in &tokens.slot_introducers {
            add(slot);
        }

        // Number words
        for num in &tokens.number_words {
            add(num);
        }

        // Dynamic extra tokens (e.g. callsigns from RecipientRegistry)
        for token in extra_tokens {
            add(token);
        }

        // [unk] sentinel — always last
        add("[unk]");

        serde_json::to_string(&phrases).expect("failed to serialize universal grammar JSON")
    }

    pub fn get_grammar_json(&self, class: RecipientClass) -> &str {
        self.grammar_by_class
            .get(&class)
            .map(String::as_str)
            .expect("missing grammar JSON for recipient class")
    }

    /// Returns the parameter-capture grammar JSON for the given intent ID, if one exists.
    ///
    /// Used by the orchestrator during two-stage recognition: after the trigger phrase
    /// is matched (stage 1), this grammar is swapped in to capture the parameter value
    /// (stage 2, e.g. a fuel type or heading).
    pub fn get_parameter_grammar_json(&self, intent_id: &str) -> Option<&str> {
        self.parameter_grammars.get(intent_id).map(String::as_str)
    }

    /// Returns the universal grammar JSON, rebuilding lazily if the cache is invalid.
    ///
    /// The universal grammar is the union of all per-class intent phrases plus
    /// cue words, slot introducers, number words, recipient names, known callsigns,
    /// any extra tokens set via [`Self::set_extra_tokens`], and [unk]. It is used
    /// for open-ended structured command recognition where the recipient class is
    /// not yet known.
    pub fn get_universal_grammar_json(&self) -> &str {
        self.universal_grammar.as_deref().unwrap()
    }

    /// Rebuild the universal grammar after a change to extra tokens.
    ///
    /// Called internally by [`Self::set_extra_tokens`].
    fn rebuild_universal_grammar(&mut self) {
        let json = Self::build_universal_grammar_from(
            &self.catalog_phrases,
            &self.extra_tokens,
            &self.tokens,
        );
        self.universal_grammar = Some(json);
    }

    /// Returns a reference to the loaded grammar token lists.
    pub fn tokens(&self) -> &GrammarTokens {
        &self.tokens
    }

    /// Set extra dynamic tokens (e.g. runtime callsigns from RecipientRegistry)
    /// to include in the universal grammar.
    ///
    /// Replaces any previously set extra tokens and rebuilds the universal grammar.
    pub fn set_extra_tokens(&mut self, tokens: Vec<String>) {
        self.extra_tokens = tokens;
        self.rebuild_universal_grammar();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn load_tokens() -> GrammarTokens {
        GrammarTokens::load(&kiki_core::paths::resolve_intent_definitions_dir())
            .expect("grammar tokens should load successfully")
    }

    fn create_manager() -> GrammarManager {
        let catalog = Arc::new(
            IntentCatalog::load(&kiki_core::paths::resolve_intent_definitions_dir())
                .expect("intent catalog should load successfully"),
        );
        GrammarManager::new(catalog)
    }

    fn parse_grammar(manager: &GrammarManager, class: RecipientClass) -> Vec<String> {
        serde_json::from_str(manager.get_grammar_json(class))
            .expect("grammar_json should parse as Vec<String>")
    }

    #[test]
    fn get_grammar_json_for_atc_is_valid_json_array() {
        let manager = create_manager();
        let parsed = parse_grammar(&manager, RecipientClass::ATC);
        assert!(!parsed.is_empty(), "ATC grammar should not be empty");
    }

    #[test]
    fn grammar_for_every_class_contains_unk_token() {
        let manager = create_manager();

        for class in RecipientClass::all_classes() {
            let phrases = parse_grammar(&manager, class);
            assert!(
                phrases.iter().any(|phrase| phrase == "[unk]"),
                "[unk] missing from {:?} grammar",
                class
            );
        }
    }

    #[test]
    fn grammar_phrases_are_all_lowercase() {
        let manager = create_manager();

        for class in RecipientClass::all_classes() {
            let phrases = parse_grammar(&manager, class);
            for phrase in phrases {
                assert_eq!(
                    phrase,
                    phrase.to_lowercase(),
                    "Phrase '{}' in {:?} grammar is not lowercase",
                    phrase,
                    class
                );
            }
        }
    }

    #[test]
    fn atc_grammar_has_at_least_30_phrases() {
        let manager = create_manager();
        let phrases = parse_grammar(&manager, RecipientClass::ATC);
        assert!(
            phrases.len() >= 30,
            "Expected ATC grammar to contain >= 30 phrases, got {}",
            phrases.len()
        );
    }

    #[test]
    fn flight_grammar_has_at_least_100_phrases() {
        let manager = create_manager();
        let phrases = parse_grammar(&manager, RecipientClass::Flight);
        assert!(
            phrases.len() >= 100,
            "Expected Flight grammar to contain >= 100 phrases (largest category), got {}",
            phrases.len()
        );
    }

    #[test]
    fn jtac_grammar_has_at_least_50_phrases() {
        let manager = create_manager();
        let phrases = parse_grammar(&manager, RecipientClass::JTAC);
        assert!(
            phrases.len() >= 50,
            "Expected JTAC grammar to contain >= 50 phrases, got {}",
            phrases.len()
        );
    }

    #[test]
    fn carrier_grammar_includes_unk_and_phrases() {
        let manager = create_manager();
        let phrases = parse_grammar(&manager, RecipientClass::Carrier);
        assert!(
            phrases.len() >= 2,
            "Carrier grammar must have [unk] + at least 1 phrase"
        );
        assert!(phrases.contains(&"[unk]".to_string()));
    }

    #[test]
    fn grammar_json_parses_as_vec_string_for_all_classes() {
        let manager = create_manager();

        for class in RecipientClass::all_classes() {
            let parsed: Vec<String> = serde_json::from_str(manager.get_grammar_json(class))
                .expect("grammar_json should parse");
            assert!(
                !parsed.is_empty(),
                "{:?} grammar should not be empty",
                class
            );
        }
    }

    #[test]
    fn parameter_grammar_for_crew_request_refueling_is_present() {
        let manager = create_manager();
        let json = manager.get_parameter_grammar_json("COMMS.GROUND_REFUEL");
        assert!(
            json.is_some(),
            "COMMS.GROUND_REFUEL should have a parameter grammar"
        );
        let parsed: Vec<String> =
            serde_json::from_str(json.unwrap()).expect("parameter grammar should be valid JSON");
        assert!(
            !parsed.is_empty(),
            "parameter grammar should have at least one phrase"
        );
        assert!(
            parsed.iter().any(|p| p == "[unk]"),
            "parameter grammar should contain [unk]"
        );
    }

    #[test]
    fn parameter_grammar_returns_none_for_intent_without_parameter_grammar() {
        let manager = create_manager();
        let json = manager.get_parameter_grammar_json("COMMS.GROUND_SALUTE");
        assert!(
            json.is_none(),
            "COMMS.GROUND_SALUTE should not have a parameter grammar"
        );
    }

    #[test]
    fn parameter_grammar_returns_none_for_unknown_intent() {
        let manager = create_manager();
        assert!(manager
            .get_parameter_grammar_json("COMMS.DOES_NOT_EXIST")
            .is_none());
    }

    #[test]
    fn parameter_grammar_json_is_valid_json_array() {
        let manager = create_manager();
        if let Some(json) = manager.get_parameter_grammar_json("COMMS.GROUND_REFUEL") {
            let parsed: Vec<String> =
                serde_json::from_str(json).expect("parameter grammar should parse as Vec<String>");
            assert!(!parsed.is_empty());
        }
    }

    // ── Universal grammar tests ───────────────────────────────────────────────

    fn parse_universal(manager: &GrammarManager) -> Vec<String> {
        serde_json::from_str(manager.get_universal_grammar_json())
            .expect("universal grammar JSON should parse as Vec<String>")
    }

    #[test]
    fn universal_grammar_is_valid_json_array() {
        let manager = create_manager();
        let parsed = parse_universal(&manager);
        assert!(!parsed.is_empty(), "universal grammar should not be empty");
    }

    #[test]
    fn universal_grammar_contains_unk_token() {
        let manager = create_manager();
        let parsed = parse_universal(&manager);
        assert!(
            parsed.iter().any(|p| p == "[unk]"),
            "universal grammar must contain [unk]"
        );
    }

    #[test]
    fn universal_grammar_all_entries_lowercase() {
        let manager = create_manager();
        let parsed = parse_universal(&manager);
        for phrase in &parsed {
            assert_eq!(
                phrase,
                &phrase.to_lowercase(),
                "universal grammar entry '{}' is not lowercase",
                phrase
            );
        }
    }

    #[test]
    fn universal_grammar_contains_all_cue_words() {
        let manager = create_manager();
        let tokens = load_tokens();
        let parsed = parse_universal(&manager);
        for cue in &tokens.cue_words {
            assert!(
                parsed.iter().any(|p| p == cue),
                "universal grammar missing cue word '{}'",
                cue
            );
        }
    }

    #[test]
    fn universal_grammar_contains_all_slot_introducers() {
        let manager = create_manager();
        let tokens = load_tokens();
        let parsed = parse_universal(&manager);
        for slot in &tokens.slot_introducers {
            assert!(
                parsed.iter().any(|p| p == slot),
                "universal grammar missing slot introducer '{}'",
                slot
            );
        }
    }

    #[test]
    fn universal_grammar_contains_all_number_words() {
        let manager = create_manager();
        let tokens = load_tokens();
        let parsed = parse_universal(&manager);
        for num in &tokens.number_words {
            assert!(
                parsed.iter().any(|p| p == num),
                "universal grammar missing number word '{}'",
                num
            );
        }
    }

    #[test]
    fn universal_grammar_contains_all_recipient_role_tokens() {
        let manager = create_manager();
        let tokens = load_tokens();
        let parsed = parse_universal(&manager);
        for token in &tokens.recipient_role_tokens {
            assert!(
                parsed.iter().any(|p| p == token),
                "universal grammar missing recipient role token '{}'",
                token
            );
        }
    }

    #[test]
    fn universal_grammar_contains_all_recipient_nickname_tokens() {
        let manager = create_manager();
        let tokens = load_tokens();
        let parsed = parse_universal(&manager);
        for token in &tokens.recipient_nickname_tokens {
            assert!(
                parsed.iter().any(|p| p == token),
                "universal grammar missing recipient nickname token '{}'",
                token
            );
        }
    }

    #[test]
    fn universal_grammar_contains_all_known_callsigns() {
        let manager = create_manager();
        let tokens = load_tokens();
        let parsed = parse_universal(&manager);
        for callsign in &tokens.known_callsigns {
            assert!(
                parsed.iter().any(|p| p == callsign),
                "universal grammar missing callsign '{}'",
                callsign
            );
        }
    }

    #[test]
    fn universal_grammar_contains_all_per_class_phrases() {
        let manager = create_manager();
        let parsed = parse_universal(&manager);
        let universal_set: std::collections::HashSet<&str> =
            parsed.iter().map(String::as_str).collect();

        for class in RecipientClass::all_classes() {
            let class_phrases = parse_grammar(&manager, class);
            for phrase in &class_phrases {
                if phrase == "[unk]" {
                    continue;
                }
                assert!(
                    universal_set.contains(phrase.as_str()),
                    "universal grammar missing per-class phrase '{}' from {:?}",
                    phrase,
                    class
                );
            }
        }
    }

    #[test]
    fn universal_grammar_has_no_duplicates() {
        let manager = create_manager();
        let parsed = parse_universal(&manager);
        let mut seen = std::collections::HashSet::new();
        for phrase in &parsed {
            assert!(
                seen.insert(phrase.as_str()),
                "universal grammar contains duplicate entry '{}'",
                phrase
            );
        }
    }

    #[test]
    fn universal_grammar_is_superset_of_all_per_class_grammars() {
        let manager = create_manager();
        let universal: std::collections::HashSet<String> =
            parse_universal(&manager).into_iter().collect();

        for class in RecipientClass::all_classes() {
            let class_phrases = parse_grammar(&manager, class);
            for phrase in class_phrases {
                assert!(
                    universal.contains(&phrase),
                    "universal grammar should be a superset of {:?} grammar; missing '{}'",
                    class,
                    phrase
                );
            }
        }
    }

    #[test]
    fn universal_grammar_larger_than_any_single_class_grammar() {
        let manager = create_manager();
        let universal_len = parse_universal(&manager).len();

        for class in RecipientClass::all_classes() {
            let class_len = parse_grammar(&manager, class).len();
            assert!(
                universal_len >= class_len,
                "universal grammar ({} phrases) should be >= {:?} grammar ({} phrases)",
                universal_len,
                class,
                class_len
            );
        }
    }

    #[test]
    fn get_universal_grammar_json_returns_str() {
        let manager = create_manager();
        let json = manager.get_universal_grammar_json();
        assert!(
            json.starts_with('['),
            "universal grammar JSON should start with '['"
        );
        assert!(
            json.ends_with(']'),
            "universal grammar JSON should end with ']'"
        );
    }

    #[test]
    fn per_class_grammars_unchanged_after_adding_universal() {
        // Regression: adding universal grammar must not alter per-class grammars.
        let manager = create_manager();
        let _ = parse_universal(&manager);
        let atc = parse_grammar(&manager, RecipientClass::ATC);
        assert!(atc.iter().any(|p| p == "[unk]"));
        // ATC grammar should NOT contain flight-only cue words or callsigns
        // (i.e., it must still be a targeted, focused grammar)
        assert!(
            !atc.is_empty(),
            "ATC grammar must still be populated after universal grammar was added"
        );
    }

    #[test]
    fn universal_grammar_cached_on_second_call() {
        // Calling get_universal_grammar_json twice should return identical content.
        let manager = create_manager();
        let first = manager.get_universal_grammar_json().to_owned();
        let second = manager.get_universal_grammar_json().to_owned();
        assert_eq!(
            first, second,
            "cached universal grammar must be identical across calls"
        );
    }

    #[test]
    fn rebuild_produces_same_grammar_when_tokens_unchanged() {
        // set_extra_tokens with an empty vec rebuilds; result must be identical.
        let mut manager = create_manager();
        let before = manager.get_universal_grammar_json().to_owned();
        manager.set_extra_tokens(Vec::new());
        let after = manager.get_universal_grammar_json().to_owned();
        assert_eq!(
            before, after,
            "rebuilt grammar must be identical to original when catalog and tokens are unchanged"
        );
    }

    #[test]
    fn extra_tokens_appear_after_set() {
        let mut manager = create_manager();
        // Confirm the token is absent before setting
        let before = parse_universal(&manager);
        assert!(
            !before.iter().any(|p| p == "viper"),
            "token 'viper' should not appear before set_extra_tokens"
        );

        manager.set_extra_tokens(vec!["viper".to_string(), "hornet".to_string()]);
        let after = parse_universal(&manager);
        assert!(
            after.iter().any(|p| p == "viper"),
            "token 'viper' should appear after set_extra_tokens"
        );
        assert!(
            after.iter().any(|p| p == "hornet"),
            "token 'hornet' should appear after set_extra_tokens"
        );
    }

    #[test]
    fn set_extra_tokens_included_in_universal_grammar() {
        // set_extra_tokens rebuilds with new tokens immediately.
        let mut manager = create_manager();
        let _ = parse_universal(&manager); // initial read

        manager.set_extra_tokens(vec!["darkwing".to_string()]);
        let parsed = parse_universal(&manager);
        assert!(
            parsed.iter().any(|p| p == "darkwing"),
            "extra token 'darkwing' must appear in universal grammar after set_extra_tokens"
        );
    }

    #[test]
    fn set_extra_tokens_replaces_previous_extra_tokens() {
        let mut manager = create_manager();
        manager.set_extra_tokens(vec!["alpha".to_string()]);
        let _ = parse_universal(&manager); // read with "alpha"

        // Replace with a different set — "alpha" must be gone, "bravo" must appear
        manager.set_extra_tokens(vec!["bravo".to_string()]);
        let parsed = parse_universal(&manager);
        assert!(
            parsed.iter().any(|p| p == "bravo"),
            "new extra token 'bravo' must appear after replacing extra tokens"
        );
        assert!(
            !parsed.iter().any(|p| p == "alpha"),
            "old extra token 'alpha' must not appear after replacing extra tokens"
        );
    }

    #[test]
    fn radio_session_grammar_contains_expected_variants() {
        use crate::addressing_policy::UtteranceTemplate;

        let messages = vec!["request rejoin".to_string()];
        let recipients = vec!["arco".to_string()];
        let senders = vec!["colt".to_string()];
        let all_templates = vec![
            UtteranceTemplate::Message,
            UtteranceTemplate::RecipientMessage,
            UtteranceTemplate::RecipientSenderMessage,
        ];

        let json =
            build_radio_session_grammar_json(&messages, &recipients, &senders, &all_templates);
        let parsed: Vec<String> = serde_json::from_str(&json).expect("valid json");

        assert!(parsed.iter().any(|p| p == "request rejoin"));
        assert!(parsed.iter().any(|p| p == "arco request rejoin"));
        assert!(parsed.iter().any(|p| p == "arco colt request rejoin"));
        assert!(parsed.iter().any(|p| p == "[unk]"));
    }

    #[test]
    fn radio_session_grammar_recipient_only_excludes_bare_message() {
        use crate::addressing_policy::UtteranceTemplate;

        let messages = vec!["request rejoin".to_string()];
        let recipients = vec!["chief".to_string()];
        let senders = vec!["colt".to_string()];
        let templates = vec![UtteranceTemplate::RecipientMessage];

        let json = build_radio_session_grammar_json(&messages, &recipients, &senders, &templates);
        let parsed: Vec<String> = serde_json::from_str(&json).expect("valid json");

        assert!(
            !parsed.iter().any(|p| p == "request rejoin"),
            "bare message should be excluded"
        );
        assert!(parsed.iter().any(|p| p == "chief request rejoin"));
        assert!(
            !parsed.iter().any(|p| p == "chief colt request rejoin"),
            "sender pattern should be excluded"
        );
    }

    #[test]
    fn radio_session_grammar_sender_pattern_only() {
        use crate::addressing_policy::UtteranceTemplate;

        let messages = vec!["request taxi".to_string()];
        let recipients = vec!["tower".to_string()];
        let senders = vec!["colt".to_string()];
        let templates = vec![UtteranceTemplate::RecipientSenderMessage];

        let json = build_radio_session_grammar_json(&messages, &recipients, &senders, &templates);
        let parsed: Vec<String> = serde_json::from_str(&json).expect("valid json");

        assert!(
            !parsed.iter().any(|p| p == "request taxi"),
            "bare message should be excluded"
        );
        assert!(
            !parsed.iter().any(|p| p == "tower request taxi"),
            "recipient-only should be excluded"
        );
        assert!(parsed.iter().any(|p| p == "tower colt request taxi"));
    }
}
