use crate::core::comms::CommIntentCategory;
use crate::core::intents::IntentCatalog;
use crate::vaicom::client::VaicomClient;
use crate::vaicom::radio::VaicomRadioState;
use crate::vaicom::recipients::RecipientRegistry;
use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum CommResult {
    Executed,
    Blocked {
        reason: String,
        suggestions: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum CommError {
    RecipientNotFound {
        callsign: String,
        suggestions: Vec<String>,
    },
    FrequencyMismatch {
        required_freq: f64,
        current_freqs: Vec<f64>,
    },
    UnknownIntent {
        intent_id: String,
    },
    VaicomError(String),
}

impl fmt::Display for CommError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CommError::RecipientNotFound {
                callsign,
                suggestions,
            } => {
                if suggestions.is_empty() {
                    write!(f, "Recipient '{}' not found", callsign)
                } else {
                    write!(
                        f,
                        "Recipient '{}' not found. Did you mean: {}?",
                        callsign,
                        suggestions.join(", ")
                    )
                }
            }
            CommError::FrequencyMismatch {
                required_freq,
                current_freqs,
            } => {
                write!(
                    f,
                    "Frequency mismatch: required {} MHz, tuned to {:?}",
                    required_freq, current_freqs
                )
            }
            CommError::UnknownIntent { intent_id } => {
                write!(f, "Unknown intent: {}", intent_id)
            }
            CommError::VaicomError(msg) => {
                write!(f, "VAICOM error: {}", msg)
            }
        }
    }
}

impl std::error::Error for CommError {}

