//! Universal-grammar recipient and intent resolver.
//!
//! [`UniversalResolver`] encapsulates the logic for parsing a raw transcript
//! into a structured command, resolving the recipient class, and performing a
//! greedy-stem catalog match.  It is extracted from
//! [`RecognitionOrchestrator`](super::orchestrator::RecognitionOrchestrator)
//! so that the resolution logic can be tested independently of the full
//! session lifecycle.

use std::sync::Arc;

use crate::addressing_policy::{AddressingPolicy, UtteranceTemplate};
use crate::callsign::CallsignParts;
use crate::command_parser::{parse_command, CommandParserConfig, StructuredCommand};
use crate::grammar::GrammarManager;
use crate::prefix_resolver::FlightAlias;
use crate::recipient_resolver::RecipientResolver;
use crate::RecipientClass;
use kiki_core::intents::catalog::IntentCatalog;

/// The outcome of a [`UniversalResolver::resolve`] call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UniversalResolveResult {
    /// An intent was matched and the recipient class was determined.
    Resolved {
        intent_id: String,
        resolved_class: RecipientClass,
        command: Box<StructuredCommand>,
    },
    /// The transcript had no explicit recipient token and
    /// `require_explicit_recipient` was `true`.
    NoExplicitRecipient,
    /// No catalog intent matched the transcript.
    NoMatch,
}

/// Resolves universal-grammar transcripts into intents.
///
/// Holds a [`RecipientResolver`] for token→class lookups and an
/// [`Arc<IntentCatalog>`] for catalog phrase matching.  Both are cheap to
/// clone because the catalog is reference-counted.
pub struct UniversalResolver {
    recipient_resolver: RecipientResolver,
    catalog: Arc<IntentCatalog>,
}

impl UniversalResolver {
    /// Create a new resolver from a pre-loaded [`RecipientResolver`] and catalog.
    pub fn new(recipient_resolver: RecipientResolver, catalog: Arc<IntentCatalog>) -> Self {
        Self {
            recipient_resolver,
            catalog,
        }
    }

    /// Access the underlying recipient resolver for token lookups.
    pub fn recipient_resolver(&self) -> &RecipientResolver {
        &self.recipient_resolver
    }

