//! RecipientRegistry for exact and fuzzy matching of VAICOM recipients.
//!
//! Merges recipients from chunks 4-8 and provides search functionality.

use std::collections::HashMap;

use strsim::normalized_levenshtein;

use crate::vaicom::chunks::Recipient;
use crate::vaicom::state::VaicomState;
use kiki_core::comms::CommsRecipient;
use kiki_core::frequency::normalize_freq_to_mhz;

/// Registry for looking up recipients by callsign with exact and fuzzy matching.
#[derive(Debug, Clone, Default)]
pub struct RecipientRegistry {
    /// Recipients grouped by category (e.g., "Tanker", "AWACS", "ATC")
    recipients: HashMap<String, Vec<Recipient>>,
}

impl RecipientRegistry {
    pub fn from_domain(domain: &HashMap<String, HashMap<u64, CommsRecipient>>) -> Self {
        Self {
            recipients: domain
                .iter()
                .map(|(category, entries)| {
                    (
                        category.clone(),
                        entries
                            .values()
                            .map(|entry| Recipient {
                                id: entry.id,
                                callsign: entry.callsign.clone(),
                                fullname: entry.fullname.clone(),
                                unit_type: entry.unit_type.clone(),
                                freq: entry.freq,
                                coalition: entry.coalition.clone(),
                                ishuman: entry.ishuman,
                                modulation: entry.modulation.clone(),
                                index: entry.index,
                                range: entry.range,
                                pos: entry.pos.clone(),
                                altfreq: entry.altfreq.clone(),
                                playerid: entry.playerid.clone(),
                            })
                            .collect(),
                    )
                })
                .collect(),
        }
    }
    /// Build registry from VAICOM state, merging recipients from chunks 4-8.
    /// Normalizes all frequencies from Hz to MHz at construction time.
    pub fn from_state(state: &VaicomState) -> Self {
        let mut recipients: HashMap<String, Vec<Recipient>> = HashMap::new();

        // Helper to merge recipients from a chunk's availablerecipients
        let mut merge_chunk = |chunk: &Option<HashMap<String, Vec<Recipient>>>| {
            if let Some(avail) = chunk {
                for (category, recs) in avail {
                    let normalized_recs: Vec<Recipient> = recs
                        .iter()
                        .map(|rec| {
                            let mut normalized = rec.clone();
                            normalized.freq = normalized.freq.map(normalize_freq_to_mhz);
                            normalized.altfreq = normalized
                                .altfreq
                                .map(|v| v.into_iter().map(normalize_freq_to_mhz).collect());
                            normalized
                        })
                        .collect();
                    recipients
                        .entry(category.clone())
                        .or_default()
                        .extend(normalized_recs);
                }
            }
        };

        // Merge from chunks 4-8
        if let Some(c) = &state.chunk4 {
            merge_chunk(&c.availablerecipients);
        }
        if let Some(c) = &state.chunk5 {
            merge_chunk(&c.availablerecipients);
        }
        if let Some(c) = &state.chunk6 {
            merge_chunk(&c.availablerecipients);
        }
        if let Some(c) = &state.chunk7 {
            merge_chunk(&c.availablerecipients);
        }
        if let Some(c) = &state.chunk8 {
            merge_chunk(&c.availablerecipients);
        }

        Self { recipients }
    }

    /// Find recipient by exact callsign match (case-insensitive).
    /// Raw matches take precedence over normalized domain callsigns.
    pub fn find_exact(&self, callsign: &str) -> Option<&Recipient> {
        let callsign_lower = callsign.to_lowercase();
        self.all_recipients()
            .find(|rec| rec.callsign.to_lowercase() == callsign_lower)
            .or_else(|| {
                self.all_recipients().find(|rec| {
                    normalize_recipient_callsign(&rec.callsign, rec.fullname.as_deref())
                        .to_lowercase()
                        == callsign_lower
                })
            })
    }

    /// Find recipients by fuzzy match above threshold (0.0-1.0).
    ///
    /// Returns recipients sorted by similarity (highest first).
    pub fn find_fuzzy(&self, callsign: &str, threshold: f64) -> Vec<&Recipient> {
        let callsign_lower = callsign.to_lowercase();
        let mut matches: Vec<(&Recipient, f64)> = Vec::new();

        for recs in self.recipients.values() {
            for rec in recs {
                let similarity =
                    normalized_levenshtein(&callsign_lower, &rec.callsign.to_lowercase());
                if similarity >= threshold {
                    matches.push((rec, similarity));
                }
            }
        }

        // Sort by similarity descending
        matches.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        matches.into_iter().map(|(r, _)| r).collect()
    }