pub static INTENT_TO_VAICOM: &[(&str, &str, u32)] = &[
    ("COMMS.TANKER_REQUEST_REFUEL", "wMsgLeaderRefueling", 4125),
    (
        "COMMS.TANKER_READY_PRECONTACT",
        "wMsgLeaderRefuelingReadyPre",
        4127,
    ),
    (
        "COMMS.TANKER_REFUELING_COMPLETE",
        "wMsgLeaderRefuelingDone",
        4128,
    ),
    ("COMMS.AWACS_DECLARE", "wMsgLeaderDeclareBogey", 4121),
    ("COMMS.AWACS_PICTURE", "wMsgLeaderRequestPicture", 4122),
    ("COMMS.ATC_INBOUND", "wMsgLeaderInbound", 4105),
    (
        "COMMS.ATC_REQUEST_LANDING",
        "wMsgLeaderRequestLanding",
        4107,
    ),
    (
        "COMMS.ATC_REQUEST_ENGINES_LAUNCH",
        "wMsgLeaderRequestEnginesLaunch",
        4099,
    ),
    (
        "COMMS.ATC_REQUEST_TAXI_TO_RUNWAY",
        "wMsgLeaderRequestTaxiToRunway",
        4101,
    ),
    (
        "COMMS.ATC_REQUEST_TAKEOFF",
        "wMsgLeaderRequestTakeOff",
        4102,
    ),
    ("COMMS.ATC_ABORT_TAKEOFF", "wMsgLeaderAbortTakeoff", 4103),
    (
        "COMMS.ATC_REQUEST_AZIMUTH",
        "wMsgLeaderRequestAzimuth",
        4104,
    ),
    ("COMMS.ATC_ABORT_INBOUND", "wMsgLeaderAbortInbound", 4106),
    (
        "COMMS.ATC_REQUEST_TAXI_FOR_TAKEOFF",
        "wMsgLeaderRequestTaxiForTakeoff",
        4108,
    ),
    (
        "COMMS.ATC_REQUEST_TAXI_TO_PARKING",
        "wMsgLeaderRequestTaxiToParking",
        4109,
    ),
    (
        "COMMS.ATC_TOWER_REQUEST_TAKEOFF",
        "wMsgLeaderTowerRequestTakeOff",
        4110,
    ),
    (
        "COMMS.ATC_INBOUND_STRAIGHT",
        "wMsgLeaderInboundStraight",
        4111,
    ),
    (
        "COMMS.ATC_APPROACH_OVERHEAD",
        "wMsgLeaderApproachOverhead",
        4112,
    ),
    (
        "COMMS.ATC_APPROACH_STRAIGHT",
        "wMsgLeaderApproachStraight",
        4113,
    ),
    (
        "COMMS.ATC_APPROACH_INSTRUMENT",
        "wMsgLeaderApproachInstrument",
        4114,
    ),
    ("COMMS.MARSHAL_CHECKIN", "wMsgATCMarshallCheckIn", 4188),
    ("COMMS.BALL_CALL", "wMsgATCLSOBallCall", 4198),
    (
        "COMMS.CARRIER_CONFIRM_LANDING",
        "wMsgLeaderConfirmLandingOnCarrier",
        4189,
    ),
    (
        "COMMS.CARRIER_REQUEST_LAUNCH",
        "wMsgLeaderRequestLaunchCarrier",
        4190,
    ),
    (
        "COMMS.CARRIER_REQUEST_INBOUND",
        "wMsgLeaderRequestInboundCarrier",
        4191,
    ),
    (
        "COMMS.CARRIER_DECLARE_EMERGENCY",
        "wMsgLeaderDeclareEmergencyCarrier",
        4192,
    ),
    (
        "COMMS.CARRIER_FUEL_STATE",
        "wMsgLeaderFuelStateCarrier",
        4193,
    ),
    (
        "COMMS.CARRIER_REQUEST_MARSHALL",
        "wMsgLeaderRequestMarshallCarrier",
        4194,
    ),
    (
        "COMMS.CARRIER_MARSHALL_AT_ANGELS",
        "wMsgLeaderMarshallAtAngelsCarrier",
        4195,
    ),
    (
        "COMMS.CARRIER_COMMENCING",
        "wMsgLeaderCommencingCarrier",
        4196,
    ),
    ("COMMS.CARRIER_PLATFORM", "wMsgLeaderPlatformCarrier", 4197),
    ("COMMS.CARRIER_CLARA_BALL", "wMsgLeaderClaraBall", 4199),
    ("COMMS.CARRIER_WAVEOFF", "wMsgLeaderWaveoffCarrier", 4200),
    ("COMMS.CARRIER_BOLTER", "wMsgLeaderBolterCarrier", 4201),
    (
        "COMMS.CARRIER_REQUEST_TAXI_TO_CAT",
        "wMsgLeaderRequestTaxiToCatCarrier",
        4202,
    ),
    (
        "COMMS.CARRIER_REQUEST_TAKEOFF",
        "wMsgLeaderRequestTakeoffCarrier",
        4203,
    ),
    (
        "COMMS.CARRIER_ABORT_TAKEOFF",
        "wMsgLeaderAbortTakeoffCarrier",
        4204,
    ),
    ("COMMS.WINGMAN_ATTACK", "wMsgLeaderEngageMyTarget", 4003),
    ("COMMS.WINGMAN_COVER", "wMsgLeaderCoverMe", 4020),
    ("COMMS.WINGMAN_REJOIN", "wMsgLeaderRejoin", 4039),
    (
        "COMMS.GROUND_POWER_ON",
        "wMsgLeaderGroundToggleElecPower",
        4174,
    ),
    (
        "COMMS.GROUND_POWER_OFF",
        "wMsgLeaderGroundToggleElecPower",
        4174,
    ),
    (
        "COMMS.GROUND_CHOCKS_PLACE",
        "wMsgLeaderGroundToggleWheelChocks",
        4174,
    ),
    (
        "COMMS.GROUND_CHOCKS_REMOVE",
        "wMsgLeaderGroundToggleWheelChocks",
        4174,
    ),
    (
        "COMMS.GROUND_CANOPY_OPEN",
        "wMsgLeaderGroundToggleCanopy",
        4174,
    ),
    (
        "COMMS.GROUND_CANOPY_CLOSE",
        "wMsgLeaderGroundToggleCanopy",
        4174,
    ),
    (
        "COMMS.GROUND_AIR_CONNECT",
        "wMsgLeaderGroundToggleAir",
        4174,
    ),
    (
        "COMMS.GROUND_AIR_DISCONNECT",
        "wMsgLeaderGroundToggleAir",
        4174,
    ),
    ("COMMS.GROUND_REPAIR", "wMsgLeaderGroundRepair", 4174),
    ("COMMS.GROUND_REARM", "wMsgLeaderRequestRearming", 4174),
    ("COMMS.GROUND_SALUTE", "wMsgLeaderGroundGestureSalut", 4174),
    (
        "COMMS.GROUND_CAT_LAUNCH",
        "wMsgLeaderGroundRequestLaunch",
        4174,
    ),
    // === ATC (expanded) ===
    ("COMMS.ATC_REQUEST_ENGINES_START", "wMsgLeaderRequestEnginesLaunch", 4099),
    ("COMMS.ATC_REQUEST_HOVER", "wMsgLeaderRequestControlHover", 4100),
    // === AWACS (expanded) ===
    ("COMMS.AWACS_REQUEST_PICTURE", "wMsgLeaderPicture", 4122),
    ("COMMS.AWACS_VECTOR_TO_BANDIT", "wMsgLeaderVectorToNearestBandit", 4118),
    ("COMMS.AWACS_VECTOR_TO_BASE", "wMsgLeaderVectorToHomeplate", 4119),
    ("COMMS.AWACS_VECTOR_TO_BULLSEYE", "wMsgLeaderVectorToBullseye", 4117),
    ("COMMS.AWACS_VECTOR_TO_TANKER", "wMsgLeaderVectorToTanker", 4120),
    // === Tanker (expanded) ===
    ("COMMS.TANKER_ABORT_REFUEL", "wMsgLeaderAbortRefueling", 4126),
    ("COMMS.TANKER_INTENT_TO_REFUEL", "wMsgLeaderIntentToRefuel", 4125),
    ("COMMS.TANKER_STOP_REFUELING", "wMsgLeaderStopRefueling", 4128),
    // === Carrier (expanded) ===
    ("COMMS.CARRIER_AIRBORNE", "wMsgLeaderAirborn", 4203),
    ("COMMS.CARRIER_APPROACH_CHECK_IN", "wMsgLeaderCheckingIn", 4194),
    ("COMMS.CARRIER_CALL_BALL", "wMsgLeaderHornetBall", 4198),
    ("COMMS.CARRIER_CLARA", "wMsgLeaderCLARA", 4199),
    ("COMMS.CARRIER_CONFIRM", "wMsgLeaderConfirm", 4189),
    ("COMMS.CARRIER_CONFIRM_REMAINING_FUEL", "wMsgLeaderConfirmRemainingFuel", 4190),
    ("COMMS.CARRIER_ESTABLISHED", "wMsgLeaderEstablished", 4192),
    ("COMMS.CARRIER_FLIGHT_KISS_OFF", "wMsgLeaderFlightKissOff", 4202),
    ("COMMS.CARRIER_INBOUND_FOR_CARRIER", "wMsgLeaderInboundCarrier", 4188),
    (
        "COMMS.CARRIER_INBOUND_MARSHALL_RESPONSE",
        "wMsgLeaderInboundMarshallRespond",
        4191,
    ),
    ("COMMS.CARRIER_OVERHEAD", "wMsgLeaderTowerOverhead", 4201),
    ("COMMS.CARRIER_PASSING_2_5_KILO", "wMsgLeaderPassing2_5Kilo", 4204),
    ("COMMS.CARRIER_REFERENCE_BALL", "wMsgLeaderBall", 4200),
    ("COMMS.CARRIER_SAY_NEEDLES", "wMsgLeaderSayNeedle", 4196),
    ("COMMS.CARRIER_SEE_YOU_AT_TEN", "wMsgLeaderSeeYouAtTen", 4197),
    // === Flight ===
    ("COMMS.FLIGHT_30LEFTGO", "wMsgLeaderTacTurnLeft30", 4073),
    ("COMMS.FLIGHT_30RIGHTGO", "wMsgLeaderTacTurnRight30", 4074),
    ("COMMS.FLIGHT_45LEFTGO", "wMsgLeaderTacTurnLeft45", 4075),
    ("COMMS.FLIGHT_45RIGHTGO", "wMsgLeaderTacTurnRight45", 4076),
    ("COMMS.FLIGHT_60LEFTGO", "wMsgLeaderTacTurnLeft60", 4077),
    ("COMMS.FLIGHT_60RIGHTGO", "wMsgLeaderTacTurnRight60", 4078),
    ("COMMS.FLIGHT_90LEFTGO", "wMsgLeaderTacTurnLeft90", 4079),
    ("COMMS.FLIGHT_90RIGHTGO", "wMsgLeaderTacTurnRight90", 4080),
    ("COMMS.FLIGHT_ANCHOR_AT_POINT", "wMsgLeaderFlyAndOrbitAtPoint", 4036),
    ("COMMS.FLIGHT_ANCHOR_AT_SPI", "wMsgLeaderFlyAndOrbitAtSPI", 4035),
    ("COMMS.FLIGHT_ANCHOR_AT_STEERPOINT", "wMsgLeaderFlyAndOrbitAtSteerPoint", 4034),
    ("COMMS.FLIGHT_ANCHOR_HERE", "wMsgLeaderAnchorHere", 4033),
    ("COMMS.FLIGHT_BREAK_HIGH", "wMsgLeaderBreakHigh", 4028),
    ("COMMS.FLIGHT_BREAK_LEFT", "wMsgLeaderBreakLeft", 4027),
    ("COMMS.FLIGHT_BREAK_LOW", "wMsgLeaderBreakLow", 4029),
    ("COMMS.FLIGHT_BREAK_RIGHT", "wMsgLeaderBreakRight", 4026),
    ("COMMS.FLIGHT_CLEAR_LEFT", "wMsgLeaderClearLeft", 4031),
    ("COMMS.FLIGHT_CLEAR_RIGHT", "wMsgLeaderClearRight", 4030),
    ("COMMS.FLIGHT_CLOSEUP", "wMsgLeaderCloseUp", 4094),
    ("COMMS.FLIGHT_CLOSE_FORMATION", "wMsgLeaderCloseFormation", 4060),
    ("COMMS.FLIGHT_CLOSE_GROUP_FORMATION", "wMsgLeaderCloseGroupFormation", 4062),
    ("COMMS.FLIGHT_COMPLETE_AND_REJOIN", "wMsgLeaderFulfilTheTaskAndJoinUp", 4016),
    (
        "COMMS.FLIGHT_COMPLETE_AND_RTB",
        "wMsgLeaderFulfilTheTaskAndReturnToBase",
        4017,
    ),
    ("COMMS.FLIGHT_COVER_ME", "wMsgLeaderCoverMe", 4020),
    ("COMMS.FLIGHT_DATALINK_TARGETS_BY_TYPE", "wMsgLeaderEngageDlinkTargetsByType", 4015),
    ("COMMS.FLIGHT_DATALINK_TARGET_BY_TYPE", "wMsgLeaderEngageDlinkTargetByType", 4014),
    ("COMMS.FLIGHT_ECM_OFF", "wMsgLeaderDisturberOff", 4046),
    ("COMMS.FLIGHT_ECM_ON", "wMsgLeaderDisturberOn", 4045),
    ("COMMS.FLIGHT_ENGAGE_AIR_DEFENSES", "wMsgLeaderEngageAirDefenses", 4008),
    ("COMMS.FLIGHT_ENGAGE_ARMOR", "wMsgLeaderEngageArmor", 4006),
    ("COMMS.FLIGHT_ENGAGE_ARTILLERY", "wMsgLeaderEngageArtillery", 4007),
    ("COMMS.FLIGHT_ENGAGE_BANDITS", "wMsgLeaderEngageBandits", 4004),
    ("COMMS.FLIGHT_ENGAGE_DATALINK_TARGET", "wMsgLeaderEngageDlinkTarget", 4012),
    ("COMMS.FLIGHT_ENGAGE_DATALINK_TARGETS", "wMsgLeaderEngageDlinkTargets", 4013),
    ("COMMS.FLIGHT_ENGAGE_GROUND_TARGETS", "wMsgLeaderEngageGroundTargets", 4005),
    ("COMMS.FLIGHT_ENGAGE_INFANTRY", "wMsgLeaderEngageInfantry", 4010),
    ("COMMS.FLIGHT_ENGAGE_MY_ENEMY", "wMsgLeaderMyEnemyAttack", 4019),
    ("COMMS.FLIGHT_ENGAGE_MY_TARGET", "wMsgLeaderEngageMyTarget", 4003),
    ("COMMS.FLIGHT_ENGAGE_SHIPS", "wMsgLeaderEngageNavalTargets", 4011),
    ("COMMS.FLIGHT_ENGAGE_UTILITY_VEHICLES", "wMsgLeaderEngageUtilityVehicles", 4009),
    ("COMMS.FLIGHT_FENCE_IN", "wMsgLeaderFenceIn", 4050),
    ("COMMS.FLIGHT_FENCE_OUT", "wMsgLeaderFenceOut", 4051),
    ("COMMS.FLIGHT_FLY_ROUTE", "wMsgLeaderFlyRoute", 4040),
    ("COMMS.FLIGHT_FLY_TO_TANKER", "wMsgLeaderGoRefueling", 4038),
    ("COMMS.FLIGHT_GO_ECHELON_LEFT", "wMsgLeaderEchelonLeft", 4057),
    ("COMMS.FLIGHT_GO_ECHELON_RIGHT", "wMsgLeaderEchelonRight", 4056),
    ("COMMS.FLIGHT_GO_FINGER_FOUR", "wMsgLeaderFingerFour", 4058),
    ("COMMS.FLIGHT_GO_LINE_ABREAST", "wMsgLeaderLineAbreast", 4053),
    ("COMMS.FLIGHT_GO_SPREAD_FOUR", "wMsgLeaderSpreadFour", 4059),
    ("COMMS.FLIGHT_GO_TRAIL", "wMsgLeaderGoTrail", 4054),
    ("COMMS.FLIGHT_GO_WEDGE", "wMsgLeaderWedge", 4055),
    ("COMMS.FLIGHT_HEADINGE", "wMsgLeaderHeading090", 4087),
    ("COMMS.FLIGHT_HEADINGN", "wMsgLeaderHeading000", 4085),
    ("COMMS.FLIGHT_HEADINGNE", "wMsgLeaderHeading045", 4086),
    ("COMMS.FLIGHT_HEADINGNW", "wMsgLeaderHeading315", 4092),
    ("COMMS.FLIGHT_HEADINGS", "wMsgLeaderHeading180", 4089),
    ("COMMS.FLIGHT_HEADINGSE", "wMsgLeaderHeading135", 4088),
    ("COMMS.FLIGHT_HEADINGSW", "wMsgLeaderHeading225", 4090),
    ("COMMS.FLIGHT_HEADINGW", "wMsgLeaderHeading270", 4091),
    ("COMMS.FLIGHT_HELO_GO_COMBAT", "wMsgLeaderHelGoCombat", 4072),
    ("COMMS.FLIGHT_HELO_GO_CRUISE", "wMsgLeaderHelGoCruise", 4071),
    ("COMMS.FLIGHT_HELO_GO_ECHELON", "wMsgLeaderHelGoEchelon", 4064),
    ("COMMS.FLIGHT_HELO_GO_HEAVY", "wMsgLeaderHelGoHeavy", 4063),
    ("COMMS.FLIGHT_HELO_GO_LEFT", "wMsgLeaderHelGoLeft", 4068),
    ("COMMS.FLIGHT_HELO_GO_OVERWATCH", "wMsgLeaderHelGoOverwatch", 4067),
    ("COMMS.FLIGHT_HELO_GO_RIGHT", "wMsgLeaderHelGoRight", 4069),
    ("COMMS.FLIGHT_HELO_GO_SPREAD", "wMsgLeaderHelGoSpread", 4065),
    ("COMMS.FLIGHT_HELO_GO_TIGHT", "wMsgLeaderHelGoTight", 4070),
    ("COMMS.FLIGHT_HELO_GO_TRAIL", "wMsgLeaderHelGoTrail", 4066),
    ("COMMS.FLIGHT_JETTISON_WEAPONS", "wMsgLeaderJettisonWeapons", 4049),
    ("COMMS.FLIGHT_JOIN_UP", "wMsgLeaderJoinUp", 4039),
    ("COMMS.FLIGHT_MAKE_RECON_10_MILES", "wMsgLeaderMakeRecon", 4041),
    ("COMMS.FLIGHT_MAKE_RECON_1_MILE", "wMsgLeaderMakeRecon", 4041),
    ("COMMS.FLIGHT_MAKE_RECON_2_MILES", "wMsgLeaderMakeRecon", 4041),
    ("COMMS.FLIGHT_MAKE_RECON_3_MILES", "wMsgLeaderMakeRecon", 4041),
    ("COMMS.FLIGHT_MAKE_RECON_5_MILES", "wMsgLeaderMakeRecon", 4041),
    ("COMMS.FLIGHT_MAKE_RECON_8_MILES", "wMsgLeaderMakeRecon", 4041),
    ("COMMS.FLIGHT_MAKE_RECON_AT_POINT", "wMsgLeaderMakeReconAtPoint", 4042),
    ("COMMS.FLIGHT_OPEN_FORMATION", "wMsgLeaderOpenFormation", 4061),
    ("COMMS.FLIGHT_OUT", "wMsgLeaderOut", 4052),
    ("COMMS.FLIGHT_PINCER_HIGH", "wMsgLeaderPincerHigh", 4024),
    ("COMMS.FLIGHT_PINCER_LEFT", "wMsgLeaderPincerLeft", 4023),
    ("COMMS.FLIGHT_PINCER_LOW", "wMsgLeaderPincerLow", 4025),
    ("COMMS.FLIGHT_PINCER_RIGHT", "wMsgLeaderPincerRight", 4022),
    ("COMMS.FLIGHT_PUMP", "wMsgLeaderPump", 4032),
    ("COMMS.FLIGHT_RADAR_OFF", "wMsgLeaderRadarOff", 4044),
    ("COMMS.FLIGHT_RADAR_ON", "wMsgLeaderRadarOn", 4043),
    ("COMMS.FLIGHT_RADIO_CHECK", "wMsgLeaderFlightCheckIn", 4021),
    ("COMMS.FLIGHT_RAY_TARGET", "wMsgLeaderRayTarget", 4018),
    ("COMMS.FLIGHT_RETURN_TO_BASE", "wMsgLeaderReturnToBase", 4037),
    ("COMMS.FLIGHT_ROTATEGO", "wMsgLeaderTacTurnRotate180", 4083),
    ("COMMS.FLIGHT_SHACKLEGO", "wMsgLeaderTacTurnShackle", 4084),
    ("COMMS.FLIGHT_SMOKE_OFF", "wMsgLeaderSmokeOff", 4048),
    ("COMMS.FLIGHT_SMOKE_ON", "wMsgLeaderSmokeOn", 4047),
    ("COMMS.FLIGHT_TURNABOUTLEFTGO", "wMsgLeaderTacTurnLeft180", 4081),
    ("COMMS.FLIGHT_TURNABOUTRIGHTGO", "wMsgLeaderTacTurnRight180", 4082),
    ("COMMS.FLIGHT_WIDEN", "wMsgLeaderWiden", 4093),
    // === Crew (expanded) ===
    ("COMMS.CREW_APPLY_AIR", "wMsgLeaderGroundApplyAir", 4179),
    ("COMMS.CREW_CANOPY_CLOSE", "wMsgLeaderGroundToggleCanopy", 4177),
    ("COMMS.CREW_CANOPY_OPEN", "wMsgLeaderGroundToggleCanopy", 4177),
    ("COMMS.CREW_CONNECT_AIR_SUPPLY", "wMsgLeaderGroundToggleAir", 4178),
    ("COMMS.CREW_DISCONNECT_AIR_SUPPLY", "wMsgLeaderGroundToggleAir", 4178),
    ("COMMS.CREW_GROUND_POWER_OFF", "wMsgLeaderGroundToggleElecPower", 4174),
    ("COMMS.CREW_GROUND_POWER_ON", "wMsgLeaderGroundToggleElecPower", 4174),
    ("COMMS.CREW_REQUEST_CANNON_RELOAD", "wMsgLeaderRequestCannonReloading", 4172),
    ("COMMS.CREW_REQUEST_CATAPULT_LAUNCH", "wMsgLeaderGroundRequestLaunch", 4182),
    ("COMMS.CREW_REQUEST_REARMING", "wMsgLeaderRequestRearming", 4173),
    ("COMMS.CREW_REQUEST_REFUELING", "wMsgLeaderRequestRefueling", 4171),
    ("COMMS.CREW_REQUEST_REPAIR", "wMsgLeaderGroundRepair", 4180),
    ("COMMS.CREW_SALUTE", "wMsgLeaderGroundGestureSalut", 4181),
    ("COMMS.CREW_WHEELCHOCKS_PLACE", "wMsgLeaderGroundToggleWheelChocks", 4175),
    ("COMMS.CREW_WHEELCHOCKS_REMOVE", "wMsgLeaderGroundToggleWheelChocks", 4175),
    // === JTAC ===
    ("COMMS.JTAC_ADVISE_READY_FOR_BDA", "wMsgLeaderAdviseWhenReadyToCopyBDA", 4146),
    ("COMMS.JTAC_ATTACK_COMPLETE", "wMsgLeader_ATTACK_COMPLETE", 4145),
    ("COMMS.JTAC_BDA", "wMsgLeaderBDA", 4166),
    ("COMMS.JTAC_BOMBS_AWAY", "wMsgLeaderBombsAway", 4163),
    ("COMMS.JTAC_CHECK_IN", "wMsgLeaderCheckIn", 4131),
    ("COMMS.JTAC_CHECK_IN_10_MINUTES", "wMsgLeaderCheckIn", 4131),
    ("COMMS.JTAC_CHECK_IN_15_MINUTES", "wMsgLeaderCheckIn", 4131),
    ("COMMS.JTAC_CHECK_IN_20_MINUTES", "wMsgLeaderCheckIn", 4131),
    ("COMMS.JTAC_CHECK_IN_25_MINUTES", "wMsgLeaderCheckIn", 4131),
    ("COMMS.JTAC_CHECK_IN_30_MINUTES", "wMsgLeaderCheckIn", 4131),
    ("COMMS.JTAC_CHECK_IN_35_MINUTES", "wMsgLeaderCheckIn", 4131),
    ("COMMS.JTAC_CHECK_IN_40_MINUTES", "wMsgLeaderCheckIn", 4131),
    ("COMMS.JTAC_CHECK_IN_45_MINUTES", "wMsgLeaderCheckIn", 4131),
    ("COMMS.JTAC_CHECK_IN_50_MINUTES", "wMsgLeaderCheckIn", 4131),
    ("COMMS.JTAC_CHECK_IN_55_MINUTES", "wMsgLeaderCheckIn", 4131),
    ("COMMS.JTAC_CHECK_IN_5_MINUTES", "wMsgLeaderCheckIn", 4131),
    ("COMMS.JTAC_CHECK_IN_60_MINUTES", "wMsgLeaderCheckIn", 4131),
    ("COMMS.JTAC_CHECK_OUT", "wMsgLeaderCheckOut", 4132),
    ("COMMS.JTAC_CONTACT", "wMsgLeaderContact", 4147),
    ("COMMS.JTAC_CONTACT_SPARKLE", "wMsgLeader_CONTACT_SPARKLE", 4155),
    ("COMMS.JTAC_CONTACT_THE_MARK", "wMsgLeader_CONTACT_the_mark", 4149),
    ("COMMS.JTAC_GUNS_GUNS_GUNS", "wMsgLeaderGuns", 4162),
    ("COMMS.JTAC_IN", "wMsgLeader_IN", 4143),
    ("COMMS.JTAC_IN_FLIGHT_REP", "wMsgLeaderINFLIGHTREP", 4167),
    ("COMMS.JTAC_IP_INBOUND", "wMsgLeader_IP_INBOUND", 4141),
    ("COMMS.JTAC_LASER_ON", "wMsgLeader_LASER_ON", 4158),
    ("COMMS.JTAC_NINE_LINE_READBACK", "wMsgLeader9LineReadback", 4135),
    ("COMMS.JTAC_NO_JOY", "wMsgLeader_NO_JOY", 4148),
    ("COMMS.JTAC_OFF", "wMsgLeader_OFF", 4144),
    ("COMMS.JTAC_ONE_MINUTE", "wMsgLeader_ONE_MINUTE", 4142),
    ("COMMS.JTAC_PULSE", "wMsgLeader_PULSE", 4152),
    ("COMMS.JTAC_READY_FOR_REMARKS", "wMsgLeaderReadyToCopyRemarks", 4134),
    ("COMMS.JTAC_READY_TO_COPY", "wMsgLeaderReadyToCopy", 4133),
    ("COMMS.JTAC_REQUEST_BDA", "wMsgLeaderRequestBDA", 4137),
    ("COMMS.JTAC_REQUEST_TASKING", "wMsgLeaderRequestTasking", 4136),
    ("COMMS.JTAC_RIFLE", "wMsgLeaderRIFLE", 4164),
    ("COMMS.JTAC_ROCKETS", "wMsgLeaderRockets", 4165),
    ("COMMS.JTAC_ROPE", "wMsgLeader_ROPE", 4154),
    ("COMMS.JTAC_SHIFT", "wMsgLeader_SHIFT", 4159),
    ("COMMS.JTAC_SNAKE", "wMsgLeader_SNAKE", 4151),
    ("COMMS.JTAC_SPARKLE", "wMsgLeader_SPARKLE", 4150),
    ("COMMS.JTAC_SPOT", "wMsgLeader_SPOT", 4160),
    ("COMMS.JTAC_STEADY", "wMsgLeader_STEADY", 4153),
    ("COMMS.JTAC_STOP", "wMsgLeader_STOP", 4156),
    ("COMMS.JTAC_TEN_SECONDS", "wMsgLeader_TEN_SECONDS", 4157),
    ("COMMS.JTAC_TERMINATE", "wMsgLeader_TERMINATE", 4161),
    ("COMMS.JTAC_UNABLE_TO_COMPLY", "wMsgLeaderUnableToComply", 4139),
    ("COMMS.JTAC_WHAT_IS_MY_TARGET", "wMsgLeaderRequestTargetDescription", 4138),
];