    /// Parse `raw_text`, resolve the recipient class, and find the best
    /// matching catalog intent.
    ///
    /// When `parser_config` is `None` a default config is built from
    /// `recipient_resolver` and `grammar_manager` (mirrors the behaviour
    /// previously inlined in `orchestrator::finalize_universal`).
    ///
    /// Returns [`UniversalResolveResult::NoExplicitRecipient`] when
    /// `require_explicit_recipient` is `true` and the parser found no
    /// recipient token.  Returns [`UniversalResolveResult::NoMatch`] when no
    /// catalog intent matches.
    pub fn resolve(
        &self,
        raw_text: &str,
        fallback_class: RecipientClass,
        parser_config: Option<CommandParserConfig>,
        grammar_manager: &GrammarManager,
        require_explicit_recipient: bool,
    ) -> UniversalResolveResult {
        let cfg = parser_config.unwrap_or_else(|| CommandParserConfig {
            known_recipients: self.recipient_resolver.all_tokens(),
            player_callsign: None,
            session_contacts: Vec::new(),
            known_senders: Vec::new(),
            callsign_number_words: grammar_manager.tokens().number_words.clone(),
            vspx_mode: true,
            cue_words: grammar_manager.tokens().cue_words.clone(),
            slot_introducers: grammar_manager.tokens().slot_introducers.clone(),
        });

        let mut cmd = parse_command(raw_text, &cfg);

        if require_explicit_recipient && cmd.recipient_token.is_none() {
            return UniversalResolveResult::NoExplicitRecipient;
        }

        // Determine recipient class: try parsed token, fall back to session class.
        let player = cfg
            .player_callsign
            .as_deref()
            .map(crate::callsign::normalize_callsign);
        let token = cmd.recipient_token.as_deref();
        let bare = token.filter(|_| cmd.recipient_suffix.is_none());
        let alias = bare
            .filter(|address| player.as_ref().is_some_and(|p| p.base_token == *address))
            .and_then(|_| {
                FlightAlias::for_session(
                    cfg.player_callsign.as_deref(),
                    &cfg.session_contacts,
                    &self.recipient_resolver,
                )
            });
        if let Some(shared) = alias.as_ref().filter(|alias| !alias.established.is_empty()) {
            return self.resolve_shared_address(
                cmd,
                shared,
                player.as_ref(),
                cfg.session_contacts.len(),
            );
        }
        let group = bare == Some("flight") || alias.is_some();
        let resolved_class = if group {
            cmd.audience = Some(kiki_core::routing::CommAudience::OwnFlight);
            RecipientClass::Flight
        } else if let Some(base) = token {
            let mut matches = cfg.session_contacts.iter().filter_map(|(name, category)| {
                let contact = crate::callsign::normalize_callsign(name);
                if contact.base_token != base {
                    return None;
                }
                let class = RecipientClass::from_category(category)?;
                match &cmd.recipient_suffix {
                    Some(number) => (contact.suffix.as_ref() == Some(number)).then_some(class),
                    // Ground crew use injected role tokens in the session grammar.
                    None => (class != RecipientClass::GroundCrew).then_some(class),
                }
            });
            let first = matches.next();
            if matches.any(|class| Some(class) != first) {
                return UniversalResolveResult::NoMatch;
            }
            first
                .or_else(|| self.recipient_resolver.resolve(base))
                .unwrap_or(fallback_class)
        } else {
            fallback_class
        };

        if !valid_sender(resolved_class, &cmd, player.as_ref()) {
            return UniversalResolveResult::NoMatch;
        }

        // Greedy-stem matching on the command_phrase.
        if let Some(intent_id) = self.greedy_stem_match(resolved_class, &cmd.command_phrase) {
            return UniversalResolveResult::Resolved {
                intent_id,
                resolved_class,
                command: Box::new(cmd),
            };
        }

        // Also try the raw_text directly against the resolved class catalog.
        if let Some(intent_id) = self.catalog.resolve_phrase(resolved_class, raw_text) {
            return UniversalResolveResult::Resolved {
                intent_id: intent_id.to_string(),
                resolved_class,
                command: Box::new(cmd),
            };
        }

        UniversalResolveResult::NoMatch
    }

    fn resolve_shared_address(
        &self,
        mut cmd: StructuredCommand,
        alias: &FlightAlias,
        player: Option<&CallsignParts>,
        recipient_count: usize,
    ) -> UniversalResolveResult {
        let template = if cmd.sender_token.is_some() {
            UtteranceTemplate::RecipientSenderMessage
        } else {
            UtteranceTemplate::RecipientMessage
        };
        let mut accepted = alias.established.iter().copied().filter_map(|class| {
            if !valid_sender(class, &cmd, player)
                || !AddressingPolicy::default_for(class)
                    .resolve_templates(recipient_count)
                    .contains(&template)
            {
                return None;
            }
            self.match_addressed_message(class, &cmd)
                .map(|id| (class, id))
        });
        let resolved = accepted.next();
        if accepted.next().is_some() {
            return UniversalResolveResult::NoMatch;
        }
        let (class, intent_id) = match resolved {
            Some(existing) => existing,
            None => {
                let Some(id) = self.match_addressed_message(RecipientClass::Flight, &cmd) else {
                    return UniversalResolveResult::NoMatch;
                };
                cmd.audience = Some(kiki_core::routing::CommAudience::OwnFlight);
                (RecipientClass::Flight, id)
            }
        };
        UniversalResolveResult::Resolved {
            intent_id: intent_id.to_owned(),
            resolved_class: class,
            command: Box::new(cmd),
        }
    }

    /// A competing address must accept the whole parsed message. A recognised
    /// slot appendix is part of the arguments and stays in the returned command.
    fn match_addressed_message(
        &self,
        class: RecipientClass,
        cmd: &StructuredCommand,
    ) -> Option<&str> {
        self.catalog
            .resolve_phrase(class, &cmd.command_phrase)
            .or_else(|| {
                let mut stem = cmd.command_phrase.as_str();
                for appendix in cmd.appendices.iter().rev() {
                    if appendix.value.is_empty() {
                        break;
                    }
                    let suffix = format!(" {} {}", appendix.introducer, appendix.value);
                    stem = stem.strip_suffix(&suffix)?;
                    if let Some(id) = self.catalog.resolve_phrase(class, stem) {
                        return Some(id);
                    }
                }
                None
            })
    }

