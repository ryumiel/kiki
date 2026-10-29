//! Reviewed endpoint display symbols, not physical locks or actuator angles.
//!
//! Evidence: analogue/gear-indicator-review.md, supplemental-flags-bugs.md,
//! right-panel and AOA inspection records. The caller must validate source
//! identity, catalog definitions and receipt freshness for this row AND every
//! value supplied by `dependent`. No thresholds infer settled float endpoints.
//! In-domain intermediate travel has its own category; it does not establish
//! glyph visibility, mechanical position, or whether a mechanism is moving.

/// Channels whose categorical semantics are implemented here. Source-defined
/// boolean lamps report lit/unlit only. Lossy boolean aliases cannot replace
/// animation arguments when a label requires a registered pose or glyph.
pub(super) const SUPPORTED_IDENTIFIERS: &[&str] = &[
    "PLT_FUEL_QUANT_SEL",
    "PLT_AHRS_MODE",
    "PLT_AHRS_HEMISPHERE",
    "PLT_BIT_SWITCH",
    "PLT_BIT_SWITCH_PUSH",
    "RIO_HCU_TCS",
    "RIO_HCU_RADAR",
    "RIO_COMP_FLAG",
    "PLT_ALT_METER_STBY",
    "RIO_ALT_METER_STBY",
    "PLT_TACAN_COMAND_PLT",
    "PLT_TACAN_COMAND_NFO",
    "PLT_TACAN_GO",
    "PLT_TACAN_NOGO",
    "RIO_TACAN_GO",
    "RIO_TACAN_NOGO",
    "RIO_TACAN_COMAND_IND",
    "PLT_HSD_BIT_INDICATOR",
    "RIO_DDD_RANGE_ROLLER",
    "RIO_TID_SRC_ROLLER",
    "RIO_DDD_RADAR_MODE",
    "RIO_TID_STEER_ROLLER",
    "PLT_WEAPON_STORE_1A",
    "PLT_WEAPON_STORE_1B",
    "PLT_WEAPON_STORE_3",
    "PLT_WEAPON_STORE_4",
    "PLT_WEAPON_STORE_5",
    "PLT_WEAPON_STORE_6",
    "PLT_WEAPON_STORE_8B",
    "PLT_WEAPON_STORE_8A",
    "PLT_GUN_LEAD_PLUSMINUS",
    "PLT_HYD_SPOIL_FLAG",
    "PLT_HYD_EMERG_HI_FLAG",
    "PLT_HYD_EMERG_LOW_FLAG",
    "PLT_AOA_FAST",
    "PLT_AOA_OPT",
    "PLT_AOA_SLOW",
    "PLT_AOA_UNITS_OFF",
    "PLT_SWEEP_FLAG_AUTO",
    "PLT_SWEEP_FLAG_EMER",
    "PLT_SWEEP_FLAG_MAN",
    "PLT_SWEEP_FLAG_OFF",
    "PLT_SWEEP_FLAG_OVER",
    "PLT_STDBYAI_OFF_FLAG",
    "PLT_COMP_FLAG",
    "RIO_STDBYAI_OFF_FLAG",
    "PLT_RADARALTI_FLAG",
    "PLT_LIQU_OXY_FLAG",
    "PLT_GEAR_NOSE_IND",
    "PLT_GEAR_L_IND",
    "PLT_GEAR_R_IND",
    "PLT_GEAR_NOSE_OFF",
    "PLT_GEAR_L_OFF",
    "PLT_GEAR_R_OFF",
    "PLT_FLAPS_IND",
    "PLT_SLATS_IND",
    "PLT_SLATS_OFF",
    "PLT_SPDBRK_IND",
    "PLT_SPDBRK_FULL",
    "PLT_SPDBRK_OFF",
    "PLT_SPOILER_IND_IL",
    "PLT_SPOILER_IND_IR",
    "PLT_SPOILER_IND_OL",
    "PLT_SPOILER_IND_OR",
    "PLT_SPOILER_DN_IL",
    "PLT_SPOILER_DN_IR",
    "PLT_SPOILER_DN_OL",
    "PLT_SPOILER_DN_OR",
];

const TRANSITION: &str = "Animation is between registered endpoints";
const DOMAIN: &str = "Animation output is outside its unsigned 16-bit domain";
const INTERMEDIATE: &str = "intermediate_indication";
const MISSING: &str = "Required paired display input is missing, stale or incompatible";
type Category = Result<&'static str, &'static str>;

