//! Bounded display-counter assembly from catalog-decoded 16-bit drum positions.
//!
//! Source: counter-semantic-review.py/json and altitude-vsi-conversion.json in
//! the F-14 investigation and carry-holdout.json. Pressure and altitude thousands
//! establish observed carry examples. Additional carries use a qualified
//! preceding-numeral phase-ordering convention with a distinct status.
//! Fuel preserves its upstream rounded-digit getter for diagnostics. Callers must check source identity,
//! catalog definitions and receipt freshness for every required drum before calling.
//! Getter and selector are optional diagnostics/context, never inferred values.
//! Latest completed records are not proof of an atomic simulator frame.

const MAX_RAW: f64 = 65535.0;
const QUANTIZATION: f64 = 1.0 / MAX_RAW + 1e-12;

type Reading = Result<f64, &'static str>;

fn fraction(raw: Option<u64>) -> Reading {
    match raw {
        Some(value) if value <= 65535 => Ok(value as f64 / MAX_RAW),
        Some(_) => Err("Counter input is outside its 16-bit domain"),
        None => Err("Required counter input is missing, stale or incompatible"),
    }
}

fn centered_digit(raw: Option<u64>, reverse: bool) -> Result<u32, &'static str> {
    let value = fraction(raw)?;
    let center = (10.0 * value).round() as u32;
    if (value - f64::from(center) / 10.0).abs() > QUANTIZATION {
        return Err(
            "Counter drum is outside the verified digit-center mapping; motion is not inferred",
        );
    }
    Ok(if reverse {
        (10 - center) % 10
    } else {
        center % 10
    })
}

/// Classify a successfully reconstructed value; missing/invalid inputs must
/// already have been rejected by its evaluator before using this evidence tag.
pub(super) fn has_offcenter_drums(raw: &[Option<u64>], reverse: bool) -> bool {
    raw.iter()
        .any(|&value| centered_digit(value, reverse).is_err())
}

/// Successful forward-counter paths outside the original observed lower-sector
/// range carry the transferred-convention qualifier rather than live evidence.
pub(super) fn extends_observed_forward_sector(drums: &[Option<u64>]) -> bool {
    let Some((fine, upper)) = drums.split_last() else {
        return false;
    };
    let Ok(fine) = fraction(*fine) else {
        return false;
    };
    let mut interval = [10.0 * fine, 10.0 * (fine + 1.0 / MAX_RAW).min(1.0)];
    for &raw in upper.iter().rev() {
        let lower = [interval[0] / 10.0, interval[1] / 10.0];
        if centered_digit(raw, false).is_err() && lower[0] < 0.7 {
            return true;
        }
        let Ok(digit) = forward_digit(raw, lower) else {
            return false;
        };
        interval = [f64::from(digit) + lower[0], f64::from(digit) + lower[1]];
    }
    false
}

fn preceding_digit(interval: [f64; 2], lower: [f64; 2]) -> Result<u32, &'static str> {
    // Overlapping export intervals admit a phase-consistent interpretation.
    // Requiring every possible upper phase to precede every lower phase rejects
    // a valid estimate at a quantized boundary. A disjoint leading phase or a
    // numeral/wrap ambiguity still cannot identify the carry branch.
    if interval[0] - interval[0].floor() > lower[1]
        || lower[1] >= 1.0
        || interval[0] < 0.0
        || interval[1] >= 10.0
        || interval[0].floor() != interval[1].floor()
    {
        return Err("Counter carry lies outside the qualified preceding-numeral sector");
    }
    Ok(interval[0].floor() as u32)
}

/// Whether a successful carry estimate depends on overlapping quantization
/// intervals rather than strictly ordered phases. Not an accuracy bound.
pub(super) fn carry_phase_overlap(drums: &[Option<u64>], reverse: bool) -> bool {
    let Some((fine, upper)) = drums.split_last() else {
        return false;
    };
    let Ok(position) = fraction(*fine) else {
        return false;
    };
    let source_interval = [position, (position + 1.0 / MAX_RAW).min(1.0)];
    let mut interval = if reverse {
        [
            10.0 - 10.0 * source_interval[1],
            10.0 - 10.0 * source_interval[0],
        ]
    } else {
        [10.0 * source_interval[0], 10.0 * source_interval[1]]
    };
    for &raw in upper.iter().rev() {
        let lower = [interval[0] / 10.0, interval[1] / 10.0];
        let Ok(position) = fraction(raw) else {
            return false;
        };
        let digit = if let Ok(center) = centered_digit(raw, reverse) {
            center
        } else {
            let end = (position + 1.0 / MAX_RAW).min(1.0);
            let coarse = if reverse {
                [10.0 - 10.0 * end, 10.0 - 10.0 * position]
            } else {
                [10.0 * position, 10.0 * end]
            };
            let Ok(digit) = preceding_digit(coarse, lower) else {
                return false;
            };
            if coarse[1] - coarse[0].floor() > lower[0] {
                return true;
            }
            digit
        };
        interval = [f64::from(digit) + lower[0], f64::from(digit) + lower[1]];
    }
    false
}

/// Reverse both ends of the floor-export interval before selecting a numeral.
/// Registered centers retain priority; off-center seams are never wrapped into
/// a single interval. Applying the sector to BDHI is a transferred convention.
fn reverse_digit(raw: Option<u64>, lower: [f64; 2]) -> Result<u32, &'static str> {
    let position = fraction(raw)?;
    if let Ok(digit) = centered_digit(raw, true) {
        return Ok(digit);
    }
    preceding_digit(
        [
            10.0 - 10.0 * (position + 1.0 / MAX_RAW),
            10.0 - 10.0 * position,
        ],
        lower,
    )
}

