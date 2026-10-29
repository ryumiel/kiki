//! Registered F-14B IAS/Mach display geometry, not physical flight telemetry.
//!
//! Knots below are copied from the inspected model/artwork registration in
//! `.ephemeral/f14-gauges/analogue/airspeed-registered-tables.json`.
//! Handoff precision follows `airspeed-handoff.md`: interpolation is bounded by
//! the adjacent painted marks, not a sensor error/confidence interval.
//! Callers must enforce exporter, aircraft, catalog and receipt guards first.
// Source table SHA-256: 6b18f54503d54e51eba363d0f085374092e0ab065ea1f901689f321734bd1c73

const IAS: &[[f64; 2]] = &[
    [0.05688918532706692, 80.0],
    [0.07813955381452624, 90.0],
    [0.09952340991451096, 100.0],
    [0.1207356342404992, 110.0],
    [0.14174928380476323, 120.0],
    [0.16539625312571288, 130.0],
    [0.18920737836829768, 140.0],
    [0.21287933001648252, 150.0],
    [0.23621978716975636, 160.0],
    [0.2596190460996468, 170.0],
    [0.2828287332199312, 180.0],
    [0.3064330190922398, 190.0],
    [0.3308217477536561, 200.0],
    [0.333948436893451, 210.0],
    [0.3565863675168031, 220.0],
    [0.38123459636486084, 230.0],
    [0.40450262825477784, 240.0],
    [0.42761127293979667, 250.0],
    [0.44688656448852754, 260.0],
    [0.46488449895784073, 270.0],
    [0.4813253215047938, 280.0],
    [0.4984889968765638, 290.0],
    [0.518154313469742, 300.0],
    [0.5345069604223799, 310.0],
    [0.547714653872591, 320.0],
    [0.5603083122195598, 330.0],
    [0.5744280095478925, 340.0],
    [0.589683452254804, 350.0],
    [0.6005181300627441, 360.0],
    [0.6120727806559527, 370.0],
    [0.6232085357760869, 380.0],
    [0.6345087102316276, 390.0],
    [0.6459733205019877, 400.0],
    [0.6900384200310611, 450.0],
    [0.7312868793060153, 500.0],
    [0.7694852660817473, 550.0],
    [0.8018680781986609, 600.0],
    [0.8345434658440645, 650.0],
    [0.8671258969964496, 700.0],
    [0.8908867381174989, 750.0],
    [0.9150732853685439, 800.0],
    [0.9393503012635045, 850.0],
];

const MACH: &[[f64; 2]] = &[
    [0.412146938202522, 0.4],
    [0.42873516385760724, 0.42],
    [0.44543408766713305, 0.44],
    [0.46199507119544914, 0.46],
    [0.47855778694263335, 0.48],
    [0.49517864280978435, 0.5],
    [0.5089440792040839, 0.52],
    [0.5226845155269286, 0.54],
    [0.5364835372515775, 0.56],
    [0.5503691733589742, 0.58],
    [0.5644527295193574, 0.6],
    [0.5761500690278261, 0.62],
    [0.5881555434939918, 0.64],
    [0.6001634462277785, 0.66],
    [0.6120902024553209, 0.68],
    [0.6236574771119128, 0.7],
    [0.6340305241889594, 0.72],
    [0.6444047241523502, 0.74],
    [0.6548911314010833, 0.76],
    [0.6652391757011205, 0.78],
    [0.6758102429424178, 0.8],
    [0.6856026003003638, 0.82],
    [0.6954227626613926, 0.84],
    [0.7052426980304278, 0.86],
    [0.715117829954585, 0.88],
    [0.7248810565123717, 0.9],
    [0.7339759749321358, 0.92],
    [0.7430700339283277, 0.94],
    [0.7522187129628088, 0.96],
    [0.7612550584308457, 0.98],
    [0.7704013943858111, 1.0],
    [0.7912188433351567, 1.05],
    [0.8121120481474435, 1.1],
    [0.8329973780808648, 1.15],
    [0.85395840174476, 1.2],
    [0.872165309488615, 1.25],
    [0.8901459135206802, 1.3],
    [0.9082897222206735, 1.35],
    [0.9261540323878773, 1.4],
    [0.9417152451492382, 1.45],
    [0.9539202286321612, 1.5],
    [0.969482410905344, 1.55],
    [0.9818001474059562, 1.6],
    [0.9931758779207843, 1.65],
    [1.0050247882854328, 1.7],
    [1.0172641941044867, 1.75],
    [1.0282010387894043, 1.8],
    [1.0399172340478442, 1.85],
    [1.0515524164273413, 1.9],
    [1.0646343760422374, 1.95],
    [1.0749131614229266, 2.0],
    [1.0851659704192904, 2.05],
    [1.095281563386228, 2.1],
    [1.1059547096063806, 2.15],
    [1.1158789049093882, 2.2],
    [1.12552637838093, 2.25],
    [1.134952508628452, 2.3],
    [1.1445742290274656, 2.35],
    [1.1540298766987387, 2.4],
    [1.1629298649367101, 2.45],
    [1.1716911723139307, 2.5],
];

