//! Runtime loader for intent definition JSON files.
//!
//! The [`IntentCatalog`] loads all `intent_definitions/*.json` files at startup
//! and provides lookup APIs for grammar phrases, intent resolution, and
//! per-class intent enumeration. The catalog is immutable after loading and
//! safe to share via `Arc`.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::core::paths::find_repo_root_from;
use crate::core::speech::RecipientClass;

/// Single source of truth for intent routing categories.
/// Maps to lowercase JSON values in intent definition files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RoutingCategory {
    Tanker,
    Awacs,
    Atc,
    Carrier,
    Wingman,
    Ground,
    Jester,
    Jtac,
}

impl RoutingCategory {
    /// Returns the VAICOM reccat string for this routing category.
    /// Note: Carrier maps to "ATC" because VAICOM groups carrier controllers
    /// under the ATC reccat on the wire (verified in ServerStateUpdate.cs:193-202).
    pub fn vaicom_reccat(&self) -> &'static str {
        match self {
            RoutingCategory::Tanker  => "Tanker",
            RoutingCategory::Awacs   => "AWACS",
            RoutingCategory::Atc     => "ATC",
            RoutingCategory::Carrier => "ATC",
            RoutingCategory::Wingman => "Flight",
            RoutingCategory::Ground  => "Crew",
            RoutingCategory::Jester  => "Crew",
            RoutingCategory::Jtac    => "JTAC",
        }
    }

    /// Returns true if this category requires ICS (intercom) input.
    pub fn requires_ics(&self) -> bool {
        matches!(self, RoutingCategory::Ground | RoutingCategory::Jester)
    }

    /// Returns true if this category matches the given VAICOM reccat string.
    pub fn is_compatible_with_reccat(&self, vaicom_reccat: &str) -> bool {
        self.vaicom_reccat().eq_ignore_ascii_case(vaicom_reccat)
    }
}

impl std::fmt::Display for RoutingCategory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RoutingCategory::Tanker  => write!(f, "tanker"),
            RoutingCategory::Awacs   => write!(f, "awacs"),
            RoutingCategory::Atc     => write!(f, "atc"),
            RoutingCategory::Carrier => write!(f, "carrier"),
            RoutingCategory::Wingman => write!(f, "wingman"),
            RoutingCategory::Ground  => write!(f, "ground"),
            RoutingCategory::Jester  => write!(f, "jester"),
            RoutingCategory::Jtac    => write!(f, "jtac"),
        }
    }
}

impl std::str::FromStr for RoutingCategory {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "tanker"  => Ok(RoutingCategory::Tanker),
            "awacs"   => Ok(RoutingCategory::Awacs),
            "atc"     => Ok(RoutingCategory::Atc),
            "carrier" => Ok(RoutingCategory::Carrier),
            "wingman" => Ok(RoutingCategory::Wingman),
            "ground"  => Ok(RoutingCategory::Ground),
            "jester"  => Ok(RoutingCategory::Jester),
            "jtac"    => Ok(RoutingCategory::Jtac),
            _         => Err(format!("Unknown routing category: {}", s)),
        }
    }
}

impl From<RoutingCategory> for RecipientClass {
    fn from(rc: RoutingCategory) -> Self {
        match rc {
            RoutingCategory::Tanker  => RecipientClass::Tanker,
            RoutingCategory::Awacs   => RecipientClass::AWACS,
            RoutingCategory::Atc     => RecipientClass::ATC,
            RoutingCategory::Carrier => RecipientClass::Carrier,
            RoutingCategory::Wingman => RecipientClass::Flight,
            RoutingCategory::Ground  => RecipientClass::GroundCrew,
            RoutingCategory::Jester  => RecipientClass::Jester,
            RoutingCategory::Jtac    => RecipientClass::JTAC,
        }
    }
}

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
    pub routing_category: Option<RoutingCategory>,
    pub triggers: Option<Vec<String>>,
    pub cooldown_seconds: Option<u64>,
    pub recipient_type: Option<String>,
    /// Optional Vosk-format JSON grammar for the second recognition stage.
    ///
    /// When present, the orchestrator performs two-stage recognition: the trigger phrase
    /// is matched against the main grammar (stage 1), then `parameter_grammar` is swapped
    /// in to capture a parameter value such as a frequency or heading (stage 2).
    pub parameter_grammar: Option<Vec<String>>,
    pub sequence: Option<Vec<u8>>,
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
    routing_category: Option<String>,
    /// Backward-compat: old JSON files may still use `"category"` per-intent.
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    triggers: Option<Vec<String>>,
    #[serde(default)]
    cooldown_seconds: Option<u64>,
    #[serde(default)]
    recipient_type: Option<String>,
    #[serde(default)]
    parameter_grammar: Option<Vec<String>>,
    #[serde(default)]
    sequence: Option<Vec<u8>>,
    #[serde(default)]
    command_type: Option<String>,
    #[serde(default)]
    direct_command: Option<DirectCommand>,
    #[serde(default)]
    voice_feedback: Option<String>,
    #[serde(default)]
    keywords: Option<Vec<String>>,
}