/// Select a forward drum under the delayed-carry phase-ordering convention. The lower-place
/// interval is expressed as a fraction of this drum's place. Upper advancement
/// must admit a phase not leading the lower cycle; this is a convention, not a
/// controller model. Overlapping quantization intervals are qualified estimates.
fn forward_digit(raw: Option<u64>, lower: [f64; 2]) -> Result<u32, &'static str> {
    let position = fraction(raw)?;
    let low = position * 10.0;
    if let Ok(digit) = centered_digit(raw, false) {
        return Ok(digit);
    }
    let high = (position + 1.0 / MAX_RAW).min(1.0) * 10.0;
    preceding_digit([low, high], lower)
}

/// Inputs are PLT_ALT_METER_10000/1000/100, then PLT_ALTIMETER_NEEDLE.
/// Thousands uses the observed forward sector; ten-thousands transfers that
/// preceding-numeral convention. STBY is backup mode, not automatic invalidity.
pub(super) fn barometric_altitude(drums: [Option<u64>; 3], pointer: Option<u64>) -> Reading {
    let hundreds = fraction(drums[2])? % 1.0;
    // The complete drums remain a readable counter when the separate pointer
    // is missing or disagrees. Do not circularly average opposite wrap sides:
    // use the hundreds drum consistently with its own coarse carry phases.
    let fine = if altimeter_uses_drum_fine(pointer, drums[2]) {
        hundreds
    } else {
        fraction(pointer)? % 1.0
    };
    let thousands = forward_digit(drums[1], [fine, fine + 1.0 / MAX_RAW])?;
    let lower = [
        (f64::from(thousands) + fine) / 10.0,
        (f64::from(thousands) + fine + 1.0 / MAX_RAW) / 10.0,
    ];
    let tens = forward_digit(drums[0], lower)?;
    Ok(f64::from(tens * 10 + thousands) * 1000.0 + fine * 1000.0)
}

/// Linear disagreement preserves opposite sides of a rollover as a discrepancy.
pub(super) fn altimeter_pointer_difference_ft(
    pointer: Option<u64>,
    hundreds: Option<u64>,
) -> Option<f64> {
    let pointer = fraction(pointer).ok()? % 1.0;
    let hundreds = fraction(hundreds).ok()? % 1.0;
    Some((pointer - hundreds).abs() * 1000.0)
}

/// The one-foot observed agreement window selects which readable indication
/// supplies the fine coordinate; it is no longer a validity/rejection threshold.
pub(super) fn altimeter_uses_drum_fine(pointer: Option<u64>, hundreds: Option<u64>) -> bool {
    altimeter_pointer_difference_ft(pointer, hundreds)
        .is_none_or(|difference| difference + 1000.0 / MAX_RAW > 1.0)
}

/// PLT_ALT_METER_SMALL_1/2/3/4, most significant first. Reconstruct from the
/// continuous finest phase, resolving only the observed forward carry sector.
/// Round the complete coordinate to hundredths, never each upper drum alone.
fn pressure_interval(drums: [Option<u64>; 4]) -> Result<[f64; 2], &'static str> {
    let fine = fraction(drums[3])?;
    // At the snapped fine wrap, registered coarse centers identify a usable
    // zero digit. Off-center coarse drums still leave the carry ambiguous.
    if fine <= 0.000072 || fine + 1.0 / MAX_RAW >= 1.0 - 0.000072 {
        let mut value = 0u32;
        for raw in &drums[..3] {
            value = value * 10 + centered_digit(*raw, false)?;
        }
        return Ok([f64::from(value) / 10.0; 2]);
    }
    let mut value = [10.0 * fine, 10.0 * (fine + 1.0 / MAX_RAW)];
    for raw in drums[..3].iter().rev() {
        let lower = [value[0] / 10.0, value[1] / 10.0];
        let digit = f64::from(forward_digit(*raw, lower)?);
        value = [digit + lower[0], digit + lower[1]];
    }
    Ok([value[0] * 10.0, value[1] * 10.0])
}

pub(super) fn pressure_setting(drums: [Option<u64>; 4]) -> Reading {
    let [low, high] = pressure_interval(drums)?;
    Ok(((low + high) * 50.0).round() / 100.0)
}

/// Possible rounded display values, not a sensor accuracy or painted-mark bracket.
pub(super) fn pressure_setting_bracket(drums: [Option<u64>; 4]) -> Result<[f64; 2], &'static str> {
    let [low, high] = pressure_interval(drums)?;
    Ok([
        (low * 100.0).round() / 100.0,
        (high * 100.0).round() / 100.0,
    ])
}

/// Inputs are PLT_COMP_ROLLER3/2/1 (arguments704/703/702), then PLT_COMP_FLAG.
/// Coarse preceding-numeral estimates plus the continuous reversed units phase give an
/// interpolated displayed NM coordinate, not fractional-NM sensor accuracy.
/// Hidden OFF alone does not establish reception validity. Unsupported sectors and
/// endpoint-snap ambiguity remain unavailable rather than choosing a decade.
pub(super) fn bdhi_range(drums: [Option<u64>; 3], off_flag: Option<u64>) -> Reading {
    if fraction(off_flag)? != 0.0 {
        return Err("BDHI range OFF flag is exposed or intermediate");
    }
    let low = fraction(drums[2])?;
    let high = (low + 1.0 / MAX_RAW).min(1.0);
    // Module.valueConvert snaps either end within 0.000072 to 0/65535. Across
    // the reversed units wrap this can mean near0 or near10. Registered coarse
    // centers identify a usable zero; off-center coarse carries stay ambiguous.
    const SOURCE_ENDPOINT_SNAP: f64 = 0.000072;
    if low <= SOURCE_ENDPOINT_SNAP || high >= 1.0 - SOURCE_ENDPOINT_SNAP {
        let hundreds = centered_digit(drums[0], true)?;
        let tens = centered_digit(drums[1], true)?;
        return Ok(f64::from(hundreds * 100 + tens * 10));
    }
    let fine = (-10.0 * low).rem_euclid(10.0);
    let fine_interval = [10.0 - 10.0 * high, 10.0 - 10.0 * low];
    let tens = reverse_digit(drums[1], [fine_interval[0] / 10.0, fine_interval[1] / 10.0])?;
    let lower = [
        (f64::from(tens) + fine_interval[0] / 10.0) / 10.0,
        (f64::from(tens) + fine_interval[1] / 10.0) / 10.0,
    ];
    let hundreds = reverse_digit(drums[0], lower)?;
    Ok(f64::from(hundreds * 100 + tens * 10) + fine)
}

