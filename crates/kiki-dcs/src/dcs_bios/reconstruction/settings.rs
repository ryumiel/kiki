//! Reviewed discrete selector values and decimal selector combinations.
//!
//! Inputs are helper-decoded indices, not animated drum fractions. The caller
//! checks the catalog, source identity and freshness of every requested input.
//! Values describe selected settings; they do not certify active operation.

const MISSING: &str =
    "Required setting input is missing, stale, incompatible or outside its reviewed domain";

#[cfg(test)]
pub(super) const IDENTIFIERS: &[&str] = &[
    "RIO_CMDS_CHAFF_SALVO_QUAN",
    "RIO_CMDS_CHAFF_SALVO_INTER",
    "RIO_CMDS_FLARE_QUAN",
    "RIO_CMDS_FLARE_INTER",
    "RIO_CMDS_JAMM_QUAN",
    "RIO_TID_RANGE",
    "RIO_RADAR_ELE_BARS",
    "RIO_RADAR_AZI_SCAN",
    "RIO_CMDS_JAMM_INTER_100",
    "RIO_CMDS_JAMM_INTER_10",
    "RIO_CMDS_JAMM_INTER_UNIT",
    "RIO_WEAPON_INTER_100",
    "RIO_WEAPON_INTER_10",
    "RIO_WEAPON_QUANT_10",
    "RIO_WEAPON_QUANTR_1",
    "RIO_IFF_M1_10",
    "RIO_IFF_M1_1",
    "RIO_IFF_M3_1000",
    "RIO_IFF_M3_100",
    "RIO_IFF_M3_10",
    "RIO_IFF_M3_1",
    "RIO_DATALINK_ADDR_HI",
    "RIO_DATALINK_ADDR_LO",
    "RIO_DATALINK_FREQ_10",
    "RIO_DATALINK_FREQ_1",
    "RIO_DATALINK_FREQ_100",
];

/// Expected catalog maximum and output unit, including the catalog's unused
/// IFF codes. Evaluation separately applies the inspected digit draw limits.
pub(super) fn spec(id: &str) -> Option<(u64, &'static str)> {
    Some(match id {
        "RIO_CMDS_CHAFF_SALVO_QUAN" => (6, "salvos"),
        "RIO_CMDS_CHAFF_SALVO_INTER" | "RIO_CMDS_FLARE_INTER" => (4, "s"),
        "RIO_CMDS_FLARE_QUAN" => (5, "flares"),
        "RIO_CMDS_JAMM_QUAN" => (3, "jammers"),
        "RIO_TID_RANGE" => (4, "NM display diameter"),
        "RIO_RADAR_ELE_BARS" => (3, "bars"),
        "RIO_RADAR_AZI_SCAN" => (3, "deg half-width"),
        "RIO_CMDS_JAMM_INTER_100" => (9, "s"),
        "RIO_WEAPON_INTER_100" => (9, "ms"),
        "RIO_WEAPON_QUANT_10" => (9, "stores"),
        "RIO_IFF_M1_10" | "RIO_IFF_M3_1000" => (9, "code"),
        "RIO_DATALINK_ADDR_HI" => (9, "address suffix"),
        "RIO_DATALINK_FREQ_10" => (9, "MHz selected"),
        "RIO_CMDS_JAMM_INTER_10"
        | "RIO_CMDS_JAMM_INTER_UNIT"
        | "RIO_WEAPON_INTER_10"
        | "RIO_WEAPON_QUANTR_1"
        | "RIO_IFF_M1_1"
        | "RIO_IFF_M3_100"
        | "RIO_IFF_M3_10"
        | "RIO_IFF_M3_1"
        | "RIO_DATALINK_ADDR_LO"
        | "RIO_DATALINK_FREQ_1"
        | "RIO_DATALINK_FREQ_100" => (9, "digit"),
        _ => return None,
    })
}

fn digit(raw: &impl Fn(&str) -> Option<u64>, id: &str, maximum: u64) -> Result<f64, &'static str> {
    raw(id)
        .filter(|value| *value <= maximum)
        .map(|value| value as f64)
        .ok_or(MISSING)
}