fn endpoint(raw: u64) -> Result<bool, &'static str> {
    match raw {
        0 => Ok(false),
        65535 => Ok(true),
        1..=65534 => Err(TRANSITION),
        _ => Err(DOMAIN),
    }
}

fn choose(raw: u64, zero: &'static str, one: &'static str) -> Category {
    endpoint(raw).map(|one_set| if one_set { one } else { zero })
}

fn selector(raw: u64, labels: &[&'static str]) -> Category {
    usize::try_from(raw)
        .ok()
        .and_then(|index| labels.get(index))
        .copied()
        .ok_or("Selector output outside its reviewed enum domain")
}

/// Match registered label positions at export quantization precision. Other
/// in-domain coordinates remain intermediate instead of guessing a label.
fn registered_position(raw: u64, positions: &[(f64, &'static str)]) -> Category {
    positions
        .iter()
        .find(|(phase, _)| (raw as f64 - phase * 65535.0).abs() <= 1.0)
        .map(|(_, label)| *label)
        .ok_or(TRANSITION)
}

/// Painted-label bounds inside the static aperture, with registration margin.
/// Require the entire export quantization interval to fit the readable region.
fn visible_label(raw: u64, regions: &[(f64, f64, &'static str)]) -> Category {
    let low = raw as f64 / 65535.0;
    let high = ((raw + 1) as f64 / 65535.0).min(1.0);
    regions
        .iter()
        .find(|(start, end, _)| low >= *start && high <= *end)
        .map(|(_, _, label)| *label)
        .ok_or(TRANSITION)
}

// Full-glyph aperture registration, two atlas pixels of margin plus 0.0002
// argument allowance inward from sampled bounds. These are not simulator enums.
const DDD_RANGE: &[(f64, f64, &str)] = &[
    (0.0, 0.0525, "range_plus_minus_10_EXP"),
    (0.1107, 0.1962, "range_5"),
    (0.2544, 0.3399, "range_10"),
    (0.3955, 0.4786, "range_20"),
    (0.5392, 0.6223, "range_50"),
    (0.6829, 0.7660, "range_100"),
    (0.8266, 0.9097, "range_200"),
    (0.9606, 1.0, "blank"),
];
const TID_SOURCE: &[(f64, f64, &str)] = &[
    (0.0, 0.0267, "SYMBOL"),
    (0.0646, 0.1887, "blank"),
    (0.2265, 0.2815, "WAY_PT"),
    (0.3519, 0.4046, "ST"),
    (0.4751, 0.5300, "FIX_PT"),
    (0.6005, 0.6554, "IP"),
    (0.7236, 0.7763, "HB"),
    (0.8468, 0.9017, "OWN_A_C"),
    (0.9722, 1.0, "TGT_1"),
];
const DDD_MODE: &[(f64, f64, &str)] = &[
    (0.0, 0.0429, "MRL"),
    (0.0688, 0.1439, "A_G"),
    (0.1698, 0.2431, "VSL"),
    (0.2708, 0.3441, "OPT_TRK"),
    (0.3718, 0.4451, "TWS_MAN"),
    (0.4639, 0.5390, "TWS_AUTO"),
    (0.5667, 0.6418, "RWS"),
    (0.6659, 0.7410, "PLM"),
    (0.7684, 0.8427, "PULSE"),
    (0.8682, 0.9425, "PD"),
    (0.9698, 1.0, "PAL"),
];
const TID_STEERING: &[(f64, f64, &str)] = &[
    (0.0, 0.0264, "MAN"),
    (0.0625, 0.1270, "DEST"),
    (0.1631, 0.2258, "TACAN"),
    (0.2637, 0.3264, "D_L"),
    (0.3643, 0.4270, "LD_CLSN"),
    (0.4560, 0.5205, "PURST"),
    (0.5584, 0.6228, "LD_PURST"),
    (0.6572, 0.7217, "CLSN"),
    (0.7595, 0.8240, "YYY"),
    (0.8601, 0.9246, "ZZZ"),
    (0.9586, 1.0, "blank"),
];

/// `None` means unsupported, `Some(Err(_))` unavailable, `Some(Ok(_))` a
/// qualified display category. The callback returns decoded catalog raw values,
/// never animation fractions. It must enforce exactly the same source, catalog
/// and freshness guards as the primary channel. Received records need not be
/// atomic, so labels do not certify transition timing or mechanical state.
pub(super) fn classify(
    identifier: &str,
    raw: u64,
    dependent: impl Fn(&str) -> Option<u64>,
) -> Option<Category> {
    if !SUPPORTED_IDENTIFIERS.contains(&identifier) {
        return None;
    }
    // Invalid primary data is never rescued by a paired OFF/DN overlay.
    if raw > 65535 {
        return Some(Err(DOMAIN));
    }
    let paired = |id: &str| dependent(id).ok_or(MISSING).and_then(endpoint);
    let result = match identifier {
        "PLT_FUEL_QUANT_SEL" => selector(raw, &["selected_EXT", "selected_FEED", "selected_WING"]),
        "PLT_AHRS_MODE" => selector(raw, &["selected_COMP", "selected_SLAVED", "selected_DG"]),
        "PLT_AHRS_HEMISPHERE" => selector(raw, &["selected_N", "selected_S"]),
        "PLT_BIT_SWITCH" => selector(
            raw,
            &[
                "selected_OFF",
                "selected_LTS",
                "selected_FIRE_DET_EXT",
                "selected_INST",
                "selected_OBC",
                "selected_EMERG_GEN",
                "selected_WG_SWP",
                "selected_FLT_GR_DN",
                "selected_FLT_GR_UP",
                "selected_DL_RAD",
                "selected_STICK_SW",
            ],
        ),
        "PLT_BIT_SWITCH_PUSH" => selector(raw, &["selector_pushed_in", "selector_pulled_out"]),
        "RIO_HCU_TCS" => selector(raw, &["TCS_not_selected", "TCS_selected"]),
        "RIO_HCU_RADAR" => selector(raw, &["RADAR_not_selected", "RADAR_selected"]),
        "RIO_COMP_FLAG" => choose(raw, "range_OFF_source_clear", "range_OFF_source_asserted"),
        "PLT_ALT_METER_STBY" | "RIO_ALT_METER_STBY" => choose(raw, "STBY_hidden", "STBY_exposed"),
        "RIO_TACAN_COMAND_IND" => choose(raw, "NFO_command_indication", "PLT_command_indication"),
        "PLT_HSD_BIT_INDICATOR" => choose(
            raw,
            "HSD_BIT_clear_indication",
            "HSD_BIT_failure_indication",
        ),
        "RIO_DDD_RANGE_ROLLER" => visible_label(raw, DDD_RANGE),
        "RIO_TID_SRC_ROLLER" => visible_label(raw, TID_SOURCE),
        "RIO_DDD_RADAR_MODE" => visible_label(raw, DDD_MODE),
        "RIO_TID_STEER_ROLLER" => visible_label(raw, TID_STEERING),
        "PLT_WEAPON_STORE_1A"
        | "PLT_WEAPON_STORE_1B"
        | "PLT_WEAPON_STORE_3"
        | "PLT_WEAPON_STORE_4"
        | "PLT_WEAPON_STORE_5"
        | "PLT_WEAPON_STORE_6"
        | "PLT_WEAPON_STORE_8B"
        | "PLT_WEAPON_STORE_8A" => registered_position(
            raw,
            &[
                (0.0, "black_not_loaded_or_not_ready_indication"),
                (0.5, "checkerboard_selected_ready_indication"),
                (1.0, "white_ready_indication"),
            ],
        ),
        "PLT_GUN_LEAD_PLUSMINUS" => choose(raw, "plus", "minus"),
        "PLT_HYD_SPOIL_FLAG" => choose(raw, "spoiler_pressure_OFF", "spoiler_pressure_ON"),
        "PLT_HYD_EMERG_HI_FLAG" => choose(raw, "emergency_pump_HIGH_OFF", "emergency_pump_HIGH_ON"),
        "PLT_HYD_EMERG_LOW_FLAG" => choose(raw, "emergency_pump_LOW_OFF", "emergency_pump_LOW_ON"),
        "PLT_AOA_FAST"
        | "PLT_AOA_OPT"
        | "PLT_AOA_SLOW"
        | "PLT_TACAN_COMAND_PLT"
        | "PLT_TACAN_COMAND_NFO"
        | "PLT_TACAN_GO"
        | "PLT_TACAN_NOGO"
        | "RIO_TACAN_GO"
        | "RIO_TACAN_NOGO" => match raw {
            0 => Ok("lamp_unlit"),
            1 => Ok("lamp_lit"),
            _ => Err("Lamp output outside boolean domain"),
        },
        "PLT_AOA_UNITS_OFF" | "PLT_RADARALTI_FLAG" => choose(raw, "OFF_hidden", "OFF_exposed"),
        "PLT_COMP_FLAG" => choose(raw, "range_OFF_hidden", "range_OFF_exposed"),
        "PLT_STDBYAI_OFF_FLAG" | "RIO_STDBYAI_OFF_FLAG" | "PLT_LIQU_OXY_FLAG" => {
            choose(raw, "OFF_exposed", "OFF_hidden")
        }
        "PLT_SWEEP_FLAG_AUTO" => choose(raw, "AUTO_hidden", "AUTO_exposed"),
        "PLT_SWEEP_FLAG_EMER" => choose(raw, "EMER_hidden", "EMER_exposed"),
        "PLT_SWEEP_FLAG_MAN" => choose(raw, "MAN_hidden", "MAN_exposed"),
        "PLT_SWEEP_FLAG_OFF" => choose(raw, "OFF_hidden", "OFF_exposed"),
        "PLT_SWEEP_FLAG_OVER" => choose(raw, "OVERSWEEP_hidden", "OVERSWEEP_exposed"),
        "PLT_GEAR_NOSE_OFF" | "PLT_GEAR_L_OFF" | "PLT_GEAR_R_OFF" => {
            choose(raw, "striped_flag_hidden", "power_off_or_unsafe_indication")
        }
        "PLT_GEAR_NOSE_IND" | "PLT_GEAR_L_IND" | "PLT_GEAR_R_IND" => {
            let off = match identifier {
                "PLT_GEAR_NOSE_IND" => "PLT_GEAR_NOSE_OFF",
                "PLT_GEAR_L_IND" => "PLT_GEAR_L_OFF",
                _ => "PLT_GEAR_R_OFF",
            };
            paired(off).and_then(|off| {
                if off {
                    Ok("power_off_or_unsafe_indication")
                } else {
                    choose(
                        raw,
                        "retracted_and_doors_closed_indication",
                        "down_indication",
                    )
                }
            })
        }
        "PLT_FLAPS_IND" => choose(raw, "UP_indication", "DN_indication"),
        "PLT_SLATS_OFF" => choose(
            raw,
            "striped_flag_hidden",
            "power_off_or_maneuver_slats_extended_indication",
        ),
        "PLT_SLATS_IND" => paired("PLT_SLATS_OFF").and_then(|off| {
            if off {
                Ok("power_off_or_maneuver_slats_extended_indication")
            } else {
                choose(raw, "retracted_indication", "extended_indication")
            }
        }),
        "PLT_SPDBRK_OFF" => choose(raw, "striped_flag_hidden", "system_power_off_indication"),
        "PLT_SPDBRK_IND" | "PLT_SPDBRK_FULL" => (|| {
            let off = paired("PLT_SPDBRK_OFF");
            let (indicator, full) = if identifier == "PLT_SPDBRK_IND" {
                (endpoint(raw), paired("PLT_SPDBRK_FULL"))
            } else {
                (paired("PLT_SPDBRK_IND"), endpoint(raw))
            };
            // All three received coordinates are required. An intermediate
            // coordinate or an OFF overlay must not hide missing/invalid data.
            for value in [&off, &indicator, &full] {
                if let Err(reason) = value {
                    if *reason != TRANSITION {
                        return Err(*reason);
                    }
                }
            }
            if off? {
                return Ok("system_power_off_indication");
            }
            match (indicator?, full?) {
                (false, false) => Ok("retracted_indication"),
                (true, false) => Ok("partial_extension_not_in_motion_indication"),
                (true, true) => Ok("fully_extended_indication"),
                (false, true) => Err("Inconsistent speed-brake display inputs"),
            }
        })(),
        "PLT_SPOILER_DN_IL" | "PLT_SPOILER_DN_IR" | "PLT_SPOILER_DN_OL" | "PLT_SPOILER_DN_OR" => {
            choose(raw, "DN_hidden", "down_and_flush_indication")
        }
        "PLT_SPOILER_IND_IL" | "PLT_SPOILER_IND_IR" | "PLT_SPOILER_IND_OL"
        | "PLT_SPOILER_IND_OR" => {
            let down = match identifier {
                "PLT_SPOILER_IND_IL" => "PLT_SPOILER_DN_IL",
                "PLT_SPOILER_IND_IR" => "PLT_SPOILER_DN_IR",
                "PLT_SPOILER_IND_OL" => "PLT_SPOILER_DN_OL",
                _ => "PLT_SPOILER_DN_OR",
            };
            paired(down).and_then(|down| {
                if down {
                    Ok("down_and_flush_indication")
                } else {
                    choose(
                        raw,
                        "extended_above_wing_indication",
                        "drooped_below_wing_indication",
                    )
                }
            })
        }
        _ => unreachable!("supported identifiers and dispatch must agree"),
    };
    // This category says only that received animation is intermediate. It
    // does not guess which glyph is visible, or claim mechanical motion.
    Some(match result {
        Err(TRANSITION) => Ok(INTERMEDIATE),
        other => other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn label(id: &str, raw: u64, values: &[(&str, u64)]) -> Option<Category> {
        classify(id, raw, |key| {
            values.iter().find(|(id, _)| *id == key).map(|(_, v)| *v)
        })
    }

    #[test]
    fn float_flags_report_intermediates_and_keep_polarity() {
        assert_eq!(
            label("PLT_HYD_SPOIL_FLAG", 65535, &[]),
            Some(Ok("spoiler_pressure_ON"))
        );
        for raw in [1, 32767, 65534] {
            assert_eq!(
                label("PLT_HYD_SPOIL_FLAG", raw, &[]),
                Some(Ok(INTERMEDIATE))
            );
        }
        assert_eq!(label("PLT_HYD_SPOIL_FLAG", 65536, &[]), Some(Err(DOMAIN)));
        assert_eq!(
            label("PLT_STDBYAI_OFF_FLAG", 0, &[]),
            Some(Ok("OFF_exposed"))
        );
        assert_eq!(label("PLT_AOA_UNITS_OFF", 0, &[]), Some(Ok("OFF_hidden")));
        assert_eq!(
            label("PLT_COMP_FLAG", 65535, &[]),
            Some(Ok("range_OFF_exposed"))
        );
        assert_eq!(
            label("PLT_LIQU_OXY_FLAG", 65535, &[]),
            Some(Ok("OFF_hidden"))
        );
    }

    #[test]
    fn lamp_bits_and_independent_mode_flags_are_not_float_thresholds() {
        assert_eq!(label("PLT_AOA_FAST", 1, &[]), Some(Ok("lamp_lit")));
        assert!(label("PLT_AOA_FAST", 65535, &[]).unwrap().is_err());
        assert_eq!(
            label("PLT_SWEEP_FLAG_AUTO", 65535, &[]),
            Some(Ok("AUTO_exposed"))
        );
        assert_eq!(
            label("PLT_SWEEP_FLAG_MAN", 65535, &[]),
            Some(Ok("MAN_exposed"))
        );
        for id in [
            "PLT_FLAPS_IND_LIGHT",
            "PLT_GEAR_L_IND_L",
            "PLT_SPDBRK_FULL_LIGHT",
            "PLT_LIQU_OXY_FLAG_LIGHT",
        ] {
            assert_eq!(label(id, 1, &[]), None);
        }
    }

    #[test]
    fn gear_needs_matching_fresh_off_and_preserves_unsafe_cause_ambiguity() {
        assert_eq!(label("PLT_GEAR_L_IND", 65535, &[]), Some(Err(MISSING)));
        assert_eq!(
            label("PLT_GEAR_L_IND", 65535, &[("PLT_GEAR_R_OFF", 0)]),
            Some(Err(MISSING))
        );
        assert_eq!(
            label("PLT_GEAR_L_IND", 65535, &[("PLT_GEAR_L_OFF", 0)]),
            Some(Ok("down_indication"))
        );
        assert_eq!(
            label("PLT_GEAR_NOSE_IND", 0, &[("PLT_GEAR_NOSE_OFF", 0)]),
            Some(Ok("retracted_and_doors_closed_indication"))
        );
        assert_eq!(
            label("PLT_GEAR_R_IND", 30000, &[("PLT_GEAR_R_OFF", 65535)]),
            Some(Ok("power_off_or_unsafe_indication"))
        );
        assert_eq!(
            label("PLT_GEAR_R_IND", 65535, &[("PLT_GEAR_R_OFF", 1)]),
            Some(Ok(INTERMEDIATE))
        );
    }

    #[test]
    fn slats_flaps_and_spoilers_keep_display_semantics() {
        assert_eq!(
            label("PLT_SLATS_IND", 0, &[("PLT_SLATS_OFF", 65535)]),
            Some(Ok("power_off_or_maneuver_slats_extended_indication"))
        );
        assert_eq!(
            label("PLT_SLATS_IND", 65535, &[("PLT_SLATS_OFF", 0)]),
            Some(Ok("extended_indication"))
        );
        assert_eq!(label("PLT_FLAPS_IND", 32767, &[]), Some(Ok(INTERMEDIATE)));
        assert_eq!(
            label("PLT_SPOILER_IND_IL", 0, &[("PLT_SPOILER_DN_IL", 0)]),
            Some(Ok("extended_above_wing_indication"))
        );
        assert_eq!(
            label("PLT_SPOILER_IND_IR", 65535, &[("PLT_SPOILER_DN_IR", 0)]),
            Some(Ok("drooped_below_wing_indication"))
        );
        assert_eq!(
            label("PLT_SPOILER_IND_OR", 32767, &[("PLT_SPOILER_DN_OR", 65535)]),
            Some(Ok("down_and_flush_indication"))
        );
        assert_eq!(label("PLT_SPOILER_IND_OL", 0, &[]), Some(Err(MISSING)));
    }

    #[test]
    fn speedbrake_checks_three_fields_without_inventing_motion() {
        for (indicator, full, expected) in [
            (0, 0, "retracted_indication"),
            (65535, 0, "partial_extension_not_in_motion_indication"),
            (65535, 65535, "fully_extended_indication"),
        ] {
            assert_eq!(
                label(
                    "PLT_SPDBRK_IND",
                    indicator,
                    &[("PLT_SPDBRK_OFF", 0), ("PLT_SPDBRK_FULL", full)]
                ),
                Some(Ok(expected))
            );
            assert_eq!(
                label(
                    "PLT_SPDBRK_FULL",
                    full,
                    &[("PLT_SPDBRK_OFF", 0), ("PLT_SPDBRK_IND", indicator)]
                ),
                Some(Ok(expected))
            );
        }
        assert!(label(
            "PLT_SPDBRK_IND",
            0,
            &[("PLT_SPDBRK_OFF", 0), ("PLT_SPDBRK_FULL", 65535)]
        )
        .unwrap()
        .is_err());
        assert!(label("PLT_SPDBRK_IND", 65535, &[("PLT_SPDBRK_OFF", 0)])
            .unwrap()
            .is_err());
        assert_eq!(
            label(
                "PLT_SPDBRK_IND",
                30000,
                &[("PLT_SPDBRK_OFF", 65535), ("PLT_SPDBRK_FULL", 0)]
            ),
            Some(Ok("system_power_off_indication"))
        );
    }

    #[test]
    fn intermediate_cannot_hide_missing_or_invalid_inputs() {
        assert_eq!(
            label("PLT_SPDBRK_IND", 0, &[("PLT_SPDBRK_OFF", 32767)]),
            Some(Err(MISSING))
        );
        assert_eq!(
            label("PLT_SPDBRK_IND", 0, &[("PLT_SPDBRK_OFF", 65535)]),
            Some(Err(MISSING))
        );
        assert_eq!(label("PLT_GEAR_L_IND", 32767, &[]), Some(Err(MISSING)));
        assert_eq!(
            label("PLT_GEAR_L_IND", 32767, &[("PLT_GEAR_L_OFF", 65536)]),
            Some(Err(DOMAIN))
        );
        assert_eq!(
            label("PLT_GEAR_L_IND", 65536, &[("PLT_GEAR_L_OFF", 65535)]),
            Some(Err(DOMAIN))
        );
        assert_eq!(
            label("PLT_SPDBRK_IND", 32767, &[("PLT_SPDBRK_OFF", 0)]),
            Some(Err(MISSING))
        );
        assert_eq!(
            label(
                "PLT_SPDBRK_IND",
                32767,
                &[("PLT_SPDBRK_OFF", 0), ("PLT_SPDBRK_FULL", 65536)]
            ),
            Some(Err(DOMAIN))
        );
        assert_eq!(
            label("PLT_SPDBRK_FULL", 32767, &[("PLT_SPDBRK_OFF", 0)]),
            Some(Err(MISSING))
        );
        assert_eq!(
            label(
                "PLT_SPDBRK_IND",
                32767,
                &[("PLT_SPDBRK_OFF", 0), ("PLT_SPDBRK_FULL", 0)]
            ),
            Some(Ok(INTERMEDIATE))
        );
        assert_eq!(
            label("PLT_SPOILER_IND_IL", 32767, &[("PLT_SPOILER_DN_IL", 0)]),
            Some(Ok(INTERMEDIATE))
        );
    }

    #[test]
    fn every_advertised_identifier_has_dispatch() {
        for id in SUPPORTED_IDENTIFIERS {
            assert!(classify(id, 0, |_| Some(0)).is_some(), "{id}");
        }
        assert_eq!(classify("unknown", 0, |_| Some(0)), None);
    }

    #[test]
    fn selectors_use_decoded_enums_not_normalized_animation_endpoints() {
        for (id, labels) in [
            (
                "PLT_FUEL_QUANT_SEL",
                vec!["selected_EXT", "selected_FEED", "selected_WING"],
            ),
            (
                "PLT_AHRS_MODE",
                vec!["selected_COMP", "selected_SLAVED", "selected_DG"],
            ),
            ("PLT_AHRS_HEMISPHERE", vec!["selected_N", "selected_S"]),
            (
                "PLT_BIT_SWITCH",
                vec![
                    "selected_OFF",
                    "selected_LTS",
                    "selected_FIRE_DET_EXT",
                    "selected_INST",
                    "selected_OBC",
                    "selected_EMERG_GEN",
                    "selected_WG_SWP",
                    "selected_FLT_GR_DN",
                    "selected_FLT_GR_UP",
                    "selected_DL_RAD",
                    "selected_STICK_SW",
                ],
            ),
            (
                "PLT_BIT_SWITCH_PUSH",
                vec!["selector_pushed_in", "selector_pulled_out"],
            ),
            ("RIO_HCU_TCS", vec!["TCS_not_selected", "TCS_selected"]),
            (
                "RIO_HCU_RADAR",
                vec!["RADAR_not_selected", "RADAR_selected"],
            ),
        ] {
            for (raw, expected) in labels.iter().enumerate() {
                assert_eq!(label(id, raw as u64, &[]), Some(Ok(*expected)), "{id}");
            }
            assert!(matches!(label(id, labels.len() as u64, &[]), Some(Err(_))));
            assert!(matches!(label(id, 65535, &[]), Some(Err(_))));
        }
        // Independent button states need no paired receipt. Two unselected
        // buttons do not classify the complete four-button HCU mode selector.
        assert_eq!(label("RIO_HCU_TCS", 0, &[]), Some(Ok("TCS_not_selected")));
    }

    #[test]
    fn rio_bdhi_classifies_source_context_without_claiming_visible_glyphs() {
        assert_eq!(
            label("RIO_COMP_FLAG", 0, &[]),
            Some(Ok("range_OFF_source_clear"))
        );
        assert_eq!(
            label("RIO_COMP_FLAG", 65535, &[]),
            Some(Ok("range_OFF_source_asserted"))
        );
        for raw in [1, 32768, 65534] {
            assert_eq!(label("RIO_COMP_FLAG", raw, &[]), Some(Ok(INTERMEDIATE)));
        }
        assert_eq!(label("RIO_COMP_FLAG", 65536, &[]), Some(Err(DOMAIN)));
    }

    #[test]
    fn altimeter_backup_flags_are_mode_labels() {
        for id in ["PLT_ALT_METER_STBY", "RIO_ALT_METER_STBY"] {
            assert_eq!(label(id, 0, &[]), Some(Ok("STBY_hidden")));
            assert_eq!(label(id, 65535, &[]), Some(Ok("STBY_exposed")));
            assert_eq!(label(id, 32768, &[]), Some(Ok(INTERMEDIATE)));
            assert_eq!(label(id, 65536, &[]), Some(Err(DOMAIN)));
        }
    }

    #[test]
    fn tacan_lamps_use_boolean_domain_not_float_endpoints() {
        for id in [
            "PLT_TACAN_COMAND_PLT",
            "PLT_TACAN_COMAND_NFO",
            "PLT_TACAN_GO",
            "PLT_TACAN_NOGO",
            "RIO_TACAN_GO",
            "RIO_TACAN_NOGO",
        ] {
            assert_eq!(label(id, 0, &[]), Some(Ok("lamp_unlit")));
            assert_eq!(label(id, 1, &[]), Some(Ok("lamp_lit")));
            assert!(matches!(label(id, 2, &[]), Some(Err(_))));
            assert!(matches!(label(id, 65535, &[]), Some(Err(_))));
        }
    }

    #[test]
    fn station_windows_have_three_registered_glyphs() {
        for id in [
            "PLT_WEAPON_STORE_1A",
            "PLT_WEAPON_STORE_1B",
            "PLT_WEAPON_STORE_3",
            "PLT_WEAPON_STORE_4",
            "PLT_WEAPON_STORE_5",
            "PLT_WEAPON_STORE_6",
            "PLT_WEAPON_STORE_8B",
            "PLT_WEAPON_STORE_8A",
        ] {
            assert_eq!(
                label(id, 0, &[]),
                Some(Ok("black_not_loaded_or_not_ready_indication"))
            );
            for raw in [32767, 32768] {
                assert_eq!(
                    label(id, raw, &[]),
                    Some(Ok("checkerboard_selected_ready_indication"))
                );
            }
            assert_eq!(label(id, 65535, &[]), Some(Ok("white_ready_indication")));
            assert_eq!(label(id, 16384, &[]), Some(Ok(INTERMEDIATE)));
            assert_eq!(label(id, 65536, &[]), Some(Err(DOMAIN)));
        }
        assert_eq!(
            label("RIO_TACAN_COMAND_IND", 0, &[]),
            Some(Ok("NFO_command_indication"))
        );
        assert_eq!(
            label("RIO_TACAN_COMAND_IND", 65535, &[]),
            Some(Ok("PLT_command_indication"))
        );
    }

    #[test]
    fn registered_label_positions_respect_export_quantization() {
        let positions = [(0.0, "first"), (0.5, "middle"), (1.0, "last")];
        assert_eq!(registered_position(0, &positions), Ok("first"));
        assert_eq!(registered_position(32767, &positions), Ok("middle"));
        assert_eq!(registered_position(32768, &positions), Ok("middle"));
        assert_eq!(registered_position(65535, &positions), Ok("last"));
        assert_eq!(registered_position(32000, &positions), Err(TRANSITION));
    }

    #[test]
    fn roller_labels_accept_readable_offsets_and_reject_gaps() {
        for (id, regions) in [
            ("RIO_DDD_RANGE_ROLLER", DDD_RANGE),
            ("RIO_TID_SRC_ROLLER", TID_SOURCE),
            ("RIO_DDD_RADAR_MODE", DDD_MODE),
            ("RIO_TID_STEER_ROLLER", TID_STEERING),
        ] {
            for &(low, high, expected) in regions {
                let middle = (((low + high) / 2.0) * 65535.0).floor() as u64;
                assert_eq!(label(id, middle, &[]), Some(Ok(expected)), "{id}");
                if low > 0.0 {
                    let before = (low * 65535.0).floor() as u64 - 1;
                    assert_eq!(label(id, before, &[]), Some(Ok(INTERMEDIATE)));
                }
                if high < 1.0 {
                    let after = (high * 65535.0).ceil() as u64 + 1;
                    assert_eq!(label(id, after, &[]), Some(Ok(INTERMEDIATE)));
                }
            }
            assert_eq!(label(id, 65536, &[]), Some(Err(DOMAIN)));
        }
        assert_eq!(label("RIO_DDD_RADAR_MODE", 38993, &[]), Some(Ok("RWS")));
        assert_eq!(label("RIO_TID_SRC_ROLLER", 57343, &[]), Some(Ok("OWN_A_C")));
        assert_eq!(label("RIO_DDD_RANGE_ROLLER", 65535, &[]), Some(Ok("blank")));
        assert_eq!(label("RIO_TID_STEER_ROLLER", 65535, &[]), Some(Ok("blank")));
        assert_eq!(
            label("PLT_HSD_BIT_INDICATOR", 0, &[]),
            Some(Ok("HSD_BIT_clear_indication"))
        );
        assert_eq!(
            label("PLT_HSD_BIT_INDICATOR", 65535, &[]),
            Some(Ok("HSD_BIT_failure_indication"))
        );
    }
}