#[derive(Debug, PartialEq)]
pub(super) struct FuelReading {
    pub pounds: f64,
    /// Reviewed aircraft/manual mapping; UNKNOWN preserves an unclassified display.
    pub group: &'static str,
}

fn rounded_fuel_getter(drums: &[Option<u64>]) -> Result<u64, &'static str> {
    // Compute the upstream independent-rounding formula for diagnostics.
    // Its agreement is not required for a drum-based display estimate.
    let mut getter_counter = 0u64;
    for &raw in drums {
        let position = fraction(raw)?;
        let low = ((position - QUANTIZATION).max(0.0) * 10.0).round() as u64;
        let high = ((position + QUANTIZATION).min(1.0) * 10.0).round() as u64;
        if low != high {
            return Err("Fuel digit lies at a quantization-ambiguous rounding boundary");
        }
        getter_counter = getter_counter * 10 + low % 10;
    }
    Ok(getter_counter * 100)
}

/// Explain preserved getter values without presenting a retained value as a
/// current independent measurement. Call only after fuel reconstruction succeeds.
pub(super) fn fuel_correction_reason(
    drums: &[Option<u64>],
    getter: Option<u64>,
    value: f64,
    maximum: u64,
) -> Option<String> {
    let Some(getter) = getter else {
        return Some(format!("Raw DCS-BIOS getter is unavailable; {value} lb is reconstructed from received drums independently"));
    };
    if getter > maximum {
        return Some(format!("Raw getter {getter} lb is outside its declared domain; {value} lb is reconstructed independently from usable drums"));
    }
    let Ok(rounded) = rounded_fuel_getter(drums) else {
        return Some(format!("Raw DCS-BIOS getter {getter} lb is preserved; its independent digit-rounding formula is quantization-ambiguous. Drum-based display estimate is {value} lb at 100 lb resolution"));
    };
    if rounded > maximum {
        let handling = if (rounded - maximum) as f64 / (maximum as f64) < 0.01 {
            "The exporter clamps this computed overflow at its limit; the preserved raw value may also lag"
        } else {
            "The preserved raw value may be retained from an earlier update because the exporter rejects this computed overflow"
        };
        return Some(format!("Independent digit rounding produces {rounded} lb above the {maximum} lb export bound; preserved raw getter is {getter} lb. {handling}. Carry-aware display estimate is {value} lb at 100 lb resolution"));
    }
    (getter != rounded || getter as f64 != value).then(|| format!("Preserved raw DCS-BIOS getter is {getter} lb; current independently rounded drums predict {rounded} lb. Carry-aware display estimate is {value} lb at 100 lb resolution"))
}

fn forward_display_interval(
    drums: &[Option<u64>],
    maximum: u64,
    step: f64,
) -> Result<[f64; 2], &'static str> {
    let (finest, upper) = drums.split_last().ok_or("Counter has no drums")?;
    let fine = fraction(*finest)?;
    let mut interval = [10.0 * fine, 10.0 * (fine + 1.0 / MAX_RAW).min(1.0)];
    if fine <= 0.000072 || fine + 1.0 / MAX_RAW >= 1.0 - 0.000072 {
        // Discrete displays have a usable zero when the coarse drums
        // identify settled digits. An off-center coarse drum at the wrap does
        // not identify whether the carry has finished.
        if has_offcenter_drums(upper, false) {
            return Err(
                "Counter fine endpoint with off-center coarse drums has an ambiguous carry",
            );
        }
        interval = [0.0, 0.0];
    }
    for &raw in upper.iter().rev() {
        let lower = [interval[0] / 10.0, interval[1] / 10.0];
        let digit = f64::from(forward_digit(raw, lower)?);
        interval = [digit + lower[0], digit + lower[1]];
    }
    let decimal_scale = 10.0_f64.powi((drums.len() - 1) as i32);
    let readings = [
        interval[0] * decimal_scale * step,
        interval[1] * decimal_scale * step,
    ];
    if (readings[1] / step).round() * step > maximum as f64 {
        return Err("Counter reconstructed display is outside its declared export bound");
    }
    Ok(readings)
}

fn fuel_pounds(drums: &[Option<u64>], _decoded_display: Option<u64>, maximum: u64) -> Reading {
    let [low, high] = forward_display_interval(drums, maximum, 100.0)?;
    Ok(((low + high) / 200.0).round() * 100.0)
}

/// Possible rounded display values; carry and domain ambiguity remain guarded.
pub(super) fn fuel_bracket(drums: &[Option<u64>], maximum: u64) -> Result<[f64; 2], &'static str> {
    let [low, high] = forward_display_interval(drums, maximum, 100.0)?;
    Ok([
        (low / 100.0).round() * 100.0,
        (high / 100.0).round() * 100.0,
    ])
}

/// Two decimal CMDS drums; displayed count, not independent inventory truth.
pub(super) fn countermeasure_count(
    drums: [Option<u64>; 2],
) -> Result<(f64, [f64; 2]), &'static str> {
    decimal_count(&drums, 99)
}