    /// Get all recipients in a category (e.g., "Tanker", "AWACS", "ATC").
    pub fn find_by_category(&self, category: &str) -> Vec<&Recipient> {
        self.recipients
            .get(category)
            .map(|recs| recs.iter().collect())
            .unwrap_or_default()
    }

    /// Suggest alternative callsigns sorted by similarity.
    pub fn suggest_alternatives(&self, callsign: &str, limit: usize) -> Vec<String> {
        let callsign_lower = callsign.to_lowercase();
        let mut scored: Vec<(String, f64)> = Vec::new();

        for recs in self.recipients.values() {
            for rec in recs {
                let similarity =
                    normalized_levenshtein(&callsign_lower, &rec.callsign.to_lowercase());
                if similarity > 0.0 {
                    scored.push((rec.callsign.clone(), similarity));
                }
            }
        }

        // Sort by similarity descending
        scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        scored.into_iter().take(limit).map(|(s, _)| s).collect()
    }

    /// Get all recipients across all categories.
    pub fn all_recipients(&self) -> impl Iterator<Item = &Recipient> {
        self.recipients.values().flatten()
    }

    /// Iterate all recipients with their category, preserving category context.
    pub fn iter_by_category(&self) -> impl Iterator<Item = (&str, &Recipient)> {
        self.recipients
            .iter()
            .flat_map(|(cat, recs)| recs.iter().map(move |r| (cat.as_str(), r)))
    }

    /// Get all category keys in the registry.
    pub fn categories(&self) -> impl Iterator<Item = &str> {
        self.recipients.keys().map(|s| s.as_str())
    }

    /// Get the number of recipients in the registry.
    pub fn len(&self) -> usize {
        self.recipients.values().map(|v| v.len()).sum()
    }

    /// Check if the registry is empty.
    pub fn is_empty(&self) -> bool {
        self.recipients.values().all(|v| v.is_empty())
    }

    /// Convert the registry into domain-level `CommsRecipient` maps grouped by category.
    ///
    /// Recipients are deduplicated by ID (last-writer-wins within each
    /// category) and callsigns are normalized (carrier name synthesis for
    /// "unknown" entries).  ATC recipients that represent carrier entities
    /// are reclassified from `"ATC"` to `"Carrier"` based on `unit_type`
    /// and `fullname` heuristics.
    ///
    /// Note: the raw `RecipientRegistry` internal data retains the
    /// original VAICOM category keys.  Only this output is enriched.
    pub fn to_domain_map(&self) -> HashMap<String, HashMap<u64, CommsRecipient>> {
        let mut result: HashMap<String, HashMap<u64, CommsRecipient>> = HashMap::new();

        for (category, recs) in &self.recipients {
            let is_atc = category.eq_ignore_ascii_case("ATC");

            for rec in recs {
                let effective_category = if is_atc
                    && is_carrier_recipient(rec.unit_type.as_deref(), rec.fullname.as_deref())
                {
                    "Carrier".to_string()
                } else {
                    category.clone()
                };
                let category_map = result.entry(effective_category).or_default();
                let callsign = normalize_recipient_callsign(&rec.callsign, rec.fullname.as_deref());
                category_map.insert(
                    rec.id,
                    CommsRecipient {
                        id: rec.id,
                        callsign,
                        fullname: rec.fullname.clone(),
                        unit_type: rec.unit_type.clone(),
                        freq: rec.freq,
                        coalition: rec.coalition.clone(),
                        ishuman: rec.ishuman,
                        modulation: rec.modulation.clone(),
                        index: rec.index,
                        range: rec.range,
                        pos: rec.pos.clone(),
                        altfreq: rec.altfreq.clone(),
                        playerid: rec.playerid.clone(),
                    },
                );
            }
        }

        result
    }
}

/// Normalize a recipient callsign, synthesizing a carrier name from `fullname`
/// when the raw callsign is empty or "unknown".
fn normalize_recipient_callsign(callsign: &str, fullname: Option<&str>) -> String {
    let trimmed = callsign.trim();
    if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("unknown") {
        return callsign.to_string();
    }

    if let Some(fullname) = fullname {
        if let Some(alias) = carrier_callsign_from_fullname(fullname) {
            return alias.to_string();
        }
    }

    callsign.to_string()
}

