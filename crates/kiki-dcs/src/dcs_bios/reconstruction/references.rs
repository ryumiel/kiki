//! Selected reference coordinates, not independently measured flight state.
//! Pilot registration also matches the RIO bug within 0.352 export count.
//! Source: supplemental-flags-bugs.json; caller enforces per-cockpit asset guards.

const MACH_REFERENCE: &[[f64; 2]] = &[
    [0.41155218812870903, 0.4],
    [0.4281404373887705, 0.42],
    [0.4448393571416243, 0.44],
    [0.4614003090720911, 0.46],
    [0.47796296558457885, 0.48],
    [0.4945837347606859, 0.5],
    [0.5083490786138736, 0.52],
    [0.5220894030748793, 0.54],
    [0.5358882951696385, 0.56],
    [0.5497737823360704, 0.58],
    [0.5638571701493341, 0.6],
    [0.5755543562694877, 0.62],
    [0.5875596622313832, 0.64],
    [0.5995673852872836, 0.66],
    [0.6114939526564869, 0.68],
    [0.6230610351590349, 0.7],
    [0.6334339031373272, 0.72],
    [0.643807917798765, 0.74],
    [0.654294132333638, 0.76],
    [0.6646419818379489, 0.78],
    [0.6752128463012225, 0.8],
    [0.6850050130165816, 0.82],
    [0.6948249822108853, 0.84],
    [0.7046447233020784, 0.86],
    [0.7145196594726309, 0.88],
    [0.7242826925955063, 0.9],
    [0.7333774319433006, 0.92],
    [0.7424713139813901, 0.94],
    [0.7516198164615235, 0.96],
    [0.760655988282187, 0.98],
    [0.769802151538963, 1.0],
    [0.7906192242130587, 1.05],
    [0.8115120804459199, 1.1],
    [0.8323970983799648, 1.15],
    [0.8533578548108762, 1.2],
    [0.8715645727093464, 1.25],
    [0.8895450309566445, 1.3],
    [0.9076887378537304, 1.35],
    [0.9255529946670507, 1.4],
    [0.9411141996702861, 1.45],
    [0.9533192026679128, 1.5],
    [0.968881442259061, 1.55],
    [0.9811992493509583, 1.6],
    [0.9925750645161435, 1.65],
    [1.0044242173124123, 1.7],
    [1.0166637476190685, 1.75],
    [1.0276007188694642, 1.8],
    [1.039317065161041, 1.85],
    [1.050952411180431, 1.9],
    [1.0640345701573808, 1.95],
    [1.074313523161845, 2.0],
    [1.0845665064595884, 2.05],
    [1.0946822788905544, 2.1],
    [1.1053556208916513, 2.15],
    [1.1152800027858945, 2.2],
    [1.1249276614150487, 2.25],
    [1.1343539752787846, 2.3],
    [1.1439758847216832, 2.35],
    [1.1534317196511688, 2.4],
    [1.162331884336841, 2.45],
    [1.1710933649942867, 2.5],
];

pub(super) fn selected_mach(raw: Option<u64>) -> Result<f64, &'static str> {
    let raw = raw
        .filter(|v| *v <= 65535)
        .ok_or("Selected Mach input is missing, stale or outside its domain")?;
    let phase = (raw as f64 / 65535.0).rem_euclid(1.0);
    let first = MACH_REFERENCE[0][0];
    let last = MACH_REFERENCE[MACH_REFERENCE.len() - 1][0];
    // One export count covers quantization and the sub-count RIO registration
    // difference at either edge. Return the printed endpoint, not extrapolation.
    let argument = [phase, phase + 1.0]
        .into_iter()
        .find(|v| *v - 1.0 / 65535.0 <= last && *v + 1.0 / 65535.0 >= first)
        .ok_or("Selected Mach reference lies outside the registered printed arc")?;
    super::interpolate(MACH_REFERENCE, argument.clamp(first, last))
        .ok_or("Selected Mach reference lies outside the registered printed arc")
}

// Latitude spokes registered against the fixed FRONT05 index. Approximately
// one-degree paint/source-axis precision; the unprinted sector is not filled.
const LATITUDE_MAIN: &[[f64; 2]] = &[
    [0.0, 1.5079191827801086],
    [0.07099361118590819, 10.0],
    [0.15346246485184112, 20.0],
    [0.2368325269481955, 30.0],
    [0.3188867256998265, 40.0],
    [0.4001162061933811, 50.0],
    [0.48378837271265435, 60.0],
    [0.5675406424190865, 70.0],
    [0.6522279364380337, 80.0],
    [0.736142863797205, 90.0],
];
const LATITUDE_END: &[[f64; 2]] = &[[0.991308678217635, 0.0], [1.0, 1.0378039095036342]];

pub(super) fn selected_latitude(raw: Option<u64>) -> Result<f64, &'static str> {
    let raw = raw
        .filter(|v| *v <= 65535)
        .ok_or("Latitude input is missing, stale or outside its domain")?;
    let argument = raw as f64 / 65535.0;
    for points in [LATITUDE_MAIN, LATITUDE_END] {
        let first = points[0][0];
        let last = points[points.len() - 1][0];
        if argument + 1.0 / 65535.0 >= first && argument - 1.0 / 65535.0 <= last {
            return super::interpolate(points, argument.clamp(first, last))
                .ok_or("Latitude index is outside the registered printed scale");
        }
    }
    Err("Latitude index lies in the unprinted sector")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn latitude_keeps_printed_segments_and_distinct_endpoints() {
        let start = selected_latitude(Some(0)).unwrap();
        let end = selected_latitude(Some(65535)).unwrap();
        assert!((start - 1.507919).abs() < 0.000001);
        assert!((end - 1.037804).abs() < 0.000001);
        assert_ne!(start, end);
        for points in [LATITUDE_MAIN, LATITUDE_END] {
            for &[phase, degrees] in points {
                assert!(
                    (selected_latitude(Some((phase * 65535.0).floor() as u64)).unwrap() - degrees)
                        .abs()
                        < 0.003
                );
            }
        }
        assert!(selected_latitude(Some(55000)).is_err());
        assert!(selected_latitude(None).is_err());
        assert!(selected_latitude(Some(65536)).is_err());
    }
    #[test]
    fn selected_mach_wraps_without_filling_the_unprinted_sector() {
        assert_eq!(selected_mach(Some(0)), selected_mach(Some(65535)));
        assert!(selected_mach(Some(16384)).is_err());
        assert!(selected_mach(None).is_err());
        assert!(selected_mach(Some(65536)).is_err());
        for anchor in MACH_REFERENCE {
            let raw = ((anchor[0] % 1.0) * 65535.0).floor() as u64;
            let reading = selected_mach(Some(raw)).unwrap();
            assert!((reading - anchor[1]).abs() < 0.001);
        }
        let first = (MACH_REFERENCE[0][0] * 65535.0).floor() as u64;
        assert!(selected_mach(Some(first - 1)).is_err());
        let last = ((MACH_REFERENCE[MACH_REFERENCE.len() - 1][0] % 1.0) * 65535.0).ceil() as u64;
        assert!(selected_mach(Some(last + 1)).is_err());
    }
}