/// Forward decimal display at unit resolution, with a source-specific bound.
pub(super) fn decimal_count(
    drums: &[Option<u64>],
    maximum: u64,
) -> Result<(f64, [f64; 2]), &'static str> {
    let [low, high] = forward_display_interval(drums, maximum, 1.0)?;
    Ok((((low + high) / 2.0).round(), [low.round(), high.round()]))
}

/// BINGO significant drums 6020/6021/6022 plus its raw integer getter. This is
/// a reconstructed display estimate, not independently verified physical fuel.
pub(super) fn bingo_fuel(drums: [Option<u64>; 3], decoded_display: Option<u64>) -> Reading {
    fuel_pounds(&drums, decoded_display, 25000)
}

/// Each side uses PLT_FUEL_{LEFT,RIGHT}_1K/100 plus its *_DISP integer and
/// PLT_FUEL_QUANT_SEL. Source command labels plus a repeated live command/draw
/// comparison establish 0 EXT, 1 FEED, 2 WING (no command-to-draw inversion).
/// This is the selected side/tank-group display, not total or fuselage-feed tape.
pub(super) fn selected_fuel(
    drums: [Option<u64>; 2],
    decoded_display: Option<u64>,
    selector: Option<u64>,
) -> Result<FuelReading, &'static str> {
    let group = match selector {
        Some(0) => "EXT",
        Some(1) => "FEED",
        Some(2) => "WING",
        _ => "UNKNOWN",
    };
    Ok(FuelReading {
        pounds: fuel_pounds(&drums, decoded_display, 2500)?,
        group,
    })
}

