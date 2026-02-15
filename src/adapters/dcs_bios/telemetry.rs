use super::f14_addresses::{AddressDef, F14Addresses};

const AIRSPEED_CALIBRATION: &[(f32, f32)] = &[
    (0.000, 0.0),
    (0.008, 60.0),
    (0.016, 100.0),
    (0.028, 150.0),
    (0.041, 200.0),
    (0.058, 220.0),
    (0.074, 250.0),
    (0.096, 300.0),
    (0.124, 350.0),
    (0.160, 400.0),
    (0.205, 450.0),
    (0.260, 500.0),
    (0.330, 550.0),
    (0.415, 600.0),
    (0.610, 700.0),
    (0.830, 800.0),
    (1.000, 850.0),
];

fn airspeed_from_needle_position(normalized: f32) -> f32 {
    let n = normalized.clamp(0.0, 1.0);

    if n <= AIRSPEED_CALIBRATION[0].0 {
        return AIRSPEED_CALIBRATION[0].1;
    }

    for window in AIRSPEED_CALIBRATION.windows(2) {
        let (x0, y0) = window[0];
        let (x1, y1) = window[1];

        if n <= x1 {
            let span = x1 - x0;
            if span <= f32::EPSILON {
                return y1;
            }

            let t = (n - x0) / span;
            return y0 + t * (y1 - y0);
        }
    }

    AIRSPEED_CALIBRATION[AIRSPEED_CALIBRATION.len() - 1].1
}

