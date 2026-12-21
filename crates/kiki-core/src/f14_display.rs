//! Classification of independently observed F-14 display evidence.
//!
//! Times are Core receipt times in milliseconds. The caller must supply
//! values from the current player binding and mark changed or interrupted
//! sources invalid instead of refreshing old values.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wheel {
    Closed,
    Contextual,
    Azimuth,
    Other,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AzimuthSample {
    pub wheel: Wheel,
    pub center: f64,
    pub half_width: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TidSample {
    pub available: bool,
    #[serde(
        default,
        deserialize_with = "read_display_field",
        skip_serializing_if = "Option::is_none"
    )]
    pub input: Option<String>,
    #[serde(
        default,
        deserialize_with = "read_display_field",
        skip_serializing_if = "Option::is_none"
    )]
    pub left: Option<String>,
    #[serde(
        default,
        deserialize_with = "read_display_field",
        skip_serializing_if = "Option::is_none"
    )]
    pub right: Option<String>,
    #[serde(
        default,
        deserialize_with = "read_display_field",
        skip_serializing_if = "Option::is_none"
    )]
    pub extra_left: Option<String>,
    #[serde(
        default,
        deserialize_with = "read_display_field",
        skip_serializing_if = "Option::is_none"
    )]
    pub extra_right: Option<String>,
    #[serde(default)]
    pub track_br: bool,
    #[serde(default)]
    pub track_aspect: bool,
}

