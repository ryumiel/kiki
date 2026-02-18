use std::collections::HashMap;
use std::sync::Arc;

use crate::core::intents::catalog::IntentCatalog;
use crate::core::speech::RecipientClass;

const RECIPIENT_CLASSES: [RecipientClass; 7] = [
    RecipientClass::ATC,
    RecipientClass::Carrier,
    RecipientClass::AWACS,
    RecipientClass::Tanker,
    RecipientClass::Flight,
    RecipientClass::Crew,
    RecipientClass::JTAC,
];

pub struct GrammarManager {
    grammar_by_class: HashMap<RecipientClass, String>,
}

impl GrammarManager {
    pub fn new(catalog: Arc<IntentCatalog>) -> Self {
        Self::from_catalog(catalog.as_ref())
    }

    pub fn from_catalog(catalog: &IntentCatalog) -> Self {
        let mut grammar_by_class = HashMap::with_capacity(RECIPIENT_CLASSES.len());

        for class in RECIPIENT_CLASSES {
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

        Self { grammar_by_class }
    }

    pub fn get_grammar_json(&self, class: RecipientClass) -> &str {
        self.grammar_by_class
            .get(&class)
            .map(String::as_str)
            .expect("missing grammar JSON for recipient class")
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use super::*;

    fn create_manager() -> GrammarManager {
        let catalog = Arc::new(
            IntentCatalog::load(Path::new("intent_definitions"))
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

        for class in RECIPIENT_CLASSES {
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

        for class in RECIPIENT_CLASSES {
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

        for class in RECIPIENT_CLASSES {
            let parsed: Vec<String> = serde_json::from_str(manager.get_grammar_json(class))
                .expect("grammar_json should parse");
            assert!(
                !parsed.is_empty(),
                "{:?} grammar should not be empty",
                class
            );
        }
    }
}
