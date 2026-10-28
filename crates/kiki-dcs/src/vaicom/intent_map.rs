use kiki_core::intents::catalog::RoutingCategory;

use super::comm_types::CommError;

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
    ("COMMS.MARSHAL_CHECKIN", "wMsgLeaderInboundCarrier", 4188),
    ("COMMS.BALL_CALL", "wMsgLeaderHornetBall", 4198),
    ("COMMS.CARRIER_CONFIRM_LANDING", "wMsgLeaderConfirm", 4189),
    (
        "COMMS.CARRIER_REQUEST_LAUNCH",
        "wMsgLeaderGroundRequestLaunch",
        4182,
    ),
    (
        "COMMS.CARRIER_REQUEST_INBOUND",
        "wMsgLeaderInboundCarrier",
        4188,
    ),
    (
        "COMMS.CARRIER_FUEL_STATE",
        "wMsgLeaderConfirmRemainingFuel",
        4190,
    ),
    (
        "COMMS.CARRIER_REQUEST_MARSHALL",
        "wMsgLeaderInboundCarrier",
        4188,
    ),
    (
        "COMMS.CARRIER_MARSHALL_AT_ANGELS",
        "wMsgLeaderEstablished",
        4192,
    ),
    ("COMMS.CARRIER_COMMENCING", "wMsgLeaderCommencing", 4193),
    ("COMMS.CARRIER_PLATFORM", "wMsgLeaderPlatform", 4195),
    ("COMMS.CARRIER_CLARA_BALL", "wMsgLeaderCLARA", 4199),
    (
        "COMMS.CARRIER_REQUEST_TAKEOFF",
        "wMsgLeaderRequestTakeOff",
        4102,
    ),
    (
        "COMMS.CARRIER_ABORT_TAKEOFF",
        "wMsgLeaderAbortTakeoff",
        4103,
    ),
    ("COMMS.WINGMAN_ATTACK", "wMsgLeaderEngageMyTarget", 4003),
    ("COMMS.WINGMAN_COVER", "wMsgLeaderCoverMe", 4020),
    ("COMMS.WINGMAN_REJOIN", "wMsgLeaderRejoin", 4039),
    (
        "COMMS.GROUND_AIR_CONNECT",
        "wMsgLeaderGroundToggleAir",
        4178,
    ),
    (
        "COMMS.GROUND_AIR_DISCONNECT",
        "wMsgLeaderGroundToggleAir",
        4178,
    ),
    ("COMMS.GROUND_APPLY_AIR", "wMsgLeaderGroundApplyAir", 4179),
    (
        "COMMS.GROUND_CANNON_RELOAD",
        "wMsgLeaderRequestCannonReloading",
        4172,
    ),
    (
        "COMMS.GROUND_CANOPY_CLOSE",
        "wMsgLeaderGroundToggleCanopy",
        4177,
    ),
    (
        "COMMS.GROUND_CANOPY_OPEN",
        "wMsgLeaderGroundToggleCanopy",
        4177,
    ),
    (
        "COMMS.GROUND_CAT_LAUNCH",
        "wMsgLeaderGroundRequestLaunch",
        4182,
    ),
    (
        "COMMS.GROUND_CHOCKS_PLACE",
        "wMsgLeaderGroundToggleWheelChocks",
        4175,
    ),
    (
        "COMMS.GROUND_CHOCKS_REMOVE",
        "wMsgLeaderGroundToggleWheelChocks",
        4175,
    ),
    (
        "COMMS.GROUND_POWER_OFF",
        "wMsgLeaderGroundToggleElecPower",
        4174,
    ),
    (
        "COMMS.GROUND_POWER_ON",
        "wMsgLeaderGroundToggleElecPower",
        4174,
    ),
    ("COMMS.GROUND_REARM", "wMsgLeaderRequestRearming", 4173),
    ("COMMS.GROUND_REFUEL", "wMsgLeaderRequestRefueling", 4171),
    ("COMMS.GROUND_REPAIR", "wMsgLeaderGroundRepair", 4180),
    ("COMMS.GROUND_SALUTE", "wMsgLeaderGroundGestureSalut", 4181),
    // === ATC (expanded) ===
    (
        "COMMS.ATC_REQUEST_ENGINES_START",
        "wMsgLeaderRequestEnginesLaunch",
        4099,
    ),
    (
        "COMMS.ATC_REQUEST_HOVER",
        "wMsgLeaderRequestControlHover",
        4100,
    ),
    // === AWACS (expanded) ===
    ("COMMS.AWACS_REQUEST_PICTURE", "wMsgLeaderPicture", 4122),
    (
        "COMMS.AWACS_VECTOR_TO_BANDIT",
        "wMsgLeaderVectorToNearestBandit",
        4118,
    ),
    (
        "COMMS.AWACS_VECTOR_TO_BASE",
        "wMsgLeaderVectorToHomeplate",
        4119,
    ),
    (
        "COMMS.AWACS_VECTOR_TO_BULLSEYE",
        "wMsgLeaderVectorToBullseye",
        4117,
    ),
    (
        "COMMS.AWACS_VECTOR_TO_TANKER",
        "wMsgLeaderVectorToTanker",
        4120,
    ),
    // === Tanker (expanded) ===
    (
        "COMMS.TANKER_ABORT_REFUEL",
        "wMsgLeaderAbortRefueling",
        4126,
    ),
    (
        "COMMS.TANKER_INTENT_TO_REFUEL",
        "wMsgLeaderIntentToRefuel",
        4125,
    ),
    (
        "COMMS.TANKER_STOP_REFUELING",
        "wMsgLeaderStopRefueling",
        4128,
    ),
    // === Carrier (expanded) ===
    ("COMMS.CARRIER_AIRBORNE", "wMsgLeaderAirborn", 4203),
    (
        "COMMS.CARRIER_APPROACH_CHECK_IN",
        "wMsgLeaderCheckingIn",
        4194,
    ),
    ("COMMS.CARRIER_CALL_BALL", "wMsgLeaderHornetBall", 4198),
    ("COMMS.CARRIER_CLARA", "wMsgLeaderCLARA", 4199),
    ("COMMS.CARRIER_CONFIRM", "wMsgLeaderConfirm", 4189),
    (
        "COMMS.CARRIER_CONFIRM_REMAINING_FUEL",
        "wMsgLeaderConfirmRemainingFuel",
        4190,
    ),
    ("COMMS.CARRIER_ESTABLISHED", "wMsgLeaderEstablished", 4192),
    (
        "COMMS.CARRIER_FLIGHT_KISS_OFF",
        "wMsgLeaderFlightKissOff",
        4202,
    ),
    (
        "COMMS.CARRIER_INBOUND_FOR_CARRIER",
        "wMsgLeaderInboundCarrier",
        4188,
    ),
    (
        "COMMS.CARRIER_INBOUND_MARSHALL_RESPONSE",
        "wMsgLeaderInboundMarshallRespond",
        4191,
    ),
    ("COMMS.CARRIER_OVERHEAD", "wMsgLeaderTowerOverhead", 4201),
    (
        "COMMS.CARRIER_PASSING_2_5_KILO",
        "wMsgLeaderPassing2_5Kilo",
        4204,
    ),
    ("COMMS.CARRIER_REFERENCE_BALL", "wMsgLeaderBall", 4200),
    ("COMMS.CARRIER_SAY_NEEDLES", "wMsgLeaderSayNeedle", 4196),
    (
        "COMMS.CARRIER_SEE_YOU_AT_TEN",
        "wMsgLeaderSeeYouAtTen",
        4197,
    ),
    // === Flight ===
    ("COMMS.FLIGHT_30LEFTGO", "wMsgLeaderTacTurnLeft30", 4073),
    ("COMMS.FLIGHT_30RIGHTGO", "wMsgLeaderTacTurnRight30", 4074),
    ("COMMS.FLIGHT_45LEFTGO", "wMsgLeaderTacTurnLeft45", 4075),
    ("COMMS.FLIGHT_45RIGHTGO", "wMsgLeaderTacTurnRight45", 4076),
    ("COMMS.FLIGHT_60LEFTGO", "wMsgLeaderTacTurnLeft60", 4077),
    ("COMMS.FLIGHT_60RIGHTGO", "wMsgLeaderTacTurnRight60", 4078),
    ("COMMS.FLIGHT_90LEFTGO", "wMsgLeaderTacTurnLeft90", 4079),
    ("COMMS.FLIGHT_90RIGHTGO", "wMsgLeaderTacTurnRight90", 4080),
    (
        "COMMS.FLIGHT_ANCHOR_AT_POINT",
        "wMsgLeaderFlyAndOrbitAtPoint",
        4036,
    ),
    (
        "COMMS.FLIGHT_ANCHOR_AT_SPI",
        "wMsgLeaderFlyAndOrbitAtSPI",
        4035,
    ),
    (
        "COMMS.FLIGHT_ANCHOR_AT_STEERPOINT",
        "wMsgLeaderFlyAndOrbitAtSteerPoint",
        4034,
    ),
    ("COMMS.FLIGHT_ANCHOR_HERE", "wMsgLeaderAnchorHere", 4033),
    ("COMMS.FLIGHT_BREAK_HIGH", "wMsgLeaderBreakHigh", 4028),
    ("COMMS.FLIGHT_BREAK_LEFT", "wMsgLeaderBreakLeft", 4027),
    ("COMMS.FLIGHT_BREAK_LOW", "wMsgLeaderBreakLow", 4029),
    ("COMMS.FLIGHT_BREAK_RIGHT", "wMsgLeaderBreakRight", 4026),
    ("COMMS.FLIGHT_CLEAR_LEFT", "wMsgLeaderClearLeft", 4031),
    ("COMMS.FLIGHT_CLEAR_RIGHT", "wMsgLeaderClearRight", 4030),
    ("COMMS.FLIGHT_CLOSEUP", "wMsgLeaderCloseUp", 4094),
    (
        "COMMS.FLIGHT_CLOSE_FORMATION",
        "wMsgLeaderCloseFormation",
        4060,
    ),
    (
        "COMMS.FLIGHT_CLOSE_GROUP_FORMATION",
        "wMsgLeaderCloseGroupFormation",
        4062,
    ),
    (
        "COMMS.FLIGHT_COMPLETE_AND_REJOIN",
        "wMsgLeaderFulfilTheTaskAndJoinUp",
        4016,
    ),
    (
        "COMMS.FLIGHT_COMPLETE_AND_RTB",
        "wMsgLeaderFulfilTheTaskAndReturnToBase",
        4017,
    ),
    ("COMMS.FLIGHT_COVER_ME", "wMsgLeaderCoverMe", 4020),
    (
        "COMMS.FLIGHT_DATALINK_TARGETS_BY_TYPE",
        "wMsgLeaderEngageDlinkTargetsByType",
        4015,
    ),
    (
        "COMMS.FLIGHT_DATALINK_TARGET_BY_TYPE",
        "wMsgLeaderEngageDlinkTargetByType",
        4014,
    ),
    ("COMMS.FLIGHT_ECM_OFF", "wMsgLeaderDisturberOff", 4046),
    ("COMMS.FLIGHT_ECM_ON", "wMsgLeaderDisturberOn", 4045),
    (
        "COMMS.FLIGHT_ENGAGE_AIR_DEFENSES",
        "wMsgLeaderEngageAirDefenses",
        4008,
    ),
    ("COMMS.FLIGHT_ENGAGE_ARMOR", "wMsgLeaderEngageArmor", 4006),
    (
        "COMMS.FLIGHT_ENGAGE_ARTILLERY",
        "wMsgLeaderEngageArtillery",
        4007,
    ),
    (
        "COMMS.FLIGHT_ENGAGE_BANDITS",
        "wMsgLeaderEngageBandits",
        4004,
    ),
    (
        "COMMS.FLIGHT_ENGAGE_DATALINK_TARGET",
        "wMsgLeaderEngageDlinkTarget",
        4012,
    ),
    (
        "COMMS.FLIGHT_ENGAGE_DATALINK_TARGETS",
        "wMsgLeaderEngageDlinkTargets",
        4013,
    ),
    (
        "COMMS.FLIGHT_ENGAGE_GROUND_TARGETS",
        "wMsgLeaderEngageGroundTargets",
        4005,
    ),
    (
        "COMMS.FLIGHT_ENGAGE_INFANTRY",
        "wMsgLeaderEngageInfantry",
        4010,
    ),
    (
        "COMMS.FLIGHT_ENGAGE_MY_ENEMY",
        "wMsgLeaderMyEnemyAttack",
        4019,
    ),
    (
        "COMMS.FLIGHT_ENGAGE_MY_TARGET",
        "wMsgLeaderEngageMyTarget",
        4003,
    ),
    (
        "COMMS.FLIGHT_ENGAGE_SHIPS",
        "wMsgLeaderEngageNavalTargets",
        4011,
    ),
    (
        "COMMS.FLIGHT_ENGAGE_UTILITY_VEHICLES",
        "wMsgLeaderEngageUtilityVehicles",
        4009,
    ),
    ("COMMS.FLIGHT_FENCE_IN", "wMsgLeaderFenceIn", 4050),
    ("COMMS.FLIGHT_FENCE_OUT", "wMsgLeaderFenceOut", 4051),
    ("COMMS.FLIGHT_FLY_ROUTE", "wMsgLeaderFlyRoute", 4040),
    ("COMMS.FLIGHT_FLY_TO_TANKER", "wMsgLeaderGoRefueling", 4038),
    (
        "COMMS.FLIGHT_GO_ECHELON_LEFT",
        "wMsgLeaderEchelonLeft",
        4057,
    ),
    (
        "COMMS.FLIGHT_GO_ECHELON_RIGHT",
        "wMsgLeaderEchelonRight",
        4056,
    ),
    ("COMMS.FLIGHT_GO_FINGER_FOUR", "wMsgLeaderFingerFour", 4058),
    (
        "COMMS.FLIGHT_GO_LINE_ABREAST",
        "wMsgLeaderLineAbreast",
        4053,
    ),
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
    (
        "COMMS.FLIGHT_HELO_GO_ECHELON",
        "wMsgLeaderHelGoEchelon",
        4064,
    ),
    ("COMMS.FLIGHT_HELO_GO_HEAVY", "wMsgLeaderHelGoHeavy", 4063),
    ("COMMS.FLIGHT_HELO_GO_LEFT", "wMsgLeaderHelGoLeft", 4068),
    (
        "COMMS.FLIGHT_HELO_GO_OVERWATCH",
        "wMsgLeaderHelGoOverwatch",
        4067,
    ),
    ("COMMS.FLIGHT_HELO_GO_RIGHT", "wMsgLeaderHelGoRight", 4069),
    ("COMMS.FLIGHT_HELO_GO_SPREAD", "wMsgLeaderHelGoSpread", 4065),
    ("COMMS.FLIGHT_HELO_GO_TIGHT", "wMsgLeaderHelGoTight", 4070),
    ("COMMS.FLIGHT_HELO_GO_TRAIL", "wMsgLeaderHelGoTrail", 4066),
    (
        "COMMS.FLIGHT_JETTISON_WEAPONS",
        "wMsgLeaderJettisonWeapons",
        4049,
    ),
    ("COMMS.FLIGHT_JOIN_UP", "wMsgLeaderJoinUp", 4039),
    (
        "COMMS.FLIGHT_MAKE_RECON_10_MILES",
        "wMsgLeaderMakeRecon",
        4041,
    ),
    (
        "COMMS.FLIGHT_MAKE_RECON_1_MILE",
        "wMsgLeaderMakeRecon",
        4041,
    ),
    (
        "COMMS.FLIGHT_MAKE_RECON_2_MILES",
        "wMsgLeaderMakeRecon",
        4041,
    ),
    (
        "COMMS.FLIGHT_MAKE_RECON_3_MILES",
        "wMsgLeaderMakeRecon",
        4041,
    ),
    (
        "COMMS.FLIGHT_MAKE_RECON_5_MILES",
        "wMsgLeaderMakeRecon",
        4041,
    ),
    (
        "COMMS.FLIGHT_MAKE_RECON_8_MILES",
        "wMsgLeaderMakeRecon",
        4041,
    ),
    (
        "COMMS.FLIGHT_MAKE_RECON_AT_POINT",
        "wMsgLeaderMakeReconAtPoint",
        4042,
    ),
    (
        "COMMS.FLIGHT_OPEN_FORMATION",
        "wMsgLeaderOpenFormation",
        4061,
    ),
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
    (
        "COMMS.FLIGHT_RETURN_TO_BASE",
        "wMsgLeaderReturnToBase",
        4037,
    ),
    ("COMMS.FLIGHT_ROTATEGO", "wMsgLeaderTacTurnRotate180", 4083),
    ("COMMS.FLIGHT_SHACKLEGO", "wMsgLeaderTacTurnShackle", 4084),
    ("COMMS.FLIGHT_SMOKE_OFF", "wMsgLeaderSmokeOff", 4048),
    ("COMMS.FLIGHT_SMOKE_ON", "wMsgLeaderSmokeOn", 4047),
    (
        "COMMS.FLIGHT_TURNABOUTLEFTGO",
        "wMsgLeaderTacTurnLeft180",
        4081,
    ),
    (
        "COMMS.FLIGHT_TURNABOUTRIGHTGO",
        "wMsgLeaderTacTurnRight180",
        4082,
    ),
    ("COMMS.FLIGHT_WIDEN", "wMsgLeaderWiden", 4093),
    // === JTAC ===
    (
        "COMMS.JTAC_ADVISE_READY_FOR_BDA",
        "wMsgLeaderAdviseWhenReadyToCopyBDA",
        4146,
    ),
    (
        "COMMS.JTAC_ATTACK_COMPLETE",
        "wMsgLeader_ATTACK_COMPLETE",
        4145,
    ),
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
    (
        "COMMS.JTAC_CONTACT_SPARKLE",
        "wMsgLeader_CONTACT_SPARKLE",
        4155,
    ),
    (
        "COMMS.JTAC_CONTACT_THE_MARK",
        "wMsgLeader_CONTACT_the_mark",
        4149,
    ),
    ("COMMS.JTAC_GUNS_GUNS_GUNS", "wMsgLeaderGuns", 4162),
    ("COMMS.JTAC_IN", "wMsgLeader_IN", 4143),
    ("COMMS.JTAC_IN_FLIGHT_REP", "wMsgLeaderINFLIGHTREP", 4167),
    ("COMMS.JTAC_IP_INBOUND", "wMsgLeader_IP_INBOUND", 4141),
    ("COMMS.JTAC_LASER_ON", "wMsgLeader_LASER_ON", 4158),
    (
        "COMMS.JTAC_NINE_LINE_READBACK",
        "wMsgLeader9LineReadback",
        4135,
    ),
    ("COMMS.JTAC_NO_JOY", "wMsgLeader_NO_JOY", 4148),
    ("COMMS.JTAC_OFF", "wMsgLeader_OFF", 4144),
    ("COMMS.JTAC_ONE_MINUTE", "wMsgLeader_ONE_MINUTE", 4142),
    ("COMMS.JTAC_PULSE", "wMsgLeader_PULSE", 4152),
    (
        "COMMS.JTAC_READY_FOR_REMARKS",
        "wMsgLeaderReadyToCopyRemarks",
        4134,
    ),
    ("COMMS.JTAC_READY_TO_COPY", "wMsgLeaderReadyToCopy", 4133),
    ("COMMS.JTAC_REQUEST_BDA", "wMsgLeaderRequestBDA", 4137),
    (
        "COMMS.JTAC_REQUEST_TASKING",
        "wMsgLeaderRequestTasking",
        4136,
    ),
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
    (
        "COMMS.JTAC_UNABLE_TO_COMPLY",
        "wMsgLeaderUnableToComply",
        4139,
    ),
    (
        "COMMS.JTAC_WHAT_IS_MY_TARGET",
        "wMsgLeaderRequestTargetDescription",
        4138,
    ),
];

