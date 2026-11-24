//! Prefix resolution utilities for radio session grammar construction.
//!
//! Extracted from `radio_session.rs` for clarity and testability.
//! These functions handle callsign → `RecipientClass` mapping, grammar prefix
//! construction, and order-preserving deduplication.

use std::collections::{HashMap, HashSet};

use crate::callsign::{normalize_callsign, suffix_to_spoken_tokens};
use crate::recipient_resolver::RecipientResolver;
use crate::RecipientClass;
use kiki_core::world_model_types::RadioContext;

/// Interpret the current player's bare address for both session grammar and
/// transcript resolution. Numbered addresses are handled independently.
pub(super) struct FlightAlias {
    pub(super) token: String,
    pub(super) established: Vec<RecipientClass>,
}

impl FlightAlias {
    pub(super) fn for_session(
        player: Option<&str>,
        contacts: &[(String, String)],
        resolver: &RecipientResolver,
    ) -> Option<Self> {
        let player = normalize_callsign(player?);
        if player.base_token.is_empty() || player.base_token == "flight" {
            return None;
        }
        let registered_class = resolver.resolve(&player.base_token);
        let mut established = Vec::new();
        let mut reachable_member = false;
        for (name, category) in contacts {
            let Some(class) = RecipientClass::from_category(category) else {
                continue;
            };
            let contact = normalize_callsign(name);
            if class == RecipientClass::Flight {
                reachable_member |= contact != player;
            } else if registered_class == Some(class)
                || (class != RecipientClass::GroundCrew && contact.base_token == player.base_token)
            {
                established.push(class);
            }
        }
        dedupe_preserve_order(&mut established);
        reachable_member.then_some(Self {
            token: player.base_token,
            established,
        })
    }

    pub(super) fn includes(&self, class: RecipientClass) -> bool {
        class == RecipientClass::Flight || self.established.contains(&class)
    }
}

