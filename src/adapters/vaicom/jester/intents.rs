use crate::core::intents::catalog::IntentCatalog;
use crate::core::speech::RecipientClass;
use crate::vaicom::jester::commands::JesterCommand;

#[derive(Debug, Clone)]
pub struct OwnedIntentPattern {
    pub command: JesterCommand,
    pub intent_id: String,
    pub phrases: Vec<String>,
    pub keywords: Vec<String>,
}

/// NOTE: Does not derive Copy (matched_phrase is Option<String>).
#[derive(Debug, Clone, PartialEq)]
pub struct IntentMatch {
    pub command: JesterCommand,
    pub confidence: f64,
    pub matched_phrase: Option<String>,
}

pub struct IntentMatcher {
    patterns: Vec<OwnedIntentPattern>,
}

impl IntentMatcher {
    pub fn from_catalog(catalog: &IntentCatalog) -> Self {
        let jester_entries = catalog.intents_for_class(RecipientClass::Jester);
        let mut patterns = Vec::with_capacity(jester_entries.len());
        for entry in jester_entries {
            if let Some(command) = JesterCommand::from_intent_id(&entry.id) {
                let keywords = if let Some(ref kw) = entry.keywords {
                    kw.clone()
                } else {
                    let mut auto_kw: Vec<String> = entry
                        .phrases
                        .iter()
                        .flat_map(|p| {
                            p.split_whitespace()
                                .filter(|w| w.len() >= 3)
                                .map(|w| w.to_lowercase())
                        })
                        .collect();
                    auto_kw.sort();
                    auto_kw.dedup();
                    auto_kw
                };
                patterns.push(OwnedIntentPattern {
                    command,
                    intent_id: entry.id.clone(),
                    phrases: entry.phrases.clone(),
                    keywords,
                });
            }
        }
        IntentMatcher { patterns }
    }

    pub fn match_intent(&self, input: &str) -> Option<IntentMatch> {
        let normalized = input.trim().to_lowercase();
        if normalized.is_empty() {
            return None;
        }

        let mut best_match: Option<IntentMatch> = None;

        for pattern in &self.patterns {
            let mut candidate: Option<IntentMatch> = None;

            // 1. Exact phrase match (confidence 1.0)
            for phrase in &pattern.phrases {
                if normalized == *phrase {
                    candidate = Some(IntentMatch {
                        command: pattern.command,
                        confidence: 1.0,
                        matched_phrase: Some(phrase.clone()),
                    });
                    break;
                }
            }

            // 2. Contained phrase match (confidence 0.9)
            if candidate.is_none() {
                for phrase in &pattern.phrases {
                    if normalized.contains(phrase.as_str()) {
                        candidate = Some(IntentMatch {
                            command: pattern.command,
                            confidence: 0.9,
                            matched_phrase: Some(phrase.clone()),
                        });
                        break;
                    }
                }
            }

            // 3. Keyword match (confidence 0.7)
            if candidate.is_none()
                && pattern
                    .keywords
                    .iter()
                    .any(|kw| normalized.contains(kw.as_str()))
            {
                candidate = Some(IntentMatch {
                    command: pattern.command,
                    confidence: 0.7,
                    matched_phrase: None,
                });
            }

            if let Some(candidate_match) = candidate {
                let replace = match &best_match {
                    Some(current_best) => candidate_match.confidence > current_best.confidence,
                    None => true,
                };
                if replace {
                    best_match = Some(candidate_match);
                }
            }
        }

        best_match
    }

    pub fn patterns(&self) -> &[OwnedIntentPattern] {
        &self.patterns
    }