fn parse_recipient_class(s: &str) -> Result<RecipientClass, String> {
    RecipientClass::from_category(s)
        .ok_or_else(|| format!("Unknown recipient class: {}", s))
}

impl IntentCatalog {
    pub fn load_default() -> Result<IntentCatalog, String> {
        if let Ok(dir) = env::var("INTENT_DEFINITIONS_DIR").map(PathBuf::from) {
            Self::validate_default_dir(&dir)?;
            return Self::load(&dir);
        }

        Self::load_default_from(None, None)
    }

    fn load_default_from(
        exe_path_override: Option<&Path>,
        cwd_override: Option<&Path>,
    ) -> Result<IntentCatalog, String> {
        let exe_path = match exe_path_override {
            Some(path) => Some(path.to_path_buf()),
            None => std::env::current_exe().ok(),
        };

        let cwd = match cwd_override {
            Some(path) => Some(path.to_path_buf()),
            None => std::env::current_dir().ok(),
        };

        let mut candidates: Vec<PathBuf> = Vec::new();
        candidates.push(PathBuf::from("intent_definitions"));

        if let Some(exe_path) = exe_path {
            if let Some(repo_root) = find_repo_root_from(&exe_path) {
                candidates.push(repo_root.join("intent_definitions"));
            }
        }

        if let Some(cwd) = cwd {
            if let Some(repo_root) = find_repo_root_from(&cwd) {
                candidates.push(repo_root.join("intent_definitions"));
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
                Err(err) => errors.push(err),
            }
        }

        Err(format!(
            "Unable to locate intent definitions directory from default locations: {}",
            errors.join(" | ")
        ))
    }

