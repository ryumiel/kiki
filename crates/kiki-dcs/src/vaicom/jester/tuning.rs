//! Numeric encodings for catalogued F-14 PROXY parameters.

use super::JesterError;
use serde_json::Value;

fn invalid(message: &str) -> JesterError {
    JesterError::InvalidCommand(message.into())
}

fn bounded_integer(value: f64, maximum: u32) -> bool {
    value.is_finite() && value.fract() == 0.0 && (1.0..=f64::from(maximum)).contains(&value)
}

pub fn arc182_preset_value(channel: f64) -> Result<f64, JesterError> {
    if !bounded_integer(channel, 30) {
        return Err(invalid("ARC-182 preset channel must be an integer 1..30"));
    }
    Ok(channel / 100.0)
}

pub fn tacan_value(channel: f64, band: &str, mode: &str) -> Result<f64, JesterError> {
    if !bounded_integer(channel, 126) {
        return Err(invalid("TACAN channel must be an integer 1..126"));
    }
    let band_digit = match band {
        "X" => 0.0,
        "Y" => 1.0,
        _ => return Err(invalid("TACAN band must be X or Y")),
    };
    let sign = match mode {
        "TR" => 1.0,
        "AA" => -1.0,
        _ => return Err(invalid("TACAN mode must be TR or AA")),
    };
    Ok(sign * (channel * 10.0 + band_digit) / 10000.0)
}

/// Whole degrees within the shared F-14B RWS and TWS MAN TID limits.
pub const ELEVATION_DEGREES: std::ops::RangeInclusive<i64> = -74..=54;

/// Resolve only the catalog-named encoding, never caller raw device fields.
pub fn parameter_value(
    name: &str,
    encoding: &str,
    payload: Option<&Value>,
) -> Result<f64, JesterError> {
    let payload = payload
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("Missing command parameters"))?;
    let allowed: &[&str] = match (name, encoding) {
        ("degrees", "radar_azimuth_degrees") => {
            let degrees = payload
                .get(name)
                .and_then(Value::as_i64)
                .filter(|d| (-55..=55).contains(d))
                .ok_or_else(|| {
                    invalid("Expected absolute radar azimuth in whole degrees -55..55")
                })?;
            if payload.keys().any(|k| k != name && k != "input") {
                return Err(invalid("Unexpected radar azimuth parameter"));
            }
            return Ok(degrees as f64 / 65.0);
        }
        ("degrees", "radar_elevation_degrees") => {
            let degrees = payload
                .get(name)
                .and_then(Value::as_i64)
                .filter(|d| ELEVATION_DEGREES.contains(d))
                .ok_or_else(|| {
                    invalid("Expected absolute radar elevation in whole degrees -74..54")
                })?;
            if payload.keys().any(|k| k != name && k != "input") {
                return Err(invalid("Unexpected radar elevation parameter"));
            }
            return Ok(degrees as f64 / if degrees < 0 { 80.0 } else { 60.0 });
        }
        ("index", "lantirn_mission_index") => &["index"],
        ("channel", "arc182_preset") => &["channel"],
        ("channel", "tacan_channel") => &["channel", "band", "mode"],
        _ => return Err(invalid("Unsupported catalog parameter encoding")),
    };
    if ["index", "channel", "band", "mode", "degrees"]
        .iter()
        .any(|key| payload.contains_key(*key) && !allowed.contains(key))
    {
        return Err(invalid("Unexpected command parameter"));
    }
    let number = payload
        .get(name)
        .and_then(Value::as_f64)
        .ok_or_else(|| invalid("Missing numeric command parameter"))?;
    match encoding {
        "lantirn_mission_index" if bounded_integer(number, 100) => Ok(number / 100.0),
        "arc182_preset" => arc182_preset_value(number),
        "tacan_channel" => tacan_value(
            number,
            payload.get("band").and_then(Value::as_str).unwrap_or(""),
            payload.get("mode").and_then(Value::as_str).unwrap_or(""),
        ),
        _ => Err(invalid("Invalid mission index")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documented_examples_and_boundaries() {
        for channel in [1, 15, 30] {
            assert_eq!(
                arc182_preset_value(f64::from(channel)).unwrap(),
                f64::from(channel) / 100.0
            );
        }
        assert_eq!(tacan_value(63.0, "X", "TR").unwrap(), 0.0630);
        assert_eq!(tacan_value(8.0, "Y", "AA").unwrap(), -0.0081);
        for (channel, x, y) in [(1.0, 0.0010, 0.0011), (126.0, 0.1260, 0.1261)] {
            for (mode, sign) in [("TR", 1.0), ("AA", -1.0)] {
                assert_eq!(tacan_value(channel, "X", mode).unwrap(), sign * x);
                assert_eq!(tacan_value(channel, "Y", mode).unwrap(), sign * y);
            }
        }
    }

    #[test]
    fn reject_invalid_channels_and_selectors() {
        for channel in [0.0, -1.0, 1.5, 127.0, f64::NAN, f64::INFINITY] {
            assert!(tacan_value(channel, "X", "TR").is_err());
        }
        for channel in [0.0, -1.0, 1.5, 31.0, f64::NAN, f64::INFINITY] {
            assert!(arc182_preset_value(channel).is_err());
        }
        assert!(tacan_value(1.0, "Z", "TR").is_err());
        assert!(tacan_value(1.0, "X", "REC").is_err());
        assert!(parameter_value(
            "channel",
            "arc182_preset",
            Some(&serde_json::json!({"channel":"1"}))
        )
        .is_err());
        assert!(parameter_value(
            "channel",
            "arc182_preset",
            Some(&serde_json::json!({"channel":1,"band":"X"}))
        )
        .is_err());
    }
}