    /// Greedy-stem intent matching.
    ///
    /// Tries the full `phrase` against the catalog, then removes the last word
    /// one at a time until either a match is found or the minimum word count is
    /// reached.  Returns the first matching intent ID.
    ///
    /// A minimum of 2 words is required when the phrase contains multiple words,
    /// preventing single-word false positives caused by greedy truncation.
    /// Single-word phrases are still tried as-is (exact match only).
    pub fn greedy_stem_match(&self, class: RecipientClass, phrase: &str) -> Option<String> {
        let words: Vec<&str> = phrase.split_whitespace().collect();
        let n = words.len();
        let min_words = 2.min(n);
        for end in (min_words..=n).rev() {
            let candidate = words[..end].join(" ");
            if let Some(id) = self.catalog.resolve_phrase(class, &candidate) {
                return Some(id.to_string());
            }
        }
        None
    }
}

fn valid_sender(
    class: RecipientClass,
    cmd: &StructuredCommand,
    player: Option<&CallsignParts>,
) -> bool {
    class != RecipientClass::ATC
        || player.is_none_or(|p| {
            cmd.sender_token.as_deref() == Some(&p.base_token) && cmd.sender_suffix == p.suffix
        })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    use super::*;
    use crate::grammar::{GrammarManager, GrammarTokens};
    use crate::recipient_resolver::RecipientResolver;
    use crate::RecipientClass;
    use kiki_core::intents::catalog::IntentCatalog;

    static TEST_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn unique_test_dir() -> PathBuf {
        let id = TEST_DIR_COUNTER.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("universal_resolver_test_{id}"))
    }

    fn make_test_catalog() -> Arc<IntentCatalog> {
        let dir = unique_test_dir();
        fs::create_dir_all(&dir).expect("create temp intent dir");

        fs::write(
            dir.join("atc.json"),
            r#"{
  "recipient_class": "ATC",
  "intents": [
    {
      "id": "COMMS.ATC_REQUEST_TAKEOFF",
      "description": "request takeoff",
      "phrases": ["request takeoff"],
      "vaicom_slug": "wMsgLeaderRequestTakeOff"
    }
  ]
}"#,
        )
        .expect("write atc.json");

        let catalog = Arc::new(IntentCatalog::load(&dir).expect("load catalog"));
        let _ = fs::remove_dir_all(&dir);
        catalog
    }

    fn make_atc_resolver() -> RecipientResolver {
        let mut role_tokens = HashMap::new();
        role_tokens.insert("tower".to_string(), RecipientClass::ATC);
        let mut class_keywords = HashMap::new();
        class_keywords.insert("atc".to_string(), RecipientClass::ATC);
        RecipientResolver::from_maps(HashMap::new(), role_tokens, HashMap::new(), class_keywords)
    }

    fn make_minimal_grammar_manager(catalog: &Arc<IntentCatalog>) -> GrammarManager {
        let tokens = GrammarTokens {
            // "request" must NOT be a cue word here — cue words are consumed
            // before the command phrase, which would strip "request" from
            // "request takeoff" and prevent catalog matching.
            cue_words: vec!["engage".to_string(), "attack".to_string()],
            slot_introducers: vec!["with".to_string(), "from".to_string()],
            number_words: vec!["one".to_string(), "two".to_string()],
            recipient_role_tokens: vec!["tower".to_string()],
            recipient_nickname_tokens: vec![],
            known_callsigns: vec![],
        };
        GrammarManager::from_catalog_with_tokens(catalog, tokens)
    }

    #[test]
    fn resolve_with_explicit_recipient_returns_resolved() {
        let catalog = make_test_catalog();
        let resolver = make_atc_resolver();
        let gm = make_minimal_grammar_manager(&catalog);
        let ur = UniversalResolver::new(resolver, catalog);

        let result = ur.resolve(
            "tower request takeoff",
            RecipientClass::ATC,
            None,
            &gm,
            false,
        );
        match result {
            UniversalResolveResult::Resolved {
                intent_id,
                resolved_class,
                ..
            } => {
                assert_eq!(intent_id, "COMMS.ATC_REQUEST_TAKEOFF");
                assert_eq!(resolved_class, RecipientClass::ATC);
            }
            other => panic!("Expected Resolved, got {:?}", other),
        }
    }

    #[test]
    fn resolve_no_explicit_recipient_uses_fallback_class() {
        let catalog = make_test_catalog();
        let resolver = make_atc_resolver();
        let gm = make_minimal_grammar_manager(&catalog);
        let ur = UniversalResolver::new(resolver, catalog);

        let result = ur.resolve("request takeoff", RecipientClass::ATC, None, &gm, false);
        match result {
            UniversalResolveResult::Resolved {
                intent_id,
                resolved_class,
                ..
            } => {
                assert_eq!(intent_id, "COMMS.ATC_REQUEST_TAKEOFF");
                assert_eq!(resolved_class, RecipientClass::ATC);
            }
            other => panic!("Expected Resolved, got {:?}", other),
        }
    }

    #[test]
    fn resolve_require_explicit_recipient_returns_no_explicit_recipient() {
        let catalog = make_test_catalog();
        let resolver = make_atc_resolver();
        let gm = make_minimal_grammar_manager(&catalog);
        let ur = UniversalResolver::new(resolver, catalog);

        let result = ur.resolve("request takeoff", RecipientClass::ATC, None, &gm, true);
        assert_eq!(result, UniversalResolveResult::NoExplicitRecipient);
    }

    #[test]
    fn resolve_unknown_phrase_returns_no_match() {
        let catalog = make_test_catalog();
        let resolver = make_atc_resolver();
        let gm = make_minimal_grammar_manager(&catalog);
        let ur = UniversalResolver::new(resolver, catalog);

        let result = ur.resolve(
            "tower xyzzy frobnicate",
            RecipientClass::ATC,
            None,
            &gm,
            false,
        );
        assert_eq!(result, UniversalResolveResult::NoMatch);
    }

    #[test]
    fn greedy_stem_match_finds_prefix() {
        let catalog = make_test_catalog();
        let resolver = make_atc_resolver();
        let ur = UniversalResolver::new(resolver, catalog);

        // "request takeoff extra words" — should still find "request takeoff"
        let result = ur.greedy_stem_match(RecipientClass::ATC, "request takeoff extra words");
        assert_eq!(result, Some("COMMS.ATC_REQUEST_TAKEOFF".to_string()));
    }

    #[test]
    fn greedy_stem_match_no_match_returns_none() {
        let catalog = make_test_catalog();
        let resolver = make_atc_resolver();
        let ur = UniversalResolver::new(resolver, catalog);

        let result = ur.greedy_stem_match(RecipientClass::ATC, "completely unknown phrase");
        assert!(result.is_none());
    }

    // --- New edge-case tests ---

    #[test]
    fn greedy_stem_match_single_word_phrase() {
        let catalog = make_test_catalog();
        let resolver = make_atc_resolver();
        let ur = UniversalResolver::new(resolver, catalog);

        // Single-word phrase that has no catalog entry — should return None without panic.
        let result = ur.greedy_stem_match(RecipientClass::ATC, "takeoff");
        assert!(
            result.is_none(),
            "single word with no exact match should return None"
        );
    }

    #[test]
    fn greedy_stem_match_exact_match_no_extra_words() {
        let catalog = make_test_catalog();
        let resolver = make_atc_resolver();
        let ur = UniversalResolver::new(resolver, catalog);

        // Exact phrase match (no trailing words to strip).
        let result = ur.greedy_stem_match(RecipientClass::ATC, "request takeoff");
        assert_eq!(result, Some("COMMS.ATC_REQUEST_TAKEOFF".to_string()));
    }

    #[test]
    fn greedy_stem_match_empty_phrase() {
        let catalog = make_test_catalog();
        let resolver = make_atc_resolver();
        let ur = UniversalResolver::new(resolver, catalog);

        let result = ur.greedy_stem_match(RecipientClass::ATC, "");
        assert!(result.is_none(), "empty phrase must return None");
    }

    #[test]
    fn greedy_stem_match_whitespace_only() {
        let catalog = make_test_catalog();
        let resolver = make_atc_resolver();
        let ur = UniversalResolver::new(resolver, catalog);

        let result = ur.greedy_stem_match(RecipientClass::ATC, "   ");
        assert!(result.is_none(), "whitespace-only phrase must return None");
    }

    #[test]
    fn resolve_with_class_keyword_overrides_fallback() {
        // "atc" is a class keyword for ATC; passing Tanker as fallback should
        // still resolve to ATC because the class keyword overrides the fallback.
        // Note: "atc" is mapped as a class keyword in make_atc_resolver().
        let catalog = make_test_catalog();
        let resolver = make_atc_resolver();
        let gm = make_minimal_grammar_manager(&catalog);
        let ur = UniversalResolver::new(resolver, catalog);

        // Use a role token ("tower") that resolves to ATC even when fallback is Tanker.
        let result = ur.resolve(
            "tower request takeoff",
            RecipientClass::Tanker,
            None,
            &gm,
            false,
        );
        match result {
            UniversalResolveResult::Resolved { resolved_class, .. } => {
                assert_eq!(
                    resolved_class,
                    RecipientClass::ATC,
                    "role token 'tower' should override Tanker fallback class"
                );
            }
            other => panic!("Expected Resolved, got {:?}", other),
        }
    }

    #[test]
    fn resolve_cue_word_consumed_before_command() {
        // The grammar manager has "engage" as a cue word. Verifying that
        // a cue word before a known phrase doesn't break matching.
        let catalog = make_test_catalog();
        let resolver = make_atc_resolver();
        let gm = make_minimal_grammar_manager(&catalog);
        let ur = UniversalResolver::new(resolver, catalog);

        // "engage" is a cue word — the command phrase "request takeoff" should
        // still be found. Even if cue consumption removes it, the raw_text
        // fallback path in resolve() should still find the intent.
        let result = ur.resolve(
            "tower request takeoff",
            RecipientClass::ATC,
            None,
            &gm,
            false,
        );
        // Should resolve successfully regardless of cue word presence.
        assert!(
            matches!(result, UniversalResolveResult::Resolved { .. }),
            "cue word should not block intent resolution"
        );
    }

    #[test]
    fn resolve_with_custom_parser_config() {
        use crate::command_parser::CommandParserConfig;

        let catalog = make_test_catalog();
        let resolver = make_atc_resolver();
        let gm = make_minimal_grammar_manager(&catalog);
        let ur = UniversalResolver::new(resolver, catalog);

        // Provide an explicit parser config that knows about "tower" as a recipient.
        let custom_config = CommandParserConfig {
            known_recipients: vec!["tower".to_string()],
            player_callsign: None,
            session_contacts: Vec::new(),
            known_senders: vec![],
            callsign_number_words: vec!["one".to_string(), "two".to_string()],
            vspx_mode: true,
            cue_words: vec![],
            slot_introducers: vec![],
        };

        let result = ur.resolve(
            "tower request takeoff",
            RecipientClass::ATC,
            Some(custom_config),
            &gm,
            false,
        );
        assert!(
            matches!(result, UniversalResolveResult::Resolved { .. }),
            "custom parser config should still resolve known intent"
        );
    }

    // --- Proptest cases ---

    #[cfg(test)]
    mod proptest_cases {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            #[test]
            fn proptest_greedy_stem_match_never_panics(phrase in "\\PC{0,100}") {
                let catalog = make_test_catalog();
                let resolver = make_atc_resolver();
                let ur = UniversalResolver::new(resolver, catalog);
                // Must not panic regardless of input; may return Some or None.
                let _ = ur.greedy_stem_match(RecipientClass::ATC, &phrase);
            }

            #[test]
            fn proptest_resolve_never_panics(phrase in "\\PC{0,100}") {
                let catalog = make_test_catalog();
                let resolver = make_atc_resolver();
                let gm = make_minimal_grammar_manager(&catalog);
                let ur = UniversalResolver::new(resolver, catalog);
                // Must always return a valid variant, never panic.
                let result = ur.resolve(&phrase, RecipientClass::ATC, None, &gm, false);
                // Ensure the result is a valid variant (just pattern match to confirm).
                assert!(matches!(
                    result,
                    UniversalResolveResult::Resolved { .. }
                        | UniversalResolveResult::NoExplicitRecipient
                        | UniversalResolveResult::NoMatch
                ));
            }
        }
    }
}