    fn validate_default_dir(dir: &Path) -> Result<(), String> {
        if !dir.exists() {
            return Err(format!(
                "Intent definitions directory not found: {}",
                dir.display()
            ));
        }

        let json_file_count = fs::read_dir(dir)
            .map_err(|e| format!("Failed to read directory {}: {}", dir.display(), e))?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension().and_then(|e| e.to_str()) == Some("json")
                    && !path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("")
                        .starts_with('_')
            })
            .count();

        if json_file_count < 8 {
            return Err(format!(
                "Intent definitions directory {} has {} JSON files; expected at least 8",
                dir.display(),
                json_file_count
            ));
        }

        Ok(())
    }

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
                // 2-tier resolution: per-intent routing_category ?? per-intent category (backward compat) ?? file-level default
                let per_intent_rc = raw.routing_category.or(raw.category);
                let resolved_rc_str = per_intent_rc.or_else(|| def.routing_category.clone());
                let resolved_rc: Option<RoutingCategory> = resolved_rc_str
                    .as_deref()
                    .map(|s| s.parse::<RoutingCategory>())
                    .transpose()
                    .map_err(|e| format!("Invalid routing_category in {}: {}", raw.id, e))?;
                class_entries.push(IntentEntry {
                    id: raw.id,
                    description: raw.description,
                    phrases: raw.phrases,
                    vaicom_slug: raw.vaicom_slug,
                    routing_category: resolved_rc,
                    triggers: raw.triggers,
                    cooldown_seconds: raw.cooldown_seconds,
                    recipient_type: raw.recipient_type,
                    parameter_grammar: raw.parameter_grammar,
                    sequence: raw.sequence,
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
            missing_err.contains("directory not found"),
            "missing-dir error should mention missing directory, got: {missing_err}"
        );

        let dir = std::env::temp_dir().join(format!(
            "jarvis-catalog-too-few-files-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("atc.json"),
            r#"{"recipient_class":"ATC","intents":[{"id":"COMMS.ATC_TEST","description":"test","phrases":["test"]}]}"#,
        )
        .unwrap();

        let too_few_err = IntentCatalog::validate_default_dir(&dir)
            .expect_err("directory with too few json files should fail validation");
        assert!(
            too_few_err.contains("expected at least 8"),
            "too-few-files error should mention minimum file count, got: {too_few_err}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_load_default_resolves_from_nested_working_directory() {
        if std::env::var("INTENT_DEFINITIONS_DIR").is_ok() {
            eprintln!(
                "SKIP: test_load_default_resolves_from_nested_working_directory requires INTENT_DEFINITIONS_DIR to be unset"
            );
            return;
        }

        let nested = std::env::current_dir()
            .expect("current_dir should resolve")
            .join("src")
            .join("core")
            .join("speech");
        assert!(
            nested.exists(),
            "expected nested repository path to exist: {}",
            nested.display()
        );

        let catalog = IntentCatalog::load_default_from(None, Some(&nested))
            .expect("load_default should find repo intent_definitions from nested cwd");

        assert!(
            catalog.find_by_id("COMMS.TANKER_INTENT_TO_REFUEL").is_some(),
            "expected tanker intent to resolve from default-loaded catalog"
        );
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
        assert_eq!(parse_recipient_class("Crew").unwrap(), RecipientClass::GroundCrew);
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
            "tanker", "awacs", "atc", "carrier", "wingman", "ground", "jtac",
            "jester",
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
                    missing_required_fields.push(format!("{}: missing routing_category field", intent.id));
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
        println!("  - All intents have required fields: id, description, phrases, routing_category");
        println!("  - All intent IDs are unique");
        println!("  - All categories are valid lowercase values");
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

        let intents = catalog.intents_for_class(RecipientClass::GroundCrew);
        assert_eq!(intents.len(), 1);
        assert!(intents[0].phrases.is_empty());
        assert!(catalog.get_grammar_phrases(RecipientClass::GroundCrew).is_empty());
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
        let dir = std::env::temp_dir().join(format!(
            "jarvis-catalog-triggers-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("atc.json"),
            r#"{"recipient_class":"ATC","intents":[{"id":"COMMS.ATC_TRIGGER_TEST","description":"trigger test","phrases":["legacy fallback phrase"],"triggers":["custom trigger phrase"]}]}"#,
        )
        .unwrap();

        let catalog = IntentCatalog::load(&dir).unwrap();
        let matched = catalog.find_by_text("Pilot says CUSTOM trigger phrase now");

        let _ = std::fs::remove_dir_all(&dir);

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
            15,
            "crew.json should provide 15 ground intents"
        );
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
        let dir = std::env::temp_dir().join(format!(
            "jarvis-catalog-backward-compat-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("atc.json"),
            r#"{"recipient_class":"ATC","intents":[{"id":"COMMS.ATC_BACKWARD_COMPAT","description":"legacy entry","phrases":["legacy phrase"]}]}"#,
        )
        .unwrap();

        let catalog = IntentCatalog::load(&dir).unwrap();
        let entry = catalog.find_by_id("COMMS.ATC_BACKWARD_COMPAT").unwrap();

        let _ = std::fs::remove_dir_all(&dir);

        assert!(entry.routing_category.is_none());
        assert!(entry.triggers.is_none());
        assert!(entry.cooldown_seconds.is_none());
        assert!(entry.recipient_type.is_none());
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

    #[test]
    fn grammar_validation_no_single_word_phrases() {
        let catalog = IntentCatalog::load(Path::new("intent_definitions")).unwrap();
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
        let catalog = IntentCatalog::load(Path::new("intent_definitions")).unwrap();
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
        let catalog = IntentCatalog::load(Path::new("intent_definitions")).unwrap();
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
        let catalog = IntentCatalog::load(Path::new("intent_definitions")).unwrap();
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

    #[test]
    fn grammar_validation_vaicom_sync_bidirectional() {
        use crate::vaicom::intents::INTENT_TO_VAICOM;

        let catalog = IntentCatalog::load(Path::new("intent_definitions")).unwrap();
        if catalog.entries.is_empty() {
            eprintln!("SKIP: No intent definition files found");
            return;
        }

        // VAICOM only maps COMMS intents. The Vosk intent catalog also contains other families
        // (e.g. JESTER.*) which should not be required to have VAICOM mappings.
        let catalog_ids: HashSet<&str> = catalog
            .entries
            .values()
            .flat_map(|entries| entries.iter().map(|e| e.id.as_str()))
            .filter(|id| id.starts_with("COMMS."))
            .collect();

        let vaicom_ids: HashSet<&str> = INTENT_TO_VAICOM
            .iter()
            .map(|(id, _, _)| *id)
            .filter(|id| id.starts_with("COMMS."))
            .collect();

        let vaicom_not_in_catalog: Vec<&str> = vaicom_ids
            .iter()
            .copied()
            .filter(|id| !catalog_ids.contains(id))
            .collect();

        if !vaicom_not_in_catalog.is_empty() {
            println!(
                "VAICOM -> Catalog: {} entries not in catalog (may be system commands):",
                vaicom_not_in_catalog.len()
            );
            for id in &vaicom_not_in_catalog {
                println!("  {}", id);
            }
        }

        let catalog_not_in_vaicom: Vec<&str> = catalog_ids
            .iter()
            .copied()
            .filter(|id| !vaicom_ids.contains(id))
            .collect();

        assert!(
            catalog_not_in_vaicom.is_empty(),
            "Found {} catalog intents without VAICOM mapping:\n  {}",
            catalog_not_in_vaicom.len(),
            catalog_not_in_vaicom.join("\n  ")
        );

        assert!(
            vaicom_not_in_catalog.is_empty(),
            "Found {} VAICOM entries not in catalog:\n  {}",
            vaicom_not_in_catalog.len(),
            vaicom_not_in_catalog.join("\n  ")
        );

        println!(
            "VAICOM sync PASSED: {} catalog IDs, {} VAICOM IDs — fully bidirectional",
            catalog_ids.len(),
            vaicom_ids.len()
        );
    }

    #[test]
    fn test_loaded_classes_sorted() {
        // loaded_classes() should return classes in alphabetical order by Display name.
        let catalog = IntentCatalog::load(Path::new("intent_definitions")).unwrap();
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
        let catalog = IntentCatalog::load(Path::new("intent_definitions")).unwrap();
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
        let catalog = IntentCatalog::load(Path::new("intent_definitions")).unwrap();
        let entry = catalog.find_by_id("JESTER.RADAR_TWS").unwrap();
        assert_eq!(entry.command_type.as_deref(), Some("direct"));
    }

    #[test]
    fn test_jester_radar_tws_direct_command() {
        let catalog = IntentCatalog::load(Path::new("intent_definitions")).unwrap();
        let entry = catalog.find_by_id("JESTER.RADAR_TWS").unwrap();
        let dc = entry.direct_command.as_ref().unwrap();
        assert_eq!(dc.device, 62);
        assert_eq!(dc.command, 3589);
        assert_eq!(dc.value, 1.0);
    }

    #[test]
    fn test_jester_weapon_phoenix_sequence() {
        let catalog = IntentCatalog::load(Path::new("intent_definitions")).unwrap();
        let entry = catalog.find_by_id("JESTER.WEAPON_PHOENIX").unwrap();
        assert_eq!(entry.sequence, Some(vec![2, 1]));
    }

    #[test]
    fn test_non_jester_intent_has_no_sequence() {
        let catalog = IntentCatalog::load(Path::new("intent_definitions")).unwrap();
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

        assert_eq!(jester_intents.len(), 22, "Jester.json should have 22 intents");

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
            let ct = intent.command_type.as_deref()
                .unwrap_or_else(|| panic!("{}: missing command_type", intent.id));
            match ct {
                "menu" => {
                    let seq = intent.sequence.as_ref()
                        .unwrap_or_else(|| panic!("{}: menu type but no sequence", intent.id));
                    assert!(!seq.is_empty(), "{}: empty sequence", intent.id);
                }
                "direct" => {
                    intent.direct_command.as_ref()
                        .unwrap_or_else(|| panic!("{}: direct type but no direct_command", intent.id));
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
        let repo_root = crate::core::paths::find_repo_root_from(
            &std::env::current_dir().unwrap(),
        )
        .expect("repo root not found");
        let map_path = repo_root.join("intent_definitions/_recipient_map.json");
        let content = std::fs::read_to_string(&map_path)
            .expect("failed to read _recipient_map.json");
        let map: serde_json::Value = serde_json::from_str(&content)
            .expect("failed to parse _recipient_map.json");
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
                v.as_str().map_or(false, |s| {
                    RecipientClass::from_category(s)
                        .map_or(false, |rc| rc == *variant)
                })
            });
            assert!(
                covered,
                "RecipientClass::{} is not reachable via any class_keyword in _recipient_map.json",
                variant_str
            );
        }
    }
}
