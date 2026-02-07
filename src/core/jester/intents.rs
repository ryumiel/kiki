use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JesterIntentCategory {
    Radar,
    Weapons,
    Navigation,
    Datalink,
    Countermeasures,
    Crew,
}

#[derive(Debug, Clone)]
pub struct JesterIntent {
    pub id: &'static str,
    pub category: JesterIntentCategory,
    pub triggers: &'static [&'static str],
    pub sequence: &'static [u8],
    pub description: &'static str,
    pub voice_feedback: &'static str,
}

impl JesterIntent {
    pub fn matches(&self, transcript: &str) -> bool {
        let normalized = transcript.to_lowercase();
        self.triggers.iter().any(|t| normalized.contains(t))
    }
}

pub static JESTER_INTENTS: &[JesterIntent] = &[
    JesterIntent {
        id: "JESTER.RADAR_TWS_AUTO",
        category: JesterIntentCategory::Radar,
        triggers: &["tws auto", "track while scan", "tws"],
        sequence: &[1, 1],
        description: "Set radar to TWS Auto mode",
        voice_feedback: "Jester: Switching to TWS Auto",
    },
    JesterIntent {
        id: "JESTER.RADAR_RWS",
        category: JesterIntentCategory::Radar,
        triggers: &["rws", "range while scan"],
        sequence: &[1, 2],
        description: "Set radar to RWS mode",
        voice_feedback: "Jester: RWS selected",
    },
    JesterIntent {
        id: "JESTER.RADAR_PULSE_STT",
        category: JesterIntentCategory::Radar,
        triggers: &["pulse stt", "pulse single target"],
        sequence: &[1, 3],
        description: "Set radar to Pulse STT mode",
        voice_feedback: "Jester: Pulse STT",
    },
    JesterIntent {
        id: "JESTER.RADAR_PD_STT",
        category: JesterIntentCategory::Radar,
        triggers: &["pd stt", "pulse doppler stt"],
        sequence: &[1, 4],
        description: "Set radar to PD STT mode",
        voice_feedback: "Jester: PD STT",
    },
    JesterIntent {
        id: "JESTER.RADAR_SPOTLIGHT",
        category: JesterIntentCategory::Radar,
        triggers: &["spotlight", "lock target", "stt"],
        sequence: &[1, 5],
        description: "Lock target in Spotlight mode",
        voice_feedback: "Jester: Spotlight, looking",
    },
    JesterIntent {
        id: "JESTER.WEAPON_PHOENIX",
        category: JesterIntentCategory::Weapons,
        triggers: &["phoenix", "select phoenix", "aim-54", "aim 54"],
        sequence: &[2, 1],
        description: "Select AIM-54 Phoenix missile",
        voice_feedback: "Jester: Phoenix selected",
    },
    JesterIntent {
        id: "JESTER.WEAPON_SPARROW",
        category: JesterIntentCategory::Weapons,
        triggers: &["sparrow", "select sparrow", "aim-7", "aim 7"],
        sequence: &[2, 2],
        description: "Select AIM-7 Sparrow missile",
        voice_feedback: "Jester: Sparrow ready",
    },
    JesterIntent {
        id: "JESTER.WEAPON_SIDEWINDER",
        category: JesterIntentCategory::Weapons,
        triggers: &[
            "sidewinder",
            "select sidewinder",
            "aim-9",
            "aim 9",
            "heaters",
        ],
        sequence: &[2, 3],
        description: "Select AIM-9 Sidewinder missile",
        voice_feedback: "Jester: Heaters selected",
    },
    JesterIntent {
        id: "JESTER.WEAPON_GUN",
        category: JesterIntentCategory::Weapons,
        triggers: &["guns", "gun", "vulcan", "select gun"],
        sequence: &[2, 4],
        description: "Select M61 Vulcan gun",
        voice_feedback: "Jester: Guns guns guns",
    },
    JesterIntent {
        id: "JESTER.NAV_TACAN",
        category: JesterIntentCategory::Navigation,
        triggers: &["tune tacan", "tacan", "set tacan"],
        sequence: &[3, 1],
        description: "Open TACAN tuning menu",
        voice_feedback: "Jester: TACAN, go ahead",
    },
    JesterIntent {
        id: "JESTER.NAV_WPT_NEXT",
        category: JesterIntentCategory::Navigation,
        triggers: &["next waypoint", "waypoint next"],
        sequence: &[3, 2, 1],
        description: "Select next waypoint",
        voice_feedback: "Jester: Next waypoint",
    },
    JesterIntent {
        id: "JESTER.NAV_WPT_PREV",
        category: JesterIntentCategory::Navigation,
        triggers: &["previous waypoint", "waypoint previous", "last waypoint"],
        sequence: &[3, 2, 2],
        description: "Select previous waypoint",
        voice_feedback: "Jester: Previous waypoint",
    },
    JesterIntent {
        id: "JESTER.DATALINK_ON",
        category: JesterIntentCategory::Datalink,
        triggers: &["datalink on", "link on", "link 4 on"],
        sequence: &[4, 1],
        description: "Enable Link-4A datalink",
        voice_feedback: "Jester: Datalink active",
    },
    JesterIntent {
        id: "JESTER.DATALINK_OFF",
        category: JesterIntentCategory::Datalink,
        triggers: &["datalink off", "link off", "link 4 off"],
        sequence: &[4, 2],
        description: "Disable Link-4A datalink",
        voice_feedback: "Jester: Datalink off",
    },
    JesterIntent {
        id: "JESTER.CM_CHAFF",
        category: JesterIntentCategory::Countermeasures,
        triggers: &["chaff", "dispense chaff"],
        sequence: &[5, 1],
        description: "Dispense chaff",
        voice_feedback: "Jester: Chaff away",
    },
    JesterIntent {
        id: "JESTER.CM_FLARE",
        category: JesterIntentCategory::Countermeasures,
        triggers: &["flare", "dispense flare", "flares"],
        sequence: &[5, 2],
        description: "Dispense flares",
        voice_feedback: "Jester: Flares away",
    },
    JesterIntent {
        id: "JESTER.CREW_EJECT_WARNING",
        category: JesterIntentCategory::Crew,
        triggers: &["eject warning", "eject eject", "punch out"],
        sequence: &[6, 1],
        description: "Issue eject warning to RIO",
        voice_feedback: "Jester: Eject eject eject!",
    },
];

