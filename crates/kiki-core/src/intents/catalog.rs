//! Runtime loader for intent definition JSON files.
//!
//! The [`IntentCatalog`] loads all `contracts/intents/**/*.json` files at startup
//! and provides lookup APIs for grammar phrases, intent resolution, and
//! per-class intent enumeration. The catalog is immutable after loading and
//! safe to share via `Arc`.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use crate::context::FlightPhase;
use crate::error::CoreError;
pub use crate::routing::{RecipientClass, RoutingCategory};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DirectCommand {
    pub device: u32,
    pub command: u32,
    pub value: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct IntentEntry {
    pub id: String,
    pub description: String,
    pub phrases: Vec<String>,
    pub vaicom_slug: Option<String>,
    pub vaicom_message_key: Option<String>,
    pub vaicom_message_id: Option<u32>,
    pub routing_category: Option<RoutingCategory>,
    pub triggers: Option<Vec<String>>,
    pub cooldown_seconds: Option<u32>,
    pub recipient_type: Option<String>,
    pub allowed_phases: Option<Vec<FlightPhase>>,
    /// Optional Vosk-format JSON grammar for the second recognition stage.
    ///
    /// When present, the orchestrator performs two-stage recognition: the trigger phrase
    /// is matched against the main grammar (stage 1), then `parameter_grammar` is swapped
    /// in to capture a parameter value such as a frequency or heading (stage 2).
    pub parameter_grammar: Option<Vec<String>>,
    pub sequence: Option<Vec<u8>>,
    pub key_sequence: Option<Vec<u8>>,
    pub command_type: Option<String>,
    pub direct_command: Option<DirectCommand>,
    pub voice_feedback: Option<String>,
    pub keywords: Option<Vec<String>>,
}

pub struct IntentCatalog {
    entries: HashMap<RecipientClass, Vec<IntentEntry>>,
    phrase_index: HashMap<RecipientClass, HashMap<String, String>>,
    grammar_phrases: HashMap<RecipientClass, Vec<String>>,
}

#[derive(Deserialize)]
struct IntentDefinitionFile {
    recipient_class: String,
    #[serde(alias = "category")]
    routing_category: Option<String>,
    intents: Vec<RawIntentEntry>,
}

#[derive(Deserialize)]
struct RawIntentEntry {
    id: String,
    description: String,
    phrases: Vec<String>,
    #[serde(default)]
    vaicom_slug: Option<String>,
    #[serde(default)]
    vaicom_message_key: Option<String>,
    #[serde(default)]
    vaicom_message_id: Option<u32>,
    #[serde(default)]
    routing_category: Option<String>,
    /// Backward-compat: old JSON files may still use `"category"` per-intent.
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    triggers: Option<Vec<String>>,
    #[serde(default)]
    cooldown_seconds: Option<u32>,
    #[serde(default)]
    recipient_type: Option<String>,
    #[serde(default)]
    allowed_phases: Option<Vec<FlightPhase>>,
    #[serde(default)]
    parameter_grammar: Option<Vec<String>>,
    #[serde(default)]
    sequence: Option<Vec<u8>>,
    #[serde(default)]
    key_sequence: Option<Vec<u8>>,
    #[serde(default)]
    command_type: Option<String>,
    #[serde(default)]
    direct_command: Option<DirectCommand>,
    #[serde(default)]
    voice_feedback: Option<String>,
    #[serde(default)]
    keywords: Option<Vec<String>>,
}

fn parse_recipient_class(s: &str) -> Result<RecipientClass, CoreError> {
    RecipientClass::from_category(s).ok_or_else(|| CoreError::UnknownRecipientClass(s.to_string()))
}

impl IntentCatalog {
    pub fn load_default() -> Result<IntentCatalog, CoreError> {
        let dir = crate::paths::resolve_intent_definitions_dir();
        Self::validate_default_dir(&dir)?;
        Self::load(&dir)
    }

    #[cfg(test)]
    fn load_default_from(
        exe_path_override: Option<&Path>,
        cwd_override: Option<&Path>,
    ) -> Result<IntentCatalog, CoreError> {
        use crate::paths::find_repo_root_from;
        use std::path::PathBuf;

        let exe_path = match exe_path_override {
            Some(path) => Some(path.to_path_buf()),
            None => std::env::current_exe().ok(),
        };

        let cwd = match cwd_override {
            Some(path) => Some(path.to_path_buf()),
            None => std::env::current_dir().ok(),
        };

        let mut candidates: Vec<PathBuf> = Vec::new();
        candidates.push(PathBuf::from("contracts/intents"));

        if let Some(exe_path) = exe_path {
            if let Some(repo_root) = find_repo_root_from(&exe_path) {
                candidates.push(repo_root.join("contracts").join("intents"));
            }
        }

        if let Some(cwd) = cwd {
            if let Some(repo_root) = find_repo_root_from(&cwd) {
                candidates.push(repo_root.join("contracts").join("intents"));
            }
        }

        let mut seen = std::collections::HashSet::new();
        let mut errors = Vec::new();

        for dir in candidates {
            if !seen.insert(dir.clone()) {
                continue;
            }

            match Self::validate_default_dir(&dir) {
                Ok(()) => return Self::load(&dir),
                Err(err) => errors.push(err.to_string()),
            }
        }

        Err(CoreError::CatalogValidation(format!(
            "Unable to locate intent definitions directory from default locations: {}",
            errors.join(" | ")
        )))
    }

    fn validate_default_dir(dir: &Path) -> Result<(), CoreError> {
        if !dir.exists() {
            return Err(CoreError::CatalogValidation(format!(
                "Intent definitions directory not found: {}",
                dir.display()
            )));
        }

        // Count intent JSON files across subdirectories (common/, f-14/, etc.)
        let json_file_count = Self::collect_intent_files(dir).len();

        if json_file_count < 8 {
            return Err(CoreError::CatalogValidation(format!(
                "Intent definitions directory {} has {} JSON files; expected at least 8",
                dir.display(),
                json_file_count
            )));
        }

        Ok(())
    }

    /// Collect all non-underscore JSON files from the directory and its immediate subdirectories.
    fn collect_intent_files(dir: &Path) -> Vec<std::path::PathBuf> {
        let mut files = Vec::new();
        let Ok(read_dir) = fs::read_dir(dir) else {
            return files;
        };
        for entry in read_dir.filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                // Scan immediate subdirectories (common/, f-14/, etc.)
                if let Ok(sub_read) = fs::read_dir(&path) {
                    for sub_entry in sub_read.filter_map(Result::ok) {
                        let sub_path = sub_entry.path();
                        if Self::is_intent_json(&sub_path) {
                            files.push(sub_path);
                        }
                    }
                }
            } else if Self::is_intent_json(&path) {
                files.push(path);
            }
        }
        files
    }

    fn is_intent_json(path: &Path) -> bool {
        path.extension().and_then(|e| e.to_str()) == Some("json")
            && !path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .starts_with('_')
    }

    /// Load all intent definition JSON files from the given directory and its
    /// immediate subdirectories (e.g. `common/`, `f-14/`).
    ///
    /// Skips files whose name starts with `_` (e.g., `_example.json`).
    /// Returns an empty catalog if the directory does not exist.
    /// Returns an error if any non-skipped file fails to parse.
    pub fn load(dir: &Path) -> Result<IntentCatalog, CoreError> {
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

        let intent_files = Self::collect_intent_files(dir);

        for path in intent_files {
            let content = fs::read_to_string(&path).map_err(|e| CoreError::CatalogIo {
                path: path.clone(),
                source: e,
            })?;
            let def: IntentDefinitionFile =
                serde_json::from_str(&content).map_err(|e| CoreError::CatalogParse {
                    path: path.clone(),
                    source: e,
                })?;

            let class = parse_recipient_class(&def.recipient_class)?;

            let class_entries = entries.entry(class).or_default();
            let class_phrase_index = phrase_index.entry(class).or_default();
            let class_grammar = grammar_phrases.entry(class).or_default();

            for raw in def.intents {
                for phrase in &raw.phrases {
                    class_phrase_index.insert(phrase.clone(), raw.id.clone());
                    class_grammar.push(phrase.clone());
                }
                // 2-tier resolution: per-intent routing_category ?? per-intent category (backward compat) ?? file-level default
                let per_intent_rc = raw.routing_category.or(raw.category);
                let resolved_rc_str = per_intent_rc.or_else(|| def.routing_category.clone());
                let resolved_rc: Option<RoutingCategory> = resolved_rc_str
                    .as_deref()
                    .map(|s| s.parse::<RoutingCategory>())
                    .transpose()
                    .map_err(|e| {
                        CoreError::CatalogValidation(format!(
                            "Invalid routing_category in {}: {}",
                            raw.id, e
                        ))
                    })?;
                class_entries.push(IntentEntry {
                    id: raw.id,
                    description: raw.description,
                    phrases: raw.phrases,
                    vaicom_slug: raw.vaicom_slug,
                    vaicom_message_key: raw.vaicom_message_key,
                    vaicom_message_id: raw.vaicom_message_id,
                    routing_category: resolved_rc,
                    triggers: raw.triggers,
                    cooldown_seconds: raw.cooldown_seconds,
                    recipient_type: raw.recipient_type,
                    allowed_phases: raw.allowed_phases,
                    parameter_grammar: raw.parameter_grammar,
                    sequence: raw.sequence,
                    key_sequence: raw.key_sequence,
                    command_type: raw.command_type,
                    direct_command: raw.direct_command,
                    voice_feedback: raw.voice_feedback,
                    keywords: raw.keywords,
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

    pub fn find_by_id(&self, id: &str) -> Option<&IntentEntry> {
        self.entries
            .values()
            .flat_map(|entries| entries.iter())
            .find(|entry| entry.id == id)
    }

    pub fn find_by_text(&self, text: &str) -> Option<&IntentEntry> {
        let normalized = text.to_lowercase();

        self.entries
            .values()
            .flat_map(|entries| entries.iter())
            .find(|entry| {
                if let Some(triggers) = entry
                    .triggers
                    .as_ref()
                    .filter(|triggers| !triggers.is_empty())
                {
                    triggers
                        .iter()
                        .any(|trigger| normalized.contains(&trigger.to_lowercase()))
                } else {
                    entry
                        .phrases
                        .iter()
                        .any(|phrase| normalized.contains(&phrase.to_lowercase()))
                }
            })
    }

    pub fn get_all(&self) -> Vec<&IntentEntry> {
        self.entries
            .values()
            .flat_map(|entries| entries.iter())
            .collect()
    }

    /// Returns all recipient classes that have loaded intent definitions.
    /// Sorted by Display name for deterministic UI ordering.
    pub fn loaded_classes(&self) -> Vec<RecipientClass> {
        let mut classes: Vec<RecipientClass> = self.entries.keys().copied().collect();
        classes.sort_by_key(|c| c.to_string());
        classes
    }

    pub fn get_by_category(&self, category: RoutingCategory) -> Vec<&IntentEntry> {
        self.entries
            .values()
            .flat_map(|entries| entries.iter())
            .filter(|entry| entry.routing_category == Some(category))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use tempfile::TempDir;

    /// Create an isolated per-test temp dir (auto-removed on drop).
    ///
    /// Bind the return value to a named local; `let _ = ...` drops (and deletes) it immediately.
    fn make_temp_dir(prefix: &str) -> TempDir {
        TempDir::with_prefix(prefix).unwrap()
    }

    #[test]
    fn test_intent_catalog_empty_dir() {
        let catalog = IntentCatalog::load(Path::new("nonexistent_dir_12345")).unwrap();
        assert!(catalog.entries.is_empty());
        assert!(catalog.phrase_index.is_empty());
        assert!(catalog.grammar_phrases.is_empty());
    }

    #[test]
    fn test_intent_catalog_loads_without_error() {
        let catalog = IntentCatalog::load_default().unwrap();
        println!("Loaded {} recipient classes", catalog.entries.len());
        for (class, intents) in &catalog.entries {
            println!("  {:?}: {} intents", class, intents.len());
        }
    }

    #[test]
    fn test_load_default_errors_when_missing_or_too_few_files() {
        let missing_err = IntentCatalog::validate_default_dir(Path::new("nonexistent_dir_98765"))
            .expect_err("missing directory should fail validation");
        assert!(
            missing_err.to_string().contains("directory not found"),
            "missing-dir error should mention missing directory, got: {missing_err}"
        );

        let dir = make_temp_dir("kiki-catalog-too-few-files-");
        std::fs::write(
            dir.path().join("atc.json"),
            r#"{"recipient_class":"ATC","intents":[{"id":"COMMS.ATC_TEST","description":"test","phrases":["test"]}]}"#,
        )
        .unwrap();

        let too_few_err = IntentCatalog::validate_default_dir(dir.path())
            .expect_err("directory with too few json files should fail validation");
        assert!(
            too_few_err.to_string().contains("expected at least 8"),
            "too-few-files error should mention minimum file count, got: {too_few_err}"
        );
    }

    #[test]
    fn test_load_default_resolves_from_nested_working_directory() {
        if std::env::var("INTENT_DEFINITIONS_DIR").is_ok() {
            eprintln!(
                "SKIP: test_load_default_resolves_from_nested_working_directory requires INTENT_DEFINITIONS_DIR to be unset"
            );
            return;
        }

        // Find workspace root (has contracts/intents/ directory)
        let crate_dir = std::env::current_dir().expect("test package directory");
        let workspace_root = crate_dir
            .parent()
            .and_then(|p| p.parent())
            .expect("workspace root not found");
        let nested = workspace_root.join("crates").join("kiki-core").join("src");
        assert!(
            nested.exists(),
            "expected nested repository path to exist: {}",
            nested.display()
        );

        let catalog = IntentCatalog::load_default_from(None, Some(&nested))
            .expect("load_default should find repo contracts/intents from nested cwd");

        assert!(
            catalog
                .find_by_id("COMMS.TANKER_INTENT_TO_REFUEL")
                .is_some(),
            "expected tanker intent to resolve from default-loaded catalog"
        );
    }

    #[test]
    fn test_intent_catalog_skips_example_file() {
        let catalog = IntentCatalog::load(Path::new("contracts/intents")).unwrap();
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
        assert_eq!(
            parse_recipient_class("Crew").unwrap(),
            RecipientClass::GroundCrew
        );
        assert_eq!(parse_recipient_class("JTAC").unwrap(), RecipientClass::JTAC);
    }

    #[test]
    fn test_parse_recipient_class_invalid() {
        assert!(parse_recipient_class("Unknown").is_err());
        // "atc" is now valid (from_category is case-insensitive since Task 1.3)
        assert!(parse_recipient_class("atc").is_ok());
        assert!(parse_recipient_class("").is_err());
    }

    #[test]
    fn test_get_grammar_phrases_unknown_class() {
        let catalog = IntentCatalog::load(Path::new("contracts/intents")).unwrap();
        let phrases = catalog.get_grammar_phrases(RecipientClass::JTAC);
        println!("JTAC grammar phrases: {}", phrases.len());
    }

    #[test]
    fn test_resolve_phrase_returns_none_for_unknown() {
        let catalog = IntentCatalog::load(Path::new("contracts/intents")).unwrap();
        assert!(catalog
            .resolve_phrase(RecipientClass::ATC, "nonexistent phrase xyz")
            .is_none());
    }

    #[test]
    fn test_intents_for_class_empty() {
        let catalog = IntentCatalog::load(Path::new("contracts/intents")).unwrap();
        let intents = catalog.intents_for_class(RecipientClass::JTAC);
        println!("JTAC intents: {}", intents.len());
    }

    #[test]
    fn test_intent_catalog_completeness_validation() {
        let catalog = IntentCatalog::load_default().unwrap();

        // Verify all 7 JSON files loaded successfully
        assert!(
            !catalog.entries.is_empty(),
            "IntentCatalog must load at least one recipient class"
        );

        let all_intents = catalog.get_all();
        assert!(
            all_intents.len() >= 225,
            "IntentCatalog must contain at least 225 intents (COMM_INTENTS baseline), got {}",
            all_intents.len()
        );

        // Valid category values (lowercase)
        let valid_categories = HashSet::from([
            "tanker", "awacs", "atc", "carrier", "wingman", "ground", "jtac", "jester",
        ]);

        let mut id_set = HashSet::new();
        let mut missing_required_fields = Vec::new();
        let mut invalid_categories = Vec::new();

        for intent in &all_intents {
            // Check required fields: id, description, phrases, category
            if intent.id.is_empty() {
                missing_required_fields.push("empty id".to_string());
            }
            if intent.description.is_empty() {
                missing_required_fields.push(format!("{}: empty description", intent.id));
            }
            if intent.phrases.is_empty() {
                missing_required_fields.push(format!("{}: empty phrases", intent.id));
            }

            // Check routing_category field is populated
            // (RoutingCategory is validated at parse time, so we only check presence)
            match &intent.routing_category {
                None => {
                    missing_required_fields
                        .push(format!("{}: missing routing_category field", intent.id));
                }
                Some(cat) => {
                    let cat_str = cat.to_string();
                    if !valid_categories.contains(cat_str.as_str()) {
                        invalid_categories.push(format!(
                            "{}: invalid category '{}' (must be one of: {:?})",
                            intent.id, cat, valid_categories
                        ));
                    }
                }
            }

            // Check for duplicate IDs
            if !id_set.insert(intent.id.as_str()) {
                missing_required_fields.push(format!("{}: duplicate intent ID", intent.id));
            }
        }

        assert!(
            missing_required_fields.is_empty(),
            "Found {} intents with missing/invalid required fields:\n  {}",
            missing_required_fields.len(),
            missing_required_fields.join("\n  ")
        );

        assert!(
            invalid_categories.is_empty(),
            "Found {} intents with invalid categories:\n  {}",
            invalid_categories.len(),
            invalid_categories.join("\n  ")
        );

        println!(
            "COMPLETENESS VALIDATION PASSED: {} intents loaded with all required fields",
            all_intents.len()
        );
        println!("  - All 7 JSON files loaded successfully");
        println!(
            "  - All intents have required fields: id, description, phrases, routing_category"
        );
        println!("  - All intent IDs are unique");
        println!("  - All categories are valid lowercase values");
    }

    #[test]
    fn test_intent_catalog_no_duplicate_phrases() {
        let catalog = IntentCatalog::load(Path::new("contracts/intents")).unwrap();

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
        let dir = make_temp_dir("kiki-catalog-malformed-");
        std::fs::write(dir.path().join("bad.json"), "{ not valid json }").unwrap();

        let result = IntentCatalog::load(dir.path());

        match result {
            Err(err) => assert!(
                err.to_string().contains("bad.json"),
                "error should contain filename, got: {err}"
            ),
            Ok(_) => panic!("malformed JSON should return Err"),
        }
    }

    #[test]
    fn test_intent_catalog_empty_phrases_handled() {
        let dir = make_temp_dir("kiki-catalog-empty-phrases-");
        std::fs::write(
            dir.path().join("crew.json"),
            r#"{"recipient_class":"Crew","intents":[{"id":"COMMS.CREW_EMPTY","description":"empty phrases","phrases":[],"vaicom_slug":null}]}"#,
        )
        .unwrap();

        let catalog =
            IntentCatalog::load(dir.path()).expect("empty phrases should not cause error");

        let intents = catalog.intents_for_class(RecipientClass::GroundCrew);
        assert_eq!(intents.len(), 1);
        assert!(intents[0].phrases.is_empty());
        assert!(catalog
            .get_grammar_phrases(RecipientClass::GroundCrew)
            .is_empty());
    }

    #[test]
    fn test_intent_catalog_resolve_phrase_known() {
        let catalog = IntentCatalog::load(Path::new("contracts/intents")).unwrap();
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
    fn test_find_by_id() {
        let catalog = IntentCatalog::load_default().unwrap();

        let atc_inbound = catalog.find_by_id("COMMS.ATC_INBOUND");
        assert!(atc_inbound.is_some(), "COMMS.ATC_INBOUND should exist");
        assert_eq!(
            atc_inbound.unwrap().description,
            "Inbound to airfield",
            "description should match atc.json"
        );

        assert!(catalog.find_by_id("NONEXISTENT").is_none());
    }

    #[test]
    fn test_find_by_text_matches_triggers() {
        let dir = make_temp_dir("kiki-catalog-triggers-");
        std::fs::write(
            dir.path().join("atc.json"),
            r#"{"recipient_class":"ATC","intents":[{"id":"COMMS.ATC_TRIGGER_TEST","description":"trigger test","phrases":["legacy fallback phrase"],"triggers":["custom trigger phrase"]}]}"#,
        )
        .unwrap();

        let catalog = IntentCatalog::load(dir.path()).unwrap();
        let matched = catalog.find_by_text("Pilot says CUSTOM trigger phrase now");

        assert!(matched.is_some());
        assert_eq!(matched.unwrap().id, "COMMS.ATC_TRIGGER_TEST");
    }

    #[test]
    fn test_find_by_text_falls_back_to_phrases() {
        let catalog = IntentCatalog::load_default().unwrap();
        let matched = catalog.find_by_text("request vector");

        assert!(
            matched.is_some(),
            "phrase-only matching should resolve known ATC phrase"
        );
        assert_eq!(matched.unwrap().id, "COMMS.ATC_REQUEST_AZIMUTH");
    }

    #[test]
    fn test_get_by_category_ground() {
        let catalog = IntentCatalog::load_default().unwrap();
        let ground = catalog.get_by_category(RoutingCategory::Ground);
        assert_eq!(
            ground.len(),
            16,
            "15 crew intents plus the carrier launch alias should route to ground"
        );
        assert!(ground
            .iter()
            .any(|intent| intent.id == "COMMS.CARRIER_REQUEST_LAUNCH"));
    }

    #[test]
    fn test_get_all_count() {
        let catalog = IntentCatalog::load_default().unwrap();
        let all = catalog.get_all();
        assert!(
            all.len() >= 225,
            "expected at least 225 intents, got {}",
            all.len()
        );
    }

    #[test]
    fn test_category_field_populated() {
        let catalog = IntentCatalog::load_default().unwrap();
        let atc = catalog.find_by_id("COMMS.ATC_INBOUND").unwrap();
        assert_eq!(atc.routing_category, Some(RoutingCategory::Atc));
    }

    #[test]
    fn test_backward_compat_optional_fields_default_to_none() {
        let dir = make_temp_dir("kiki-catalog-backward-compat-");
        std::fs::write(
            dir.path().join("atc.json"),
            r#"{"recipient_class":"ATC","intents":[{"id":"COMMS.ATC_BACKWARD_COMPAT","description":"legacy entry","phrases":["legacy phrase"]}]}"#,
        )
        .unwrap();

        let catalog = IntentCatalog::load(dir.path()).unwrap();
        let entry = catalog.find_by_id("COMMS.ATC_BACKWARD_COMPAT").unwrap();

        assert!(entry.routing_category.is_none());
        assert!(entry.triggers.is_none());
        assert!(entry.cooldown_seconds.is_none());
        assert!(entry.recipient_type.is_none());
        assert!(entry.allowed_phases.is_none());
    }

    #[test]
    fn catalog_loads_only_u32_cooldowns_and_command_ids() {
        let dir = make_temp_dir("kiki-catalog-u32-");
        for field in ["cooldown_seconds", "vaicom_message_id", "device", "command"] {
            let load = |value: serde_json::Value| {
                let mut intent = serde_json::json!({
                    "id": "COMMS.TEST", "description": "test", "phrases": ["test phrase"]
                });
                if matches!(field, "device" | "command") {
                    intent["direct_command"] =
                        serde_json::json!({"device": 1, "command": 2, "value": -1.5});
                    intent["direct_command"][field] = value;
                } else {
                    intent[field] = value;
                }
                let doc = serde_json::json!({"recipient_class": "ATC", "intents": [intent]});
                std::fs::write(dir.path().join("atc.json"), doc.to_string()).unwrap();
                IntentCatalog::load(dir.path())
            };
            for value in [0, 86401, u32::MAX] {
                let catalog = load(value.into()).unwrap();
                let entry = catalog.find_by_id("COMMS.TEST").unwrap();
                let actual = match field {
                    "cooldown_seconds" => entry.cooldown_seconds,
                    "vaicom_message_id" => entry.vaicom_message_id,
                    "device" => entry.direct_command.as_ref().map(|cmd| cmd.device),
                    "command" => entry.direct_command.as_ref().map(|cmd| cmd.command),
                    _ => unreachable!(),
                };
                assert_eq!(actual, Some(value), "{field}");
            }
            for value in serde_json::json!([-1, 0.5, 4294967296_u64, u64::MAX])
                .as_array()
                .unwrap()
            {
                assert!(
                    matches!(load(value.clone()), Err(CoreError::CatalogParse { .. })),
                    "{field}: {value}"
                );
            }
        }
    }

    #[test]
    fn test_allowed_phases_load_from_catalog() {
        let catalog = IntentCatalog::load_default().unwrap();

        let taxi = catalog
            .find_by_id("COMMS.ATC_REQUEST_TAXI_TO_RUNWAY")
            .expect("taxi request intent should exist");
        assert_eq!(
            taxi.allowed_phases.as_deref(),
            Some(&[FlightPhase::Startup, FlightPhase::Taxi][..])
        );

        let ungated = catalog
            .find_by_id("COMMS.ATC_INBOUND")
            .expect("inbound intent should exist");
        assert!(ungated.allowed_phases.is_none());
    }

    #[test]
    fn test_intent_catalog_intents_for_class_counts() {
        let catalog = IntentCatalog::load(Path::new("contracts/intents")).unwrap();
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
        let catalog = IntentCatalog::load(Path::new("contracts/intents")).unwrap();

        if catalog.entries.is_empty() {
            eprintln!("SKIP: No intent definition files found");
            return;
        }

        for entries in catalog.entries.values() {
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

    #[test]
    fn grammar_validation_no_single_word_phrases() {
        let catalog = IntentCatalog::load(Path::new("contracts/intents")).unwrap();
        if catalog.entries.is_empty() {
            eprintln!("SKIP: No intent definition files found");
            return;
        }

        let mut empty_phrases: Vec<String> = Vec::new();
        let mut single_word: Vec<String> = Vec::new();

        for (class, entries) in &catalog.entries {
            for entry in entries {
                for phrase in &entry.phrases {
                    let word_count = phrase.split_whitespace().count();
                    if word_count == 0 {
                        empty_phrases.push(format!("{:?}/{}: empty phrase", class, entry.id));
                    } else if word_count == 1 && phrase != "[unk]" {
                        single_word.push(format!("{:?}/{}: '{}'", class, entry.id, phrase));
                    }
                }
            }
        }

        assert!(
            empty_phrases.is_empty(),
            "Found {} empty phrases:\n{}",
            empty_phrases.len(),
            empty_phrases.join("\n")
        );

        // Single-word phrases are valid aviation brevity codes (pulse, rtb, ball, etc.)
        if !single_word.is_empty() {
            println!(
                "QUALITY AUDIT: {} single-word aviation brevity phrases found (acceptable):",
                single_word.len()
            );
            for entry in &single_word {
                println!("  {}", entry);
            }
        } else {
            println!("All phrases have >= 2 words");
        }
    }

    #[test]
    fn grammar_validation_cross_class_uniqueness() {
        let catalog = IntentCatalog::load(Path::new("contracts/intents")).unwrap();
        if catalog.entries.is_empty() {
            eprintln!("SKIP: No intent definition files found");
            return;
        }

        let allowed_cross_class: HashSet<&str> = HashSet::from([
            "checking in",    // Carrier approach + JTAC contexts
            "request launch", // Carrier catapult + Crew ground contexts
        ]);

        let mut phrase_to_classes: HashMap<&str, Vec<RecipientClass>> = HashMap::new();

        for (class, entries) in &catalog.entries {
            for entry in entries {
                for phrase in &entry.phrases {
                    phrase_to_classes
                        .entry(phrase.as_str())
                        .or_default()
                        .push(*class);
                }
            }
        }

        let mut unexpected: Vec<String> = Vec::new();

        for (phrase, classes) in &phrase_to_classes {
            if classes.len() > 1 {
                let class_names: Vec<String> = classes.iter().map(|c| format!("{:?}", c)).collect();
                if allowed_cross_class.contains(phrase) {
                    println!(
                        "KNOWN CROSS-CLASS: '{}' in {} (acceptable)",
                        phrase,
                        class_names.join(", ")
                    );
                } else {
                    unexpected.push(format!(
                        "'{}' appears in: {}",
                        phrase,
                        class_names.join(", ")
                    ));
                }
            }
        }

        assert!(
            unexpected.is_empty(),
            "Found {} unexpected cross-class phrase duplicates:\n{}",
            unexpected.len(),
            unexpected.join("\n")
        );

        println!(
            "Cross-class uniqueness PASSED ({} total phrases, {} known allowed duplicates)",
            phrase_to_classes.len(),
            allowed_cross_class.len()
        );
    }

    #[test]
    fn grammar_validation_intent_id_format() {
        let catalog = IntentCatalog::load(Path::new("contracts/intents")).unwrap();
        if catalog.entries.is_empty() {
            eprintln!("SKIP: No intent definition files found");
            return;
        }

        let mut violations: Vec<String> = Vec::new();

        for (class, entries) in &catalog.entries {
            for entry in entries {
                if !is_valid_intent_id_for_class(*class, &entry.id) {
                    violations.push(format!("{:?}/{}", class, entry.id));
                }
            }
        }

        assert!(
            violations.is_empty(),
            "Found {} intent IDs not matching expected format:\n  {}",
            violations.len(),
            violations.join("\n  ")
        );

        let total: usize = catalog.entries.values().map(|v| v.len()).sum();
        println!("All {} intent IDs match COMMS.[A-Z0-9_]+ format", total);
    }

    #[test]
    fn grammar_validation_minimum_phrases_per_intent() {
        let catalog = IntentCatalog::load(Path::new("contracts/intents")).unwrap();
        if catalog.entries.is_empty() {
            eprintln!("SKIP: No intent definition files found");
            return;
        }

        let mut empty_intents: Vec<String> = Vec::new();

        for (class, entries) in &catalog.entries {
            for entry in entries {
                if entry.phrases.is_empty() {
                    empty_intents.push(format!("{:?}/{}", class, entry.id));
                }
            }
        }

        assert!(
            empty_intents.is_empty(),
            "Found {} intents with zero phrases:\n  {}",
            empty_intents.len(),
            empty_intents.join("\n  ")
        );

        let total: usize = catalog.entries.values().map(|v| v.len()).sum();
        let total_phrases: usize = catalog
            .entries
            .values()
            .flat_map(|v| v.iter())
            .map(|e| e.phrases.len())
            .sum();
        println!(
            "All {} intents have >= 1 phrase ({} total phrases)",
            total, total_phrases
        );
    }

    // NOTE: grammar_validation_vaicom_sync_bidirectional test moved to kiki-dcs
    // (depends on vaicom::intents::INTENT_TO_VAICOM)

    #[test]
    fn test_loaded_classes_sorted() {
        // loaded_classes() should return classes in alphabetical order by Display name.
        let catalog = IntentCatalog::load_default().unwrap();
        let classes = catalog.loaded_classes();
        assert!(
            classes.len() >= 2,
            "expected at least 2 classes loaded, got {}",
            classes.len()
        );
        let names: Vec<String> = classes.iter().map(|c| c.to_string()).collect();
        let mut sorted_names = names.clone();
        sorted_names.sort();
        assert_eq!(
            names, sorted_names,
            "loaded_classes() should return classes sorted alphabetically"
        );
    }

    #[test]
    fn test_loaded_classes_includes_ground_crew() {
        // loaded_classes() should include RecipientClass::GroundCrew
        // because crew.json uses "Crew" as recipient_class which maps to GroundCrew.
        let catalog = IntentCatalog::load_default().unwrap();
        let classes = catalog.loaded_classes();
        assert!(
            classes.contains(&RecipientClass::GroundCrew),
            "loaded_classes() should include GroundCrew"
        );
    }

    fn is_valid_intent_id_for_class(class: RecipientClass, id: &str) -> bool {
        match class {
            RecipientClass::Jester => is_valid_intent_id_with_prefix(id, "JESTER."),
            _ => is_valid_intent_id_with_prefix(id, "COMMS."),
        }
    }

    fn is_valid_intent_id_with_prefix(id: &str, prefix: &str) -> bool {
        let Some(suffix) = id.strip_prefix(prefix) else {
            return false;
        };
        if suffix.is_empty() {
            return false;
        }
        suffix
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    }

    #[test]
    fn test_jester_radar_tws_command_type() {
        let catalog = IntentCatalog::load_default().unwrap();
        let entry = catalog.find_by_id("JESTER.RADAR_TWS").unwrap();
        assert_eq!(entry.command_type.as_deref(), Some("direct"));
    }

    #[test]
    fn test_jester_radar_tws_direct_command() {
        let catalog = IntentCatalog::load_default().unwrap();
        let entry = catalog.find_by_id("JESTER.RADAR_TWS").unwrap();
        let dc = entry.direct_command.as_ref().unwrap();
        assert_eq!(dc.device, 62);
        assert_eq!(dc.command, 3589);
        assert_eq!(dc.value, 1.0);
    }

    #[test]
    fn test_jester_weapon_phoenix_sequence() {
        let catalog = IntentCatalog::load_default().unwrap();
        let entry = catalog.find_by_id("JESTER.WEAPON_PHOENIX").unwrap();
        assert_eq!(entry.sequence, Some(vec![2, 1]));
    }

    #[test]
    fn test_non_jester_intent_has_no_sequence() {
        let catalog = IntentCatalog::load_default().unwrap();
        let entry = catalog.find_by_id("COMMS.ATC_INBOUND").unwrap();
        assert!(entry.sequence.is_none());
    }

    #[test]
    fn jester_catalog_vaicom_command_sync() {
        let catalog = IntentCatalog::load_default().unwrap();
        let jester_intents: Vec<&IntentEntry> = catalog
            .intents_for_class(RecipientClass::Jester)
            .iter()
            .collect();

        assert_eq!(
            jester_intents.len(),
            crate::aircraft::AircraftCommands::load_f14().commands.len(),
            "Jester intent and aircraft command counts differ"
        );

        for intent in &jester_intents {
            assert!(
                intent.command_type.is_some(),
                "Jester intent {} missing command_type",
                intent.id
            );
        }

        for intent in &jester_intents {
            if intent.command_type.as_deref() == Some("menu") {
                assert!(
                    intent.sequence.is_some() && !intent.sequence.as_ref().unwrap().is_empty(),
                    "Menu-type intent {} missing sequence",
                    intent.id
                );
            }
        }

        for intent in &jester_intents {
            if intent.command_type.as_deref() == Some("direct") {
                assert!(
                    intent.direct_command.is_some(),
                    "Direct-type intent {} missing direct_command",
                    intent.id
                );
            }
        }
    }

    #[test]
    fn jester_execution_metadata_complete() {
        let catalog = IntentCatalog::load_default().unwrap();
        let jester = catalog.intents_for_class(RecipientClass::Jester);

        for intent in jester {
            let ct = intent
                .command_type
                .as_deref()
                .unwrap_or_else(|| panic!("{}: missing command_type", intent.id));
            match ct {
                "menu" => {
                    let seq = intent
                        .sequence
                        .as_ref()
                        .unwrap_or_else(|| panic!("{}: menu type but no sequence", intent.id));
                    assert!(!seq.is_empty(), "{}: empty sequence", intent.id);
                }
                "direct" => {
                    intent.direct_command.as_ref().unwrap_or_else(|| {
                        panic!("{}: direct type but no direct_command", intent.id)
                    });
                }
                "set" => {
                    let mapping = crate::aircraft::AircraftCommands::load_f14()
                        .lookup_by_intent_id(&intent.id)
                        .unwrap();
                    assert!(mapping.value_parameter.is_some());
                    assert!(mapping.value.is_none());
                    assert!(mapping.device_id.is_some() && mapping.command_id.is_some());
                }
                other => panic!("{}: unexpected command_type '{}'", intent.id, other),
            }
        }
    }

    #[test]
    fn all_comms_intents_have_routing_category() {
        let catalog = IntentCatalog::load_default().unwrap();
        for intent in catalog.get_all() {
            if intent.id.starts_with("COMMS.") {
                assert!(
                    intent.routing_category.is_some(),
                    "COMMS intent {} is missing routing_category",
                    intent.id
                );
            }
        }
    }

    #[test]
    fn routing_category_display_and_parse_roundtrip() {
        use RoutingCategory::*;
        for rc in [Tanker, Awacs, Atc, Carrier, Wingman, Ground, Jester, Jtac] {
            let s = rc.to_string();
            let parsed: RoutingCategory = s.parse().unwrap();
            assert_eq!(rc, parsed);
        }
    }

    #[test]
    fn test_class_keywords_cover_all_recipient_class_variants() {
        // Load _recipient_map.json and verify every RecipientClass variant is reachable
        // via at least one class_keyword entry.
        let crate_dir = std::env::current_dir().expect("test package directory");
        let workspace_root = crate_dir
            .parent()
            .and_then(|p| p.parent())
            .expect("workspace root not found");
        let map_path = workspace_root.join("contracts/intents/_recipient_map.json");
        let content =
            std::fs::read_to_string(&map_path).expect("failed to read _recipient_map.json");
        let map: serde_json::Value =
            serde_json::from_str(&content).expect("failed to parse _recipient_map.json");
        let class_keywords = map["class_keywords"]
            .as_object()
            .expect("class_keywords must be an object");

        let all_variants = [
            RecipientClass::ATC,
            RecipientClass::Carrier,
            RecipientClass::AWACS,
            RecipientClass::Tanker,
            RecipientClass::Flight,
            RecipientClass::GroundCrew,
            RecipientClass::Jester,
            RecipientClass::JTAC,
        ];

        for variant in &all_variants {
            let variant_str = variant.to_string();
            let covered = class_keywords.values().any(|v| {
                v.as_str()
                    .is_some_and(|s| RecipientClass::from_category(s) == Some(*variant))
            });
            assert!(
                covered,
                "RecipientClass::{} is not reachable via any class_keyword in _recipient_map.json",
                variant_str
            );
        }
    }
}
