use crate::vaicom::jester::commands::JesterCommand;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IntentPattern {
    pub command: JesterCommand,
    pub phrases: &'static [&'static str],
    pub keywords: &'static [&'static str],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IntentMatch {
    pub command: JesterCommand,
    pub confidence: f64,
    pub matched_phrase: Option<&'static str>,
}

pub static INTENT_PATTERNS: &[IntentPattern] = &[
    IntentPattern {
        command: JesterCommand::RadarTws,
        phrases: &["tws", "track while scan"],
        keywords: &["tws", "track", "scan"],
    },
    IntentPattern {
        command: JesterCommand::RadarRws,
        phrases: &["rws", "range while search"],
        keywords: &["rws", "range", "search"],
    },
    IntentPattern {
        command: JesterCommand::RadarModeAuto,
        phrases: &["radar auto", "auto mode"],
        keywords: &["radar", "auto", "mode"],
    },
    IntentPattern {
        command: JesterCommand::RadarBreakLock,
        phrases: &["break lock", "unlock"],
        keywords: &["break", "lock", "unlock"],
    },
    IntentPattern {
        command: JesterCommand::Silence,
        phrases: &["be quiet", "shut up", "silence"],
        keywords: &["quiet", "shut", "silence"],
    },
    IntentPattern {
        command: JesterCommand::WeaponPhoenix,
        phrases: &["phoenix", "aim-54"],
        keywords: &["phoenix", "aim-54"],
    },
    IntentPattern {
        command: JesterCommand::WeaponSparrow,
        phrases: &["sparrow", "aim-7"],
        keywords: &["sparrow", "aim-7"],
    },
    IntentPattern {
        command: JesterCommand::WeaponSidewinder,
        phrases: &["sidewinder", "heaters"],
        keywords: &["sidewinder", "heaters"],
    },
    IntentPattern {
        command: JesterCommand::CmChaff,
        phrases: &["chaff"],
        keywords: &["chaff"],
    },
    IntentPattern {
        command: JesterCommand::CmFlare,
        phrases: &["flare"],
        keywords: &["flare"],
    },
];

pub fn list_intents() -> &'static [IntentPattern] {
    INTENT_PATTERNS
}

pub fn match_intent(input: &str) -> Option<IntentMatch> {
    let normalized = input.trim().to_lowercase();
    if normalized.is_empty() {
        return None;
    }

    let mut best_match: Option<IntentMatch> = None;

    for pattern in INTENT_PATTERNS {
        let mut candidate: Option<IntentMatch> = None;

        for phrase in pattern.phrases {
            if normalized == *phrase {
                candidate = Some(IntentMatch {
                    command: pattern.command,
                    confidence: 1.0,
                    matched_phrase: Some(*phrase),
                });
                break;
            }
        }

        if candidate.is_none() {
            for phrase in pattern.phrases {
                if normalized.contains(*phrase) {
                    candidate = Some(IntentMatch {
                        command: pattern.command,
                        confidence: 0.9,
                        matched_phrase: Some(*phrase),
                    });
                    break;
                }
            }
        }

        if candidate.is_none() && pattern.keywords.iter().any(|kw| normalized.contains(*kw)) {
            candidate = Some(IntentMatch {
                command: pattern.command,
                confidence: 0.7,
                matched_phrase: None,
            });
        }

        if let Some(candidate_match) = candidate {
            let replace = match best_match {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_exact_match_confidence() {
        let result = match_intent("tws").expect("Expected match");
        assert_eq!(result.command, JesterCommand::RadarTws);
        assert_eq!(result.confidence, 1.0);
        assert_eq!(result.matched_phrase, Some("tws"));
    }

    #[test]
    fn test_exact_match_phrase_variant() {
        let result = match_intent("track while scan").expect("Expected match");
        assert_eq!(result.command, JesterCommand::RadarTws);
        assert_eq!(result.confidence, 1.0);
        assert_eq!(result.matched_phrase, Some("track while scan"));
    }

    #[test]
    fn test_contained_phrase_match() {
        let result = match_intent("set radar to track while scan").expect("Expected match");
        assert_eq!(result.command, JesterCommand::RadarTws);
        assert_eq!(result.confidence, 0.9);
        assert_eq!(result.matched_phrase, Some("track while scan"));
    }

    #[test]
    fn test_keyword_match_confidence() {
        let result = match_intent("scan targets").expect("Expected match");
        assert_eq!(result.command, JesterCommand::RadarTws);
        assert_eq!(result.confidence, 0.7);
        assert_eq!(result.matched_phrase, None);
    }

    #[test]
    fn test_case_insensitive_match() {
        let result = match_intent("ShUt Up").expect("Expected match");
        assert_eq!(result.command, JesterCommand::Silence);
        assert_eq!(result.confidence, 1.0);
        assert_eq!(result.matched_phrase, Some("shut up"));
    }

    #[test]
    fn test_no_match_returns_none() {
        assert!(match_intent("hello jester").is_none());
    }

    #[test]
    fn test_contained_phrase_beats_keyword() {
        let result = match_intent("track while scan now").expect("Expected match");
        assert_eq!(result.command, JesterCommand::RadarTws);
        assert_eq!(result.confidence, 0.9);
        assert_eq!(result.matched_phrase, Some("track while scan"));
    }

    #[test]
    fn test_radar_mode_auto_match() {
        let result = match_intent("radar auto").expect("Expected match");
        assert_eq!(result.command, JesterCommand::RadarModeAuto);
        assert_eq!(result.confidence, 1.0);
    }

    #[test]
    fn test_break_lock_match() {
        let result = match_intent("unlock").expect("Expected match");
        assert_eq!(result.command, JesterCommand::RadarBreakLock);
        assert_eq!(result.confidence, 1.0);
    }

    #[test]
    fn test_rws_match() {
        let result = match_intent("range while search").expect("Expected match");
        assert_eq!(result.command, JesterCommand::RadarRws);
        assert_eq!(result.confidence, 1.0);
    }

    #[test]
    fn test_stubbed_weapon_match() {
        let result = match_intent("aim-7").expect("Expected match");
        assert_eq!(result.command, JesterCommand::WeaponSparrow);
        assert_eq!(result.confidence, 1.0);
    }

    #[test]
    fn test_all_intents_match_first_phrase() {
        for pattern in INTENT_PATTERNS {
            let phrase = pattern.phrases[0];
            let result = match_intent(phrase).expect("Expected match");
            assert_eq!(result.command, pattern.command);
            assert_eq!(result.confidence, 1.0);
        }
    }

    #[test]
    fn test_list_intents_returns_patterns() {
        assert_eq!(list_intents().len(), INTENT_PATTERNS.len());
    }
}