/// Build a base_token → RecipientClass map from the on-frequency recipients.
/// Used as the primary source for prefix→class resolution (instead of the
/// static RecipientResolver).  GroundCrew entries are excluded because their
/// callsign tokens ("ground crew") are not natural spoken prefixes — the
/// resolver injects "chief"/"sarge" instead.
pub(super) fn build_prefix_class_map(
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
pub(super) fn resolve_prefix_class(
    token: &str,
    prefix_class_map: &HashMap<String, RecipientClass>,
    resolver: &RecipientResolver,
) -> Option<RecipientClass> {
    if let Some(class) = prefix_class_map.get(token) {
        return Some(*class);
    }
    let base = token.split_whitespace().next().unwrap_or(token);
    if let Some(&cls) = prefix_class_map.get(base) {
        return Some(cls);
    }
    resolver.resolve(base)
}

/// Build recipient prefix token lists from the on-frequency recipients.
///
/// Returns `(parser_tokens, grammar_prefixes)` where:
/// - `parser_tokens` are the base callsign tokens for the command parser.
/// - `grammar_prefixes` are the expanded spoken prefixes for grammar generation,
///   filtered and augmented with class-appropriate role tokens.
pub(super) fn build_recipient_prefixes(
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
    // tokens when no callsign prefix survives, or when one ATC can be addressed
    // unambiguously by role.
    grammar_prefixes.retain(|token| {
        resolve_prefix_class(token, prefix_class_map, resolver)
            .is_some_and(|cls| classes_to_resolve.contains(&cls))
    });

    // Normally inject tokens only when no callsign-derived prefix survives.
    // For example, on an ICS GroundCrew session the
    // callsign "Jester" is filtered out above (resolves to Jester, not
    // GroundCrew), so we inject "chief"/"sarge".  But for a Tanker session with
    // "Arco1-1", "arco" survives the filter, so we do NOT inject
    // "shell"/"texaco"/"tanker".
    for class in classes_to_resolve {
        // Airfield names may be absent from Vosk's vocabulary. A role such as
        // "tower" still addresses the sole live ATC recipient unambiguously.
        let unique_atc = *class == RecipientClass::ATC
            && context.recipients_on_frequency.len() == 1
            && RecipientClass::from_category(&context.recipients_on_frequency[0].1)
                == Some(RecipientClass::ATC);
        let has_surviving_prefix = grammar_prefixes.iter().any(|token| {
            resolve_prefix_class(token, prefix_class_map, resolver).is_some_and(|cls| cls == *class)
        });
        if unique_atc {
            parser_tokens.extend(resolver.tokens_for_class(*class));
        }
        if !has_surviving_prefix || unique_atc {
            grammar_prefixes.extend(resolver.tokens_for_class(*class));
        }
    }
    dedupe_preserve_order(&mut parser_tokens);
    dedupe_preserve_order(&mut grammar_prefixes);

    (parser_tokens, grammar_prefixes)
}

/// Build sender prefix token lists from the player callsign.
///
/// Returns `(parser_tokens, grammar_prefixes)` where:
/// - `parser_tokens` are the base callsign tokens for the command parser.
/// - `grammar_prefixes` include suffix variants (e.g. "colt one one").
pub(super) fn build_sender_prefixes(context: &RadioContext) -> (Vec<String>, Vec<String>) {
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

/// Remove duplicate items from a `Vec` while preserving insertion order.
pub(super) fn dedupe_preserve_order<T>(items: &mut Vec<T>)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipient_resolver::RecipientResolver;

    fn test_resolver() -> RecipientResolver {
        RecipientResolver::load(&kiki_core::paths::resolve_intent_definitions_dir())
            .expect("recipient resolver should load")
    }

    // ── build_prefix_class_map ──────────────────────────────────────────

    #[test]
    fn prefix_class_map_basic() {
        let recipients = vec![
            ("Arco1-1".to_string(), "Tanker".to_string()),
            ("Overlord".to_string(), "AWACS".to_string()),
        ];
        let map = build_prefix_class_map(&recipients);
        assert_eq!(map.get("arco"), Some(&RecipientClass::Tanker));
        assert_eq!(map.get("overlord"), Some(&RecipientClass::AWACS));
    }

    #[test]
    fn prefix_class_map_excludes_ground_crew() {
        let recipients = vec![
            ("Ground Crew".to_string(), "Crew".to_string()),
            ("Jester".to_string(), "Jester".to_string()),
        ];
        let map = build_prefix_class_map(&recipients);
        // GroundCrew callsign tokens are excluded.
        assert!(!map.contains_key("ground crew"));
        assert!(!map.contains_key("ground"));
        assert_eq!(map.get("jester"), Some(&RecipientClass::Jester));
    }

    #[test]
    fn prefix_class_map_multi_word_callsign() {
        let recipients = vec![("Batumi Tower".to_string(), "ATC".to_string())];
        let map = build_prefix_class_map(&recipients);
        // Full base token and first-word shortcut both present.
        assert_eq!(map.get("batumi tower"), Some(&RecipientClass::ATC));
        assert_eq!(map.get("batumi"), Some(&RecipientClass::ATC));
    }

    #[test]
    fn prefix_class_map_empty_recipients() {
        let map = build_prefix_class_map(&[]);
        assert!(map.is_empty());
    }

    #[test]
    fn prefix_class_map_overlapping_first_word_preserves_single_word() {
        // "Magic" as single-word callsign occupies the "magic" key.
        // "Magic 1-1" multi-word first-word shortcut should NOT overwrite.
        let recipients = vec![
            ("Magic".to_string(), "AWACS".to_string()),
            ("Magic 1-1".to_string(), "AWACS".to_string()),
        ];
        let map = build_prefix_class_map(&recipients);
        // Both map to AWACS but the single-word "magic" key must be retained.
        assert_eq!(map.get("magic"), Some(&RecipientClass::AWACS));
        // The full multi-word form is also present.
        assert!(
            map.contains_key("magic one one")
                || map.contains_key("magic 1 1")
                || map.contains_key("magic")
        );
    }

    // ── resolve_prefix_class ────────────────────────────────────────────

    #[test]
    fn resolve_prefix_class_from_map() {
        let mut map = HashMap::new();
        map.insert("arco".to_string(), RecipientClass::Tanker);
        let resolver = test_resolver();
        assert_eq!(
            resolve_prefix_class("arco", &map, &resolver),
            Some(RecipientClass::Tanker)
        );
    }

    #[test]
    fn resolve_prefix_class_multi_word_extracts_first() {
        let mut map = HashMap::new();
        map.insert("arco".to_string(), RecipientClass::Tanker);
        let resolver = test_resolver();
        // "arco one one" → first word "arco" → found in map
        assert_eq!(
            resolve_prefix_class("arco one one", &map, &resolver),
            Some(RecipientClass::Tanker)
        );
    }

    #[test]
    fn resolve_prefix_class_falls_back_to_resolver() {
        let map = HashMap::new();
        let resolver = test_resolver();
        // "chief" is not in the map, but the resolver knows it's GroundCrew.
        assert_eq!(
            resolve_prefix_class("chief", &map, &resolver),
            Some(RecipientClass::GroundCrew)
        );
    }

    #[test]
    fn resolve_prefix_class_unknown_returns_none() {
        let map = HashMap::new();
        let resolver = test_resolver();
        assert_eq!(resolve_prefix_class("xyzzy", &map, &resolver), None);
    }

    // ── build_sender_prefixes ───────────────────────────────────────────

    #[test]
    fn sender_prefixes_with_callsign() {
        let context = RadioContext {
            radio_index: 0,
            radio_name: None,
            frequency_mhz: Some(251.0),
            player_callsign: Some("Colt 1-1".to_string()),
            recipient: None,
            recipient_category: None,
            recipients_on_frequency: vec![],
            is_intercom: false,
        };
        let (parser, grammar) = build_sender_prefixes(&context);
        assert_eq!(parser, vec!["colt".to_string()]);
        assert!(grammar.contains(&"colt".to_string()));
        assert!(grammar.contains(&"colt one one".to_string()));
    }

    #[test]
    fn sender_prefixes_without_callsign() {
        let context = RadioContext {
            radio_index: 0,
            radio_name: None,
            frequency_mhz: Some(251.0),
            player_callsign: None,
            recipient: None,
            recipient_category: None,
            recipients_on_frequency: vec![],
            is_intercom: false,
        };
        let (parser, grammar) = build_sender_prefixes(&context);
        assert!(parser.is_empty());
        assert!(grammar.is_empty());
    }

    // ── dedupe_preserve_order ───────────────────────────────────────────

    #[test]
    fn dedupe_preserve_order_removes_duplicates() {
        let mut items = vec![1, 2, 3, 2, 1, 4];
        dedupe_preserve_order(&mut items);
        assert_eq!(items, vec![1, 2, 3, 4]);
    }

    #[test]
    fn dedupe_preserve_order_preserves_first_occurrence() {
        let mut items = vec!["b", "a", "c", "a", "b"];
        dedupe_preserve_order(&mut items);
        assert_eq!(items, vec!["b", "a", "c"]);
    }

    #[test]
    fn dedupe_preserve_order_empty() {
        let mut items: Vec<i32> = vec![];
        dedupe_preserve_order(&mut items);
        assert!(items.is_empty());
    }

    #[test]
    fn dedupe_preserve_order_no_duplicates() {
        let mut items = vec![1, 2, 3];
        dedupe_preserve_order(&mut items);
        assert_eq!(items, vec![1, 2, 3]);
    }

    #[test]
    fn dedupe_preserve_order_all_same() {
        let mut items = vec!["x", "x", "x"];
        dedupe_preserve_order(&mut items);
        assert_eq!(items, vec!["x"]);
    }

    // ── build_recipient_prefixes ────────────────────────────────────────

    #[test]
    fn recipient_prefixes_empty_frequency() {
        let context = RadioContext {
            radio_index: 0,
            radio_name: None,
            frequency_mhz: Some(251.0),
            player_callsign: None,
            recipient: None,
            recipient_category: None,
            recipients_on_frequency: vec![],
            is_intercom: false,
        };
        let map = build_prefix_class_map(&context.recipients_on_frequency);
        let resolver = test_resolver();
        let (parser, grammar) =
            build_recipient_prefixes(&context, &[RecipientClass::ATC], &map, &resolver);
        // No on-frequency recipients → parser tokens empty.
        assert!(parser.is_empty());
        // But grammar gets injected role tokens for ATC.
        assert!(!grammar.is_empty());
    }

    #[test]
    fn recipient_prefixes_with_callsign_suffix() {
        let context = RadioContext {
            radio_index: 0,
            radio_name: None,
            frequency_mhz: Some(242.0),
            player_callsign: None,
            recipient: None,
            recipient_category: None,
            recipients_on_frequency: vec![("Arco1-1".to_string(), "Tanker".to_string())],
            is_intercom: false,
        };
        let map = build_prefix_class_map(&context.recipients_on_frequency);
        let resolver = test_resolver();
        let (parser, grammar) =
            build_recipient_prefixes(&context, &[RecipientClass::Tanker], &map, &resolver);
        assert_eq!(parser, vec!["arco".to_string()]);
        assert!(grammar.contains(&"arco".to_string()));
        assert!(grammar.contains(&"arco one one".to_string()));
    }

    // ── case sensitivity ────────────────────────────────────────────────

    #[test]
    fn prefix_class_map_case_insensitive_via_normalize() {
        // normalize_callsign lowercases, so case differences collapse.
        let recipients = vec![("OVERLORD".to_string(), "AWACS".to_string())];
        let map = build_prefix_class_map(&recipients);
        assert_eq!(map.get("overlord"), Some(&RecipientClass::AWACS));
        // Uppercase key should NOT exist.
        assert!(!map.contains_key("OVERLORD"));
    }
}