pub fn find_intent(transcript: &str) -> Option<&'static JesterIntent> {
    let normalized = transcript.to_lowercase();
    if !normalized.contains("jester") {
        return None;
    }
    JESTER_INTENTS
        .iter()
        .find(|intent| intent.matches(&normalized))
}

pub fn build_intent_map() -> HashMap<&'static str, &'static JesterIntent> {
    JESTER_INTENTS.iter().map(|i| (i.id, i)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_tws_auto_intent() {
        let intent = find_intent("Jester, TWS Auto").unwrap();
        assert_eq!(intent.id, "JESTER.RADAR_TWS_AUTO");
        assert_eq!(intent.sequence, &[1, 1]);
    }

    #[test]
    fn find_sidewinder_intent() {
        let intent = find_intent("Jester, select Sidewinder").unwrap();
        assert_eq!(intent.id, "JESTER.WEAPON_SIDEWINDER");
        assert_eq!(intent.sequence, &[2, 3]);
    }

    #[test]
    fn no_match_without_jester_prefix() {
        let intent = find_intent("TWS Auto");
        assert!(intent.is_none());
    }

    #[test]
    fn case_insensitive_matching() {
        let intent = find_intent("JESTER, PHOENIX").unwrap();
        assert_eq!(intent.id, "JESTER.WEAPON_PHOENIX");
    }
}