/// PLT_FUEL_TOTAL_10K/1K/100 and PLT_FUEL_TOTAL_DISP; independent of QTY SEL.
pub(super) fn total_fuel(drums: [Option<u64>; 3], decoded_display: Option<u64>) -> Reading {
    fuel_pounds(&drums, decoded_display, 25000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn countermeasure_decimal_counts_and_qualified_carries() {
        let raw = |phase: f64| Some((phase * 65535.0).floor() as u64);
        for count in 0..=99 {
            let drums = [
                raw(f64::from(count / 10) / 10.0),
                raw(f64::from(count % 10) / 10.0),
            ];
            assert_eq!(countermeasure_count(drums).unwrap().0, f64::from(count));
        }
        assert_eq!(countermeasure_count([raw(0.16), raw(0.8)]).unwrap().0, 18.0);
        assert!(countermeasure_count([raw(0.18), raw(0.2)]).is_err());
        assert!(countermeasure_count([raw(0.16), Some(0)]).is_err());
        assert!(countermeasure_count([None, raw(0.8)]).is_err());
        assert!(countermeasure_count([raw(0.1), Some(65536)]).is_err());
        assert!(countermeasure_count([raw(0.9), raw(0.99)]).is_err());
    }

    fn raw(value: f64) -> Option<u64> {
        Some((value * MAX_RAW).floor() as u64)
    }

    #[test]
    fn three_decimal_drums_preserve_places_and_carry_bounds() {
        for count in 0..=999 {
            let drums = [
                raw(f64::from(count / 100) / 10.0),
                raw(f64::from(count / 10 % 10) / 10.0),
                raw(f64::from(count % 10) / 10.0),
            ];
            assert_eq!(decimal_count(&drums, 999).unwrap().0, f64::from(count));
        }
        assert_eq!(
            decimal_count(&[raw(0.16), raw(0.8), raw(0.5)], 999)
                .unwrap()
                .0,
            185.0
        );
        assert!(decimal_count(&[raw(0.18), raw(0.2), raw(0.5)], 999).is_err());
        assert!(decimal_count(&[raw(0.16), raw(0.8), Some(0)], 999).is_err());
        assert!(decimal_count(&[raw(0.1), None, raw(0.5)], 999).is_err());
        assert!(decimal_count(&[raw(0.9), raw(0.99), raw(0.99)], 999).is_err());
    }

    #[test]
    fn steady_live_fuel_drums_need_not_be_centered() {
        assert_eq!(
            selected_fuel([Some(6771), Some(52428)], Some(1800), Some(1)),
            Ok(FuelReading {
                pounds: 1800.0,
                group: "FEED"
            })
        );
        assert_eq!(
            total_fuel([Some(240), Some(52428), Some(5832)], Some(8100)),
            Ok(8100.0)
        );
        assert_eq!(
            total_fuel([Some(240), Some(52428), Some(5832)], Some(8000)),
            Ok(8100.0)
        );
        assert!(selected_fuel([None, Some(52428)], Some(1800), Some(1)).is_err());
        // Visual 10 wraps to zero exactly as the exporter does.
        assert_eq!(
            total_fuel([Some(65535), Some(0), Some(0)], Some(0)),
            Ok(0.0)
        );
        for boundary in 0..10 {
            let near = raw((boundary as f64 + 0.5) / 10.0);
            assert!(fuel_pounds(&[near], Some(0), 25000).is_ok());
            let bounds = fuel_bracket(&[near], 25000).unwrap();
            assert_eq!(bounds[1] - bounds[0], 100.0);
        }
    }

    #[test]
    fn quantized_rounding_returns_estimate_and_explicit_possible_values() {
        let pressure = [raw(0.2), raw(0.9), raw(0.9), raw(0.25)];
        let bounds = pressure_setting_bracket(pressure).unwrap();
        assert_eq!(bounds, [29.92, 29.93]);
        assert!(bounds.contains(&pressure_setting(pressure).unwrap()));
        let fuel = [raw(0.1), raw(0.2), raw(0.35)];
        let bounds = fuel_bracket(&fuel, 25000).unwrap();
        assert_eq!(bounds, [12300.0, 12400.0]);
        assert!(bounds.contains(&total_fuel(fuel, None).unwrap()));
        assert!(fuel_correction_reason(&fuel, None, 12400.0, 25000)
            .unwrap()
            .contains("getter is unavailable"));
        // Optional metadata cannot supply a missing drum or allow excess range.
        assert!(total_fuel([None, raw(0.2), raw(0.35)], None).is_err());
        assert!(fuel_bracket(&[raw(0.2), raw(0.5), raw(0.1)], 25000).is_err());
    }

    #[test]
    fn digit_centers_allow_only_export_quantization_and_visual_wrap() {
        for digit in 0..=10 {
            assert_eq!(
                centered_digit(raw(f64::from(digit) / 10.0), false),
                Ok(digit % 10)
            );
            assert_eq!(
                centered_digit(raw(f64::from(digit) / 10.0), true),
                Ok((10 - digit) % 10)
            );
        }
        assert_eq!(centered_digit(Some(6554), false), Ok(1));
        assert!(centered_digit(Some(6556), false).is_err());
        for value in [None, Some(65536), raw(0.05), raw(0.95)] {
            assert!(centered_digit(value, false).is_err());
        }
    }

    #[test]
    fn altitude_retains_continuous_fine_motion_and_rejects_unsupported_carries() {
        let fine = raw(0.25);
        let altitude = barometric_altitude([raw(0.1), raw(0.2), fine], fine).unwrap();
        assert!((altitude - (12000.0 + 1000.0 * 16383.0 / MAX_RAW)).abs() < 1e-8);
        assert!(barometric_altitude([raw(0.05), raw(0.95), raw(0.999)], raw(0.999)).is_ok());
        let drum_estimate = barometric_altitude([raw(0.1), raw(0.2), raw(0.3)], raw(0.25)).unwrap();
        assert!((drum_estimate - 12300.0).abs() < 1000.0 / MAX_RAW);
        assert!(altimeter_uses_drum_fine(raw(0.25), raw(0.3)));
        assert!(barometric_altitude([None, raw(0.0), raw(0.0)], raw(0.0)).is_err());
        assert_eq!(
            barometric_altitude([raw(0.0), raw(0.1), raw(1.0)], raw(0.0)),
            Ok(1000.0)
        );
        assert!(barometric_altitude([raw(0.0), raw(0.0), Some(10)], Some(13)).is_ok());
    }

    #[test]
    fn bdhi_reverses_continuous_fine_phase_and_requires_hidden_flag() {
        let drums = [raw(0.3), raw(0.2), raw(0.1)];
        assert!((bdhi_range(drums, Some(0)).unwrap() - 789.0).abs() <= 10.0 / MAX_RAW);
        for flag in [None, Some(1), Some(65535), Some(65536)] {
            assert!(bdhi_range(drums, flag).is_err());
        }
        for (coarse, fine, expected) in [
            ([0.0, 0.0], 0.95, 0.5),
            ([0.0, 0.0], 0.05, 9.5),
            ([0.0, 0.1], 0.05, 99.5),
            ([0.9, 0.0], 0.95, 100.5),
        ] {
            let value = bdhi_range([raw(coarse[0]), raw(coarse[1]), raw(fine)], Some(0)).unwrap();
            assert!((value - expected).abs() <= 10.0 / MAX_RAW);
        }
        // Intermediate coarse drums require the decoded lower place to lie
        // within the qualified preceding-numeral sector.
        assert!(bdhi_range([raw(0.95), raw(0.0), raw(0.05)], Some(0)).is_err());
        assert!(
            (bdhi_range([raw(0.0), raw(0.95), raw(0.05)], Some(0)).unwrap() - 9.5).abs()
                < 10.0 / MAX_RAW
        );
        for bad in [None, Some(65536)] {
            for index in 0..3 {
                let mut inputs = drums;
                inputs[index] = bad;
                assert!(bdhi_range(inputs, Some(0)).is_err());
            }
        }
    }

    #[test]
    fn transferred_carries_use_preceding_numerals_at_both_coarse_places() {
        // Synthetic display poses exercise the transferred convention, not
        // independent evidence that the simulator emits these exact poses.
        for (ten_thousands, thousands, fine, expected) in [
            (0.05, 0.95, 0.99, 9990.0),
            (0.1, 0.0, 0.01, 10010.0),
            (0.85, 0.95, 0.99, 89990.0),
            (0.9, 0.0, 0.01, 90010.0),
        ] {
            let drums = [raw(ten_thousands), raw(thousands), raw(fine)];
            let value = barometric_altitude(drums, raw(fine)).unwrap();
            assert!((value - expected).abs() <= 1000.0 / MAX_RAW);
            assert_eq!(has_offcenter_drums(&drums[..1], false), fine > 0.9);
        }
        for (hundreds, tens, fine, expected, transferred) in [
            (0.95, 0.05, 0.05, 99.5, true),
            (0.9, 0.0, 0.95, 100.5, false),
            (0.85, 0.05, 0.05, 199.5, true),
            (0.05, 0.05, 0.05, 999.5, true),
            (0.0, 0.0, 0.95, 0.5, false),
        ] {
            let drums = [raw(hundreds), raw(tens), raw(fine)];
            assert!((bdhi_range(drums, Some(0)).unwrap() - expected).abs() <= 10.0 / MAX_RAW);
            assert_eq!(has_offcenter_drums(&drums[..2], true), transferred);
        }
    }

    #[test]
    fn reversed_intervals_and_sector_boundaries_do_not_guess_postcarry_lag() {
        for lower in [0.7, 0.85, 0.99] {
            assert_eq!(reverse_digit(raw(0.05), [lower, lower + 0.00001]), Ok(9));
        }
        for lower in [[0.49, 0.49001], [0.01, 0.01001], [0.99999, 1.00001]] {
            assert!(reverse_digit(raw(0.05), lower).is_err());
        }
        assert_eq!(reverse_digit(raw(0.05), [0.49999, 0.50001]), Ok(9));
        // Reversing a floor-quantized source interval means its upper source
        // endpoint determines the lower decoded endpoint. Nominal 7NM is
        // accepted when its interval remains ahead of the coarse advancement.
        assert!(bdhi_range([Some(0), raw(0.05), raw(0.3)], Some(0)).is_ok());
        assert!(bdhi_range([Some(0), raw(0.05), Some(19659)], Some(0)).is_ok());
        assert!(preceding_digit([8.99999, 9.00001], [0.85, 0.85001]).is_err());
        assert!(preceding_digit([-0.00001, 0.00001], [0.85, 0.85001]).is_err());
        assert!(preceding_digit([9.99999, 10.00001], [0.85, 0.85001]).is_err());
        for center in 0..=10 {
            assert_eq!(
                reverse_digit(raw(center as f64 / 10.0), [0.01, 0.02]),
                Ok((10 - center) % 10)
            );
        }
        // A postcarry lower phase does not license selecting the next digit.
        assert!(barometric_altitude([raw(0.08), raw(0.0), raw(0.01)], raw(0.01)).is_err());
        assert!(bdhi_range([raw(0.95), raw(0.0), raw(0.95)], Some(0)).is_err());
    }

    #[test]
    fn bdhi_endpoint_snap_band_does_not_invent_a_decade_branch() {
        for fine in [0, 1, 2, 3, 4, 65530, 65531, 65532, 65533, 65534, 65535] {
            assert_eq!(
                bdhi_range([raw(0.0), raw(0.0), Some(fine)], Some(0)),
                Ok(0.0)
            );
            assert!(bdhi_range([raw(0.05), raw(0.0), Some(fine)], Some(0)).is_err());
        }
        // These one-code intervals lie wholly outside the source snap band.
        assert!(bdhi_range([raw(0.0), raw(0.0), Some(5)], Some(0)).is_ok());
        assert!(bdhi_range([raw(0.0), raw(0.0), Some(65529)], Some(0)).is_ok());
    }

    #[test]
    fn altitude_uses_complete_drums_when_pointer_disagrees() {
        // Archived moving sweep pairs, preserving both directions and the
        // thousands rollover. They differ by34..42codes, all below1foot.
        for [ten, thousand, hundred, pointer] in [
            [0, 0, 40162, 40204],
            [0, 71, 48020, 48061],
            [0, 1552, 63740, 63774],
            [0, 6553, 24391, 24427],
            [0, 6553, 16606, 16571],
            [0, 0, 37628, 37586],
        ] {
            assert!(
                barometric_altitude([Some(ten), Some(thousand), Some(hundred)], Some(pointer))
                    .is_ok()
            );
        }
        assert!(barometric_altitude([Some(0), Some(0), Some(30000)], Some(30064)).is_ok());
        let drums = [Some(0), Some(0), Some(30000)];
        assert_eq!(
            barometric_altitude(drums, Some(30065)),
            barometric_altitude(drums, None)
        );
        assert_eq!(
            barometric_altitude(drums, Some(65536)),
            barometric_altitude(drums, None)
        );
        let wrap_drums = [Some(0), Some(0), Some(65530)];
        assert!(
            (barometric_altitude(wrap_drums, Some(5)).unwrap() - 65530.0 * 1000.0 / MAX_RAW).abs()
                < 1e-8
        );
        assert!(altimeter_uses_drum_fine(Some(5), Some(65530)));
        assert!(altimeter_pointer_difference_ft(Some(5), Some(65530)).unwrap() > 999.0);
        assert!(barometric_altitude([Some(0), Some(0), None], Some(5)).is_err());
        assert!(barometric_altitude([None, Some(0), Some(5)], None).is_err());
        assert!(barometric_altitude([Some(0), Some(0), Some(0)], Some(65535)).is_ok());
    }

    #[test]
    fn phase_ordering_replaces_fixed_sector_and_qualifies_transferred_cases() {
        assert_eq!(preceding_digit([3.1, 3.1001], [0.6, 0.6001]), Ok(3));
        assert_eq!(preceding_digit([3.6, 3.6001], [0.6, 0.6001]), Ok(3));
        assert!(preceding_digit([3.9, 3.9001], [0.1, 0.1001]).is_err());
        let pressure = [raw(0.2), raw(0.9), raw(0.01), raw(0.6)];
        assert_eq!(pressure_setting(pressure), Ok(29.06));
        assert!(extends_observed_forward_sector(&pressure));
        assert_eq!(
            bingo_fuel([raw(0.0), raw(0.31), raw(0.6)], Some(3600)),
            Ok(3600.0)
        );
        assert!(extends_observed_forward_sector(&[
            raw(0.0),
            raw(0.31),
            raw(0.6)
        ]));
        assert!(!extends_observed_forward_sector(&[
            Some(0),
            Some(25214),
            Some(60402)
        ]));
        let quantity = [raw(0.15), raw(0.9)];
        assert_eq!(
            selected_fuel(quantity, Some(1800), Some(1)).map(|v| v.pounds),
            Ok(1900.0)
        );
        assert!(fuel_correction_reason(&quantity, Some(1800), 1900.0, 2500)
            .unwrap()
            .contains("quantization-ambiguous"));
        assert_eq!(
            fuel_bracket(&[raw(0.0), raw(0.1), raw(0.25)], 25000),
            Ok([1200.0, 1300.0])
        );
    }

    #[test]
    fn carry_overlap_accepts_a_possible_phase_without_selecting_another_digit() {
        assert_eq!(preceding_digit([3.6, 3.6001], [0.59999, 0.60001]), Ok(3));
        assert!(preceding_digit([3.60002, 3.60012], [0.59999, 0.60001]).is_err());
        assert!(preceding_digit([3.99999, 4.00001], [0.99998, 0.99999]).is_err());
        assert!(preceding_digit([9.99999, 10.00001], [0.99998, 0.99999]).is_err());
        assert!(preceding_digit([3.5, 3.5001], [0.99999, 1.00001]).is_err());

        // Forward and reversed export quantization overlap the same carry
        // threshold. A disjoint leading phase remains ambiguous, not rounded.
        assert!(carry_phase_overlap(&[raw(0.25), raw(0.5)], false));
        assert!(!carry_phase_overlap(&[raw(0.25), raw(0.6)], false));
        assert!(!carry_phase_overlap(&[raw(0.26), raw(0.5)], false));
        assert!(carry_phase_overlap(&[raw(0.05), raw(0.5)], true));
        assert!(!carry_phase_overlap(&[raw(0.05), raw(0.3)], true));
        assert!(!carry_phase_overlap(&[raw(0.04), raw(0.5)], true));

        // Recorded BINGO endpoint after the 3900-to-4000 carry: naive floor
        // would return 3000. No overlap rule may invent that wrong decade.
        assert!(bingo_fuel([Some(0), Some(26164), Some(0)], Some(4000)).is_err());
    }

    #[test]
    fn settled_holdout_carry_states_match_in_both_directions() {
        // Seventeen unique states from the independent 33-point sweep. Every
        // descending state exactly matches its ascending raw values.
        let states: [([u64; 4], u64, u64, f64); 17] = [
            ([16166, 59407, 52648, 52428], 0, 37585, 29.88),
            ([16820, 59516, 58981, 6553], 0, 39550, 29.91),
            ([17909, 59625, 58981, 26214], 0, 41514, 29.94),
            ([18997, 61141, 59195, 47823], 0, 43478, 29.97),
            ([19660, 0, 0, 6553], 0, 45442, 30.01),
            ([19660, 0, 0, 26214], 51, 47406, 30.04),
            ([19660, 0, 206, 46510], 116, 49370, 30.07),
            ([19660, 0, 6553, 6553], 182, 51334, 30.11),
            ([19660, 0, 6553, 26214], 247, 53298, 30.14),
            ([19660, 0, 6752, 46400], 312, 55262, 30.17),
            ([19660, 0, 13107, 6553], 403, 57227, 30.21),
            ([19660, 0, 13107, 26214], 501, 59191, 30.24),
            ([19660, 0, 13298, 46290], 600, 61155, 30.27),
            ([19660, 0, 19660, 6553], 1171, 63119, 30.31),
            ([19660, 0, 19660, 26214], 4295, 65083, 30.34),
            ([19660, 0, 19844, 46187], 6553, 1512, 30.37),
            ([19660, 0, 26214, 6553], 6553, 3476, 30.41),
        ];
        for (index, (pressure, thousands, fine, expected)) in states
            .into_iter()
            .enumerate()
            .chain(states.into_iter().enumerate().rev())
        {
            assert_eq!(pressure_setting(pressure.map(Some)), Ok(expected));
            let altitude =
                barometric_altitude([Some(0), Some(thousands), Some(fine)], Some(fine)).unwrap();
            let expected_coarse = if index >= 15 { 1000.0 } else { 0.0 };
            assert!((altitude - expected_coarse - fine as f64 * 1000.0 / MAX_RAW).abs() < 1e-8);
        }
    }

    #[test]
    fn carry_requires_phase_ordering_and_preserves_other_guards() {
        assert!(forward_digit(raw(0.999), [0.9, 0.91]).is_err());
        assert_eq!(forward_digit(Some(65535), [0.9, 0.91]), Ok(0));
        assert_eq!(forward_digit(raw(0.65), [0.69999, 0.70001]), Ok(6));
        assert!(forward_digit(raw(0.65), [0.99999, 1.00001]).is_err());
        assert!(forward_digit(Some(6553), [0.8, 0.81]).is_ok()); // existing center tolerance
        assert!(barometric_altitude([raw(0.01), raw(0.0), raw(0.9)], raw(0.9)).is_err());
        assert!(barometric_altitude([raw(0.0), raw(0.06), raw(0.5)], raw(0.5)).is_err());
        assert!(barometric_altitude([raw(0.0), raw(0.06), Some(65080)], Some(65083)).is_ok());
        for finest in [0, 4, 65530, 65535] {
            assert_eq!(
                pressure_setting([raw(0.2), raw(0.9), raw(0.9), Some(finest)]),
                Ok(29.9)
            );
            assert!(pressure_setting([raw(0.24), raw(0.9), raw(0.9), Some(finest)]).is_err());
        }
        assert_eq!(
            pressure_setting_bracket([raw(0.2), raw(0.9), raw(0.9), raw(0.25)]),
            Ok([29.92, 29.93])
        );
        for bad in [None, Some(65536)] {
            for index in 0..4 {
                let mut inputs = [raw(0.2), raw(0.9), raw(0.9), raw(0.2)];
                inputs[index] = bad;
                assert!(pressure_setting(inputs).is_err());
            }
        }
    }

    #[test]
    fn actual_bingo_sweep_corrects_independently_rounded_getter_carries() {
        let cases: [([u64; 3], u64, Option<f64>); 17] = [
            ([0, 26214, 0], 4000, Some(4000.0)),
            ([0, 25262, 60652], 4900, Some(3900.0)),
            ([0, 24272, 59650], 4900, Some(3900.0)),
            ([0, 23268, 59506], 4900, Some(3900.0)),
            ([0, 22722, 59405], 3900, Some(3900.0)),
            ([0, 22382, 59309], 3900, Some(3900.0)),
            ([0, 22047, 59240], 3900, Some(3900.0)),
            ([0, 21712, 59173], 3900, Some(3900.0)),
            ([0, 21382, 59107], 3900, Some(3900.0)),
            ([0, 21678, 59166], 3900, Some(3900.0)),
            ([0, 22012, 59233], 3900, Some(3900.0)),
            ([0, 22345, 59300], 3900, Some(3900.0)),
            ([0, 22676, 59394], 3900, Some(3900.0)),
            ([0, 23186, 59495], 4900, Some(3900.0)),
            ([0, 24161, 59595], 4900, Some(3900.0)),
            ([0, 25163, 60362], 4900, Some(3900.0)),
            ([0, 26164, 0], 4000, None),
        ];
        for (drums, getter, expected) in cases {
            assert_eq!(bingo_fuel(drums.map(Some), Some(getter)).ok(), expected);
        }
        assert_eq!(
            bingo_fuel([Some(0), Some(26214), Some(0)], Some(4000)),
            Ok(4000.0)
        );
        assert_eq!(bingo_fuel([Some(0); 3], Some(0)), Ok(0.0));
        assert_eq!(
            bingo_fuel([Some(0), Some(26214), Some(65535)], Some(4000)),
            Ok(4000.0)
        );
        assert!(bingo_fuel([Some(0), Some(26164), Some(0)], Some(4000)).is_err());
        assert_eq!(
            bingo_fuel([Some(0), Some(25262), Some(60652)], Some(3900)),
            Ok(3900.0)
        );
        assert!(bingo_fuel([Some(0), Some(25262), None], Some(4900)).is_err());
        assert_eq!(
            bingo_fuel([Some(0), Some(25262), Some(60652)], None),
            Ok(3900.0)
        );
        // Quantity displays transfer the convention, keeping100lb resolution.
        assert_eq!(
            total_fuel([raw(0.06), raw(0.96), raw(0.9)], Some(10900)),
            Ok(9900.0)
        );
        assert_eq!(
            selected_fuel([raw(0.15), raw(0.9)], Some(1800), Some(1)).map(|v| v.pounds),
            Ok(1900.0)
        );
        assert_eq!(
            selected_fuel([raw(0.16), raw(0.9)], Some(1800), Some(1)).map(|v| v.pounds),
            Ok(1900.0)
        );
    }

    #[test]
    fn fuel_export_overflow_preserves_bounded_display_estimates() {
        let side = [raw(0.18), raw(0.94)];
        assert_eq!(
            selected_fuel(side, Some(1800), Some(1)).map(|v| v.pounds),
            Ok(1900.0)
        );
        assert!(fuel_correction_reason(&side, Some(1800), 1900.0, 2500)
            .unwrap()
            .contains("may be retained"));
        assert_eq!(
            selected_fuel(side, Some(2900), Some(1)).unwrap().pounds,
            1900.0
        );
        assert_eq!(selected_fuel(side, None, Some(1)).unwrap().pounds, 1900.0);
        let total = [raw(0.18), raw(0.94), raw(0.94)];
        assert_eq!(total_fuel(total, Some(18000)), Ok(19900.0));
        assert_eq!(bingo_fuel(total, Some(18000)), Ok(19900.0));
        assert!(fuel_correction_reason(&total, Some(18000), 19900.0, 25000)
            .unwrap()
            .contains("29900 lb"));
        assert!(total_fuel([raw(0.28), raw(0.94), raw(0.94)], Some(18000)).is_err());
        // A raw getter mismatch is diagnostic, but neither a mismatched nor
        // matching clamp permits a reconstructed value beyond the range.
        let clamped = [raw(0.2), raw(0.5), raw(0.1)];
        assert!(total_fuel(clamped, Some(24900))
            .unwrap_err()
            .contains("reconstructed display"));
        assert!(total_fuel(clamped, Some(25000))
            .unwrap_err()
            .contains("reconstructed display"));
        assert!(
            fuel_correction_reason(&clamped, Some(25000), 25100.0, 25000)
                .unwrap()
                .contains("clamps")
        );
        assert_eq!(
            total_fuel([Some(240), Some(52428), Some(5832)], Some(8000)),
            Ok(8100.0)
        );
        // Independent longer hold: this erroneous4900 getter and these drum
        // values repeat after the motion settles, rather than a packet transient.
        assert_eq!(
            bingo_fuel([Some(0), Some(25214), Some(60402)], Some(4900)),
            Ok(3900.0)
        );
    }

    #[test]
    fn fuel_requires_usable_drums_but_getter_and_selector_are_optional() {
        for (selector, group) in [(0, "EXT"), (1, "FEED"), (2, "WING")] {
            assert_eq!(
                selected_fuel([raw(0.2), raw(0.5)], Some(2500), Some(selector)),
                Ok(FuelReading {
                    pounds: 2500.0,
                    group
                })
            );
        }
        assert_eq!(
            selected_fuel([raw(0.2), raw(0.5)], Some(2500), None)
                .unwrap()
                .group,
            "UNKNOWN"
        );
        assert_eq!(
            selected_fuel([raw(0.2), raw(0.5)], Some(2500), Some(3))
                .unwrap()
                .group,
            "UNKNOWN"
        );
        let overlap = [raw(0.25), raw(0.5)];
        assert_eq!(
            selected_fuel(overlap, Some(2500), Some(1)).unwrap().pounds,
            2500.0
        );
        assert!(carry_phase_overlap(&overlap, false));
        assert_eq!(
            selected_fuel([raw(0.2), raw(0.5)], Some(2400), Some(1)).map(|v| v.pounds),
            Ok(2500.0)
        );
        assert_eq!(
            selected_fuel([raw(0.2), raw(0.5)], None, Some(1))
                .unwrap()
                .pounds,
            2500.0
        );
        assert_eq!(
            total_fuel([raw(0.1), raw(0.2), raw(0.3)], Some(12300)),
            Ok(12300.0)
        );
        assert_eq!(
            fuel_bracket(&[raw(0.1), raw(0.2), raw(0.35)], 25000),
            Ok([12300.0, 12400.0])
        );
        assert_eq!(
            total_fuel([raw(0.1), raw(0.2), raw(0.3)], Some(65536)),
            Ok(12300.0)
        );
    }
}