pub(super) const GROUND_BOOL_PARAMETERS: &[(&str, bool)] = &[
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
    ("COMMS.CARRIER_REQUEST_LAUNCH", true),
];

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
    category: RoutingCategory,
) -> (bool, Vec<serde_json::Value>) {
    // DCS F-14 comm.lua uses flight selector 5, followed by range in metres.
    // These catalog commands address the whole flight, not an individual slot.
    let recon_nautical_miles = match intent_id {
        "COMMS.FLIGHT_MAKE_RECON_1_MILE" => Some(1),
        "COMMS.FLIGHT_MAKE_RECON_2_MILES" => Some(2),
        "COMMS.FLIGHT_MAKE_RECON_3_MILES" => Some(3),
        "COMMS.FLIGHT_MAKE_RECON_5_MILES" => Some(5),
        "COMMS.FLIGHT_MAKE_RECON_8_MILES" => Some(8),
        "COMMS.FLIGHT_MAKE_RECON_10_MILES" => Some(10),
        _ => None,
    };
    if let Some(miles) = recon_nautical_miles {
        return (false, vec![5.into(), (miles * 1852).into()]);
    }

    // Lua inserts the recipient communicator before the duration in seconds.
    let jtac_minutes = match intent_id {
        "COMMS.JTAC_CHECK_IN_5_MINUTES" => Some(5),
        "COMMS.JTAC_CHECK_IN_10_MINUTES" => Some(10),
        "COMMS.JTAC_CHECK_IN_15_MINUTES" => Some(15),
        "COMMS.JTAC_CHECK_IN_20_MINUTES" => Some(20),
        "COMMS.JTAC_CHECK_IN_25_MINUTES" => Some(25),
        "COMMS.JTAC_CHECK_IN_30_MINUTES" => Some(30),
        "COMMS.JTAC_CHECK_IN_35_MINUTES" => Some(35),
        "COMMS.JTAC_CHECK_IN_40_MINUTES" => Some(40),
        "COMMS.JTAC_CHECK_IN_45_MINUTES" => Some(45),
        "COMMS.JTAC_CHECK_IN_50_MINUTES" => Some(50),
        "COMMS.JTAC_CHECK_IN_55_MINUTES" => Some(55),
        "COMMS.JTAC_CHECK_IN_60_MINUTES" => Some(60),
        _ => None,
    };
    if let Some(minutes) = jtac_minutes {
        return (true, vec![(minutes * 60).into()]);
    }

    if !category.requires_ics() {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Every Ground-category intent whose vaicom_slug contains "Toggle" must
    /// have a corresponding entry in GROUND_BOOL_PARAMETERS so that VAICOM
    /// receives an explicit on/off parameter instead of a bare toggle.
    #[test]
    fn toggle_intents_have_bool_parameters() {
        let toggle_intents: Vec<&str> = INTENT_TO_VAICOM
            .iter()
            .filter(|(_, slug, _)| slug.contains("Toggle"))
            .map(|(id, _, _)| *id)
            .collect();

        assert!(
            !toggle_intents.is_empty(),
            "sanity: should find at least one Toggle intent"
        );

        for intent_id in &toggle_intents {
            let has_param = GROUND_BOOL_PARAMETERS.iter().any(|(id, _)| id == intent_id);
            assert!(
                has_param,
                "Toggle intent {intent_id} is missing from GROUND_BOOL_PARAMETERS — \
                 VAICOM will send a bare toggle instead of explicit on/off"
            );
        }
    }
}
