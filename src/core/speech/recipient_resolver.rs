//! Semantic mapping from spoken recipient tokens to [`RecipientClass`] values.
//!
//! Resolution order:
//! 1. Exact callsign match (e.g. "texaco" -> Tanker).
//! 2. Role-token match (e.g. "tower" -> ATC, "overlord" -> AWACS).
//! 3. Class keyword match (e.g. "atc", "tanker", "flight").
//! 4. Returns None -- caller routes to Agent Service fallback.

use std::collections::HashMap;

use crate::core::speech::RecipientClass;

pub struct RecipientResolver {
    callsigns: HashMap<&'static str, RecipientClass>,
    role_tokens: HashMap<&'static str, RecipientClass>,
    class_keywords: HashMap<&'static str, RecipientClass>,
}

impl RecipientResolver {
    pub fn new() -> Self {
        let callsigns: HashMap<&'static str, RecipientClass> = [
            ("texaco", RecipientClass::Tanker),
            ("shell", RecipientClass::Tanker),
            ("arco", RecipientClass::Tanker),
            ("overlord", RecipientClass::AWACS),
            ("magic", RecipientClass::AWACS),
            ("darkstar", RecipientClass::AWACS),
            ("wizard", RecipientClass::AWACS),
            ("focus", RecipientClass::AWACS),
        ]
        .into_iter()
        .collect();

        let role_tokens: HashMap<&'static str, RecipientClass> = [
            ("tower", RecipientClass::ATC),
            ("approach", RecipientClass::ATC),
            ("departure", RecipientClass::ATC),
            ("radar", RecipientClass::ATC),
            ("director", RecipientClass::ATC),
            ("centre", RecipientClass::ATC),
            ("center", RecipientClass::ATC),
            ("control", RecipientClass::ATC),
            ("marshal", RecipientClass::Carrier),
            ("paddles", RecipientClass::Carrier),
            ("lso", RecipientClass::Carrier),
            ("catapult", RecipientClass::Carrier),
            ("tanker", RecipientClass::Tanker),
            ("refueler", RecipientClass::Tanker),
            ("awacs", RecipientClass::AWACS),
            ("gci", RecipientClass::AWACS),
            ("controller", RecipientClass::AWACS),
            ("wingman", RecipientClass::Flight),
            ("lead", RecipientClass::Flight),
            ("two", RecipientClass::Flight),
            ("three", RecipientClass::Flight),
            ("four", RecipientClass::Flight),
            ("element", RecipientClass::Flight),
            ("rio", RecipientClass::Crew),
            ("wso", RecipientClass::Crew),
            ("crew", RecipientClass::Crew),
            ("jester", RecipientClass::Crew),
            ("jtac", RecipientClass::JTAC),
            ("fac", RecipientClass::JTAC),
            ("forward", RecipientClass::JTAC),
        ]
        .into_iter()
        .collect();

        let class_keywords: HashMap<&'static str, RecipientClass> = [
            ("atc", RecipientClass::ATC),
            ("carrier", RecipientClass::Carrier),
            ("awacs", RecipientClass::AWACS),
            ("tanker", RecipientClass::Tanker),
            ("flight", RecipientClass::Flight),
            ("crew", RecipientClass::Crew),
            ("jtac", RecipientClass::JTAC),
            ("ground", RecipientClass::Ground),
        ]
        .into_iter()
        .collect();

        Self { callsigns, role_tokens, class_keywords }
    }

    pub fn resolve(&self, token: &str) -> Option<RecipientClass> {
        let normalised = token.trim().to_lowercase();
        if let Some(&class) = self.callsigns.get(normalised.as_str()) {
            return Some(class);
        }
        if let Some(&class) = self.role_tokens.get(normalised.as_str()) {
            return Some(class);
        }
        if let Some(last_word) = normalised.split_whitespace().last() {
            if let Some(&class) = self.role_tokens.get(last_word) {
                return Some(class);
            }
        }
        if let Some(&class) = self.class_keywords.get(normalised.as_str()) {
            return Some(class);
        }
        None
    }

    pub fn all_tokens(&self) -> Vec<&'static str> {
        let mut tokens: Vec<&'static str> = self
            .callsigns
            .keys()
            .chain(self.role_tokens.keys())
            .chain(self.class_keywords.keys())
            .copied()
            .collect();
        tokens.sort_unstable();
        tokens.dedup();
        tokens
    }
}

impl Default for RecipientResolver {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn resolver() -> RecipientResolver { RecipientResolver::new() }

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
    fn rio_resolves_to_crew() {
        assert_eq!(resolver().resolve("rio"), Some(RecipientClass::Crew));
    }
    #[test]
    fn jester_resolves_to_crew() {
        assert_eq!(resolver().resolve("jester"), Some(RecipientClass::Crew));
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
    fn crew_keyword_resolves_to_crew() {
        assert_eq!(resolver().resolve("crew"), Some(RecipientClass::Crew));
    }
    #[test]
    fn mixed_case_token_normalised() {
        assert_eq!(resolver().resolve("TOWER"), Some(RecipientClass::ATC));
        assert_eq!(resolver().resolve("Texaco"), Some(RecipientClass::Tanker));
        assert_eq!(resolver().resolve("ATC"), Some(RecipientClass::ATC));
    }
    #[test]
    fn nellis_tower_resolves_via_last_word() {
        assert_eq!(resolver().resolve("nellis tower"), Some(RecipientClass::ATC));
    }
    #[test]
    fn batumi_tower_resolves_via_last_word() {
        assert_eq!(resolver().resolve("batumi tower"), Some(RecipientClass::ATC));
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
    #[test]
    fn all_tokens_non_empty() {
        assert!(!resolver().all_tokens().is_empty());
    }
    #[test]
    fn all_tokens_contains_known_callsigns() {
        let tokens = resolver().all_tokens();
        assert!(tokens.contains(&"texaco"));
        assert!(tokens.contains(&"overlord"));
    }
    #[test]
    fn all_tokens_contains_role_tokens() {
        let tokens = resolver().all_tokens();
        assert!(tokens.contains(&"tower"));
        assert!(tokens.contains(&"paddles"));
    }
    #[test]
    fn all_tokens_no_duplicates() {
        let tokens = resolver().all_tokens();
        let unique: std::collections::HashSet<&&str> = tokens.iter().collect();
        assert_eq!(tokens.len(), unique.len());
    }
}