/// Detect whether a recipient represents a carrier entity.
///
/// Two independent detection paths:
/// 1. `unit_type` hull designator (CV/CVN prefix or LSO) — works when
///    VAICOM Lua exports the DCS `typeName` field.
/// 2. `fullname` patterns — hull designator substrings (`cvn-`/`cv-`)
///    OR known carrier names via [`carrier_callsign_from_fullname`].
///
/// # Caller note
///
/// The `fullname` short-form fallbacks (`Vinson`, `Stennis`, etc.) can
/// match a non-carrier recipient whose display name happens to contain a
/// carrier surname.  Callers that care about false positives must gate
/// this check on a known-narrow category (e.g. VAICOM `"ATC"`).  The
/// only current production caller, `to_domain_map`, applies that gate.
fn is_carrier_recipient(unit_type: Option<&str>, fullname: Option<&str>) -> bool {
    // Path 1: unit_type hull designator
    if let Some(ut) = unit_type {
        if ut.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("CV"))
            || ut.eq_ignore_ascii_case("LSO")
        {
            return true;
        }
    }
    // Path 2: fullname — hull designator substrings OR known names
    if let Some(name) = fullname {
        if !name.is_empty() {
            let lowered = name.to_ascii_lowercase();
            if lowered.contains("cvn-") || lowered.contains("cv-") {
                return true;
            }
            return carrier_callsign_from_lowered(&lowered).is_some();
        }
    }
    false
}

/// Map carrier full names to short radio callsigns.
fn carrier_callsign_from_fullname(fullname: &str) -> Option<&'static str> {
    carrier_callsign_from_lowered(&fullname.to_ascii_lowercase())
}