pub(super) fn evaluate(id: &str, raw: impl Fn(&str) -> Option<u64>) -> Result<f64, &'static str> {
    let table: Option<&[f64]> = match id {
        "RIO_CMDS_CHAFF_SALVO_QUAN" => Some(&[1., 2., 4., 6., 8., 10., 15.]),
        "RIO_CMDS_CHAFF_SALVO_INTER" | "RIO_CMDS_FLARE_INTER" => Some(&[2., 4., 6., 8., 10.]),
        "RIO_CMDS_FLARE_QUAN" => Some(&[2., 3., 4., 6., 8., 10.]),
        "RIO_CMDS_JAMM_QUAN" => Some(&[1., 2., 3., 4.]),
        "RIO_TID_RANGE" => Some(&[25., 50., 100., 200., 400.]),
        "RIO_RADAR_ELE_BARS" => Some(&[1., 2., 4., 8.]),
        "RIO_RADAR_AZI_SCAN" => Some(&[10., 20., 40., 65.]),
        _ => None,
    };
    if let Some(values) = table {
        return raw(id)
            .and_then(|value| usize::try_from(value).ok())
            .and_then(|index| values.get(index))
            .copied()
            .ok_or(MISSING);
    }
    Ok(match id {
        "RIO_CMDS_JAMM_INTER_100" => {
            100. * digit(&raw, id, 9)?
                + 10. * digit(&raw, "RIO_CMDS_JAMM_INTER_10", 9)?
                + digit(&raw, "RIO_CMDS_JAMM_INTER_UNIT", 9)?
        }
        "RIO_WEAPON_INTER_100" => {
            100. * digit(&raw, id, 9)? + 10. * digit(&raw, "RIO_WEAPON_INTER_10", 9)?
        }
        "RIO_WEAPON_QUANT_10" => 10. * digit(&raw, id, 9)? + digit(&raw, "RIO_WEAPON_QUANTR_1", 9)?,
        "RIO_IFF_M1_10" => 10. * digit(&raw, id, 7)? + digit(&raw, "RIO_IFF_M1_1", 3)?,
        "RIO_IFF_M3_1000" => {
            1000. * digit(&raw, id, 7)?
                + 100. * digit(&raw, "RIO_IFF_M3_100", 7)?
                + 10. * digit(&raw, "RIO_IFF_M3_10", 7)?
                + digit(&raw, "RIO_IFF_M3_1", 7)?
        }
        "RIO_DATALINK_ADDR_HI" => {
            10. * digit(&raw, id, 9)? + digit(&raw, "RIO_DATALINK_ADDR_LO", 9)?
        }
        "RIO_DATALINK_FREQ_10" => {
            300. + 10. * digit(&raw, id, 9)?
                + digit(&raw, "RIO_DATALINK_FREQ_1", 9)?
                + 0.1 * digit(&raw, "RIO_DATALINK_FREQ_100", 9)?
        }
        "RIO_IFF_M1_1" => digit(&raw, id, 3)?,
        "RIO_IFF_M3_100" | "RIO_IFF_M3_10" | "RIO_IFF_M3_1" => digit(&raw, id, 7)?,
        _ if spec(id).is_some() => digit(&raw, id, 9)?,
        _ => return Err("Setting has no reviewed mapping"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn tables_cover_every_detent_and_reject_spare_codes() {
        for (id, values) in [
            (
                "RIO_CMDS_CHAFF_SALVO_QUAN",
                &[1., 2., 4., 6., 8., 10., 15.][..],
            ),
            ("RIO_CMDS_CHAFF_SALVO_INTER", &[2., 4., 6., 8., 10.][..]),
            ("RIO_CMDS_FLARE_QUAN", &[2., 3., 4., 6., 8., 10.][..]),
            ("RIO_CMDS_FLARE_INTER", &[2., 4., 6., 8., 10.][..]),
            ("RIO_CMDS_JAMM_QUAN", &[1., 2., 3., 4.][..]),
            ("RIO_TID_RANGE", &[25., 50., 100., 200., 400.][..]),
            ("RIO_RADAR_ELE_BARS", &[1., 2., 4., 8.][..]),
            ("RIO_RADAR_AZI_SCAN", &[10., 20., 40., 65.][..]),
        ] {
            for (raw, expected) in values.iter().enumerate() {
                assert_eq!(evaluate(id, |_| Some(raw as u64)), Ok(*expected));
            }
            assert!(evaluate(id, |_| Some(values.len() as u64)).is_err());
            assert!(evaluate(id, |_| None).is_err());
        }
        let mut ids = std::collections::BTreeSet::new();
        for id in IDENTIFIERS {
            assert!(ids.insert(id));
            assert!(spec(id).is_some());
        }
        assert_eq!(spec("UNREVIEWED_SETTING"), None);
    }

    #[test]
    fn composite_place_values_keep_literal_settings_and_digit_limits() {
        for (id, digits, expected) in [
            (
                "RIO_CMDS_JAMM_INTER_100",
                vec![
                    ("RIO_CMDS_JAMM_INTER_100", 9),
                    ("RIO_CMDS_JAMM_INTER_10", 8),
                    ("RIO_CMDS_JAMM_INTER_UNIT", 7),
                ],
                987.,
            ),
            (
                "RIO_WEAPON_INTER_100",
                vec![("RIO_WEAPON_INTER_100", 9), ("RIO_WEAPON_INTER_10", 8)],
                980.,
            ),
            (
                "RIO_WEAPON_QUANT_10",
                vec![("RIO_WEAPON_QUANT_10", 9), ("RIO_WEAPON_QUANTR_1", 8)],
                98.,
            ),
            (
                "RIO_IFF_M1_10",
                vec![("RIO_IFF_M1_10", 7), ("RIO_IFF_M1_1", 3)],
                73.,
            ),
            (
                "RIO_IFF_M3_1000",
                vec![
                    ("RIO_IFF_M3_1000", 7),
                    ("RIO_IFF_M3_100", 6),
                    ("RIO_IFF_M3_10", 5),
                    ("RIO_IFF_M3_1", 4),
                ],
                7654.,
            ),
            (
                "RIO_DATALINK_ADDR_HI",
                vec![("RIO_DATALINK_ADDR_HI", 9), ("RIO_DATALINK_ADDR_LO", 8)],
                98.,
            ),
            (
                "RIO_DATALINK_FREQ_10",
                vec![
                    ("RIO_DATALINK_FREQ_10", 9),
                    ("RIO_DATALINK_FREQ_1", 8),
                    ("RIO_DATALINK_FREQ_100", 7),
                ],
                398.7,
            ),
        ] {
            let mut raw: BTreeMap<_, _> = digits.into_iter().collect();
            assert!((evaluate(id, |key| raw.get(key).copied()).unwrap() - expected).abs() < 1e-9);
            let peer = *raw.keys().find(|key| **key != id).unwrap();
            raw.remove(peer);
            assert!(evaluate(id, |key| raw.get(key).copied()).is_err());
        }
        assert!(evaluate("RIO_IFF_M1_1", |_| Some(4)).is_err());
        assert!(evaluate("RIO_IFF_M1_10", |_| Some(8)).is_err());
        assert!(evaluate("RIO_IFF_M3_1", |_| Some(8)).is_err());
        assert!(evaluate("RIO_IFF_M3_1000", |_| Some(8)).is_err());
    }
}
