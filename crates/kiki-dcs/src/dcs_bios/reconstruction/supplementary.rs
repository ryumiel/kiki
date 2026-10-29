//! Supplementary indications registered against the installed model and artwork.
//!
//! Sources: supplementary-geometry.json and standby-geometry-review.json in the
//! F-14 investigation; tilted compass composition additionally has controlled
//! renderer witnesses. These remain source/model estimates, not sensor-accuracy
//! checks. Callers enforce source identity, catalog and freshness.

const MAX_RAW: u64 = 65535;

fn checked_raw(raw: Option<u64>) -> Result<u64, &'static str> {
    match raw {
        Some(value) if value <= MAX_RAW => Ok(value),
        Some(_) => Err("Supplementary indication is outside its 16-bit domain"),
        None => Err("Required supplementary input is missing, stale or incompatible"),
    }
}

/// Neutral tilt retains the established source-axis phase estimate, including
/// unavailable roll context. Tilted readings require all geometry inputs and
/// use a baseline-relative fixed-index correction with explicit qualifications.
pub(super) fn compass_heading(
    heading: Option<u64>,
    tilt: Option<u64>,
    roll: Option<u64>,
) -> Result<f64, &'static str> {
    let heading = checked_raw(heading)?;
    let tilt = checked_raw(tilt)?;
    if let Some(roll) = roll {
        checked_raw(Some(roll))?;
    }
    let phase = heading as f64 / MAX_RAW as f64;
    if matches!(tilt, 32767 | 32768) {
        return Ok((360.0 * phase).rem_euclid(360.0));
    }
    let roll = checked_raw(roll)?;
    let roll = if matches!(roll, 32767 | 32768) {
        0.0
    } else {
        2.0 * roll as f64 / MAX_RAW as f64 - 1.0
    };
    super::compass::heading(phase, 2.0 * tilt as f64 / MAX_RAW as f64 - 1.0, roll)
}

/// Color of each brake accumulator's indicated sector, without interpolated PSI.
/// The source registration retains a two-degree boundary allowance. Unknown
/// color within that region is explicit, rather than guessing a pressure band.
pub(super) fn brake_band(identifier: &str, raw: Option<u64>) -> Result<&'static str, &'static str> {
    let phase = checked_raw(raw)? as f64 / MAX_RAW as f64;
    let (red_end, green_start) = match identifier {
        "PLT_BRAKE_PRESS_L" => (0.10725033892761086, 0.22574966107238914),
        "PLT_BRAKE_PRESS_R" => (0.15806861255477314, 0.2699313874452269),
        _ => return Err("Unsupported brake accumulator channel"),
    };
    Ok(if phase <= red_end {
        "red_band"
    } else if phase >= green_start {
        "green_band"
    } else {
        "band_boundary_indeterminate"
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compass_cardinals_and_north_alias_preserve_the_registered_orientation() {
        for (raw, expected) in [
            (0, 0.0),
            (16384, 90.0),
            (32768, 180.0),
            (49151, 270.0),
            (65535, 0.0),
        ] {
            let actual = compass_heading(Some(raw), Some(32767), Some(32768)).unwrap();
            assert!((actual - expected).abs() <= 360.0 / MAX_RAW as f64);
        }
    }

    #[test]
    fn compass_requires_each_valid_dependency_and_supported_geometry() {
        for missing in [None, Some(65536)] {
            assert!(compass_heading(missing, Some(32768), Some(32768)).is_err());
            assert!(compass_heading(Some(0), missing, Some(32768)).is_err());
        }
        assert!(compass_heading(Some(0), Some(32768), Some(65536)).is_err());
        for non_neutral in [0, 32766, 32769, 65535] {
            assert!(compass_heading(Some(0), Some(non_neutral), None).is_err());
        }
    }

    #[test]
    fn neutral_tilt_axis_heading_is_invariant_to_roll_context() {
        // The independent geometry grid has eight headings and five roll poses
        // with the same central-ray UV intersection (difference below 1e-5).
        for heading in [0, 8192, 16384, 24576, 32768, 40959, 49151, 57343] {
            let neutral = compass_heading(Some(heading), Some(32768), Some(32768));
            for roll in [
                None,
                Some(0),
                Some(16384),
                Some(32768),
                Some(49151),
                Some(65535),
            ] {
                assert_eq!(compass_heading(Some(heading), Some(32768), roll), neutral);
            }
        }
    }

    #[test]
    fn independent_brake_geometry_and_boundaries_do_not_become_psi() {
        for id in ["PLT_BRAKE_PRESS_L", "PLT_BRAKE_PRESS_R"] {
            assert_eq!(brake_band(id, Some(0)), Ok("red_band"));
            assert_eq!(brake_band(id, Some(65535)), Ok("green_band"));
            assert_eq!(
                brake_band(id, Some(12000)),
                Ok("band_boundary_indeterminate")
            );
            assert!(brake_band(id, None).is_err());
            assert!(brake_band(id, Some(65536)).is_err());
        }
        // At identical raw coordinates PARK and AUX can occupy different bands.
        assert_eq!(
            brake_band("PLT_BRAKE_PRESS_L", Some(8000)),
            Ok("band_boundary_indeterminate")
        );
        assert_eq!(brake_band("PLT_BRAKE_PRESS_R", Some(8000)), Ok("red_band"));
        assert_eq!(
            brake_band("PLT_BRAKE_PRESS_L", Some(16000)),
            Ok("green_band")
        );
        assert_eq!(
            brake_band("PLT_BRAKE_PRESS_R", Some(16000)),
            Ok("band_boundary_indeterminate")
        );
        assert!(brake_band("unknown", Some(0)).is_err());
    }

    #[test]
    fn brake_transition_raw_codes_match_source_intervals() {
        for (id, red_end, green_start) in [
            (
                "PLT_BRAKE_PRESS_L",
                0.10725033892761086,
                0.22574966107238914,
            ),
            ("PLT_BRAKE_PRESS_R", 0.15806861255477314, 0.2699313874452269),
        ] {
            let last_red = (red_end * MAX_RAW as f64).floor() as u64;
            let first_green = (green_start * MAX_RAW as f64).ceil() as u64;
            assert_eq!(brake_band(id, Some(last_red)), Ok("red_band"));
            assert_eq!(
                brake_band(id, Some(last_red + 1)),
                Ok("band_boundary_indeterminate")
            );
            assert_eq!(
                brake_band(id, Some(first_green - 1)),
                Ok("band_boundary_indeterminate")
            );
            assert_eq!(brake_band(id, Some(first_green)), Ok("green_band"));
        }
    }
}