/// Inner lookup on an already-lowercased fullname string.
fn carrier_callsign_from_lowered(lowered: &str) -> Option<&'static str> {
    if lowered.contains("forrestal") || lowered.contains("cv-59") {
        return Some("Forrestal");
    }
    if lowered.contains("carl vinson") || lowered.contains("cvn-70") {
        return Some("Vinson");
    }
    if lowered.contains("theodore roosevelt") || lowered.contains("cvn-71") {
        return Some("Roosevelt");
    }
    if lowered.contains("abraham lincoln") || lowered.contains("cvn-72") {
        return Some("Lincoln");
    }
    if lowered.contains("george washington") || lowered.contains("cvn-73") {
        return Some("Washington");
    }
    if lowered.contains("john c. stennis")
        || lowered.contains("john c stennis")
        || lowered.contains("cvn-74")
    {
        return Some("Stennis");
    }
    if lowered.contains("harry s. truman")
        || lowered.contains("harry s truman")
        || lowered.contains("cvn-75")
    {
        return Some("Truman");
    }
    // Short-form fallbacks (checked after full names to avoid false positives).
    //
    // Two callers reach here:
    // - is_carrier_recipient (via to_domain_map): gated to ATC-category
    //   recipients only, so a Tanker named "Vinson" is not reclassified.
    // - normalize_recipient_callsign: only invoked when the raw callsign is
    //   empty or "unknown", in which case synthesizing the surname as the
    //   callsign is the desired behavior regardless of category.
    if lowered.contains("vinson") {
        return Some("Vinson");
    }
    if lowered.contains("stennis") {
        return Some("Stennis");
    }
    if lowered.contains("truman") {
        return Some("Truman");
    }
    if lowered.contains("roosevelt") {
        return Some("Roosevelt");
    }
    if lowered.contains("lincoln") {
        return Some("Lincoln");
    }
    if lowered.contains("washington") {
        return Some("Washington");
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vaicom::chunks::Recipient;

    fn make_test_registry() -> RecipientRegistry {
        let mut recipients = HashMap::new();
        recipients.insert(
            "Tanker".to_string(),
            vec![
                Recipient {
                    id: 1,
                    callsign: "Texaco".to_string(),
                    freq: Some(265.0),
                    ..Default::default()
                },
                Recipient {
                    id: 2,
                    callsign: "Shell".to_string(),
                    freq: Some(270.0),
                    ..Default::default()
                },
                Recipient {
                    id: 3,
                    callsign: "Arco".to_string(),
                    freq: Some(275.0),
                    ..Default::default()
                },
                Recipient {
                    id: 4,
                    callsign: "Navy One".to_string(),
                    freq: Some(280.0),
                    ..Default::default()
                },
                Recipient {
                    id: 5,
                    callsign: "Bloodhound".to_string(),
                    freq: Some(285.0),
                    ..Default::default()
                },
                Recipient {
                    id: 6,
                    callsign: "Mauler".to_string(),
                    freq: Some(290.0),
                    ..Default::default()
                },
            ],
        );
        recipients.insert(
            "AWACS".to_string(),
            vec![Recipient {
                id: 10,
                callsign: "Overlord".to_string(),
                freq: Some(251.0),
                ..Default::default()
            }],
        );
        RecipientRegistry { recipients }
    }

    #[test]
    fn test_find_exact() {
        let registry = make_test_registry();

        // Exact match
        let rec = registry.find_exact("Texaco");
        assert!(rec.is_some());
        assert_eq!(rec.unwrap().callsign, "Texaco");

        // Case insensitive
        let rec2 = registry.find_exact("texaco");
        assert!(rec2.is_some());
        assert_eq!(rec2.unwrap().callsign, "Texaco");

        // Not found
        assert!(registry.find_exact("Unknown").is_none());
    }

    #[test]
    fn test_find_exact_normalized_carrier_preserves_raw_identity() {
        for raw_callsign in ["unknown", ""] {
            let mut registry = RecipientRegistry {
                recipients: HashMap::from([(
                    "ATC".to_string(),
                    vec![Recipient {
                        id: 100,
                        callsign: raw_callsign.to_string(),
                        fullname: Some("John C. Stennis".to_string()),
                        unit_type: Some("CVN-74".to_string()),
                        freq: Some(250.0),
                        ..Default::default()
                    }],
                )]),
            };

            for name in ["Stennis", "sTeNnIs", raw_callsign] {
                let recipient = registry.find_exact(name).expect("carrier must resolve");
                assert_eq!(recipient.id, 100);
                assert_eq!(recipient.callsign, raw_callsign);
                assert_eq!(recipient.freq, Some(250.0));
            }
            assert_eq!(registry.find_by_category("ATC").len(), 1);
            assert!(registry.find_exact("Vinson").is_none());
            registry.recipients.get_mut("ATC").unwrap().push(Recipient {
                id: 101,
                callsign: "Stennis".to_string(),
                ..Default::default()
            });
            assert_eq!(registry.find_exact("Stennis").unwrap().id, 101);
        }
    }

    #[test]
    fn test_find_fuzzy() {
        let registry = make_test_registry();

        // Typo "Texac" should match "Texaco" (5/6 chars = 0.833)
        let matches = registry.find_fuzzy("Texac", 0.8);
        assert!(!matches.is_empty());
        assert_eq!(matches[0].callsign, "Texaco");

        // Very low threshold returns all
        let all_matches = registry.find_fuzzy("x", 0.0);
        assert_eq!(all_matches.len(), 7);

        // High threshold with exact match
        let exact = registry.find_fuzzy("Overlord", 1.0);
        assert_eq!(exact.len(), 1);
        assert_eq!(exact[0].callsign, "Overlord");
    }

    #[test]
    fn test_suggest_alternatives() {
        let registry = make_test_registry();
        let suggestions = registry.suggest_alternatives("Txaco", 3);
        assert!(!suggestions.is_empty());
        // "Texaco" should be in top suggestions
        assert!(suggestions.contains(&"Texaco".to_string()));
    }

    #[test]
    fn test_find_by_category() {
        let registry = make_test_registry();

        let tankers = registry.find_by_category("Tanker");
        assert_eq!(tankers.len(), 6);

        let awacs = registry.find_by_category("AWACS");
        assert_eq!(awacs.len(), 1);

        let empty = registry.find_by_category("NonExistent");
        assert!(empty.is_empty());
    }

    #[test]
    fn test_all_recipients() {
        let registry = make_test_registry();
        let all: Vec<_> = registry.all_recipients().collect();
        assert_eq!(all.len(), 7);
    }

    #[test]
    fn test_len_and_is_empty() {
        let registry = make_test_registry();
        assert_eq!(registry.len(), 7);
        assert!(!registry.is_empty());

        let empty_registry = RecipientRegistry::default();
        assert_eq!(empty_registry.len(), 0);
        assert!(empty_registry.is_empty());
    }

    #[test]
    fn test_new_tanker_callsigns_3081() {
        let registry = make_test_registry();

        assert!(registry.find_exact("Navy One").is_some());
        let navy_fuzzy = registry.find_fuzzy("Navy", 0.5);
        assert!(!navy_fuzzy.is_empty());
        assert_eq!(navy_fuzzy[0].callsign, "Navy One");

        assert!(registry.find_exact("Bloodhound").is_some());
        let blood_fuzzy = registry.find_fuzzy("Blood", 0.5);
        assert!(!blood_fuzzy.is_empty());
        assert_eq!(blood_fuzzy[0].callsign, "Bloodhound");

        assert!(registry.find_exact("Mauler").is_some());
        let mauler_fuzzy = registry.find_fuzzy("Maul", 0.5);
        assert!(!mauler_fuzzy.is_empty());
        assert_eq!(mauler_fuzzy[0].callsign, "Mauler");
    }

    #[test]
    fn test_from_state() {
        use crate::vaicom::chunks::{Chunk4Payload, Chunk5Payload};

        let mut state = VaicomState::default();

        // Add recipients to chunk4
        let mut chunk4_recipients = HashMap::new();
        chunk4_recipients.insert(
            "Tanker".to_string(),
            vec![Recipient {
                id: 1,
                callsign: "Texaco".to_string(),
                freq: Some(265.0),
                ..Default::default()
            }],
        );
        state.chunk4 = Some(Chunk4Payload {
            availablerecipients: Some(chunk4_recipients),
        });

        // Add recipients to chunk5
        let mut chunk5_recipients = HashMap::new();
        chunk5_recipients.insert(
            "ATC".to_string(),
            vec![Recipient {
                id: 100,
                callsign: "Nellis Tower".to_string(),
                freq: Some(132.55),
                ..Default::default()
            }],
        );
        state.chunk5 = Some(Chunk5Payload {
            availablerecipients: Some(chunk5_recipients),
        });

        let registry = RecipientRegistry::from_state(&state);

        assert_eq!(registry.len(), 2);
        assert!(registry.find_exact("Texaco").is_some());
        assert!(registry.find_exact("Nellis Tower").is_some());

        let tankers = registry.find_by_category("Tanker");
        assert_eq!(tankers.len(), 1);

        let atc = registry.find_by_category("ATC");
        assert_eq!(atc.len(), 1);
    }

    #[test]
    fn test_from_state_normalizes_hz_to_mhz() {
        use crate::vaicom::chunks::Chunk4Payload;

        let mut state = VaicomState::default();

        let mut chunk4_recipients = HashMap::new();
        chunk4_recipients.insert(
            "Tanker".to_string(),
            vec![Recipient {
                id: 1,
                callsign: "Texaco".to_string(),
                freq: Some(242_000_000.0),
                altfreq: Some(vec![243_000_000.0, 121_500_000.0]),
                ..Default::default()
            }],
        );
        state.chunk4 = Some(Chunk4Payload {
            availablerecipients: Some(chunk4_recipients),
        });

        let registry = RecipientRegistry::from_state(&state);
        let texaco = registry.find_exact("Texaco").unwrap();

        assert_eq!(texaco.freq, Some(242.0));
        assert_eq!(texaco.altfreq, Some(vec![243.0, 121.5]));
    }

    #[test]
    fn test_from_state_keeps_mhz_unchanged() {
        use crate::vaicom::chunks::Chunk4Payload;

        let mut state = VaicomState::default();

        let mut chunk4_recipients = HashMap::new();
        chunk4_recipients.insert(
            "Tanker".to_string(),
            vec![Recipient {
                id: 1,
                callsign: "Texaco".to_string(),
                freq: Some(242.0),
                ..Default::default()
            }],
        );
        state.chunk4 = Some(Chunk4Payload {
            availablerecipients: Some(chunk4_recipients),
        });

        let registry = RecipientRegistry::from_state(&state);
        let texaco = registry.find_exact("Texaco").unwrap();

        assert_eq!(texaco.freq, Some(242.0));
    }

    #[test]
    fn test_altfreq_empty_vec_stays_empty() {
        use crate::vaicom::chunks::Chunk4Payload;

        let mut state = VaicomState::default();

        let mut chunk4_recipients = HashMap::new();
        chunk4_recipients.insert(
            "Tanker".to_string(),
            vec![Recipient {
                id: 1,
                callsign: "Texaco".to_string(),
                freq: Some(242_000_000.0),
                altfreq: Some(vec![]),
                ..Default::default()
            }],
        );
        state.chunk4 = Some(Chunk4Payload {
            availablerecipients: Some(chunk4_recipients),
        });

        let registry = RecipientRegistry::from_state(&state);
        let texaco = registry.find_exact("Texaco").unwrap();

        assert_eq!(texaco.altfreq, Some(vec![]));
    }

    #[test]
    fn test_altfreq_mixed_hz_mhz_normalized_correctly() {
        use crate::vaicom::chunks::Chunk4Payload;

        let mut state = VaicomState::default();

        let mut chunk4_recipients = HashMap::new();
        chunk4_recipients.insert(
            "Tanker".to_string(),
            vec![Recipient {
                id: 1,
                callsign: "Texaco".to_string(),
                freq: Some(242_000_000.0),
                altfreq: Some(vec![243_000_000.0, 121.5]),
                ..Default::default()
            }],
        );
        state.chunk4 = Some(Chunk4Payload {
            availablerecipients: Some(chunk4_recipients),
        });

        let registry = RecipientRegistry::from_state(&state);
        let texaco = registry.find_exact("Texaco").unwrap();

        assert_eq!(texaco.altfreq, Some(vec![243.0, 121.5]));
    }

    #[test]
    fn test_altfreq_none_stays_none() {
        use crate::vaicom::chunks::Chunk4Payload;

        let mut state = VaicomState::default();

        let mut chunk4_recipients = HashMap::new();
        chunk4_recipients.insert(
            "Tanker".to_string(),
            vec![Recipient {
                id: 1,
                callsign: "Texaco".to_string(),
                freq: Some(242_000_000.0),
                altfreq: None,
                ..Default::default()
            }],
        );
        state.chunk4 = Some(Chunk4Payload {
            availablerecipients: Some(chunk4_recipients),
        });

        let registry = RecipientRegistry::from_state(&state);
        let texaco = registry.find_exact("Texaco").unwrap();

        assert_eq!(texaco.altfreq, None);
    }

    // --- is_carrier_recipient tests ---

    #[test]
    fn is_carrier_recipient_unit_type_cv_cvn_lso() {
        assert!(is_carrier_recipient(Some("CV-59"), None));
        assert!(is_carrier_recipient(Some("CV-67"), None));
        assert!(is_carrier_recipient(Some("CVN-70"), None));
        assert!(is_carrier_recipient(Some("CVN-71"), None));
        assert!(is_carrier_recipient(Some("CVN-72"), None));
        assert!(is_carrier_recipient(Some("CVN-73"), None));
        assert!(is_carrier_recipient(Some("CVN-74"), None));
        assert!(is_carrier_recipient(Some("CVN-75"), None));
        assert!(is_carrier_recipient(Some("LSO"), None));
        // case-insensitive
        assert!(is_carrier_recipient(Some("cvn-72"), None));
        assert!(is_carrier_recipient(Some("lso"), None));
        assert!(is_carrier_recipient(Some("Cv-67"), None));
    }

    #[test]
    fn is_carrier_recipient_unit_type_non_carrier() {
        assert!(!is_carrier_recipient(None, None));
        assert!(!is_carrier_recipient(Some(""), None));
        assert!(!is_carrier_recipient(Some("Tower"), None));
    }

    #[test]
    fn is_carrier_recipient_fullname_known_carriers() {
        assert!(is_carrier_recipient(None, Some("John C. Stennis")));
        assert!(is_carrier_recipient(None, Some("Stennis")));
        assert!(is_carrier_recipient(None, Some("Theodore Roosevelt")));
        assert!(is_carrier_recipient(None, Some("Roosevelt")));
        assert!(is_carrier_recipient(None, Some("Abraham Lincoln")));
        assert!(is_carrier_recipient(None, Some("Lincoln")));
        assert!(is_carrier_recipient(None, Some("George Washington")));
        assert!(is_carrier_recipient(None, Some("Washington")));
        assert!(is_carrier_recipient(None, Some("Harry S. Truman")));
        assert!(is_carrier_recipient(None, Some("Truman")));
        assert!(is_carrier_recipient(None, Some("Forrestal")));
        assert!(is_carrier_recipient(None, Some("Carl Vinson")));
        assert!(is_carrier_recipient(None, Some("Vinson")));
        // hull designator in fullname
        assert!(is_carrier_recipient(None, Some("CVN-74 John C. Stennis")));
        assert!(is_carrier_recipient(None, Some("CV-59 Forrestal")));
    }

    #[test]
    fn is_carrier_recipient_fullname_non_carrier() {
        assert!(!is_carrier_recipient(None, Some("Batumi Tower")));
        assert!(!is_carrier_recipient(None, Some("Kutaisi-Kopitnari")));
        assert!(!is_carrier_recipient(None, Some("")));
        assert!(!is_carrier_recipient(None, None));
    }

    // --- to_domain_map enrichment tests ---

    #[test]
    fn to_domain_map_enriches_carrier_atc_to_carrier_bucket() {
        let mut recipients = HashMap::new();
        recipients.insert(
            "ATC".to_string(),
            vec![Recipient {
                id: 100,
                callsign: "Kennedy Tower".to_string(),
                unit_type: Some("CV-67".to_string()),
                freq: Some(308.0),
                ..Default::default()
            }],
        );
        let registry = RecipientRegistry { recipients };
        let domain = registry.to_domain_map();

        assert!(domain.contains_key("Carrier"), "carrier should be enriched");
        assert!(
            !domain.contains_key("ATC"),
            "ATC bucket should be empty/absent"
        );
        assert_eq!(
            domain["Carrier"].get(&100).unwrap().callsign,
            "Kennedy Tower"
        );
    }

    #[test]
    fn to_domain_map_shore_atc_stays_atc() {
        let mut recipients = HashMap::new();
        recipients.insert(
            "ATC".to_string(),
            vec![Recipient {
                id: 200,
                callsign: "Batumi Tower".to_string(),
                freq: Some(132.55),
                ..Default::default()
            }],
        );
        let registry = RecipientRegistry { recipients };
        let domain = registry.to_domain_map();

        assert!(domain.contains_key("ATC"));
        assert!(!domain.contains_key("Carrier"));
    }

    #[test]
    fn to_domain_map_mixed_atc_splits_carrier_and_shore() {
        let mut recipients = HashMap::new();
        recipients.insert(
            "ATC".to_string(),
            vec![
                Recipient {
                    id: 300,
                    callsign: "Stennis".to_string(),
                    fullname: Some("John C. Stennis".to_string()),
                    freq: Some(225.0),
                    ..Default::default()
                },
                Recipient {
                    id: 301,
                    callsign: "Batumi Tower".to_string(),
                    freq: Some(132.55),
                    ..Default::default()
                },
            ],
        );
        let registry = RecipientRegistry { recipients };
        let domain = registry.to_domain_map();

        assert!(domain.contains_key("Carrier"));
        assert!(domain.contains_key("ATC"));
        assert_eq!(domain["Carrier"].len(), 1);
        assert_eq!(domain["ATC"].len(), 1);
        assert_eq!(domain["Carrier"].get(&300).unwrap().callsign, "Stennis");
        assert_eq!(domain["ATC"].get(&301).unwrap().callsign, "Batumi Tower");
    }

    #[test]
    fn to_domain_map_enriches_carrier_via_hull_designator_in_fullname() {
        // Path 2 sub-case: carrier identified via "cv-"/"cvn-" substring
        // in fullname, with no unit_type and no known carrier surname.
        let mut recipients = HashMap::new();
        recipients.insert(
            "ATC".to_string(),
            vec![Recipient {
                id: 500,
                callsign: "Mystery Carrier".to_string(),
                fullname: Some("CVN-99 Future Class".to_string()),
                freq: Some(308.0),
                ..Default::default()
            }],
        );
        let registry = RecipientRegistry { recipients };
        let domain = registry.to_domain_map();

        assert!(domain.contains_key("Carrier"));
        assert!(!domain.contains_key("ATC"));
        assert_eq!(
            domain["Carrier"].get(&500).unwrap().callsign,
            "Mystery Carrier"
        );
    }

    #[test]
    fn to_domain_map_non_atc_carrier_like_stays_in_original() {
        let mut recipients = HashMap::new();
        recipients.insert(
            "Tanker".to_string(),
            vec![Recipient {
                id: 400,
                callsign: "Texaco".to_string(),
                unit_type: Some("CV-67".to_string()),
                freq: Some(265.0),
                ..Default::default()
            }],
        );
        let registry = RecipientRegistry { recipients };
        let domain = registry.to_domain_map();

        assert!(domain.contains_key("Tanker"));
        assert!(!domain.contains_key("Carrier"));
    }
}
