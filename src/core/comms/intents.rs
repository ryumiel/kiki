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
        id: "COMMS.ATC_REQUEST_ENGINES_LAUNCH",
        category: CommIntentCategory::Atc,
        key_sequence: &[8, 3, 3],
        description: "Request engine start clearance",
        recipient_type: "atc",
        cooldown_seconds: 30,
        triggers: &["request engine start", "engines launch", "start engines"],
    },
    CommIntent {
        id: "COMMS.ATC_REQUEST_TAXI_TO_RUNWAY",
        category: CommIntentCategory::Atc,
        key_sequence: &[8, 3, 4],
        description: "Request taxi to runway",
        recipient_type: "atc",
        cooldown_seconds: 20,
        triggers: &["taxi to runway", "request taxi runway"],
    },
    CommIntent {
        id: "COMMS.ATC_REQUEST_TAKEOFF",
        category: CommIntentCategory::Atc,
        key_sequence: &[8, 3, 5],
        description: "Request takeoff clearance",
        recipient_type: "atc",
        cooldown_seconds: 20,
        triggers: &[
            "request takeoff",
            "takeoff clearance",
            "ready for departure",
        ],
    },
    CommIntent {
        id: "COMMS.ATC_ABORT_TAKEOFF",
        category: CommIntentCategory::Atc,
        key_sequence: &[8, 3, 6],
        description: "Abort takeoff",
        recipient_type: "atc",
        cooldown_seconds: 10,
        triggers: &["abort takeoff", "aborting takeoff"],
    },
    CommIntent {
        id: "COMMS.ATC_REQUEST_AZIMUTH",
        category: CommIntentCategory::Atc,
        key_sequence: &[8, 3, 7],
        description: "Request azimuth to airfield",
        recipient_type: "atc",
        cooldown_seconds: 15,
        triggers: &["request azimuth", "azimuth", "heading to field"],
    },
    CommIntent {
        id: "COMMS.ATC_ABORT_INBOUND",
        category: CommIntentCategory::Atc,
        key_sequence: &[8, 3, 8],
        description: "Abort inbound approach",
        recipient_type: "atc",
        cooldown_seconds: 10,
        triggers: &["abort inbound", "aborting approach"],
    },
    CommIntent {
        id: "COMMS.ATC_REQUEST_TAXI_FOR_TAKEOFF",
        category: CommIntentCategory::Atc,
        key_sequence: &[8, 3, 9],
        description: "Request taxi for takeoff",
        recipient_type: "atc",
        cooldown_seconds: 20,
        triggers: &["taxi for takeoff", "request taxi takeoff"],
    },
    CommIntent {
        id: "COMMS.ATC_REQUEST_TAXI_TO_PARKING",
        category: CommIntentCategory::Atc,
        key_sequence: &[8, 3, 10],
        description: "Request taxi to parking",
        recipient_type: "atc",
        cooldown_seconds: 20,
        triggers: &["taxi to parking", "request taxi parking"],
    },
    CommIntent {
        id: "COMMS.ATC_TOWER_REQUEST_TAKEOFF",
        category: CommIntentCategory::Atc,
        key_sequence: &[8, 3, 11],
        description: "Tower request takeoff clearance",
        recipient_type: "atc",
        cooldown_seconds: 20,
        triggers: &["tower request takeoff", "ready for takeoff tower"],
    },
    CommIntent {
        id: "COMMS.ATC_INBOUND_STRAIGHT",
        category: CommIntentCategory::Atc,
        key_sequence: &[8, 3, 12],
        description: "Inbound straight-in approach",
        recipient_type: "atc",
        cooldown_seconds: 30,
        triggers: &["inbound straight", "straight in approach"],
    },
    CommIntent {
        id: "COMMS.ATC_APPROACH_OVERHEAD",
        category: CommIntentCategory::Atc,
        key_sequence: &[8, 3, 13],
        description: "Request overhead approach",
        recipient_type: "atc",
        cooldown_seconds: 30,
        triggers: &["overhead approach", "overhead break"],
    },
    CommIntent {
        id: "COMMS.ATC_APPROACH_STRAIGHT",
        category: CommIntentCategory::Atc,
        key_sequence: &[8, 3, 14],
        description: "Request straight-in approach",
        recipient_type: "atc",
        cooldown_seconds: 30,
        triggers: &["straight approach", "straight in"],
    },
    CommIntent {
        id: "COMMS.ATC_APPROACH_INSTRUMENT",
        category: CommIntentCategory::Atc,
        key_sequence: &[8, 3, 15],
        description: "Request instrument approach",
        recipient_type: "atc",
        cooldown_seconds: 30,
        triggers: &["instrument approach", "ils approach", "tacan approach"],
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
        id: "COMMS.CARRIER_CONFIRM_LANDING",
        category: CommIntentCategory::Carrier,
        key_sequence: &[8, 4, 5],
        description: "Confirm landing on carrier",
        recipient_type: "carrier",
        cooldown_seconds: 10,
        triggers: &["confirm landing", "landing confirmed"],
    },
    CommIntent {
        id: "COMMS.CARRIER_REQUEST_LAUNCH",
        category: CommIntentCategory::Carrier,
        key_sequence: &[8, 4, 6],
        description: "Request carrier launch",
        recipient_type: "carrier",
        cooldown_seconds: 20,
        triggers: &["request launch", "ready for launch"],
    },
    CommIntent {
        id: "COMMS.CARRIER_REQUEST_INBOUND",
        category: CommIntentCategory::Carrier,
        key_sequence: &[8, 4, 7],
        description: "Request inbound to carrier",
        recipient_type: "carrier",
        cooldown_seconds: 30,
        triggers: &["request inbound carrier", "inbound carrier"],
    },
    CommIntent {
        id: "COMMS.CARRIER_DECLARE_EMERGENCY",
        category: CommIntentCategory::Carrier,
        key_sequence: &[8, 4, 8],
        description: "Declare emergency to carrier",
        recipient_type: "carrier",
        cooldown_seconds: 60,
        triggers: &["declare emergency", "emergency"],
    },
    CommIntent {
        id: "COMMS.CARRIER_FUEL_STATE",
        category: CommIntentCategory::Carrier,
        key_sequence: &[8, 4, 9],
        description: "Report fuel state to carrier",
        recipient_type: "carrier",
        cooldown_seconds: 15,
        triggers: &["fuel state", "report fuel"],
    },
    CommIntent {
        id: "COMMS.CARRIER_REQUEST_MARSHALL",
        category: CommIntentCategory::Carrier,
        key_sequence: &[8, 4, 10],
        description: "Request marshall instructions",
        recipient_type: "carrier",
        cooldown_seconds: 30,
        triggers: &["request marshall", "marshall instructions"],
    },
    CommIntent {
        id: "COMMS.CARRIER_MARSHALL_AT_ANGELS",
        category: CommIntentCategory::Carrier,
        key_sequence: &[8, 4, 11],
        description: "Report marshall at angels",
        recipient_type: "carrier",
        cooldown_seconds: 20,
        triggers: &["marshall at angels", "at angels"],
    },
    CommIntent {
        id: "COMMS.CARRIER_COMMENCING",
        category: CommIntentCategory::Carrier,
        key_sequence: &[8, 4, 12],
        description: "Commencing carrier approach",
        recipient_type: "carrier",
        cooldown_seconds: 20,
        triggers: &["commencing", "commencing approach"],
    },
    CommIntent {
        id: "COMMS.CARRIER_PLATFORM",
        category: CommIntentCategory::Carrier,
        key_sequence: &[8, 4, 13],
        description: "Report platform",
        recipient_type: "carrier",
        cooldown_seconds: 15,
        triggers: &["platform", "at the platform"],
    },
    CommIntent {
        id: "COMMS.CARRIER_CLARA_BALL",
        category: CommIntentCategory::Carrier,
        key_sequence: &[8, 4, 14],
        description: "Clara ball call (no visual)",
        recipient_type: "carrier",
        cooldown_seconds: 10,
        triggers: &["clara", "clara ball"],
    },
    CommIntent {
        id: "COMMS.CARRIER_WAVEOFF",
        category: CommIntentCategory::Carrier,
        key_sequence: &[8, 4, 15],
        description: "Acknowledge waveoff",
        recipient_type: "carrier",
        cooldown_seconds: 10,
        triggers: &["waveoff", "wave off"],
    },
    CommIntent {
        id: "COMMS.CARRIER_BOLTER",
        category: CommIntentCategory::Carrier,
        key_sequence: &[8, 4, 16],
        description: "Report bolter",
        recipient_type: "carrier",
        cooldown_seconds: 10,
        triggers: &["bolter", "bolter bolter"],
    },
    CommIntent {
        id: "COMMS.CARRIER_REQUEST_TAXI_TO_CAT",
        category: CommIntentCategory::Carrier,
        key_sequence: &[8, 4, 17],
        description: "Request taxi to catapult",
        recipient_type: "carrier",
        cooldown_seconds: 20,
        triggers: &["taxi to cat", "request taxi catapult"],
    },
    CommIntent {
        id: "COMMS.CARRIER_REQUEST_TAKEOFF",
        category: CommIntentCategory::Carrier,
        key_sequence: &[8, 4, 18],
        description: "Request carrier takeoff",
        recipient_type: "carrier",
        cooldown_seconds: 20,
        triggers: &["request takeoff carrier", "ready for cat"],
    },
    CommIntent {
        id: "COMMS.CARRIER_ABORT_TAKEOFF",
        category: CommIntentCategory::Carrier,
        key_sequence: &[8, 4, 19],
        description: "Abort carrier takeoff",
        recipient_type: "carrier",
        cooldown_seconds: 10,
        triggers: &["abort takeoff carrier", "aborting cat"],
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

pub fn find_comm_intent_by_id(id: &str) -> Option<&'static CommIntent> {
    COMM_INTENTS.iter().find(|intent| intent.id == id)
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
