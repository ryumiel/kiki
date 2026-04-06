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
    pub fn find_exact(&self, callsign: &str) -> Option<&Recipient> {
        let callsign_lower = callsign.to_lowercase();
        for recs in self.recipients.values() {
            for rec in recs {
                if rec.callsign.to_lowercase() == callsign_lower {
                    return Some(rec);
                }
            }
        }
        None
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
    /// Recipients are deduplicated by ID (last-writer-wins within each category)
    /// and callsigns are normalized (carrier name synthesis for "unknown" entries).
    pub fn to_domain_map(&self) -> HashMap<String, HashMap<u64, CommsRecipient>> {
        let mut result: HashMap<String, HashMap<u64, CommsRecipient>> = HashMap::new();

        for (category, recs) in &self.recipients {
            let category_map = result.entry(category.clone()).or_default();
            for rec in recs {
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

/// Map carrier full names to short radio callsigns.
///
/// Keep these mappings aligned with `fullname_indicates_carrier` in
/// kiki-core/routing.rs so that any carrier recognized here is also
/// classified as Carrier by the routing enrichment layer.
fn carrier_callsign_from_fullname(fullname: &str) -> Option<&'static str> {
    let lowered = fullname.to_ascii_lowercase();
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
}
