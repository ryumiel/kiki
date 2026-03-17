//! Semantic mapping from spoken recipient tokens to [`RecipientClass`] values.
//!
//! Resolution order:
//! 1. Exact callsign match (e.g. "texaco" -> Tanker).
//! 2. Role-token match (e.g. "tower" -> ATC, "overlord" -> AWACS).
//! 3. Class keyword match (e.g. "atc", "tanker", "flight").
//! 4. Returns None -- caller routes to Agent Service fallback.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use serde::Deserialize;

use crate::RecipientClass;

/// JSON schema for `_recipient_map.json`.
#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct RecipientMapFile {
    callsigns: HashMap<String, RecipientClass>,
    role_tokens: HashMap<String, RecipientClass>,
    nickname_tokens: HashMap<String, RecipientClass>,
    class_keywords: HashMap<String, RecipientClass>,
}

pub struct RecipientResolver {
    callsigns: HashMap<String, RecipientClass>,
    role_tokens: HashMap<String, RecipientClass>,
    nickname_tokens: HashMap<String, RecipientClass>,
    class_keywords: HashMap<String, RecipientClass>,
}

impl RecipientResolver {
    /// Create a resolver by loading `_recipient_map.json` from the default
    /// intent definitions directory.
    ///
    /// Panics if the file is missing or malformed. Prefer [`try_new`](Self::try_new)
    /// when graceful error handling is needed.
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self::try_new().expect("failed to load recipient map from _recipient_map.json")
    }

    /// Try to create a resolver from the default intent definitions directory.
    /// Returns an error if the file is missing or malformed.
    pub fn try_new() -> Result<Self, crate::SpeechError> {
        let dir = kiki_core::paths::resolve_intent_definitions_dir();
        Self::load(&dir)
    }

    /// Load the recipient mapping from `_recipient_map.json` in the given directory.
    pub fn load(dir: &Path) -> Result<Self, crate::SpeechError> {
        let path = dir.join("_recipient_map.json");
        let content = fs::read_to_string(&path).map_err(|e| crate::SpeechError::GrammarIo {
            path: path.clone(),
            source: e,
        })?;
        let map: RecipientMapFile = serde_json::from_str(&content)
            .map_err(|e| crate::SpeechError::GrammarParse { path, source: e })?;

        Ok(Self {
            callsigns: map.callsigns,
            role_tokens: map.role_tokens,
            nickname_tokens: map.nickname_tokens,
            class_keywords: map.class_keywords,
        })
    }

    /// Create a resolver from pre-built maps (for testing or non-filesystem use).
    pub fn from_maps(
        callsigns: HashMap<String, RecipientClass>,
        role_tokens: HashMap<String, RecipientClass>,
        nickname_tokens: HashMap<String, RecipientClass>,
        class_keywords: HashMap<String, RecipientClass>,
    ) -> Self {
        Self {
            callsigns,
            role_tokens,
            nickname_tokens,
            class_keywords,
        }
    }

    pub fn resolve(&self, token: &str) -> Option<RecipientClass> {
        let normalised = token.trim().to_lowercase();
        if let Some(&class) = self.callsigns.get(&normalised) {
            return Some(class);
        }
        if let Some(&class) = self.role_tokens.get(&normalised) {
            return Some(class);
        }
        if let Some(last_word) = normalised.split_whitespace().last() {
            if let Some(&class) = self.role_tokens.get(last_word) {
                return Some(class);
            }
        }
        if let Some(&class) = self.nickname_tokens.get(&normalised) {
            return Some(class);
        }
        if let Some(&class) = self.class_keywords.get(&normalised) {
            return Some(class);
        }
        None
    }

    /// Return all tokens (callsigns, role tokens, nickname tokens) that resolve
    /// to the given recipient class.
    pub fn tokens_for_class(&self, class: RecipientClass) -> Vec<String> {
        let mut tokens: Vec<String> = self
            .callsigns
            .iter()
            .chain(self.role_tokens.iter())
            .chain(self.nickname_tokens.iter())
            .filter(|(_, &c)| c == class)
            .map(|(k, _)| k.clone())
            .collect();
        tokens.sort_unstable();
        tokens.dedup();
        tokens
    }

    pub fn all_tokens(&self) -> Vec<String> {
        let mut tokens: Vec<String> = self
            .callsigns
            .keys()
            .chain(self.role_tokens.keys())
            .chain(self.nickname_tokens.keys())
            .chain(self.class_keywords.keys())
            .cloned()
            .collect();
        tokens.sort_unstable();
        tokens.dedup();
        tokens
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn resolver() -> RecipientResolver {
        RecipientResolver::new()
    }

    #[test]
    fn texaco_resolves_to_tanker() {
        assert_eq!(resolver().resolve("texaco"), Some(RecipientClass::Tanker));
    }
    #[test]
    fn shell_resolves_to_tanker() {
        assert_eq!(resolver().resolve("shell"), Some(RecipientClass::Tanker));
    }
    #[test]
    fn overlord_resolves_to_awacs() {
        assert_eq!(resolver().resolve("overlord"), Some(RecipientClass::AWACS));
    }
    #[test]
    fn magic_resolves_to_awacs() {
        assert_eq!(resolver().resolve("magic"), Some(RecipientClass::AWACS));
    }
    #[test]
    fn dark_star_resolves_to_awacs() {
        assert_eq!(resolver().resolve("dark star"), Some(RecipientClass::AWACS));
    }
    #[test]
    fn tower_resolves_to_atc() {
        assert_eq!(resolver().resolve("tower"), Some(RecipientClass::ATC));
    }
    #[test]
    fn approach_resolves_to_atc() {
        assert_eq!(resolver().resolve("approach"), Some(RecipientClass::ATC));
    }
    #[test]
    fn paddles_resolves_to_carrier() {
        assert_eq!(resolver().resolve("paddles"), Some(RecipientClass::Carrier));
    }
    #[test]
    fn marshal_resolves_to_carrier() {
        assert_eq!(resolver().resolve("marshal"), Some(RecipientClass::Carrier));
    }
    #[test]
    fn rio_no_longer_speakable() {
        assert_eq!(resolver().resolve("rio"), None);
    }
    #[test]
    fn jester_resolves_to_jester() {
        assert_eq!(resolver().resolve("jester"), Some(RecipientClass::Jester));
    }
    #[test]
    fn jtac_role_resolves_to_jtac() {
        assert_eq!(resolver().resolve("jtac"), Some(RecipientClass::JTAC));
    }
    #[test]
    fn fac_resolves_to_jtac() {
        assert_eq!(resolver().resolve("fac"), Some(RecipientClass::JTAC));
    }
    #[test]
    fn wingman_resolves_to_flight() {
        assert_eq!(resolver().resolve("wingman"), Some(RecipientClass::Flight));
    }
    #[test]
    fn two_resolves_to_flight() {
        assert_eq!(resolver().resolve("two"), Some(RecipientClass::Flight));
    }
    #[test]
    fn atc_keyword_resolves_to_atc() {
        assert_eq!(resolver().resolve("atc"), Some(RecipientClass::ATC));
    }
    #[test]
    fn tanker_keyword_resolves_to_tanker() {
        assert_eq!(resolver().resolve("tanker"), Some(RecipientClass::Tanker));
    }
    #[test]
    fn flight_keyword_resolves_to_flight() {
        assert_eq!(resolver().resolve("flight"), Some(RecipientClass::Flight));
    }
    #[test]
    fn crew_keyword_resolves_to_ground_crew() {
        // "crew" is a class_keyword mapping to GroundCrew
        assert_eq!(resolver().resolve("crew"), Some(RecipientClass::GroundCrew));
    }
    #[test]
    fn chief_nickname_resolves_to_ground_crew() {
        assert_eq!(
            resolver().resolve("chief"),
            Some(RecipientClass::GroundCrew)
        );
    }
    #[test]
    fn sarge_nickname_resolves_to_ground_crew() {
        assert_eq!(
            resolver().resolve("sarge"),
            Some(RecipientClass::GroundCrew)
        );
    }
    #[test]
    fn ground_resolves_to_atc() {
        assert_eq!(resolver().resolve("ground"), Some(RecipientClass::ATC));
    }
    #[test]
    fn mixed_case_token_normalised() {
        assert_eq!(resolver().resolve("TOWER"), Some(RecipientClass::ATC));
        assert_eq!(resolver().resolve("Texaco"), Some(RecipientClass::Tanker));
        assert_eq!(resolver().resolve("ATC"), Some(RecipientClass::ATC));
    }
    #[test]
    fn nellis_tower_resolves_via_last_word() {
        assert_eq!(
            resolver().resolve("nellis tower"),
            Some(RecipientClass::ATC)
        );
    }
    #[test]
    fn batumi_tower_resolves_via_last_word() {
        assert_eq!(
            resolver().resolve("batumi tower"),
            Some(RecipientClass::ATC)
        );
    }
    #[test]
    fn unknown_token_returns_none() {
        assert_eq!(resolver().resolve("banana"), None);
    }
    #[test]
    fn empty_token_returns_none() {
        assert_eq!(resolver().resolve(""), None);
    }
    #[test]
    fn whitespace_token_returns_none() {
        assert_eq!(resolver().resolve("   "), None);
    }

    // ── from_maps tests ─────────────────────────────────────────────────

    fn test_resolver_from_maps() -> RecipientResolver {
        let mut callsigns = HashMap::new();
        callsigns.insert("texaco".to_string(), RecipientClass::Tanker);
        callsigns.insert("overlord".to_string(), RecipientClass::AWACS);

        let mut role_tokens = HashMap::new();
        role_tokens.insert("tower".to_string(), RecipientClass::ATC);
        role_tokens.insert("paddles".to_string(), RecipientClass::Carrier);

        let mut nickname_tokens = HashMap::new();
        nickname_tokens.insert("chief".to_string(), RecipientClass::GroundCrew);

        let mut class_keywords = HashMap::new();
        class_keywords.insert("tanker".to_string(), RecipientClass::Tanker);
        class_keywords.insert("atc".to_string(), RecipientClass::ATC);

        RecipientResolver::from_maps(callsigns, role_tokens, nickname_tokens, class_keywords)
    }

    #[test]
    fn from_maps_callsign_resolves() {
        let r = test_resolver_from_maps();
        assert_eq!(r.resolve("texaco"), Some(RecipientClass::Tanker));
        assert_eq!(r.resolve("overlord"), Some(RecipientClass::AWACS));
    }

    #[test]
    fn from_maps_role_token_resolves() {
        let r = test_resolver_from_maps();
        assert_eq!(r.resolve("tower"), Some(RecipientClass::ATC));
        assert_eq!(r.resolve("paddles"), Some(RecipientClass::Carrier));
    }

    #[test]
    fn from_maps_nickname_resolves() {
        let r = test_resolver_from_maps();
        assert_eq!(r.resolve("chief"), Some(RecipientClass::GroundCrew));
    }

    #[test]
    fn from_maps_class_keyword_resolves() {
        let r = test_resolver_from_maps();
        assert_eq!(r.resolve("atc"), Some(RecipientClass::ATC));
    }

    #[test]
    fn from_maps_priority_callsign_over_keyword() {
        // "tanker" is both a callsign key and class_keyword — callsign wins
        let mut callsigns = HashMap::new();
        callsigns.insert("tanker".to_string(), RecipientClass::AWACS); // deliberately wrong class
        let mut class_keywords = HashMap::new();
        class_keywords.insert("tanker".to_string(), RecipientClass::Tanker);
        let r =
            RecipientResolver::from_maps(callsigns, HashMap::new(), HashMap::new(), class_keywords);
        assert_eq!(
            r.resolve("tanker"),
            Some(RecipientClass::AWACS),
            "callsign should take priority"
        );
    }

    #[test]
    fn from_maps_empty_returns_none() {
        let r = RecipientResolver::from_maps(
            HashMap::new(),
            HashMap::new(),
            HashMap::new(),
            HashMap::new(),
        );
        assert_eq!(r.resolve("anything"), None);
    }

    #[test]
    fn from_maps_mixed_case_normalised() {
        let r = test_resolver_from_maps();
        assert_eq!(r.resolve("TOWER"), Some(RecipientClass::ATC));
        assert_eq!(r.resolve("Texaco"), Some(RecipientClass::Tanker));
    }

    #[test]
    fn from_maps_tokens_for_class() {
        let r = test_resolver_from_maps();
        let tanker_tokens = r.tokens_for_class(RecipientClass::Tanker);
        assert!(tanker_tokens.contains(&"texaco".to_string()));
    }

    #[test]
    fn from_maps_all_tokens_no_duplicates() {
        let r = test_resolver_from_maps();
        let tokens = r.all_tokens();
        let unique: std::collections::HashSet<&String> = tokens.iter().collect();
        assert_eq!(tokens.len(), unique.len());
    }

    #[test]
    fn all_tokens_non_empty() {
        assert!(!resolver().all_tokens().is_empty());
    }
    #[test]
    fn all_tokens_contains_known_callsigns() {
        let tokens = resolver().all_tokens();
        assert!(tokens.iter().any(|t| t == "texaco"));
        assert!(tokens.iter().any(|t| t == "overlord"));
    }
    #[test]
    fn all_tokens_contains_role_tokens() {
        let tokens = resolver().all_tokens();
        assert!(tokens.iter().any(|t| t == "tower"));
        assert!(tokens.iter().any(|t| t == "paddles"));
    }
    #[test]
    fn all_tokens_no_duplicates() {
        let tokens = resolver().all_tokens();
        let unique: std::collections::HashSet<&String> = tokens.iter().collect();
        assert_eq!(tokens.len(), unique.len());
    }
}
