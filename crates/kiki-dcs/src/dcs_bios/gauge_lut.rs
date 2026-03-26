use std::collections::HashMap;
use std::sync::LazyLock;

use serde::Deserialize;

const GAUGE_LUT_JSON: &str = include_str!("../../../../contracts/aircraft/f-14/gauge-luts.json");

/// All control IDs that must have a LUT entry.
const EXPECTED_CONTROL_IDS: [&str; 11] = [
    "PLT_AIRSPEED_NEEDLE",
    "PLT_RADARALTI_NEEDLE",
    "PLT_ENGINE_TIT_L",
    "PLT_ENGINE_TIT_R",
    "PLT_AOA_UNITS",
    "PLT_ENGINE_RPM_L",
    "PLT_ENGINE_RPM_R",
    "PLT_ENGINE_NOZZLE_L",
    "PLT_ENGINE_NOZZLE_R",
    "PLT_HYD_PRESS_COMB",
    "PLT_HYD_PRESS_FLY",
];

// --- JSON deserialization types ---

#[derive(Debug, Deserialize)]
struct GaugeLutFile {
    gauges: HashMap<String, GaugeEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum GaugeEntry {
    #[serde(rename = "linear")]
    Linear { scale: f32, offset: f32 },
    #[serde(rename = "piecewise")]
    Piecewise { points: Vec<[f32; 2]> },
}

// --- Resolved runtime types ---

#[derive(Debug)]
enum ResolvedGauge {
    Linear { scale: f32, offset: f32 },
    Piecewise { points: Vec<[f32; 2]> },
}

static GAUGE_LUTS: LazyLock<HashMap<String, ResolvedGauge>> = LazyLock::new(load_gauge_luts);

fn load_gauge_luts() -> HashMap<String, ResolvedGauge> {
    let file: GaugeLutFile = serde_json::from_str(GAUGE_LUT_JSON)
        .expect("failed to parse contracts/aircraft/f-14/gauge-luts.json");

    let mut map = HashMap::new();

    for (control_id, entry) in file.gauges {
        let resolved = match entry {
            GaugeEntry::Linear { scale, offset } => ResolvedGauge::Linear { scale, offset },
            GaugeEntry::Piecewise { points } => {
                assert!(
                    points.len() >= 2,
                    "gauge LUT {control_id}: need at least 2 points, got {}",
                    points.len()
                );
                for window in points.windows(2) {
                    assert!(
                        window[1][0] > window[0][0],
                        "gauge LUT {control_id}: points must be strictly increasing in x, \
                         but {:.4} >= {:.4}",
                        window[0][0],
                        window[1][0]
                    );
                }
                ResolvedGauge::Piecewise { points }
            }
        };
        map.insert(control_id, resolved);
    }

    let mut missing = Vec::new();
    for id in EXPECTED_CONTROL_IDS {
        if !map.contains_key(id) {
            missing.push(id);
        }
    }
    assert!(
        missing.is_empty(),
        "gauge LUT missing required controls: {}",
        missing.join(", ")
    );

    map
}

/// Denormalize a 0.0-1.0 normalized gauge reading to real-world units.
///
/// # Panics
///
/// Panics if `control_id` is not found in the gauge LUT. This is a programmer
/// error — all expected control IDs are validated at LazyLock init time.
pub fn denormalize(control_id: &str, normalized: f32) -> f32 {
    if !normalized.is_finite() {
        return 0.0;
    }

    let gauge = GAUGE_LUTS
        .get(control_id)
        .unwrap_or_else(|| panic!("gauge LUT: unknown control_id: {control_id}"));

    match gauge {
        ResolvedGauge::Linear { scale, offset } => normalized * scale + offset,
        ResolvedGauge::Piecewise { points } => interpolate_piecewise(points, normalized),
    }
}

fn interpolate_piecewise(points: &[[f32; 2]], x: f32) -> f32 {
    // Clamp below first point
    if x <= points[0][0] {
        return points[0][1];
    }
    // Clamp above last point
    let last = points.len() - 1;
    if x >= points[last][0] {
        return points[last][1];
    }

    // Binary search for the segment
    let idx = match points.binary_search_by(|p| p[0].partial_cmp(&x).unwrap()) {
        Ok(i) => return points[i][1], // exact match
        Err(i) => i,                  // insertion point
    };

    // Interpolate between points[idx-1] and points[idx]
    let (x0, y0) = (points[idx - 1][0], points[idx - 1][1]);
    let (x1, y1) = (points[idx][0], points[idx][1]);
    let t = (x - x0) / (x1 - x0);
    y0 + t * (y1 - y0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lut_loads_successfully() {
        // Force LazyLock init
        assert!(GAUGE_LUTS.len() >= EXPECTED_CONTROL_IDS.len());
    }

    #[test]
    fn test_linear_denormalize() {
        // RPM: 0.5 * 110 = 55
        let result = denormalize("PLT_ENGINE_RPM_L", 0.5);
        assert!((result - 55.0).abs() < 0.01, "got {result}");
    }

    #[test]
    fn test_linear_with_offset() {
        // Hydraulic: 0.75 * 4000 + 0 = 3000
        let result = denormalize("PLT_HYD_PRESS_COMB", 0.75);
        assert!((result - 3000.0).abs() < 0.01, "got {result}");
    }

    #[test]
    fn test_piecewise_endpoint_clamp_low() {
        // Below first point should clamp to first y
        let result = denormalize("PLT_AIRSPEED_NEEDLE", 0.0);
        assert!((result - 0.0).abs() < 0.01, "got {result}");
    }

    #[test]
    fn test_piecewise_endpoint_clamp_high() {
        // At/above last point should clamp to last y
        let result = denormalize("PLT_AIRSPEED_NEEDLE", 1.0);
        assert!((result - 850.0).abs() < 0.01, "got {result}");
    }

    #[test]
    fn test_piecewise_interpolation_midpoint() {
        // Between [0.055, 60] and [0.110, 100]: midpoint 0.0825 => 80
        let result = denormalize("PLT_AIRSPEED_NEEDLE", 0.0825);
        assert!((result - 80.0).abs() < 1.0, "got {result}");
    }

    #[test]
    fn test_piecewise_exact_point() {
        // Exact calibration point: 0.440 => 300
        let result = denormalize("PLT_AIRSPEED_NEEDLE", 0.440);
        assert!((result - 300.0).abs() < 0.01, "got {result}");
    }

    #[test]
    fn test_radar_alt_nonlinear() {
        // 0.50 => 500 ft (exact point)
        let result = denormalize("PLT_RADARALTI_NEEDLE", 0.50);
        assert!((result - 500.0).abs() < 0.01, "got {result}");
    }

    #[test]
    fn test_tit_nonlinear() {
        // 0.50 => 650 degC (exact point)
        let result = denormalize("PLT_ENGINE_TIT_L", 0.50);
        assert!((result - 650.0).abs() < 0.01, "got {result}");
    }

    #[test]
    fn test_aoa_linear() {
        // 0.5 * 30 = 15 units
        let result = denormalize("PLT_AOA_UNITS", 0.5);
        assert!((result - 15.0).abs() < 0.01, "got {result}");
    }

    #[test]
    fn test_nozzle_linear() {
        // 0.6 * 100 = 60%
        let result = denormalize("PLT_ENGINE_NOZZLE_L", 0.6);
        assert!((result - 60.0).abs() < 0.01, "got {result}");
    }

    #[test]
    fn test_nan_returns_zero() {
        assert_eq!(denormalize("PLT_ENGINE_RPM_L", f32::NAN), 0.0);
        assert_eq!(denormalize("PLT_AIRSPEED_NEEDLE", f32::NAN), 0.0);
    }

    #[test]
    fn test_infinity_returns_zero() {
        assert_eq!(denormalize("PLT_ENGINE_RPM_L", f32::INFINITY), 0.0);
        assert_eq!(denormalize("PLT_ENGINE_RPM_L", f32::NEG_INFINITY), 0.0);
    }
}
