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
    ("COMMS.MARSHAL_CHECKIN", "wMsgATCMarshallCheckIn", 4188),
    ("COMMS.BALL_CALL", "wMsgATCLSOBallCall", 4198),
    ("COMMS.WINGMAN_ATTACK", "wMsgLeaderEngageMyTarget", 4003),
    ("COMMS.WINGMAN_COVER", "wMsgLeaderCoverMe", 4020),
    ("COMMS.WINGMAN_REJOIN", "wMsgLeaderRejoin", 4039),
    (
        "COMMS.GROUND_POWER_ON",
        "wMsgLeaderGroundToggleElecPower",
        4174,
    ),
];
