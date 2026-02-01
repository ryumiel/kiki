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
    // RADAR - existing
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
    // RADAR - new
    IntentPattern {
        command: JesterCommand::RadarPulseStt,
        phrases: &["pulse stt", "pulse"],
        keywords: &["pulse", "stt"],
    },
    IntentPattern {
        command: JesterCommand::RadarPdStt,
        phrases: &["pd stt", "pulse doppler"],
        keywords: &["pd", "doppler"],
    },
    IntentPattern {
        command: JesterCommand::RadarSpotlight,
        phrases: &["spotlight", "lock target"],
        keywords: &["spotlight"],
    },
    // WEAPONS - existing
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
    // WEAPONS - new
    IntentPattern {
        command: JesterCommand::WeaponGun,
        phrases: &["gun", "guns", "vulcan"],
        keywords: &["gun", "vulcan"],
    },
    // NAVIGATION - new
    IntentPattern {
        command: JesterCommand::NavTacan,
        phrases: &["tacan", "tune tacan"],
        keywords: &["tacan"],
    },
    IntentPattern {
        command: JesterCommand::NavWptNext,
        phrases: &["next waypoint", "waypoint next"],
        keywords: &["next", "waypoint"],
    },
    IntentPattern {
        command: JesterCommand::NavWptPrev,
        phrases: &["previous waypoint", "waypoint prev"],
        keywords: &["previous", "waypoint"],
    },
    // DATALINK - new
    IntentPattern {
        command: JesterCommand::DatalinkOn,
        phrases: &["datalink on", "link on"],
        keywords: &["datalink", "on"],
    },
    IntentPattern {
        command: JesterCommand::DatalinkOff,
        phrases: &["datalink off", "link off"],
        keywords: &["datalink", "off"],
    },
    // COUNTERMEASURES - existing + new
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
    IntentPattern {
        command: JesterCommand::CmEcm,
        phrases: &["ecm", "jammer"],
        keywords: &["ecm", "jammer"],
    },
    // CREW - new
    IntentPattern {
        command: JesterCommand::CrewEjectWarn,
        phrases: &["eject warning", "eject eject"],
        keywords: &["eject"],
    },
    // SYSTEM - existing + new
    IntentPattern {
        command: JesterCommand::Silence,
        phrases: &["be quiet", "shut up", "silence"],
        keywords: &["quiet", "shut", "silence"],
    },
    IntentPattern {
        command: JesterCommand::Unsilence,
        phrases: &["speak", "talk", "unsilence"],
        keywords: &["speak", "talk", "unsilence"],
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
    fn test_intent_count() {
        assert_eq!(INTENT_PATTERNS.len(), 22, "Expected 22 intents");
    }

    #[test]
    fn test_new_radar_intents() {
        let result = match_intent("pulse stt").expect("pulse stt match");
        assert_eq!(result.command, JesterCommand::RadarPulseStt);

        let result = match_intent("pd stt").expect("pd stt match");
        assert_eq!(result.command, JesterCommand::RadarPdStt);

        let result = match_intent("spotlight").expect("spotlight match");
        assert_eq!(result.command, JesterCommand::RadarSpotlight);
    }

    #[test]
    fn test_new_weapon_intent() {
        let result = match_intent("gun").expect("gun match");
        assert_eq!(result.command, JesterCommand::WeaponGun);

        let result = match_intent("vulcan").expect("vulcan match");
        assert_eq!(result.command, JesterCommand::WeaponGun);
    }

    #[test]
    fn test_navigation_intents() {
        let result = match_intent("tacan").expect("tacan match");
        assert_eq!(result.command, JesterCommand::NavTacan);

        let result = match_intent("next waypoint").expect("next wp match");
        assert_eq!(result.command, JesterCommand::NavWptNext);

        let result = match_intent("previous waypoint").expect("prev wp match");
        assert_eq!(result.command, JesterCommand::NavWptPrev);
    }

    #[test]
    fn test_datalink_intents() {
        let result = match_intent("datalink on").expect("dl on match");
        assert_eq!(result.command, JesterCommand::DatalinkOn);

        let result = match_intent("datalink off").expect("dl off match");
        assert_eq!(result.command, JesterCommand::DatalinkOff);
    }

    #[test]
    fn test_ecm_intent() {
        let result = match_intent("ecm").expect("ecm match");
        assert_eq!(result.command, JesterCommand::CmEcm);

        let result = match_intent("jammer").expect("jammer match");
        assert_eq!(result.command, JesterCommand::CmEcm);
    }

    #[test]
    fn test_crew_intent() {
        let result = match_intent("eject warning").expect("eject warn match");
        assert_eq!(result.command, JesterCommand::CrewEjectWarn);
    }

    #[test]
    fn test_unsilence_intent() {
        let result = match_intent("speak").expect("speak match");
        assert_eq!(result.command, JesterCommand::Unsilence);

        let result = match_intent("talk").expect("talk match");
        assert_eq!(result.command, JesterCommand::Unsilence);
    }
}
