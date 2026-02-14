use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommIntentCategory {
    Tanker,
    Awacs,
    Atc,
    Carrier,
    Wingman,
    Ground,
}

#[derive(Debug, Clone)]
pub struct CommIntent {
    pub id: &'static str,
    pub category: CommIntentCategory,
    pub key_sequence: &'static [u8],
    pub description: &'static str,
    pub recipient_type: &'static str,
    pub cooldown_seconds: u32,
    pub triggers: &'static [&'static str],
}

impl CommIntent {
    pub fn matches(&self, transcript: &str) -> bool {
        let normalized = transcript.to_lowercase();
        self.triggers.iter().any(|t| normalized.contains(t))
    }
}

pub static COMM_INTENTS: &[CommIntent] = &[
    CommIntent {
        id: "COMMS.TANKER_REQUEST_REFUEL",
        category: CommIntentCategory::Tanker,
        key_sequence: &[8, 1, 1],
        description: "Request refueling from tanker",
        recipient_type: "tanker",
        cooldown_seconds: 30,
        triggers: &[
            "request refuel",
            "approaching for refuel",
            "need fuel",
            "tanker",
        ],
    },
    CommIntent {
        id: "COMMS.TANKER_READY_PRECONTACT",
        category: CommIntentCategory::Tanker,
        key_sequence: &[8, 1, 2],
        description: "Ready for precontact position",
        recipient_type: "tanker",
        cooldown_seconds: 10,
        triggers: &["ready precontact", "precontact", "in position"],
    },
    CommIntent {
        id: "COMMS.TANKER_REFUELING_COMPLETE",
        category: CommIntentCategory::Tanker,
        key_sequence: &[8, 1, 4],
        description: "Refueling complete, departing tanker",
        recipient_type: "tanker",
        cooldown_seconds: 10,
        triggers: &["refueling complete", "done refueling", "departing tanker"],
    },
    CommIntent {
        id: "COMMS.AWACS_DECLARE",
        category: CommIntentCategory::Awacs,
        key_sequence: &[8, 2, 1],
        description: "Request bogey dope / declare",
        recipient_type: "awacs",
        cooldown_seconds: 15,
        triggers: &["declare", "bogey dope", "say bogey"],
    },
    CommIntent {
        id: "COMMS.AWACS_PICTURE",
        category: CommIntentCategory::Awacs,
        key_sequence: &[8, 2, 2],
        description: "Request tactical picture",
        recipient_type: "awacs",
        cooldown_seconds: 20,
        triggers: &["picture", "request picture", "tactical picture"],
    },
    CommIntent {
        id: "COMMS.ATC_INBOUND",
        category: CommIntentCategory::Atc,
        key_sequence: &[8, 3, 1],
        description: "Inbound to airfield",
        recipient_type: "atc",
        cooldown_seconds: 30,
        triggers: &["inbound", "approaching", "request approach"],
    },
    CommIntent {
        id: "COMMS.ATC_REQUEST_LANDING",
        category: CommIntentCategory::Atc,
        key_sequence: &[8, 3, 2],
        description: "Request landing clearance",
        recipient_type: "atc",
        cooldown_seconds: 20,
        triggers: &["request landing", "landing clearance", "permission to land"],
    },
    CommIntent {
        id: "COMMS.MARSHAL_CHECKIN",
        category: CommIntentCategory::Carrier,
        key_sequence: &[8, 4, 1],
        description: "Check in with carrier marshal",
        recipient_type: "carrier",
        cooldown_seconds: 30,
        triggers: &["marshal", "checking in", "check in"],
    },
    CommIntent {
        id: "COMMS.BALL_CALL",
        category: CommIntentCategory::Carrier,
        key_sequence: &[8, 4, 4],
        description: "Call the ball on final approach",
        recipient_type: "carrier",
        cooldown_seconds: 10,
        triggers: &["ball", "call the ball", "tomcat ball"],
    },
    CommIntent {
        id: "COMMS.WINGMAN_ATTACK",
        category: CommIntentCategory::Wingman,
        key_sequence: &[1, 1],
        description: "Wingman attack my target",
        recipient_type: "wingman",
        cooldown_seconds: 5,
        triggers: &["attack my target", "weapons free", "engage"],
    },
    CommIntent {
        id: "COMMS.WINGMAN_COVER",
        category: CommIntentCategory::Wingman,
        key_sequence: &[1, 2],
        description: "Wingman cover me",
        recipient_type: "wingman",
        cooldown_seconds: 5,
        triggers: &["cover me", "cover my six", "got my back"],
    },
    CommIntent {
        id: "COMMS.WINGMAN_REJOIN",
        category: CommIntentCategory::Wingman,
        key_sequence: &[1, 3],
        description: "Wingman rejoin formation",
        recipient_type: "wingman",
        cooldown_seconds: 5,
        triggers: &["rejoin", "form up", "join up"],
    },
    CommIntent {
        id: "COMMS.GROUND_POWER_ON",
        category: CommIntentCategory::Ground,
        key_sequence: &[0],
        description: "Request ground crew connect external power",
        recipient_type: "ground_crew",
        cooldown_seconds: 10,
        triggers: &["ground power on", "connect power", "external power"],
    },
    CommIntent {
        id: "COMMS.GROUND_POWER_OFF",
        category: CommIntentCategory::Ground,
        key_sequence: &[0],
        description: "Request ground crew disconnect external power",
        recipient_type: "ground_crew",
        cooldown_seconds: 10,
        triggers: &["ground power off", "disconnect power", "remove power"],
    },
    CommIntent {
        id: "COMMS.GROUND_CHOCKS_PLACE",
        category: CommIntentCategory::Ground,
        key_sequence: &[0],
        description: "Request ground crew place wheel chocks",
        recipient_type: "ground_crew",
        cooldown_seconds: 10,
        triggers: &["place chocks", "wheel chocks", "chock wheels"],
    },
    CommIntent {
        id: "COMMS.GROUND_CHOCKS_REMOVE",
        category: CommIntentCategory::Ground,
        key_sequence: &[0],
        description: "Request ground crew remove wheel chocks",
        recipient_type: "ground_crew",
        cooldown_seconds: 10,
        triggers: &["remove chocks", "pull chocks", "unchock"],
    },
    CommIntent {
        id: "COMMS.GROUND_CANOPY_OPEN",
        category: CommIntentCategory::Ground,
        key_sequence: &[0],
        description: "Request ground crew open canopy",
        recipient_type: "ground_crew",
        cooldown_seconds: 10,
        triggers: &["open canopy", "canopy open"],
    },
    CommIntent {
        id: "COMMS.GROUND_CANOPY_CLOSE",
        category: CommIntentCategory::Ground,
        key_sequence: &[0],
        description: "Request ground crew close canopy",
        recipient_type: "ground_crew",
        cooldown_seconds: 10,
        triggers: &["close canopy", "canopy close"],
    },
    CommIntent {
        id: "COMMS.GROUND_AIR_CONNECT",
        category: CommIntentCategory::Ground,
        key_sequence: &[0],
        description: "Request ground crew connect air supply",
        recipient_type: "ground_crew",
        cooldown_seconds: 10,
        triggers: &["connect air", "air supply on"],
    },
    CommIntent {
        id: "COMMS.GROUND_AIR_DISCONNECT",
        category: CommIntentCategory::Ground,
        key_sequence: &[0],
        description: "Request ground crew disconnect air supply",
        recipient_type: "ground_crew",
        cooldown_seconds: 10,
        triggers: &["disconnect air", "air supply off"],
    },
    CommIntent {
        id: "COMMS.GROUND_REPAIR",
        category: CommIntentCategory::Ground,
        key_sequence: &[0],
        description: "Request ground crew repair aircraft",
        recipient_type: "ground_crew",
        cooldown_seconds: 10,
        triggers: &["request repair", "repair aircraft"],
    },
    CommIntent {
        id: "COMMS.GROUND_REARM",
        category: CommIntentCategory::Ground,
        key_sequence: &[0],
        description: "Request ground crew rearm aircraft",
        recipient_type: "ground_crew",
        cooldown_seconds: 10,
        triggers: &["request rearming", "rearm", "reload weapons"],
    },
    CommIntent {
        id: "COMMS.GROUND_SALUTE",
        category: CommIntentCategory::Ground,
        key_sequence: &[0],
        description: "Request ground crew salute",
        recipient_type: "ground_crew",
        cooldown_seconds: 10,
        triggers: &["crew salute", "salute"],
    },
    CommIntent {
        id: "COMMS.GROUND_CAT_LAUNCH",
        category: CommIntentCategory::Ground,
        key_sequence: &[0],
        description: "Request catapult launch",
        recipient_type: "ground_crew",
        cooldown_seconds: 10,
        triggers: &["cat launch", "catapult launch", "request launch"],
    },
];

pub fn find_comm_intent(transcript: &str) -> Option<&'static CommIntent> {
    COMM_INTENTS
        .iter()
        .find(|intent| intent.matches(transcript))
}

pub fn build_intent_map() -> HashMap<&'static str, &'static CommIntent> {
    COMM_INTENTS.iter().map(|i| (i.id, i)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_tanker_intent() {
        let intent = find_comm_intent("Texaco, Sniper 3, approaching for refuel").unwrap();
        assert_eq!(intent.id, "COMMS.TANKER_REQUEST_REFUEL");
        assert_eq!(intent.key_sequence, &[8, 1, 1]);
    }

    #[test]
    fn find_ball_call_intent() {
        let intent = find_comm_intent("Tomcat ball, 3.2").unwrap();
        assert_eq!(intent.id, "COMMS.BALL_CALL");
    }

    #[test]
    fn find_awacs_intent() {
        let intent = find_comm_intent("Darkstar, Sniper 3, picture").unwrap();
        assert_eq!(intent.id, "COMMS.AWACS_PICTURE");
    }

    #[test]
    fn no_match_returns_none() {
        let intent = find_comm_intent("Hello world");
        assert!(intent.is_none());
    }
}