fn read_display_field<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    let value = String::deserialize(deserializer)?;
    if value.chars().count() > 32 {
        return Err(serde::de::Error::custom(
            "TID display field exceeds 32 characters",
        ));
    }
    Ok(Some(value))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timed<T> {
    pub value: T,
    pub observed_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WcsMode {
    Rws,
    TwsAuto,
    TwsMan,
    PulseSearch,
    PdSearch,
    PulseStt,
    PdStt,
}

impl WcsMode {
    /// F-14B TID references: TWS MAN constrains the sector even when
    /// the selectors retain a different setting. Unknown combinations fail closed.
    pub fn scan_half_width(self, selected: u8) -> Option<u8> {
        match (self, selected) {
            (Self::Rws, 10 | 20 | 40 | 65) => Some(selected),
            (Self::TwsMan, 10 | 20) => Some(20),
            (Self::TwsMan, 40) => Some(40),
            _ => None,
        }
    }

    pub fn permits_azimuth(self, degrees: i64) -> bool {
        match self {
            Self::Rws => (-55..=55).contains(&degrees),
            Self::TwsMan => (-45..=45).contains(&degrees),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
    Available,
    Unavailable,
    AllOff,
    Conflicting,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WcsIndication {
    pub source: &'static str,
    pub availability: Availability,
    pub mode: Option<WcsMode>,
    pub observed_at_ms: Option<u64>,
}

/// Every lamp must have a fresh independent receipt. `now_ms` is read on
/// the same Core clock as each lamp receipt.
pub fn classify_wcs(
    lamps: &[Option<Timed<bool>>; 7],
    now_ms: u64,
    max_age_ms: u64,
) -> WcsIndication {
    let mut active = Vec::new();
    let mut oldest = now_ms;
    for (index, lamp) in lamps.iter().enumerate() {
        let Some(lamp) = lamp else {
            return WcsIndication {
                source: "dcs_bios",
                availability: Availability::Unavailable,
                mode: None,
                observed_at_ms: None,
            };
        };
        if lamp.observed_at_ms > now_ms || now_ms - lamp.observed_at_ms > max_age_ms {
            return WcsIndication {
                source: "dcs_bios",
                availability: Availability::Unavailable,
                mode: None,
                observed_at_ms: None,
            };
        }
        oldest = oldest.min(lamp.observed_at_ms);
        if lamp.value {
            active.push(index);
        }
    }
    let (availability, mode) = match active.as_slice() {
        [] => (Availability::AllOff, None),
        [index] => (
            Availability::Available,
            Some(
                [
                    WcsMode::Rws,
                    WcsMode::TwsAuto,
                    WcsMode::TwsMan,
                    WcsMode::PulseSearch,
                    WcsMode::PdSearch,
                    WcsMode::PulseStt,
                    WcsMode::PdStt,
                ][*index],
            ),
        ),
        _ => (Availability::Conflicting, None),
    };
    WcsIndication {
        source: "dcs_bios",
        availability,
        mode,
        observed_at_ms: Some(oldest),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TidContext {
    OwnAircraft,
    NavigationSlot,
    SelectedTrack,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TidClassification {
    pub context: TidContext,
    pub slot: Option<&'static str>,
    pub category: Option<u16>,
    pub function: Option<&'static str>,
    pub observed_at_ms: u64,
}

fn numeric_field(value: &str, prefixes: &[&str]) -> bool {
    prefixes.iter().any(|prefix| {
        value.strip_prefix(prefix).is_some_and(|tail| {
            tail.bytes().any(|b| b.is_ascii_digit())
                && tail.bytes().all(|b| {
                    b.is_ascii_digit() || matches!(b, b' ' | b'@' | b'.' | b'\'' | b'+' | b'-')
                })
        })
    })
}

fn recognised_navigation(sample: &TidSample) -> bool {
    let (Some(input), Some(left), Some(right), Some(extra_left), Some(extra_right)) = (
        sample.input.as_deref(),
        sample.left.as_deref(),
        sample.right.as_deref(),
        sample.extra_left.as_deref(),
        sample.extra_right.as_deref(),
    ) else {
        return false;
    };
    if !extra_left.is_empty() || !extra_right.is_empty() {
        return false;
    }
    let input_ok = input.is_empty() || numeric_field(input, &["LN", "LS", "LE", "LW", "AL"]);
    let blank = left.is_empty() && right.is_empty();
    let coordinates = coordinate_pair(sample);
    let altitude = numeric_field(left, &["AL "]) && right.is_empty();
    let speed = (numeric_field(left, &["GS "]) && numeric_field(right, &["MC ", "MD "]))
        || (numeric_field(left, &["AS "]) && numeric_field(right, &["TH "]));
    input_ok && (blank || coordinates || altitude || speed)
}

fn coordinate_pair(sample: &TidSample) -> bool {
    fn coordinate(value: Option<&str>, prefixes: &[&str], max_degrees: u16) -> bool {
        let Some(value) = value else {
            return false;
        };
        let Some(tail) = prefixes
            .iter()
            .find_map(|prefix| value.strip_prefix(prefix))
        else {
            return false;
        };
        let Some((degrees, minutes)) = tail.split_once('@') else {
            return false;
        };
        let Some(minutes) = minutes.strip_suffix('\'') else {
            return false;
        };
        let Some((whole, decimal)) = minutes.split_once('.') else {
            return false;
        };
        if degrees.is_empty()
            || !degrees.bytes().all(|b| b.is_ascii_digit())
            || whole.len() != 2
            || !whole.bytes().all(|b| b.is_ascii_digit())
            || decimal.len() != 1
            || !decimal.bytes().all(|b| b.is_ascii_digit())
        {
            return false;
        }
        let Ok(degrees) = degrees.parse::<u16>() else {
            return false;
        };
        let Ok(whole) = whole.parse::<u8>() else {
            return false;
        };
        degrees <= max_degrees
            && whole < 60
            && (degrees < max_degrees || (whole == 0 && decimal == "0"))
    }
    coordinate(sample.left.as_deref(), &["LN ", "LS "], 90)
        && coordinate(sample.right.as_deref(), &["LE ", "LW "], 180)
}

/// Values represent one complete CAP/roller observation. The caller must
/// require independent, sufficiently recent receipts for every control and a
/// stable selection around the TID sample before setting `stable`.
pub fn classify_tid(
    sample: &TidSample,
    category: Option<u16>,
    roller: Option<u16>,
    buttons: &[bool; 10],
    stable: bool,
    observed_at_ms: u64,
) -> TidClassification {
    let mut result = TidClassification {
        context: TidContext::Unknown,
        slot: None,
        category,
        function: None,
        observed_at_ms,
    };
    if !sample.available {
        return result;
    }
    if sample.track_br && sample.track_aspect {
        result.context = TidContext::SelectedTrack;
        return result;
    }
    if sample.track_br || sample.track_aspect || !stable {
        return result;
    }
    if !recognised_navigation(sample) {
        return result;
    }
    let left = sample.left.as_deref().unwrap();
    let right = sample.right.as_deref().unwrap();
    result.function = if !sample.input.as_deref().unwrap().is_empty() {
        Some("entry")
    } else if left.starts_with("AL ") {
        Some("altitude")
    } else if coordinate_pair(sample) {
        Some("coordinates")
    } else if left.starts_with("GS ") && right.starts_with("MC ") {
        Some("groundspeed")
    } else if left.starts_with("GS ")
        && right.starts_with("MD ")
        && category == Some(2)
        && roller == Some(8191)
        && buttons[3]
        && buttons
            .iter()
            .enumerate()
            .all(|(i, value)| i == 3 || !value)
    {
        Some("wind")
    } else if left.starts_with("AS ") && right.starts_with("TH ") {
        Some("airspeed")
    } else if left.is_empty() && right.is_empty() {
        Some("blank")
    } else {
        None
    };
    let own_nav = category == Some(2)
        && buttons[0]
        && buttons.iter().skip(2).all(|value| !value)
        && (!buttons[1] || coordinate_pair(sample));
    if roller == Some(57343)
        && ((category == Some(0) && buttons.iter().all(|value| !value)) || own_nav)
    {
        result.context = TidContext::OwnAircraft;
        return result;
    }
    if category != Some(3) {
        return result;
    }
    let selected: Vec<usize> = buttons
        .iter()
        .enumerate()
        .filter_map(|(i, &v)| v.then_some(i))
        .collect();
    if let [index] = selected.as_slice() {
        let slots = [
            "WAY PT 1", "WAY PT 2", "WAY PT 3", "FP", "IP", "HB", "DP", "HA", "ST",
        ];
        let rollers = [16383, 16383, 16383, 32767, 40959, 49151, 0, 0, 24575];
        if let Some(slot) = slots
            .get(*index)
            .filter(|_| roller == rollers.get(*index).copied())
        {
            result.context = TidContext::NavigationSlot;
            result.slot = Some(slot);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wcs_requires_seven_fresh_lamps_and_distinguishes_conflict_and_off() {
        let mut lamps = std::array::from_fn(|_| {
            Some(Timed {
                value: false,
                observed_at_ms: 1000,
            })
        });
        assert_eq!(
            classify_wcs(&lamps, 1100, 500).availability,
            Availability::AllOff
        );
        // The first five fixtures reproduce the F-14B live lamp observations.
        // Indices 5 and 6 are definition-only PULSE STT and PD STT fixtures.
        for i in 0..7 {
            lamps[i].as_mut().unwrap().value = true;
            assert_eq!(
                classify_wcs(&lamps, 1100, 500).mode,
                Some(
                    [
                        WcsMode::Rws,
                        WcsMode::TwsAuto,
                        WcsMode::TwsMan,
                        WcsMode::PulseSearch,
                        WcsMode::PdSearch,
                        WcsMode::PulseStt,
                        WcsMode::PdStt
                    ][i]
                )
            );
            lamps[i].as_mut().unwrap().value = false;
        }
        lamps[0].as_mut().unwrap().value = true;
        lamps[1].as_mut().unwrap().value = true;
        assert_eq!(
            classify_wcs(&lamps, 1100, 500).availability,
            Availability::Conflicting
        );
        lamps[0] = None;
        assert_eq!(
            classify_wcs(&lamps, 1100, 500).availability,
            Availability::Unavailable
        );
        assert_eq!(classify_wcs(&lamps, 2000, 500).mode, None);
    }

    #[test]
    fn tid_requires_stable_compatible_evidence_and_preserves_blank_fields() {
        let sample = TidSample {
            available: true,
            input: Some("".into()),
            left: Some("".into()),
            right: Some("".into()),
            extra_left: Some("".into()),
            extra_right: Some("".into()),
            track_br: false,
            track_aspect: false,
        };
        let mut buttons = [false; 10];
        buttons[1] = true;
        assert_eq!(
            classify_tid(&sample, Some(3), Some(16383), &buttons, true, 10).slot,
            Some("WAY PT 2")
        );
        assert_eq!(
            classify_tid(&sample, Some(3), Some(16383), &buttons, false, 10).context,
            TidContext::Unknown
        );
        assert_eq!(
            classify_tid(&sample, Some(2), Some(28229), &buttons, true, 10).context,
            TidContext::Unknown
        );
        buttons[1] = false;
        buttons[0] = true;
        assert_eq!(
            classify_tid(&sample, Some(2), Some(57343), &buttons, true, 10).context,
            TidContext::OwnAircraft
        );
        let track = TidSample {
            track_br: true,
            track_aspect: true,
            left: None,
            right: None,
            ..sample
        };
        assert_eq!(
            classify_tid(&track, Some(3), Some(16383), &buttons, true, 10).context,
            TidContext::SelectedTrack
        );
    }

    #[test]
    fn elvis54_own_aircraft_with_nav_buttons_one_and_two_requires_coordinates() {
        // Elvis54 210.426 s, source roller 57343.
        let sample = TidSample {
            available: true,
            input: Some(String::new()),
            left: Some("LN 41@27.6'".into()),
            right: Some("LE 40@30.1'".into()),
            extra_left: Some(String::new()),
            extra_right: Some(String::new()),
            track_br: false,
            track_aspect: false,
        };
        let mut buttons = [false; 10];
        buttons[0] = true;
        buttons[1] = true;
        assert_eq!(
            classify_tid(&sample, Some(2), Some(57343), &buttons, true, 210426).context,
            TidContext::OwnAircraft
        );
        let blank = TidSample {
            left: Some(String::new()),
            right: Some(String::new()),
            ..sample
        };
        assert_eq!(
            classify_tid(&blank, Some(2), Some(57343), &buttons, true, 210426).context,
            TidContext::Unknown
        );
    }

    #[test]
    fn wind_function_retains_category_for_internal_navigation_consumer() {
        let sample = TidSample {
            available: true,
            input: Some(String::new()),
            left: Some("GS 27".into()),
            right: Some("MD 135".into()),
            extra_left: Some(String::new()),
            extra_right: Some(String::new()),
            track_br: false,
            track_aspect: false,
        };
        let mut buttons = [false; 10];
        buttons[3] = true;
        let result = classify_tid(&sample, Some(2), Some(8191), &buttons, true, 100);
        assert_eq!(result.context, TidContext::Unknown);
        assert_eq!(result.category, Some(2));
        assert_eq!(result.function, Some("wind"));
        assert_eq!(
            classify_tid(&sample, Some(5), Some(57343), &[false; 10], true, 100).function,
            None
        );
    }

    #[test]
    fn malformed_coordinate_pair_stays_unknown() {
        let sample = TidSample {
            available: true,
            input: Some(String::new()),
            left: Some("LN 999@00.0'".into()),
            right: Some("LE 40@30.1'".into()),
            extra_left: Some(String::new()),
            extra_right: Some(String::new()),
            track_br: false,
            track_aspect: false,
        };
        let mut buttons = [false; 10];
        buttons[0] = true;
        assert_eq!(
            classify_tid(&sample, Some(3), Some(16383), &buttons, true, 100).context,
            TidContext::Unknown
        );
    }

    #[test]
    fn elvis54_capture_replay() {
        let rows = include_str!("../tests/fixtures/elvis54-tid.jsonl");
        let expected = [
            "WAY PT 1", "WAY PT 1", "WAY PT 1", "WAY PT 1", "FP", "IP", "ST", "HB", "DP", "HA",
            "HA",
        ];
        for (i, line) in rows.lines().enumerate() {
            let row: serde_json::Value = serde_json::from_str(line).unwrap();
            let mut buttons = [false; 10];
            for button in row["buttons"].as_array().unwrap() {
                buttons[button.as_u64().unwrap() as usize - 1] = true;
            }
            let field = |name: &str| Some(row[name].as_str().unwrap().to_owned());
            let sample = TidSample {
                available: true,
                input: field("buffer"),
                left: field("left"),
                right: field("right"),
                extra_left: Some(String::new()),
                extra_right: Some(String::new()),
                track_br: false,
                track_aspect: false,
            };
            let result = classify_tid(
                &sample,
                row["category"].as_u64().map(|v| v as u16),
                row["source"].as_u64().map(|v| v as u16),
                &buttons,
                true,
                (row["t"].as_f64().unwrap() * 1000.0) as u64,
            );
            if i < expected.len() {
                assert_eq!(result.slot, Some(expected[i]), "row {i}");
            } else if i == expected.len() {
                assert_eq!(result.context, TidContext::Unknown, "transition");
            } else {
                assert_eq!(result.context, TidContext::OwnAircraft, "row {i}");
            }
        }
    }
}