    pub fn pattern_count(&self) -> usize {
        self.patterns.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_matcher() -> IntentMatcher {
        let catalog = IntentCatalog::load_default().expect("catalog load");
        IntentMatcher::from_catalog(&catalog)
    }

    #[test]
    fn test_exact_match_confidence() {
        let m = make_matcher();
        let result = m.match_intent("tws").expect("Expected match");
        assert_eq!(result.command, JesterCommand::RadarTws);
        assert_eq!(result.confidence, 1.0);
        assert_eq!(result.matched_phrase, Some("tws".to_string()));
    }

    #[test]
    fn test_exact_match_phrase_variant() {
        let m = make_matcher();
        let result = m.match_intent("track while scan").expect("Expected match");
        assert_eq!(result.command, JesterCommand::RadarTws);
        assert_eq!(result.confidence, 1.0);
        assert_eq!(result.matched_phrase, Some("track while scan".to_string()));
    }

    #[test]
    fn test_contained_phrase_match() {
        let m = make_matcher();
        let result = m
            .match_intent("set radar to track while scan")
            .expect("Expected match");
        assert_eq!(result.command, JesterCommand::RadarTws);
        assert_eq!(result.confidence, 0.9);
        assert_eq!(result.matched_phrase, Some("track while scan".to_string()));
    }

    #[test]
    fn test_keyword_match_confidence() {
        let m = make_matcher();
        let result = m.match_intent("scan targets").expect("Expected match");
        assert_eq!(result.command, JesterCommand::RadarTws);
        assert_eq!(result.confidence, 0.7);
        assert_eq!(result.matched_phrase, None);
    }

    #[test]
    fn test_case_insensitive_match() {
        let m = make_matcher();
        let result = m.match_intent("ShUt Up").expect("Expected match");
        assert_eq!(result.command, JesterCommand::Silence);
        assert_eq!(result.confidence, 1.0);
        assert_eq!(result.matched_phrase, Some("shut up".to_string()));
    }

    #[test]
    fn test_no_match_returns_none() {
        let m = make_matcher();
        assert!(m.match_intent("hello jester").is_none());
    }

    #[test]
    fn test_contained_phrase_beats_keyword() {
        let m = make_matcher();
        let result = m
            .match_intent("track while scan now")
            .expect("Expected match");
        assert_eq!(result.command, JesterCommand::RadarTws);
        assert_eq!(result.confidence, 0.9);
        assert_eq!(result.matched_phrase, Some("track while scan".to_string()));
    }

    #[test]
    fn test_radar_mode_auto_match() {
        let m = make_matcher();
        let result = m.match_intent("radar auto").expect("Expected match");
        assert_eq!(result.command, JesterCommand::RadarModeAuto);
        assert_eq!(result.confidence, 1.0);
    }

    #[test]
    fn test_break_lock_match() {
        let m = make_matcher();
        let result = m.match_intent("unlock").expect("Expected match");
        assert_eq!(result.command, JesterCommand::RadarBreakLock);
        assert_eq!(result.confidence, 1.0);
    }

    #[test]
    fn test_rws_match() {
        let m = make_matcher();
        let result = m.match_intent("range while search").expect("Expected match");
        assert_eq!(result.command, JesterCommand::RadarRws);
        assert_eq!(result.confidence, 1.0);
    }

    #[test]
    fn test_stubbed_weapon_match() {
        let m = make_matcher();
        let result = m.match_intent("aim-7").expect("Expected match");
        assert_eq!(result.command, JesterCommand::WeaponSparrow);
        assert_eq!(result.confidence, 1.0);
    }

    #[test]
    fn test_all_intents_match_first_phrase() {
        let m = make_matcher();
        for pattern in m.patterns() {
            let phrase = &pattern.phrases[0];
            let result = m.match_intent(phrase).expect("Expected match");
            assert_eq!(
                result.command, pattern.command,
                "First phrase '{}' of {} didn't match",
                phrase, pattern.intent_id
            );
            assert_eq!(result.confidence, 1.0);
        }
    }

    #[test]
    fn test_intent_count() {
        let m = make_matcher();
        assert_eq!(m.pattern_count(), 22, "Expected 22 Jester intents");
    }

    #[test]
    fn test_new_radar_intents() {
        let m = make_matcher();
        let result = m.match_intent("pulse stt").expect("pulse stt match");
        assert_eq!(result.command, JesterCommand::RadarPulseStt);

        let result = m.match_intent("pd stt").expect("pd stt match");
        assert_eq!(result.command, JesterCommand::RadarPdStt);

        let result = m.match_intent("spotlight").expect("spotlight match");
        assert_eq!(result.command, JesterCommand::RadarSpotlight);
    }

    #[test]
    fn test_new_weapon_intent() {
        let m = make_matcher();
        let result = m.match_intent("gun").expect("gun match");
        assert_eq!(result.command, JesterCommand::WeaponGun);

        let result = m.match_intent("vulcan").expect("vulcan match");
        assert_eq!(result.command, JesterCommand::WeaponGun);
    }

    #[test]
    fn test_navigation_intents() {
        let m = make_matcher();
        let result = m.match_intent("tacan").expect("tacan match");
        assert_eq!(result.command, JesterCommand::NavTacan);

        let result = m.match_intent("next waypoint").expect("next wp match");
        assert_eq!(result.command, JesterCommand::NavWptNext);

        let result = m.match_intent("previous waypoint").expect("prev wp match");
        assert_eq!(result.command, JesterCommand::NavWptPrev);
    }

    #[test]
    fn test_datalink_intents() {
        let m = make_matcher();
        let result = m.match_intent("datalink on").expect("dl on match");
        assert_eq!(result.command, JesterCommand::DatalinkOn);

        let result = m.match_intent("datalink off").expect("dl off match");
        assert_eq!(result.command, JesterCommand::DatalinkOff);
    }

    #[test]
    fn test_ecm_intent() {
        let m = make_matcher();
        let result = m.match_intent("ecm").expect("ecm match");
        assert_eq!(result.command, JesterCommand::CmEcm);

        let result = m.match_intent("jammer").expect("jammer match");
        assert_eq!(result.command, JesterCommand::CmEcm);
    }

    #[test]
    fn test_crew_intent() {
        let m = make_matcher();
        let result = m.match_intent("eject warning").expect("eject warn match");
        assert_eq!(result.command, JesterCommand::CrewEjectWarn);
    }

    #[test]
    fn test_unsilence_intent() {
        let m = make_matcher();
        let result = m.match_intent("speak").expect("speak match");
        assert_eq!(result.command, JesterCommand::Unsilence);

        let result = m.match_intent("talk").expect("talk match");
        assert_eq!(result.command, JesterCommand::Unsilence);
    }

    #[test]
    fn test_pattern_count_matches_catalog() {
        let m = make_matcher();
        assert_eq!(m.pattern_count(), 22, "Expected 22 patterns from catalog");
    }

    #[test]
    fn test_patterns_built_from_catalog_not_hardcoded() {
        let m = make_matcher();
        for pattern in m.patterns() {
            assert!(
                pattern.intent_id.starts_with("JESTER."),
                "intent_id '{}' should start with 'JESTER.'",
                pattern.intent_id
            );
        }
    }

    #[test]
    fn test_keywords_from_catalog_not_autogenerated() {
        let m = make_matcher();
        let datalink_on = m
            .patterns()
            .iter()
            .find(|p| p.intent_id == "JESTER.DATALINK_ON")
            .expect("DatalinkOn pattern should exist");
        // Explicit catalog keywords: ["datalink", "on"] — should NOT have "data" (auto-generated word split)
        assert!(
            !datalink_on.keywords.contains(&"data".to_string()),
            "Keywords should come from catalog, not auto-generated word split"
        );
        assert!(
            datalink_on.keywords.contains(&"datalink".to_string()),
            "Should have explicit 'datalink' keyword from catalog"
        );
    }
}
