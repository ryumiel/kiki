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
    parameter_grammars: HashMap<String, String>,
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

        let mut parameter_grammars = HashMap::new();
        for class in RECIPIENT_CLASSES {
            for entry in catalog.intents_for_class(class) {
                if let Some(ref phrases) = entry.parameter_grammar {
                    let grammar_json = serde_json::to_string(phrases)
                        .expect("failed to serialize parameter grammar JSON");
                    parameter_grammars.insert(entry.id.clone(), grammar_json);
                }
            }
        }

        Self {
            grammar_by_class,
            parameter_grammars,
        }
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
        self.parameter_grammars
            .get(intent_id)
            .map(String::as_str)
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

    #[test]
    fn parameter_grammar_for_crew_request_refueling_is_present() {
        let manager = create_manager();
        let json = manager.get_parameter_grammar_json("COMMS.CREW_REQUEST_REFUELING");
        assert!(
            json.is_some(),
            "COMMS.CREW_REQUEST_REFUELING should have a parameter grammar"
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
        let json = manager.get_parameter_grammar_json("COMMS.CREW_SALUTE");
        assert!(
            json.is_none(),
            "COMMS.CREW_SALUTE should not have a parameter grammar"
        );
    }

    #[test]
    fn parameter_grammar_returns_none_for_unknown_intent() {
        let manager = create_manager();
        assert!(manager.get_parameter_grammar_json("COMMS.DOES_NOT_EXIST").is_none());
    }

    #[test]
    fn parameter_grammar_json_is_valid_json_array() {
        let manager = create_manager();
        if let Some(json) = manager.get_parameter_grammar_json("COMMS.CREW_REQUEST_REFUELING") {
            let parsed: Vec<String> =
                serde_json::from_str(json).expect("parameter grammar should parse as Vec<String>");
            assert!(!parsed.is_empty());
        }
    }
}
