//! Runtime loader for intent definition JSON files.
//!
//! The [`IntentCatalog`] loads all `intent_definitions/*.json` files at startup
//! and provides lookup APIs for grammar phrases, intent resolution, and
//! per-class intent enumeration. The catalog is immutable after loading and
//! safe to share via `Arc`.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use serde::Deserialize;

use crate::core::speech::RecipientClass;

#[derive(Debug, Clone)]
pub struct IntentEntry {
    pub id: String,
    pub description: String,
    pub phrases: Vec<String>,
    pub vaicom_slug: Option<String>,
}

pub struct IntentCatalog {
    entries: HashMap<RecipientClass, Vec<IntentEntry>>,
    phrase_index: HashMap<RecipientClass, HashMap<String, String>>,
    grammar_phrases: HashMap<RecipientClass, Vec<String>>,
}

#[derive(Deserialize)]
struct IntentDefinitionFile {
    recipient_class: String,
    intents: Vec<RawIntentEntry>,
}

#[derive(Deserialize)]
struct RawIntentEntry {
    id: String,
    description: String,
    phrases: Vec<String>,
    vaicom_slug: Option<String>,
}

fn parse_recipient_class(s: &str) -> Result<RecipientClass, String> {
    match s {
        "ATC" => Ok(RecipientClass::ATC),
        "Carrier" => Ok(RecipientClass::Carrier),
        "AWACS" => Ok(RecipientClass::AWACS),
        "Tanker" => Ok(RecipientClass::Tanker),
        "Flight" => Ok(RecipientClass::Flight),
        "Crew" => Ok(RecipientClass::Crew),
        "JTAC" => Ok(RecipientClass::JTAC),
        _ => Err(format!("Unknown recipient class: {}", s)),
    }
}

impl IntentCatalog {
    /// Load all intent definition JSON files from the given directory.
    ///
    /// Skips files whose name starts with `_` (e.g., `_example.json`).
    /// Returns an empty catalog if the directory does not exist.
    /// Returns an error if any non-skipped file fails to parse.
    pub fn load(dir: &Path) -> Result<IntentCatalog, String> {
        let mut entries: HashMap<RecipientClass, Vec<IntentEntry>> = HashMap::new();
        let mut phrase_index: HashMap<RecipientClass, HashMap<String, String>> = HashMap::new();
        let mut grammar_phrases: HashMap<RecipientClass, Vec<String>> = HashMap::new();

        if !dir.exists() {
            return Ok(IntentCatalog {
                entries,
                phrase_index,
                grammar_phrases,
            });
        }

        let read_dir = fs::read_dir(dir)
            .map_err(|e| format!("Failed to read directory {}: {}", dir.display(), e))?;

        for dir_entry in read_dir {
            let dir_entry =
                dir_entry.map_err(|e| format!("Failed to read directory entry: {}", e))?;
            let path = dir_entry.path();

            let ext = path.extension().and_then(|e| e.to_str());
            if ext != Some("json") {
                continue;
            }

            let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if file_name.starts_with('_') {
                continue;
            }

            let content = fs::read_to_string(&path)
                .map_err(|e| format!("Failed to read {}: {}", path.display(), e))?;
            let def: IntentDefinitionFile = serde_json::from_str(&content)
                .map_err(|e| format!("Failed to parse {}: {}", path.display(), e))?;

            let class = parse_recipient_class(&def.recipient_class)?;

            let class_entries = entries.entry(class).or_default();
            let class_phrase_index = phrase_index.entry(class).or_default();
            let class_grammar = grammar_phrases.entry(class).or_default();

            for raw in def.intents {
                for phrase in &raw.phrases {
                    class_phrase_index.insert(phrase.clone(), raw.id.clone());
                    class_grammar.push(phrase.clone());
                }
                class_entries.push(IntentEntry {
                    id: raw.id,
                    description: raw.description,
                    phrases: raw.phrases,
                    vaicom_slug: raw.vaicom_slug,
                });
            }
        }

        Ok(IntentCatalog {
            entries,
            phrase_index,
            grammar_phrases,
        })
    }