const MACH_VISIBLE: [f64; 2] = [0.3178919822324751, 0.9789296345073015];
const VISIBILITY_MARGIN: f64 = 2.0 / 360.0;
#[derive(Debug, PartialEq)]
pub(super) struct AirspeedReading {
    pub ias_knots: Option<f64>,
    pub ias_bracket_knots: Option<[f64; 2]>,
    pub ias_quality: &'static str,
    pub displayed_mach: Option<f64>,
    pub mach_quality: &'static str,
    pub mach_unavailable_reason: Option<&'static str>,
}

/// Decode catalog-masked unsigned 16-bit outputs; missing inputs never become zero.
pub(super) fn interpret(ias_raw: Option<u64>, card_raw: Option<u64>) -> AirspeedReading {
    let Some(ias_phase) = phase(ias_raw) else {
        return AirspeedReading {
            ias_knots: None,
            ias_bracket_knots: None,
            ias_quality: "invalid_or_missing_ias_raw",
            displayed_mach: None,
            mach_quality: "unavailable",
            mach_unavailable_reason: Some("requires_valid_ias_phase"),
        };
    };
    interpret_phases(ias_phase, phase(card_raw))
}

fn phase(raw: Option<u64>) -> Option<f64> {
    raw.filter(|v| *v <= u16::MAX.into())
        .map(|v| v as f64 / f64::from(u16::MAX))
}