const GROUND_BOOL_PARAMETERS: &[(&str, bool)] = &[
    ("COMMS.GROUND_POWER_ON", true),
    ("COMMS.GROUND_POWER_OFF", false),
    ("COMMS.GROUND_CHOCKS_PLACE", true),
    ("COMMS.GROUND_CHOCKS_REMOVE", false),
    ("COMMS.GROUND_CANOPY_OPEN", true),
    ("COMMS.GROUND_CANOPY_CLOSE", false),
    ("COMMS.GROUND_AIR_CONNECT", true),
    ("COMMS.GROUND_AIR_DISCONNECT", false),
    ("COMMS.GROUND_SALUTE", true),
    ("COMMS.GROUND_CAT_LAUNCH", true),
];

/// Maps Jarvis CommIntentCategory to VAICOM reccat string
pub fn category_to_reccat(category: CommIntentCategory) -> &'static str {
    match category {
        CommIntentCategory::Tanker => "Tanker",
        CommIntentCategory::Awacs => "AWACS",
        CommIntentCategory::Atc => "ATC",
        CommIntentCategory::Carrier => "ATC",
        CommIntentCategory::Wingman => "Flight",
        CommIntentCategory::Ground => "Crew",
        CommIntentCategory::Jtac => "JTAC",
    }
}