#[derive(Debug, Clone, Default)]
pub struct F14Telemetry {
    pub airspeed_normalized: Option<f32>,
    pub altitude_ft: Option<f32>,
    pub aoa_units: Option<f32>,
    pub aoa_indexer: AoaIndexer,
    pub gear: GearState,
    pub hook_down: Option<bool>,
    pub flaps_position: Option<f32>,
    pub weight_on_wheels: Option<bool>,
    pub fuel_lbs: Option<u16>,
    pub radar_alt_normalized: Option<f32>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct AoaIndexer {
    pub fast: bool,
    pub on_speed: bool,
    pub slow: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct GearState {
    pub lever_down: bool,
    pub nose_down: bool,
    pub left_down: bool,
    pub right_down: bool,
}

impl GearState {
    pub fn all_down(&self) -> bool {
        self.nose_down && self.left_down && self.right_down
    }

    pub fn all_up(&self) -> bool {
        !self.nose_down && !self.left_down && !self.right_down
    }
}

impl F14Telemetry {
    pub fn extract_from_memory(memory: &[u8]) -> Self {
        let gear_threshold = 0.9;
        let hook_threshold = 0.5;

        Self {
            // Keep the current export and validate POINTER1 vs NEEDLE in live testing.
            airspeed_normalized: F14Addresses::PLT_AIRSPEED_NEEDLE.extract_normalized(memory),
            altitude_ft: Self::extract_altitude(memory),
            aoa_units: F14Addresses::PLT_AOA_UNITS.extract_normalized(memory),
            aoa_indexer: Self::extract_aoa_indexer(memory),
            gear: Self::extract_gear_state(memory, gear_threshold),
            hook_down: Self::extract_bool_threshold(
                &F14Addresses::PLT_HOOK_LEVER,
                memory,
                hook_threshold,
            ),
            flaps_position: F14Addresses::PLT_FLAPS_IND.extract_normalized(memory),
            weight_on_wheels: Self::extract_weight_on_wheels(memory),
            fuel_lbs: F14Addresses::PLT_FUEL_TOTAL_DISP.extract(memory),
            radar_alt_normalized: F14Addresses::PLT_RADARALTI_NEEDLE.extract_normalized(memory),
        }
    }

    fn extract_altitude(memory: &[u8]) -> Option<f32> {
        let ten_k = F14Addresses::PLT_ALT_METER_10000.extract_normalized(memory)? * 10.0;
        let one_k = F14Addresses::PLT_ALT_METER_1000.extract_normalized(memory)? * 10.0;
        let hund = F14Addresses::PLT_ALT_METER_100.extract_normalized(memory)? * 10.0;

        let altitude = (ten_k.round() % 10.0) * 10000.0
            + (one_k.round() % 10.0) * 1000.0
            + (hund.round() % 10.0) * 100.0;
        Some(altitude)
    }

    fn extract_aoa_indexer(memory: &[u8]) -> AoaIndexer {
        AoaIndexer {
            fast: F14Addresses::PLT_AOA_FAST.extract(memory) == Some(1),
            on_speed: F14Addresses::PLT_AOA_OPT.extract(memory) == Some(1),
            slow: F14Addresses::PLT_AOA_SLOW.extract(memory) == Some(1),
        }
    }

    fn extract_gear_state(memory: &[u8], threshold: f32) -> GearState {
        GearState {
            lever_down: F14Addresses::PLT_GEAR_LEVER.extract(memory) == Some(1),
            nose_down: F14Addresses::PLT_GEAR_NOSE_IND
                .extract_normalized(memory)
                .map(|v| v > threshold)
                .unwrap_or(false),
            left_down: F14Addresses::PLT_GEAR_L_IND
                .extract_normalized(memory)
                .map(|v| v > threshold)
                .unwrap_or(false),
            right_down: F14Addresses::PLT_GEAR_R_IND
                .extract_normalized(memory)
                .map(|v| v > threshold)
                .unwrap_or(false),
        }
    }

    fn extract_bool_threshold(addr: &AddressDef, memory: &[u8], threshold: f32) -> Option<bool> {
        addr.extract_normalized(memory).map(|v| v > threshold)
    }

    fn extract_weight_on_wheels(memory: &[u8]) -> Option<bool> {
        let nose = F14Addresses::EXT_WOW_NOSE.extract(memory)? == 1;
        let left = F14Addresses::EXT_WOW_LEFT.extract(memory)? == 1;
        let right = F14Addresses::EXT_WOW_RIGHT.extract(memory)? == 1;
        Some(nose || left || right)
    }

    pub fn to_indicated_airspeed_kts(&self) -> Option<f32> {
        self.airspeed_normalized.map(airspeed_from_needle_position)
    }

    pub fn describe_aoa_status(&self) -> &'static str {
        if self.aoa_indexer.on_speed {
            "ON_SPEED"
        } else if self.aoa_indexer.slow {
            "SLOW"
        } else if self.aoa_indexer.fast {
            "FAST"
        } else {
            "UNKNOWN"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_test_memory() -> Vec<u8> {
        vec![0u8; 0x10000]
    }

    fn set_normalized(memory: &mut [u8], address: u16, normalized: f32) {
        let clamped = normalized.clamp(0.0, 1.0);
        let raw = (clamped * 65535.0).round() as u16;
        let bytes = raw.to_le_bytes();
        let offset = address as usize;
        memory[offset] = bytes[0];
        memory[offset + 1] = bytes[1];
    }

    #[test]
    fn test_extract_gear_lever() {
        let mut memory = create_test_memory();
        memory[0x1200] = 0x00;
        memory[0x1201] = 0x80;

        let telemetry = F14Telemetry::extract_from_memory(&memory);
        assert!(telemetry.gear.lever_down);
    }

    #[test]
    fn test_extract_weight_on_wheels() {
        let mut memory = create_test_memory();
        memory[0x143C] = 0x00;
        memory[0x143D] = 0x80;

        let telemetry = F14Telemetry::extract_from_memory(&memory);
        assert_eq!(telemetry.weight_on_wheels, Some(true));
    }

    #[test]
    fn test_extract_aoa_indexer() {
        let mut memory = create_test_memory();
        memory[0x12D4] = 0x08;
        memory[0x12D5] = 0x00;

        let telemetry = F14Telemetry::extract_from_memory(&memory);
        assert!(telemetry.aoa_indexer.on_speed);
        assert!(!telemetry.aoa_indexer.fast);
        assert!(!telemetry.aoa_indexer.slow);
    }

    #[test]
    fn test_airspeed_from_needle_position_endpoints() {
        assert_eq!(airspeed_from_needle_position(0.0), 0.0);
        assert_eq!(airspeed_from_needle_position(1.0), 850.0);
    }

    #[test]
    fn test_airspeed_from_needle_position_calibration_points() {
        assert!((airspeed_from_needle_position(0.016) - 100.0).abs() < 0.001);
        assert!((airspeed_from_needle_position(0.058) - 220.0).abs() < 0.001);
        assert!((airspeed_from_needle_position(0.074) - 250.0).abs() < 0.001);
        assert!((airspeed_from_needle_position(0.260) - 500.0).abs() < 0.001);
    }

    #[test]
    fn test_airspeed_from_needle_position_interpolation() {
        let kt = airspeed_from_needle_position(0.066);
        assert!((kt - 235.0).abs() < 0.001);
    }

    #[test]
    fn test_airspeed_from_needle_position_clamps() {
        assert_eq!(airspeed_from_needle_position(-1.0), 0.0);
        assert_eq!(airspeed_from_needle_position(2.0), 850.0);
    }

    #[test]
    fn test_extract_altitude_standard_values() {
        let mut memory = create_test_memory();
        set_normalized(&mut memory, 0x1346, 0.24);
        set_normalized(&mut memory, 0x1348, 0.72);
        set_normalized(&mut memory, 0x134A, 0.24);
        assert_eq!(F14Telemetry::extract_altitude(&memory), Some(27200.0));

        set_normalized(&mut memory, 0x1346, 0.00);
        set_normalized(&mut memory, 0x1348, 0.00);
        set_normalized(&mut memory, 0x134A, 0.00);
        assert_eq!(F14Telemetry::extract_altitude(&memory), Some(0.0));

        set_normalized(&mut memory, 0x1346, 0.30);
        set_normalized(&mut memory, 0x1348, 0.50);
        set_normalized(&mut memory, 0x134A, 0.80);
        assert_eq!(F14Telemetry::extract_altitude(&memory), Some(35800.0));

        set_normalized(&mut memory, 0x1346, 0.24);
        set_normalized(&mut memory, 0x1348, 0.04);
        set_normalized(&mut memory, 0x134A, 0.04);
        assert_eq!(F14Telemetry::extract_altitude(&memory), Some(20000.0));
    }

    #[test]
    fn test_extract_altitude_rollover_uses_rounding() {
        let mut memory = create_test_memory();
        set_normalized(&mut memory, 0x1346, 0.96);
        set_normalized(&mut memory, 0x1348, 0.96);
        set_normalized(&mut memory, 0x134A, 0.96);
        assert_eq!(F14Telemetry::extract_altitude(&memory), Some(0.0));
    }
}