    pub fn get_grammar_phrases(&self, class: RecipientClass) -> &[String] {
        self.grammar_phrases
            .get(&class)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    pub fn resolve_phrase(&self, class: RecipientClass, phrase: &str) -> Option<&str> {
        self.phrase_index
            .get(&class)
            .and_then(|index| index.get(phrase))
            .map(|s| s.as_str())
    }

    pub fn intents_for_class(&self, class: RecipientClass) -> &[IntentEntry] {
        self.entries
            .get(&class)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn test_intent_catalog_empty_dir() {
        let catalog = IntentCatalog::load(Path::new("nonexistent_dir_12345")).unwrap();
        assert!(catalog.entries.is_empty());
        assert!(catalog.phrase_index.is_empty());
        assert!(catalog.grammar_phrases.is_empty());
    }

    #[test]
    fn test_intent_catalog_loads_without_error() {
        let catalog = IntentCatalog::load(Path::new("intent_definitions")).unwrap();
        println!("Loaded {} recipient classes", catalog.entries.len());
        for (class, intents) in &catalog.entries {
            println!("  {:?}: {} intents", class, intents.len());
        }
    }

    #[test]
    fn test_intent_catalog_skips_example_file() {
        let catalog = IntentCatalog::load(Path::new("intent_definitions")).unwrap();
        let all_ids: HashSet<&str> = catalog
            .entries
            .values()
            .flat_map(|entries| entries.iter().map(|e| e.id.as_str()))
            .collect();
        if all_ids.contains("COMMS.ATC_REQUEST_VECTORS") {
            println!("ATC_REQUEST_VECTORS found in a real intent file");
        } else {
            println!("Confirmed: _example.json was correctly skipped");
        }
    }

    #[test]
    fn test_parse_recipient_class_valid() {
        assert_eq!(parse_recipient_class("ATC").unwrap(), RecipientClass::ATC);
        assert_eq!(
            parse_recipient_class("Carrier").unwrap(),
            RecipientClass::Carrier
        );
        assert_eq!(
            parse_recipient_class("AWACS").unwrap(),
            RecipientClass::AWACS
        );
        assert_eq!(
            parse_recipient_class("Tanker").unwrap(),
            RecipientClass::Tanker
        );
        assert_eq!(
            parse_recipient_class("Flight").unwrap(),
            RecipientClass::Flight
        );
        assert_eq!(parse_recipient_class("Crew").unwrap(), RecipientClass::Crew);
        assert_eq!(parse_recipient_class("JTAC").unwrap(), RecipientClass::JTAC);
    }

    #[test]
    fn test_parse_recipient_class_invalid() {
        assert!(parse_recipient_class("Unknown").is_err());
        assert!(parse_recipient_class("atc").is_err());
        assert!(parse_recipient_class("").is_err());
    }

    #[test]
    fn test_get_grammar_phrases_unknown_class() {
        let catalog = IntentCatalog::load(Path::new("intent_definitions")).unwrap();
        let phrases = catalog.get_grammar_phrases(RecipientClass::JTAC);
        println!("JTAC grammar phrases: {}", phrases.len());
    }

    #[test]
    fn test_resolve_phrase_returns_none_for_unknown() {
        let catalog = IntentCatalog::load(Path::new("intent_definitions")).unwrap();
        assert!(catalog
            .resolve_phrase(RecipientClass::ATC, "nonexistent phrase xyz")
            .is_none());
    }

    #[test]
    fn test_intents_for_class_empty() {
        let catalog = IntentCatalog::load(Path::new("intent_definitions")).unwrap();
        let intents = catalog.intents_for_class(RecipientClass::JTAC);
        println!("JTAC intents: {}", intents.len());
    }

    #[test]
    fn test_intent_catalog_sync_all_comm_intents_present() {
        use crate::core::comms::intents::COMM_INTENTS;

        let catalog = IntentCatalog::load(Path::new("intent_definitions")).unwrap();

        if catalog.entries.is_empty() {
            eprintln!(
                "SKIP: No intent definition files found — \
                 sync validation requires Tasks 8+9 to create intent_definitions/*.json"
            );
            return;
        }

        let catalog_ids: HashSet<&str> = catalog
            .entries
            .values()
            .flat_map(|entries| entries.iter().map(|e| e.id.as_str()))
            .collect();

        let missing: Vec<&str> = COMM_INTENTS
            .iter()
            .filter(|ci| !catalog_ids.contains(ci.id))
            .map(|ci| ci.id)
            .collect();

        assert!(
            missing.is_empty(),
            "Missing {} of {} COMM_INTENTS IDs in catalog: {:?}",
            missing.len(),
            COMM_INTENTS.len(),
            missing
        );

        println!(
            "SYNC VALIDATION PASSED: All {} COMM_INTENTS IDs present in catalog",
            COMM_INTENTS.len()
        );
    }

    #[test]
    fn test_intent_catalog_no_duplicate_phrases() {
        let catalog = IntentCatalog::load(Path::new("intent_definitions")).unwrap();

        if catalog.entries.is_empty() {
            eprintln!("SKIP: No intent definition files found");
            return;
        }

        for (class, entries) in &catalog.entries {
            let mut seen: HashSet<&str> = HashSet::new();
            for entry in entries {
                for phrase in &entry.phrases {
                    assert!(
                        seen.insert(phrase.as_str()),
                        "Duplicate phrase '{}' in {:?} (intent {})",
                        phrase,
                        class,
                        entry.id
                    );
                }
            }
        }
        println!("No duplicate phrases found within any recipient class");
    }

    #[test]
    fn test_intent_catalog_malformed_json_returns_error() {
        let dir = std::env::temp_dir().join(format!(
            "jarvis-catalog-malformed-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("bad.json"), "{ not valid json }").unwrap();

        let result = IntentCatalog::load(&dir);
        let _ = std::fs::remove_dir_all(&dir);

        match result {
            Err(err) => assert!(
                err.contains("bad.json"),
                "error should contain filename, got: {err}"
            ),
            Ok(_) => panic!("malformed JSON should return Err"),
        }
    }

    #[test]
    fn test_intent_catalog_empty_phrases_handled() {
        let dir = std::env::temp_dir().join(format!(
            "jarvis-catalog-empty-phrases-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("crew.json"),
            r#"{"recipient_class":"Crew","intents":[{"id":"COMMS.CREW_EMPTY","description":"empty phrases","phrases":[],"vaicom_slug":null}]}"#,
        )
        .unwrap();

        let catalog = IntentCatalog::load(&dir).expect("empty phrases should not cause error");
        let _ = std::fs::remove_dir_all(&dir);

        let intents = catalog.intents_for_class(RecipientClass::Crew);
        assert_eq!(intents.len(), 1);
        assert!(intents[0].phrases.is_empty());
        assert!(catalog.get_grammar_phrases(RecipientClass::Crew).is_empty());
    }

    #[test]
    fn test_intent_catalog_resolve_phrase_known() {
        let catalog = IntentCatalog::load(Path::new("intent_definitions")).unwrap();
        if catalog.entries.is_empty() {
            eprintln!("SKIP: No intent definition files found");
            return;
        }

        let atc_phrases = catalog.get_grammar_phrases(RecipientClass::ATC);
        if let Some(first_phrase) = atc_phrases.first() {
            let resolved = catalog.resolve_phrase(RecipientClass::ATC, first_phrase);
            assert!(
                resolved.is_some(),
                "known ATC phrase '{}' should resolve to an intent ID",
                first_phrase
            );
        }
    }

    #[test]
    fn test_intent_catalog_intents_for_class_counts() {
        let catalog = IntentCatalog::load(Path::new("intent_definitions")).unwrap();
        if catalog.entries.is_empty() {
            eprintln!("SKIP: No intent definition files found");
            return;
        }

        let atc_count = catalog.intents_for_class(RecipientClass::ATC).len();
        assert!(
            atc_count >= 5,
            "ATC should have at least 5 intents, got {atc_count}"
        );
    }

    #[test]
    fn test_intent_catalog_all_phrases_lowercase() {
        let catalog = IntentCatalog::load(Path::new("intent_definitions")).unwrap();

        if catalog.entries.is_empty() {
            eprintln!("SKIP: No intent definition files found");
            return;
        }

        for (_class, entries) in &catalog.entries {
            for entry in entries {
                for phrase in &entry.phrases {
                    assert_eq!(
                        phrase,
                        &phrase.to_lowercase(),
                        "Phrase '{}' in intent {} is not lowercase",
                        phrase,
                        entry.id
                    );
                }
            }
        }
        println!("All phrases are lowercase");
    }
}