/// Maps category string to VAICOM reccat string
fn category_str_to_reccat(category: &str) -> &'static str {
    match category {
        "tanker" => "Tanker",
        "awacs" => "AWACS",
        "atc" => "ATC",
        "carrier" => "ATC",
        "wingman" => "Flight",
        "ground" => "Crew",
        "jtac" => "JTAC",
        _ => "ATC",
    }
}

const FUZZY_THRESHOLD: f64 = 0.8;
const MAX_SUGGESTIONS: usize = 3;

pub fn find_intent_by_id(
    intent_id: &str,
) -> Result<CommIntentCategory, CommError> {
    let catalog = IntentCatalog::load_default()
        .map_err(|e| CommError::VaicomError(e))?;
    
    let entry = catalog.get_all()
        .into_iter()
        .find(|i| i.id == intent_id)
        .ok_or_else(|| CommError::UnknownIntent {
            intent_id: intent_id.to_string(),
        })?;
    
    // Parse category string to CommIntentCategory
    let category = match entry.category.as_deref().unwrap_or("atc") {
        "tanker" => CommIntentCategory::Tanker,
        "awacs" => CommIntentCategory::Awacs,
        "atc" => CommIntentCategory::Atc,
        "carrier" => CommIntentCategory::Carrier,
        "wingman" => CommIntentCategory::Wingman,
        "ground" => CommIntentCategory::Ground,
        "jtac" => CommIntentCategory::Jtac,
        _ => CommIntentCategory::Atc,
    };
    
    Ok(category)
}

