use super::f14_addresses::{AddressDef, F14Addresses};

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

        let altitude =
            (ten_k.floor() * 10000.0) + (one_k.floor() * 1000.0) + (hund.floor() * 100.0);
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
        self.airspeed_normalized.map(|n| {
            // F-14B airspeed indicator: 0-850 knots range (approximate)
            n * 850.0
        })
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
}