fn interpret_phases(ias_phase: f64, card_phase: Option<f64>) -> AirspeedReading {
    // DCS-BIOS floors this unsigned export. The first registered mark can
    // therefore occupy the bin immediately below its exact model coordinate.
    // Only that overlapping bin qualifies; do not extrapolate the scale or
    // reuse this allowance for the sum of IAS and Mach-card coordinates.
    let quantized_endpoint =
        ias_phase < IAS[0][0] && ias_phase + 1.0 / f64::from(u16::MAX) > IAS[0][0];
    let ias_coordinate = if quantized_endpoint {
        IAS[0][0]
    } else {
        ias_phase
    };
    let (ias_knots, ias_bracket_knots) = lookup(ias_coordinate, IAS)
        .map_or((None, None), |(value, bracket)| {
            (Some(value), Some(bracket))
        });
    let ias_quality = match ias_bracket_knots {
        None => "outside_registered_scale",
        Some(_) if quantized_endpoint => "registered-scale-quantized-endpoint",
        Some([200.0, 210.0]) => "interpolated_handoff",
        _ => "registered_scale",
    };
    let mut result = AirspeedReading {
        ias_knots,
        ias_bracket_knots,
        ias_quality,
        displayed_mach: None,
        mach_quality: "registered_scale",
        mach_unavailable_reason: None,
    };
    let Some(card_phase) = card_phase else {
        result.mach_unavailable_reason = Some("invalid_or_missing_card_raw");
        return result;
    };
    let [low, high] = MACH_VISIBLE;
    // The registered face-triangle boundary determines geometric visibility.
    // The earlier two-degree exclusion was not a measured error bound. Keep it
    // as a qualification, while only a raw quantization bin at the edge rejects.
    let quantization = 1.0 / f64::from(u16::MAX);
    let visible = ias_phase > low && ias_phase + quantization < high;
    if !visible {
        result.mach_unavailable_reason =
            Some(if ias_phase + quantization < low || ias_phase > high {
                "mach_scale_covered"
            } else {
                "mach_visibility_boundary_uncertain"
            });
        return result;
    }
    if ias_phase < low + VISIBILITY_MARGIN || ias_phase > high - VISIBILITY_MARGIN {
        result.mach_quality = "registered-geometry-visibility-edge-estimate";
    }
    let mut coordinate = (ias_phase + card_phase).rem_euclid(1.0);
    if coordinate < MACH[0][0] {
        coordinate += 1.0;
    }
    result.displayed_mach = lookup(coordinate, MACH).map(|(value, _)| value);
    if result.displayed_mach.is_none() {
        result.mach_unavailable_reason = Some("outside_registered_mach_scale");
    }
    result
}