pub fn find_vaicom_mapping(
    intent_id: &str,
) -> Result<(&'static str, &'static str, u32), CommError> {
    INTENT_TO_VAICOM
        .iter()
        .find(|(id, _, _)| *id == intent_id)
        .copied()
        .ok_or_else(|| CommError::UnknownIntent {
            intent_id: intent_id.to_string(),
        })
}

pub fn command_insert_and_parameters(
    intent_id: &str,
    category: CommIntentCategory,
) -> (bool, Vec<serde_json::Value>) {
    if category != CommIntentCategory::Ground {
        return (true, vec![]);
    }

    let bool_param = GROUND_BOOL_PARAMETERS
        .iter()
        .find(|(id, _)| *id == intent_id)
        .map(|(_, value)| *value);

    let parameters = match bool_param {
        Some(value) => vec![serde_json::Value::Bool(value)],
        None => vec![],
    };

    (false, parameters)
}

pub async fn execute_comm_intent(
    client: &VaicomClient,
    intent_id: &str,
    recipient_name: Option<String>,
    recipient_unit_id: Option<u64>,
    radio_state: &VaicomRadioState,
    registry: &RecipientRegistry,
) -> Result<CommResult, CommError> {
    let category = find_intent_by_id(intent_id)?;
    let mapping = find_vaicom_mapping(intent_id)?;

    let (_, dcsid, wmsg_id) = mapping;
    let reccat = category_to_reccat(category);

    if category != CommIntentCategory::Ground {
        if let Some(ref name) = recipient_name {
            let recipient = registry
                .find_exact(name)
                .or_else(|| registry.find_fuzzy(name, FUZZY_THRESHOLD).first().copied());

            match recipient {
                Some(rec) => {
                    if let Some(freq) = rec.freq {
                        if !radio_state.is_tuned_to(freq) {
                            return Ok(CommResult::Blocked {
                                reason: "FREQ_MISMATCH".to_string(),
                                suggestions: vec![],
                            });
                        }
                    }
                }
                None => {
                    let suggestions = registry.suggest_alternatives(name, MAX_SUGGESTIONS);
                    return Ok(CommResult::Blocked {
                        reason: "RECIPIENT_NOT_AVAILABLE".to_string(),
                        suggestions,
                    });
                }
            }
        }
    }
    let (insert, parameters) = command_insert_and_parameters(intent_id, category);

    client
        .send_aicomms(
            wmsg_id,
            dcsid.to_string(),
            reccat.to_string(),
            recipient_unit_id.unwrap_or(0),
            recipient_name.unwrap_or_default(),
            insert,
            parameters,
        )
        .await
        .map_err(|e| CommError::VaicomError(e.to_string()))?;

    Ok(CommResult::Executed)
}

