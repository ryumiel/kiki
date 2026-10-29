//! Reviewed source enum positions useful for configuration and checklist checks.
//! A selected position does not establish system operation or checklist completion.
//! Orders are checked against installed BIOS helpers and DCS input bindings;
//! Conflicting labels use reviewed model/panel geometry recorded in the profile.

pub(super) const POSITIONS: &[(&str, &[&str])] = &[
    (
        "RIO_CMDS_LOAD_TYP_L10",
        &["selected_CHAFF", "selected_JAMMER", "selected_FLARE"],
    ),
    (
        "RIO_CMDS_LOAD_TYP_L20",
        &["selected_CHAFF", "selected_JAMMER", "selected_FLARE"],
    ),
    (
        "RIO_CMDS_LOAD_TYP_R10",
        &["selected_CHAFF", "selected_JAMMER", "selected_FLARE"],
    ),
    (
        "RIO_CMDS_LOAD_TYP_R20",
        &["selected_CHAFF", "selected_JAMMER", "selected_FLARE"],
    ),
    ("RIO_RADAR_STABI", &["selected_OUT", "selected_IN"]),
    (
        "RIO_RADAR_VSL",
        &["selected_LO", "selected_OFF", "selected_HI"],
    ),
    (
        "PLT_ICS_AMP_SEL",
        &["selected_B_U", "selected_NORM", "selected_EMER"],
    ),
    (
        "PLT_ICS_FUNC_SEL",
        &[
            "selected_COLD_MIC",
            "selected_HOT_MIC",
            "selected_RADIO_OVERRIDE",
        ],
    ),
    (
        "RIO_ICS_AMP_SEL",
        &["selected_B_U", "selected_NORM", "selected_EMER"],
    ),
    (
        "RIO_ICS_FUNC_SEL",
        &[
            "selected_COLD_MIC",
            "selected_HOT_MIC",
            "selected_RADIO_OVERRIDE",
        ],
    ),
    (
        "RIO_ICS_XMTR_SEL",
        &["selected_UHF_2", "selected_BOTH", "selected_UHF_1"],
    ),
    ("RIO_ICS_UHF_UPR_LWR", &["selected_LWR", "selected_UPR"]),
    (
        "RIO_ICS_KY_MODE",
        &["selected_DP", "selected_AUTO", "selected_BB"],
    ),
    (
        "RIO_WEAPON_ATTK_MODE",
        &[
            "selected_CMPTR_TGT",
            "selected_CMPTR_IP",
            "selected_CMPTR_PLT",
            "selected_MAN",
            "selected_DL_BOMB",
        ],
    ),
    (
        "RIO_WEAPON_ELEC_FUSE",
        &[
            "selected_SAFE",
            "selected_VT",
            "selected_INST",
            "selected_DLY_1",
            "selected_DLY_2",
        ],
    ),
    (
        "RIO_WEAPON_MSL_SPD",
        &[
            "selected_WIDE",
            "selected_NAR",
            "selected_NOSE",
            "selected_NOSE_QTR",
            "selected_TAIL_QTR",
            "selected_TAIL",
        ],
    ),
    (
        "RIO_WEAPON_SEL_JETT",
        &["selected_AUX", "selected_SAFE", "selected_JETT"],
    ),
    (
        "RIO_WEAPON_SEL_JETT_COVER",
        &["selected_CLOSED", "selected_OPEN"],
    ),
    (
        "RIO_WEAPON_MECH_FUSE",
        &["selected_NOSE_TAIL", "selected_SAFE", "selected_NOSE"],
    ),
    (
        "RIO_WEAPON_MSL_OPT",
        &["selected_PH_ACT", "selected_NORM", "selected_SP_PD"],
    ),
    ("RIO_WEAPON_BOMB_SINGLE", &["selected_PRS", "selected_SGL"]),
    ("RIO_WEAPON_BOMB_STEP", &["selected_RPL", "selected_STP"]),
    ("RIO_WEAPON_AG_GUN", &["selected_OFF", "selected_MIXED"]),
    (
        "RIO_WEAPON_JETT_RACK",
        &["selected_WPNS", "selected_MER_TER"],
    ),
    (
        "RIO_WEAPON_JETT_STAT_1",
        &["selected_SW", "selected_SAFE", "selected_SEL_B"],
    ),
    (
        "RIO_WEAPON_JETT_STAT_8",
        &["selected_SW", "selected_SAFE", "selected_SEL_B"],
    ),
    (
        "RIO_TID_MODE",
        &[
            "selected_GND_STAB",
            "selected_AC_STAB",
            "selected_ATTK",
            "selected_TV",
        ],
    ),
    (
        "RIO_CMDS_CHAFF_BURST_QUAN",
        &[
            "selected_1",
            "selected_2",
            "selected_3",
            "selected_4",
            "selected_CONTINUOUS",
            "selected_RANDOM",
        ],
    ),
    (
        "RIO_CMDS_CHAFF_BURST_INTER",
        &[
            "selected_0_1",
            "selected_0_2",
            "selected_0_5",
            "selected_0_7",
            "selected_1_0",
            "selected_RANDOM",
        ],
    ),
    ("RIO_WEAPON_JETT_TANK_L", &["selected_SAFE", "selected_SEL"]),
    ("RIO_WEAPON_JETT_TANK_R", &["selected_SAFE", "selected_SEL"]),
    ("RIO_WEAPON_JETT_STAT_3", &["selected_SAFE", "selected_SEL"]),
    ("RIO_WEAPON_JETT_STAT_4", &["selected_SAFE", "selected_SEL"]),
    ("RIO_WEAPON_JETT_STAT_5", &["selected_SAFE", "selected_SEL"]),
    ("RIO_WEAPON_JETT_STAT_6", &["selected_SAFE", "selected_SEL"]),
    (
        "PLT_UHF1_SHOW_PRESET_FREQ",
        &["selected_NO", "selected_YES"],
    ),
    ("PLT_UHF1_SQUELCH", &["selected_OFF", "selected_SQL"]),
    ("RIO_VUHF_SQUELCH", &["selected_OFF", "selected_SQL"]),
    ("RIO_VUHF_FM_AM", &["selected_FM", "selected_AM"]),
    ("PLT_ACM_COVER", &["selected_CLOSED", "selected_OPEN"]),
    (
        "RIO_TCS_ACQ",
        &["selected_AUTO", "selected_MAN", "selected_AUTO_SRCH"],
    ),
    ("RIO_TCS_FOV", &["selected_NAR", "selected_WIDE"]),
    (
        "RIO_TCS_SLAVE",
        &["selected_TCS", "selected_INDEP", "selected_RDR"],
    ),
    (
        "RIO_IFF_MASTER",
        &[
            "selected_EMER",
            "selected_NORM",
            "selected_LOW",
            "selected_STBY",
            "selected_OFF",
        ],
    ),
    (
        "RIO_IFF_CODE",
        &["selected_ZERO", "selected_B", "selected_A", "selected_HOLD"],
    ),
    (
        "RIO_DATALINK_PW",
        &["selected_AUX", "selected_OFF", "selected_ON"],
    ),
    (
        "RIO_DATALINK_ANT",
        &["selected_UHF1_UPR_DL_LWR", "selected_UHF1_LWR_DL_UPR"],
    ),
    (
        "RIO_IFF_AUDIOLIGHT",
        &["selected_LIGHT", "selected_OUT", "selected_AUDIO"],
    ),
    (
        "RIO_IFF_M1",
        &["selected_OUT", "selected_ON", "selected_TEST"],
    ),
    (
        "RIO_IFF_M2",
        &["selected_OUT", "selected_ON", "selected_TEST"],
    ),
    (
        "RIO_IFF_M3A",
        &["selected_OUT", "selected_ON", "selected_TEST"],
    ),
    (
        "RIO_IFF_MC",
        &["selected_OUT", "selected_ON", "selected_TEST"],
    ),
    (
        "RIO_IFF_RAD",
        &["selected_MON", "selected_OUT", "selected_TEST"],
    ),
    (
        "RIO_IFF_IDENT",
        &["selected_MIC", "selected_OUT", "selected_IDENT"],
    ),
    ("RIO_IFF_M4", &["selected_OUT", "selected_ON"]),
    ("RIO_DATALINK_REPLY", &["selected_CANC", "selected_NORM"]),
    (
        "RIO_DATALINK_CAINS",
        &["selected_TAC", "selected_CAINS_WAYPT"],
    ),
    (
        "RIO_DATALINK_ANTIJAM",
        &["selected_A_J", "selected_NORM", "selected_TEST"],
    ),
    (
        "RIO_BEACON_MODE",
        &[
            "selected_ACLS",
            "selected_SINGLE",
            "selected_DOUBLE_1",
            "selected_DOUBLE_2",
            "selected_DOUBLE_3",
            "selected_DOUBLE_4",
            "selected_DOUBLE_5",
        ],
    ),
    (
        "RIO_BEACON_PW",
        &["selected_OFF", "selected_STBY", "selected_ON"],
    ),
    ("PLT_VDI_PW_SW", &["selected_OFF", "selected_ON"]),
    ("PLT_HUD_PW_SW", &["selected_OFF", "selected_ON"]),
    ("PLT_HSD_PW_SW", &["selected_OFF", "selected_ON"]),
    ("PLT_HUD_DECLUTTER", &["selected_OFF", "selected_ON"]),
    ("PLT_ANTICOL_LIGHT", &["selected_OFF", "selected_ON"]),
    (
        "PLT_HSD_DIS_MODE",
        &["selected_ECM", "selected_TID", "selected_NAV"],
    ),
    ("PLT_HSD_ECM_OVER", &["selected_OFF", "selected_ORIDE"]),
    ("PLT_VDI_MODE_DISP", &["selected_NORM", "selected_TV"]),
    ("PLT_VDI_MODE_LAND", &["selected_ACL", "selected_ILS"]),
    ("PLT_HUD_MODE_AWL", &["selected_ACL", "selected_ILS"]),
    (
        "PLT_POS_LIGHT_WING",
        &["selected_DIM", "selected_OFF", "selected_BRT"],
    ),
    (
        "PLT_POS_LIGHT_TAIL",
        &["selected_DIM", "selected_OFF", "selected_BRT"],
    ),
    (
        "PLT_POS_LIGHT_FLASH",
        &["selected_STEADY", "selected_FLASH"],
    ),
    ("PLT_HUD_MODE_TAKEOFF", &["selected_NO", "selected_YES"]),
    ("PLT_HUD_MODE_CRUISE", &["selected_NO", "selected_YES"]),
    ("PLT_HUD_MODE_A2A", &["selected_NO", "selected_YES"]),
    ("PLT_HUD_MODE_A2G", &["selected_NO", "selected_YES"]),
    ("PLT_HUD_MODE_LAND", &["selected_NO", "selected_YES"]),
    ("PLT_NAV_STEER_TACAN", &["selected_NO", "selected_YES"]),
    ("PLT_NAV_STEER_DEST", &["selected_NO", "selected_YES"]),
    ("PLT_NAV_STEER_AWL", &["selected_NO", "selected_YES"]),
    ("PLT_NAV_STEER_VECTOR", &["selected_NO", "selected_YES"]),
    ("PLT_NAV_STEER_MAN", &["selected_NO", "selected_YES"]),
    (
        "PLT_ALTIMETER_MODE",
        &["selected_STDBY", "selected_NORM", "selected_RESET"],
    ),
    (
        "RIO_ALTIMETER_MODE",
        &["selected_STDBY", "selected_NORM", "selected_RESET"],
    ),
    ("PLT_ARA63_PW", &["selected_OFF", "selected_ON"]),
    (
        "PLT_TACAN_DIAL_ONES",
        &[
            "selected_0",
            "selected_1",
            "selected_2",
            "selected_3",
            "selected_4",
            "selected_5",
            "selected_6",
            "selected_7",
            "selected_8",
            "selected_9",
        ],
    ),
    (
        "RIO_TACAN_DIAL_ONES",
        &[
            "selected_0",
            "selected_1",
            "selected_2",
            "selected_3",
            "selected_4",
            "selected_5",
            "selected_6",
            "selected_7",
            "selected_8",
            "selected_9",
        ],
    ),
    ("RIO_RWR_PW", &["selected_OFF", "selected_ON"]),
    (
        "RIO_RWR_MODE",
        &["selected_LMT", "selected_OFF", "selected_OFST"],
    ),
    (
        "RIO_DECM_PW_MODE",
        &[
            "selected_OFF",
            "selected_TEST_STBY",
            "selected_TEST_HOLD_3_SEC",
            "selected_TEST_ACT",
            "selected_REC",
            "selected_RPT",
        ],
    ),
    (
        "RIO_CMDS_PW",
        &["selected_OFF", "selected_MAN", "selected_AUTO_CHAFF_MAN"],
    ),
    (
        "RIO_CMDS_DISP_CHAFF",
        &["selected_SGL", "selected_STBY", "selected_PRGM"],
    ),
    (
        "RIO_CMDS_DISP_FLAR",
        &["selected_SGL", "selected_STBY", "selected_PRGM"],
    ),
    (
        "RIO_CMDS_DISP_JAMMER",
        &["selected_SGL", "selected_STBY", "selected_PRGM"],
    ),
    (
        "RIO_CMDS_FLAREMODE",
        &["selected_PILOT", "selected_NORM", "selected_MULTI"],
    ),
    (
        "RIO_LIQUD_COOL",
        &["selected_AWG_9", "selected_OFF", "selected_AWG_9_AIM_54"],
    ),
    ("PLT_EJECT_SEAT_SAFE", &["selected_OFF", "selected_ARMED"]),
    ("RIO_EJECT_SEAT_SAFE", &["selected_OFF", "selected_ARMED"]),
    ("RIO_EJECT_CMD", &["selected_MCO_AFT", "selected_PILOT_FWD"]),
    (
        "PLT_EMERG_WING_SWEEPLT_COVER",
        &["selected_CLOSED", "selected_OPEN"],
    ),
    (
        "PLT_EMERG_WING_SWEEPLT_POP",
        &["selected_STOWED", "selected_EXTENDED"],
    ),
    ("PLT_HOOK_BYPASS", &["selected_CARRIER", "selected_FIELD"]),
    (
        "PLT_NOSE_STRUT_SW",
        &["selected_KNEEL", "selected_OFF", "selected_EXTD"],
    ),
    (
        "PLT_SPOIL_OVER_INBOARD",
        &["selected_NORM", "selected_ORIDE"],
    ),
    (
        "PLT_SPOIL_OVER_OUTBOARD",
        &["selected_NORM", "selected_ORIDE"],
    ),
    (
        "PLT_SPOIL_OVER_COVER_INBOARD",
        &["selected_CLOSED", "selected_OPEN"],
    ),
    (
        "PLT_SPOIL_OVER_COVER_OUTBOARD",
        &["selected_CLOSED", "selected_OPEN"],
    ),
    ("PLT_CABIN_PRESS_DUMP", &["selected_NORM", "selected_DUMP"]),
    ("PLT_TEMP_AUTO_MAN", &["selected_AUTO", "selected_MAN"]),
    (
        "PLT_WINDSHIELD_AIR",
        &["selected_OFF", "selected_AIR", "selected_RAIN_REPEL"],
    ),
    ("PLT_TAXI_LIGHT", &["selected_OFF", "selected_ON"]),
    ("PLT_EMERG_GEN_SW", &["selected_NORM", "selected_OFF_RESET"]),
    (
        "PLT_TACAN_MODE_NORMAL_INV",
        &["selected_NORMAL", "selected_INVERSE"],
    ),
    (
        "RIO_TACAN_MODE_NORMAL_INV",
        &["selected_NORMAL", "selected_INVERSE"],
    ),
    ("PLT_AIR_SOURCE_RAM", &["selected_NO", "selected_YES"]),
    ("PLT_AIR_SOURCE_OFF", &["selected_NO", "selected_YES"]),
    ("PLT_AIR_SOURCE_L", &["selected_NO", "selected_YES"]),
    ("PLT_AIR_SOURCE_R", &["selected_NO", "selected_YES"]),
    ("PLT_AIR_SOURCE_BOTH", &["selected_NO", "selected_YES"]),
    ("PLT_TACAN_CHANNEL", &["selected_X", "selected_Y"]),
    ("RIO_TACAN_CHANNEL", &["selected_X", "selected_Y"]),
    (
        "PLT_L_GEN_SW",
        &["selected_TEST", "selected_OFF_RESET", "selected_NORM"],
    ),
    (
        "PLT_R_GEN_SW",
        &["selected_TEST", "selected_OFF_RESET", "selected_NORM"],
    ),
    (
        "PLT_HYD_TRANS_PUMPLT_SW",
        &["selected_NORMAL", "selected_SHUTOFF"],
    ),
    ("PLT_HYD_ISOL_SW", &["selected_TO_LDG", "selected_FLT"]),
    (
        "PLT_HYD_EMERG_FCONTR_SW",
        &["selected_AUTO_LOW", "selected_LOW", "selected_HIGH"],
    ),
    ("PLT_INLET_RAMPS_L", &["selected_AUTO", "selected_STOW"]),
    ("PLT_INLET_RAMPS_R", &["selected_AUTO", "selected_STOW"]),
    (
        "PLT_THROTTLE_MODE",
        &["selected_MAN", "selected_BOOST", "selected_AUTO"],
    ),
    (
        "PLT_THROTTLE_TEMP",
        &["selected_COLD", "selected_NORM", "selected_HOT"],
    ),
    (
        "PLT_ANTI_ICE",
        &["selected_OFF", "selected_AUTO", "selected_ORIDE"],
    ),
    ("PLT_ENGINE_AIRSTART", &["selected_NORM", "selected_ON"]),
    (
        "PLT_ENGINE_CRANK",
        &["selected_R", "selected_OFF", "selected_L"],
    ),
    ("PLT_ENGINE_MODE_L", &["selected_PRI", "selected_SEC"]),
    ("PLT_ENGINE_MODE_R", &["selected_PRI", "selected_SEC"]),
    ("PLT_ASY_THRUST_LIMIT", &["selected_ON", "selected_OFF"]),
    (
        "PLT_FUEL_FEED",
        &["selected_AFT", "selected_NORM", "selected_FWD"],
    ),
    (
        "PLT_FUEL_WING_EXT_TRANS",
        &["selected_OFF", "selected_AUTO", "selected_ORIDE"],
    ),
    (
        "PLT_REFUEL_PROBE",
        &["selected_RET", "selected_EXT_FUS", "selected_EXT_ALL"],
    ),
    ("PLT_FUEL_DUMP", &["selected_OFF", "selected_DUMP"]),
    ("PLT_GEAR_LEVER", &["selected_UP", "selected_DOWN"]),
    ("PLT_HOOK_LEVER", &["selected_UP", "selected_DOWN"]),
    (
        "PLT_ANTI_SKID_SW",
        &["selected_SPOILER_BK", "selected_OFF", "selected_BOTH"],
    ),
    (
        "PLT_PARK_BRAKE",
        &["selected_PULLED_APPLY", "selected_STOWED_RELEASE"],
    ),
    (
        "PLT_HYD_TRANS_PUMPLT_COVER",
        &["selected_CLOSED", "selected_OPEN"],
    ),
    (
        "PLT_HYD_EMERG_FCONTR_COVER",
        &["selected_CLOSED", "selected_OPEN"],
    ),
    (
        "PLT_ASY_THRUST_LIMIT_COVER",
        &["selected_CLOSED", "selected_OPEN"],
    ),
    ("PLT_FUEL_FEED_COVER", &["selected_CLOSED", "selected_OPEN"]),
    ("PLT_EMERG_GEN_COVER", &["selected_CLOSED", "selected_OPEN"]),
    ("PLT_AFCS_PITCH", &["selected_OFF", "selected_ON"]),
    ("PLT_AFCS_ROLL", &["selected_OFF", "selected_ON"]),
    ("PLT_AFCS_YAW", &["selected_OFF", "selected_ON"]),
    (
        "PLT_AUTOPLT_VECTOR_CARRIER",
        &["selected_ACL", "selected_OFF", "selected_VEC_PCD"],
    ),
    ("PLT_AUTOPLT_ALT", &["selected_OFF", "selected_ON"]),
    (
        "PLT_AUTOPLT_HDG",
        &["selected_GT", "selected_OFF", "selected_HDG"],
    ),
    ("PLT_AUTOPLT_ENGAGE", &["selected_OFF", "selected_ENGAGE"]),
    ("PLT_OXY_ON", &["selected_OFF", "selected_ON"]),
    ("RIO_OXY_ON", &["selected_OFF", "selected_ON"]),
    (
        "PLT_MASTER_ARM_SW",
        &["selected_ON", "selected_OFF", "selected_TNG"],
    ),
    (
        "PLT_MASTER_ARM_COVER",
        &["selected_CLOSED", "selected_OPEN"],
    ),
    (
        "PLT_UHF1_FREQ_MODE",
        &["selected_PRESET", "selected_MANUAL", "selected_GUARD"],
    ),
    (
        "PLT_UHF1_FUNCTION",
        &[
            "selected_OFF",
            "selected_MAIN",
            "selected_BOTH",
            "selected_ADF",
        ],
    ),
    (
        "RIO_VUHF_FREQ_MODE",
        &[
            "selected_243",
            "selected_MAN",
            "selected_G",
            "selected_PRESET",
            "selected_READ",
            "selected_LOAD",
        ],
    ),
    (
        "RIO_VUHF_MODE",
        &[
            "selected_OFF",
            "selected_TR",
            "selected_TR_G",
            "selected_DF",
            "selected_TEST",
        ],
    ),
    (
        "RIO_TID_MODE_NAV",
        &[
            "selected_OFF",
            "selected_ALIGN_GND",
            "selected_ALIGN_CVA",
            "selected_ALIGN_CAT",
            "selected_INS",
            "selected_AM_AHRS",
            "selected_AM_IMU",
        ],
    ),
    (
        "RIO_TID_MODE_DEST",
        &[
            "selected_SP1",
            "selected_SP2",
            "selected_SP3",
            "selected_FP",
            "selected_IP",
            "selected_ST",
            "selected_HB",
            "selected_MAN",
        ],
    ),
    (
        "PLT_TACAN_MODE",
        &[
            "selected_OFF",
            "selected_REC",
            "selected_TR",
            "selected_AA",
            "selected_BCN",
        ],
    ),
    (
        "RIO_TACAN_MODE",
        &[
            "selected_OFF",
            "selected_REC",
            "selected_TR",
            "selected_AA",
            "selected_BCN",
        ],
    ),
];

pub(super) fn positions(id: &str) -> Option<&'static [&'static str]> {
    POSITIONS
        .iter()
        .find_map(|(candidate, labels)| (*candidate == id).then_some(*labels))
}

pub(super) fn classify(id: &str, raw: u64) -> Option<&'static str> {
    let index = usize::try_from(raw).ok()?;
    positions(id)?.get(index).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_reviewed_positions_are_classified() {
        let mut ids = std::collections::BTreeSet::new();
        for (id, labels) in POSITIONS {
            assert!(ids.insert(id));
            for (index, label) in labels.iter().enumerate() {
                assert_eq!(classify(id, index as u64), Some(*label));
            }
            assert_eq!(classify(id, labels.len() as u64), None);
            assert_eq!(classify(id, u64::MAX), None);
        }
        assert_eq!(classify("UNREVIEWED_CONTROL", 0), None);
        assert_eq!(classify("PLT_ENGINE_FUEL_CUT_L", 0), None);
    }
}