fn lookup(coordinate: f64, anchors: &[[f64; 2]]) -> Option<(f64, [f64; 2])> {
    if !coordinate.is_finite() || coordinate < anchors[0][0] || coordinate > anchors.last()?[0] {
        return None;
    }
    // Exact anchors have a singleton display bracket. Other positions retain
    // both neighboring marks, rather than claiming a finer readable precision.
    if let Some(anchor) = anchors.iter().find(|p| (coordinate - p[0]).abs() < 1e-12) {
        return Some((anchor[1], [anchor[1], anchor[1]]));
    }
    let pair = anchors
        .windows(2)
        .find(|p| p[0][0] <= coordinate && coordinate < p[1][0])?;
    let [a, b] = [pair[0], pair[1]];
    let value = a[1] + (coordinate - a[0]) / (b[0] - a[0]) * (b[1] - a[1]);
    Some((value, [a[1], b[1]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_anchor_and_unmarked_endpoint_is_bounded() {
        for anchors in [IAS, MACH] {
            assert!(anchors
                .windows(2)
                .all(|p| p[0][0] < p[1][0] && p[0][1] < p[1][1]));
            for &[phase, value] in anchors {
                assert_eq!(lookup(phase, anchors), Some((value, [value, value])));
            }
            assert_eq!(lookup(anchors[0][0] - 0.0001, anchors), None);
            assert_eq!(lookup(anchors.last().unwrap()[0] + 0.0001, anchors), None);
        }
        assert_eq!(interpret(Some(0), Some(0)).ias_knots, None);
        assert_eq!(interpret(Some(65535), Some(0)).ias_knots, None);
        assert_eq!(interpret(Some(0), Some(0)).displayed_mach, None);
    }

    #[test]
    fn missing_inputs_preserve_only_independent_ias() {
        for bad in [None, Some(65536), Some(u64::MAX)] {
            let result = interpret(bad, Some(32768));
            assert!(result.ias_knots.is_none() && result.displayed_mach.is_none());
            let result = interpret(Some(32768), bad);
            assert!(result.ias_knots.is_some() && result.displayed_mach.is_none());
            assert_eq!(
                result.mach_unavailable_reason,
                Some("invalid_or_missing_card_raw")
            );
        }
    }

    #[test]
    fn floored_first_ias_mark_is_qualified_without_extending_the_scale() {
        let raw = (IAS[0][0] * f64::from(u16::MAX)).floor() as u64;
        assert_eq!(raw, 3728);
        let reading = interpret(Some(raw), None);
        assert_eq!(reading.ias_knots, Some(80.0));
        assert_eq!(reading.ias_bracket_knots, Some([80.0, 80.0]));
        assert_eq!(reading.ias_quality, "registered-scale-quantized-endpoint");
        assert_eq!(interpret(Some(raw - 1), None).ias_knots, None);

        let above_last = (IAS.last().unwrap()[0] * f64::from(u16::MAX)).ceil() as u64;
        assert_eq!(interpret(Some(above_last), None).ias_knots, None);
        // The transformed Mach coordinate retains its own registered bounds.
        assert_eq!(lookup(MACH[0][0] - 0.5 / 65535.0, MACH), None);
        assert_eq!(lookup(MACH.last().unwrap()[0] + 0.5 / 65535.0, MACH), None);
    }

    #[test]
    fn entire_200_to_210_raw_interval_is_monotone_and_bracketed() {
        let low = IAS.iter().find(|p| p[1] == 200.0).unwrap()[0];
        let high = IAS.iter().find(|p| p[1] == 210.0).unwrap()[0];
        let mut previous = 200.0;
        let mut count = 0;
        for raw in (low * 65535.0).ceil() as u64..=(high * 65535.0).floor() as u64 {
            let r = interpret(Some(raw), None);
            assert_eq!(r.ias_quality, "interpolated_handoff");
            assert_eq!(r.ias_bracket_knots, Some([200.0, 210.0]));
            let value = r.ias_knots.unwrap();
            assert!(value >= previous && value <= 210.0);
            previous = value;
            count += 1;
        }
        assert_eq!(count, 205);
    }

    #[test]
    fn saved_renderer_poses_and_coupling_match_readable_marks() {
        let c = interpret_phases(0.5, Some(0.0));
        let d = interpret_phases(0.75, Some(0.0));
        let e = interpret_phases(0.5, Some(0.25));
        assert!((290.0..310.0).contains(&c.ias_knots.unwrap()));
        assert!((0.49..0.52).contains(&c.displayed_mach.unwrap()));
        assert!((500.0..550.0).contains(&d.ias_knots.unwrap()));
        assert!((0.93..0.98).contains(&d.displayed_mach.unwrap()));
        assert_eq!(e.ias_knots, c.ias_knots);
        assert_eq!(e.displayed_mach, d.displayed_mach);
        assert!(interpret_phases(0.8, Some(0.3)).displayed_mach.unwrap() > 2.0);
    }

    #[test]
    fn interior_visibility_margin_is_qualified_instead_of_discarded() {
        for phase in [MACH_VISIBLE[0] + 0.001, MACH_VISIBLE[1] - 0.001] {
            let reading = interpret_phases(phase, Some(0.1));
            assert!(reading.displayed_mach.is_some());
            assert_eq!(
                reading.mach_quality,
                "registered-geometry-visibility-edge-estimate"
            );
        }
        let edge = MACH_VISIBLE[1] - 0.5 / f64::from(u16::MAX);
        assert_eq!(
            interpret_phases(edge, Some(0.2)).mach_unavailable_reason,
            Some("mach_visibility_boundary_uncertain")
        );
    }

    #[test]
    fn visibility_boundaries_and_unprinted_mach_arc_are_not_readings() {
        let [low, high] = MACH_VISIBLE;
        for phase in [low, high] {
            assert_eq!(
                interpret_phases(phase, Some(0.2)).mach_unavailable_reason,
                Some("mach_visibility_boundary_uncertain")
            );
        }
        assert_eq!(
            interpret_phases(0.25, Some(0.25)).mach_unavailable_reason,
            Some("mach_scale_covered")
        );
        assert_eq!(
            interpret_phases(0.5, Some(0.8)).mach_unavailable_reason,
            Some("outside_registered_mach_scale")
        );
    }
}