/// Send a VAICOM intent directly without radio/recipient validation.
/// For CLI testing tools - bypasses frequency checks and recipient registry.
pub async fn send_intent_direct(
    client: &VaicomClient,
    intent_id: &str,
) -> Result<CommResult, CommError> {
    let category = find_intent_by_id(intent_id)?;
    let (_, dcsid, wmsg_id) = find_vaicom_mapping(intent_id)?;
    let reccat = category_to_reccat(category);
    let (insert, parameters) = command_insert_and_parameters(intent_id, category);

    client
        .send_aicomms(
            wmsg_id,
            dcsid.to_string(),
            reccat.to_string(),
            0,
            String::new(),
            insert,
            parameters,
        )
        .await
        .map_err(|e| CommError::VaicomError(e.to_string()))?;

    Ok(CommResult::Executed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vaicom::chunks::{Chunk2Payload, Chunk4Payload, RadioInfo, Recipient};
    use crate::vaicom::state::VaicomState;
    use std::collections::HashMap;

    fn make_radio_state(freqs: Vec<f64>) -> VaicomRadioState {
        let radios = freqs
            .into_iter()
            .enumerate()
            .map(|(i, freq)| RadioInfo {
                name: format!("Radio{}", i),
                freq,
                modulation: Some("AM".to_string()),
                volume: Some(1.0),
                guard: Some(false),
                on: None,
                intercom: None,
                deviceid: None,
                isavailable: None,
                am: None,
                fm: None,
            })
            .collect();
        let chunk2 = Chunk2Payload {
            radios: Some(radios),
            ..Default::default()
        };
        VaicomRadioState::from_chunk2(&chunk2)
    }

    fn make_registry_with_recipients(recipients: Vec<(&str, Option<f64>)>) -> RecipientRegistry {
        let mut state = VaicomState::default();
        let mut chunk4_recipients = HashMap::new();
        chunk4_recipients.insert(
            "Tanker".to_string(),
            recipients
                .into_iter()
                .enumerate()
                .map(|(i, (callsign, freq))| Recipient {
                    id: i as u64 + 1,
                    callsign: callsign.to_string(),
                    freq,
                    ..Default::default()
                })
                .collect(),
        );
        state.chunk4 = Some(Chunk4Payload {
            availablerecipients: Some(chunk4_recipients),
        });
        RecipientRegistry::from_state(&state)
    }

    #[test]
    fn test_category_mapping() {
        assert_eq!(category_to_reccat(CommIntentCategory::Tanker), "Tanker");
        assert_eq!(category_to_reccat(CommIntentCategory::Awacs), "AWACS");
        assert_eq!(category_to_reccat(CommIntentCategory::Atc), "ATC");
        assert_eq!(category_to_reccat(CommIntentCategory::Carrier), "ATC");
        assert_eq!(category_to_reccat(CommIntentCategory::Wingman), "Flight");
        assert_eq!(category_to_reccat(CommIntentCategory::Ground), "Crew");
    }

    #[test]
    fn test_intent_mapping_completeness() {
        let catalog = IntentCatalog::load_default().expect("Failed to load intent catalog");
        for intent in catalog.get_all() {
            let mapping = INTENT_TO_VAICOM.iter().find(|(id, _, _)| *id == intent.id);
            assert!(
                mapping.is_some(),
                "Intent {} is missing VAICOM mapping",
                intent.id
            );
        }
    }

    #[test]
    fn test_vaicom_mappings_have_comm_intents() {
        let catalog = IntentCatalog::load_default().expect("Failed to load intent catalog");
        for (id, _, _) in INTENT_TO_VAICOM {
            let exists = catalog.get_all().iter().any(|i| i.id == *id);
            assert!(
                exists,
                "VAICOM mapping ID {} does not exist in intent catalog",
                id
            );
        }
    }

    #[test]
    fn test_validation_freq_mismatch_blocks_comm() {
        let radio_state = make_radio_state(vec![251.0, 127.5]);
        let registry = make_registry_with_recipients(vec![("Texaco", Some(265.0))]);

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        rt.block_on(async {
            let mock_client = VaicomClient::new().await.unwrap();
            let result = execute_comm_intent(
                &mock_client,
                "COMMS.TANKER_REQUEST_REFUEL",
                Some("Texaco".to_string()),
                None,
                &radio_state,
                &registry,
            )
            .await;

            match result {
                Ok(CommResult::Blocked { reason, .. }) => {
                    assert_eq!(reason, "FREQ_MISMATCH");
                }
                other => panic!("Expected Blocked with FREQ_MISMATCH, got {:?}", other),
            }
        });
    }

    #[test]
    fn test_validation_executes_when_tuned() {
        let radio_state = make_radio_state(vec![265.0, 127.5]);
        let registry = make_registry_with_recipients(vec![("Texaco", Some(265.0))]);

        let recipient = registry.find_exact("Texaco").unwrap();
        assert!(radio_state.is_tuned_to(recipient.freq.unwrap()));
    }

    #[test]
    fn test_validation_recipient_not_found_blocks_comm() {
        let radio_state = make_radio_state(vec![265.0]);
        let registry = make_registry_with_recipients(vec![("Texaco", Some(265.0))]);

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        rt.block_on(async {
            let mock_client = VaicomClient::new().await.unwrap();
            let result = execute_comm_intent(
                &mock_client,
                "COMMS.TANKER_REQUEST_REFUEL",
                Some("Unknown".to_string()),
                None,
                &radio_state,
                &registry,
            )
            .await;

            match result {
                Ok(CommResult::Blocked { reason, .. }) => {
                    assert_eq!(reason, "RECIPIENT_NOT_AVAILABLE");
                }
                other => panic!(
                    "Expected Blocked with RECIPIENT_NOT_AVAILABLE, got {:?}",
                    other
                ),
            }
        });
    }

    #[test]
    fn test_validation_suggestions_included_when_not_found() {
        let radio_state = make_radio_state(vec![265.0]);
        let registry = make_registry_with_recipients(vec![
            ("Texaco", Some(265.0)),
            ("Shell", Some(270.0)),
            ("Arco", Some(275.0)),
        ]);

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        rt.block_on(async {
            let mock_client = VaicomClient::new().await.unwrap();
            let result = execute_comm_intent(
                &mock_client,
                "COMMS.TANKER_REQUEST_REFUEL",
                Some("Txc".to_string()),
                None,
                &radio_state,
                &registry,
            )
            .await;

            match result {
                Ok(CommResult::Blocked {
                    reason,
                    suggestions,
                }) => {
                    assert_eq!(reason, "RECIPIENT_NOT_AVAILABLE");
                    assert!(!suggestions.is_empty(), "Suggestions should not be empty");
                    assert!(
                        suggestions.contains(&"Texaco".to_string()),
                        "Suggestions should contain 'Texaco'"
                    );
                }
                other => panic!("Expected Blocked with suggestions, got {:?}", other),
            }
        });
    }

    #[test]
    fn test_ground_power_bypasses_frequency_validation() {
        let radio_state = make_radio_state(vec![251.0]);
        let registry = make_registry_with_recipients(vec![]);

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        rt.block_on(async {
            let mock_client = VaicomClient::new().await.unwrap();
            let result = execute_comm_intent(
                &mock_client,
                "COMMS.GROUND_POWER_ON",
                Some("Ground Crew".to_string()),
                None,
                &radio_state,
                &registry,
            )
            .await;

            match result {
                Err(CommError::VaicomError(_)) | Ok(CommResult::Executed) => {}
                Ok(CommResult::Blocked { reason, .. }) => {
                    panic!(
                        "GROUND_POWER_ON should bypass validation, but got blocked: {}",
                        reason
                    );
                }
                other => panic!("Expected VaicomError or Executed, got {:?}", other),
            }
        });
    }

    #[test]
    fn test_unknown_intent_returns_error() {
        let radio_state = make_radio_state(vec![265.0]);
        let registry = make_registry_with_recipients(vec![]);

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        rt.block_on(async {
            let mock_client = VaicomClient::new().await.unwrap();
            let result = execute_comm_intent(
                &mock_client,
                "COMMS.DOES_NOT_EXIST",
                None,
                None,
                &radio_state,
                &registry,
            )
            .await;

            match result {
                Err(CommError::UnknownIntent { intent_id }) => {
                    assert_eq!(intent_id, "COMMS.DOES_NOT_EXIST");
                }
                other => panic!("Expected UnknownIntent error, got {:?}", other),
            }
        });
    }

    #[test]
    fn test_atc_intents_have_atc_category() {
        let catalog = IntentCatalog::load_default().expect("Failed to load intent catalog");
        for intent in catalog.get_all() {
            if intent.id.starts_with("COMMS.ATC_") {
                // IntentEntry.category is Option<String>, so we check the string value
                assert_eq!(
                    intent.category.as_deref(),
                    Some("atc"),
                    "ATC intent {} should have 'atc' category",
                    intent.id
                );
            }
        }
    }

    #[test]
    fn test_atc_category_maps_to_atc_reccat() {
        let reccat = category_to_reccat(CommIntentCategory::Atc);
        assert_eq!(reccat, "ATC");
    }
}



