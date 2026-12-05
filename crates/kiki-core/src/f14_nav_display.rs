//! Read-only F-14 navigation display samples from the Export producer.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct F14NavDisplays {
    pub tid: F14TidNav,
    pub hsd: F14NavDisplay,
    pub ecmd: F14NavDisplay,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct F14TidNav {
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_elapsed_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alignment_visible: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct F14NavDisplay {
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_elapsed_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wind_direction: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wind_speed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tas: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gs: Option<String>,
}

impl F14NavDisplays {
    pub fn validate(&self) -> bool {
        fn time_ok(time: Option<f64>) -> bool {
            time.is_none_or(|value| value.is_finite() && value >= 0.0)
        }
        fn digits(value: &Option<String>, width: usize) -> bool {
            value
                .as_ref()
                .is_none_or(|v| v.len() == width && v.bytes().all(|b| b.is_ascii_digit()))
        }
        fn display_ok(v: &F14NavDisplay) -> bool {
            time_ok(v.sample_elapsed_s)
                && (v.available
                    || (v.distance.is_none()
                        && v.wind_direction.is_none()
                        && v.wind_speed.is_none()
                        && v.tas.is_none()
                        && v.gs.is_none()))
                && v.distance.is_some() == v.distance_source.is_some()
                && v.distance.as_ref().is_none_or(|s| {
                    let b = s.as_bytes();
                    b.len() == 5
                        && b[..3].iter().all(u8::is_ascii_digit)
                        && b[3] == b'.'
                        && match v.distance_source.as_deref() {
                            Some("dest") => b[4] == b' ',
                            Some("tacan") => b[4].is_ascii_digit(),
                            _ => false,
                        }
                })
                && digits(&v.wind_direction, 3)
                && digits(&v.wind_speed, 3)
                && digits(&v.tas, 4)
                && digits(&v.gs, 4)
        }
        time_ok(self.tid.sample_elapsed_s)
            && (self.tid.available
                || (self.tid.mode.is_none() && self.tid.alignment_visible.is_none()))
            && self
                .tid
                .mode
                .as_deref()
                .is_none_or(|v| matches!(v, "IN" | "AH" | "IM" | "MV"))
            && display_ok(&self.hsd)
            && display_ok(&self.ecmd)
    }
}
