use std::collections::HashMap;
use std::sync::LazyLock;

use serde::Deserialize;

const F14_CATALOG_JSON: &str = include_str!("../../../contracts/f14-catalog.json");

const REQUIRED_CONTROL_IDS: [&str; 26] = [
    "PLT_AIRSPEED_NEEDLE",
    "PLT_AIRSPEED_INNER",
    "PLT_ALTIMETER_NEEDLE",
    "PLT_ALT_METER_10000",
    "PLT_ALT_METER_1000",
    "PLT_ALT_METER_100",
    "PLT_AOA_UNITS",
    "PLT_AOA_FAST",
    "PLT_AOA_OPT",
    "PLT_AOA_SLOW",
    "PLT_GEAR_LEVER",
    "PLT_GEAR_NOSE_IND",
    "PLT_GEAR_L_IND",
    "PLT_GEAR_R_IND",
    "PLT_GEAR_NOSE_IND_L",
    "PLT_GEAR_L_IND_L",
    "PLT_GEAR_R_IND_L",
    "PLT_HOOK_LEVER",
    "EXT_HOOK",
    "PLT_FLAPS_LEVER",
    "PLT_FLAPS_IND",
    "EXT_WOW_NOSE",
    "EXT_WOW_LEFT",
    "EXT_WOW_RIGHT",
    "PLT_FUEL_TOTAL_DISP",
    "PLT_RADARALTI_NEEDLE",
];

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

static F14_CATALOG: LazyLock<HashMap<String, AddressDef>> = LazyLock::new(load_f14_catalog);

#[derive(Debug, Clone, Copy)]
pub struct AddressDef {
    pub address: u16,
    pub mask: u16,
    pub shift: u8,
    pub max_value: u16,
}

impl AddressDef {
    pub fn extract(&self, memory: &[u8]) -> Option<u16> {
        let offset = self.address as usize;
        if offset + 2 > memory.len() {
            return None;
        }

        let raw = u16::from_le_bytes([memory[offset], memory[offset + 1]]);
        let masked = raw & self.mask;
        let shifted = masked >> self.shift;
        Some(shifted)
    }

    pub fn extract_normalized(&self, memory: &[u8]) -> Option<f32> {
        self.extract(memory)
            .map(|v| v as f32 / self.max_value as f32)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogFile {
    controls: Vec<CatalogControl>,
}

#[derive(Debug, Deserialize)]
struct CatalogControl {
    id: String,
    #[serde(default)]
    read: Option<CatalogRead>,
    #[serde(default)]
    outputs: Vec<CatalogOutput>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogRead {
    address: u16,
    mask: Option<u16>,
    shift: Option<u8>,
    max_value: Option<u16>,
}

#[derive(Debug, Deserialize)]
struct CatalogOutput {
    address: u16,
    mask: Option<u16>,
    #[serde(alias = "shift")]
    shift_by: Option<u8>,
    max_value: Option<u16>,
}

impl CatalogControl {
    fn as_address_def(&self) -> Option<AddressDef> {
        if let Some(read) = &self.read {
            return Some(AddressDef {
                address: read.address,
                mask: read.mask.unwrap_or(u16::MAX),
                shift: read.shift.unwrap_or(0),
                max_value: read.max_value.unwrap_or(u16::MAX),
            });
        }

        let output = self.outputs.first()?;
        Some(AddressDef {
            address: output.address,
            mask: output.mask.unwrap_or(u16::MAX),
            shift: output.shift_by.unwrap_or(0),
            max_value: output.max_value.unwrap_or(u16::MAX),
        })
    }
}

fn load_f14_catalog() -> HashMap<String, AddressDef> {
    let catalog: CatalogFile = serde_json::from_str(F14_CATALOG_JSON)
        .expect("failed to parse contracts/f14-catalog.json for telemetry extraction");

    let mut map = HashMap::new();
    for control in catalog.controls {
        if let Some(address) = control.as_address_def() {
            map.insert(control.id, address);
        }
    }

    let mut missing = Vec::new();
    for control_id in REQUIRED_CONTROL_IDS {
        if !map.contains_key(control_id) {
            missing.push(control_id);
        }
    }

    assert!(
        missing.is_empty(),
        "missing required telemetry controls in catalog: {}",
        missing.join(", ")
    );

    map
}

fn catalog_address(control_id: &str) -> &'static AddressDef {
    F14_CATALOG
        .get(control_id)
        .unwrap_or_else(|| panic!("required telemetry control missing from catalog: {control_id}"))
}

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
            airspeed_normalized: catalog_address("PLT_AIRSPEED_NEEDLE").extract_normalized(memory),
            altitude_ft: Self::extract_altitude(memory),
            aoa_units: catalog_address("PLT_AOA_UNITS").extract_normalized(memory),
            aoa_indexer: Self::extract_aoa_indexer(memory),
            gear: Self::extract_gear_state(memory, gear_threshold),
            hook_down: Self::extract_bool_threshold(
                catalog_address("PLT_HOOK_LEVER"),
                memory,
                hook_threshold,
            ),
            flaps_position: catalog_address("PLT_FLAPS_IND").extract_normalized(memory),
            weight_on_wheels: Self::extract_weight_on_wheels(memory),
            fuel_lbs: catalog_address("PLT_FUEL_TOTAL_DISP").extract(memory),
            radar_alt_normalized: catalog_address("PLT_RADARALTI_NEEDLE")
                .extract_normalized(memory),
        }
    }

    fn extract_altitude(memory: &[u8]) -> Option<f32> {
        let ten_k = catalog_address("PLT_ALT_METER_10000").extract_normalized(memory)? * 10.0;
        let one_k = catalog_address("PLT_ALT_METER_1000").extract_normalized(memory)? * 10.0;
        let hund = catalog_address("PLT_ALT_METER_100").extract_normalized(memory)? * 10.0;

        let altitude = (ten_k.round() % 10.0) * 10000.0
            + (one_k.round() % 10.0) * 1000.0
            + (hund.round() % 10.0) * 100.0;
        Some(altitude)
    }

    fn extract_aoa_indexer(memory: &[u8]) -> AoaIndexer {
        AoaIndexer {
            fast: catalog_address("PLT_AOA_FAST").extract(memory) == Some(1),
            on_speed: catalog_address("PLT_AOA_OPT").extract(memory) == Some(1),
            slow: catalog_address("PLT_AOA_SLOW").extract(memory) == Some(1),
        }
    }

    fn extract_gear_state(memory: &[u8], threshold: f32) -> GearState {
        GearState {
            lever_down: catalog_address("PLT_GEAR_LEVER").extract(memory) == Some(1),
            nose_down: catalog_address("PLT_GEAR_NOSE_IND")
                .extract_normalized(memory)
                .map(|v| v > threshold)
                .unwrap_or(false),
            left_down: catalog_address("PLT_GEAR_L_IND")
                .extract_normalized(memory)
                .map(|v| v > threshold)
                .unwrap_or(false),
            right_down: catalog_address("PLT_GEAR_R_IND")
                .extract_normalized(memory)
                .map(|v| v > threshold)
                .unwrap_or(false),
        }
    }

    fn extract_bool_threshold(addr: &AddressDef, memory: &[u8], threshold: f32) -> Option<bool> {
        addr.extract_normalized(memory).map(|v| v > threshold)
    }

    fn extract_weight_on_wheels(memory: &[u8]) -> Option<bool> {
        let nose = catalog_address("EXT_WOW_NOSE").extract(memory)? == 1;
        let left = catalog_address("EXT_WOW_LEFT").extract(memory)? == 1;
        let right = catalog_address("EXT_WOW_RIGHT").extract(memory)? == 1;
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

    fn set_control_value(memory: &mut [u8], address: AddressDef, value: u16) {
        let offset = address.address as usize;
        let current = u16::from_le_bytes([memory[offset], memory[offset + 1]]);
        let cleared = current & !address.mask;
        let shifted = (value << address.shift) & address.mask;
        let next = cleared | shifted;
        let bytes = next.to_le_bytes();
        memory[offset] = bytes[0];
        memory[offset + 1] = bytes[1];
    }

    fn set_control_normalized(memory: &mut [u8], control_id: &str, normalized: f32) {
        let address = *catalog_address(control_id);
        let clamped = normalized.clamp(0.0, 1.0);
        let raw = (clamped * address.max_value as f32).round() as u16;
        set_control_value(memory, address, raw);
    }

    fn set_control_raw(memory: &mut [u8], control_id: &str, value: u16) {
        let address = *catalog_address(control_id);
        set_control_value(memory, address, value);
    }

    #[test]
    fn test_telemetry_extraction_uses_catalog_addresses() {
        let mut memory = create_test_memory();

        set_control_normalized(&mut memory, "PLT_AIRSPEED_NEEDLE", 0.26);
        set_control_normalized(&mut memory, "PLT_ALT_METER_10000", 0.20);
        set_control_normalized(&mut memory, "PLT_ALT_METER_1000", 0.30);
        set_control_normalized(&mut memory, "PLT_ALT_METER_100", 0.40);
        set_control_raw(&mut memory, "PLT_HOOK_LEVER", 1);
        set_control_raw(&mut memory, "EXT_WOW_RIGHT", 1);

        let telemetry = F14Telemetry::extract_from_memory(&memory);

        assert_eq!(telemetry.weight_on_wheels, Some(true));
        assert_eq!(telemetry.hook_down, Some(true));
        assert!((telemetry.airspeed_normalized.unwrap_or_default() - 0.26).abs() < 0.001);
        assert_eq!(telemetry.altitude_ft, Some(23400.0));
    }

    #[test]
    fn test_extract_gear_lever() {
        let mut memory = create_test_memory();
        set_control_raw(&mut memory, "PLT_GEAR_LEVER", 1);

        let telemetry = F14Telemetry::extract_from_memory(&memory);
        assert!(telemetry.gear.lever_down);
    }

    #[test]
    fn test_extract_weight_on_wheels() {
        let mut memory = create_test_memory();
        set_control_raw(&mut memory, "EXT_WOW_RIGHT", 1);

        let telemetry = F14Telemetry::extract_from_memory(&memory);
        assert_eq!(telemetry.weight_on_wheels, Some(true));
    }

    #[test]
    fn test_extract_aoa_indexer() {
        let mut memory = create_test_memory();
        set_control_raw(&mut memory, "PLT_AOA_OPT", 1);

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
        set_control_normalized(&mut memory, "PLT_ALT_METER_10000", 0.24);
        set_control_normalized(&mut memory, "PLT_ALT_METER_1000", 0.72);
        set_control_normalized(&mut memory, "PLT_ALT_METER_100", 0.24);
        assert_eq!(F14Telemetry::extract_altitude(&memory), Some(27200.0));

        set_control_normalized(&mut memory, "PLT_ALT_METER_10000", 0.00);
        set_control_normalized(&mut memory, "PLT_ALT_METER_1000", 0.00);
        set_control_normalized(&mut memory, "PLT_ALT_METER_100", 0.00);
        assert_eq!(F14Telemetry::extract_altitude(&memory), Some(0.0));

        set_control_normalized(&mut memory, "PLT_ALT_METER_10000", 0.30);
        set_control_normalized(&mut memory, "PLT_ALT_METER_1000", 0.50);
        set_control_normalized(&mut memory, "PLT_ALT_METER_100", 0.80);
        assert_eq!(F14Telemetry::extract_altitude(&memory), Some(35800.0));

        set_control_normalized(&mut memory, "PLT_ALT_METER_10000", 0.24);
        set_control_normalized(&mut memory, "PLT_ALT_METER_1000", 0.04);
        set_control_normalized(&mut memory, "PLT_ALT_METER_100", 0.04);
        assert_eq!(F14Telemetry::extract_altitude(&memory), Some(20000.0));
    }

    #[test]
    fn test_extract_altitude_rollover_uses_rounding() {
        let mut memory = create_test_memory();
        set_control_normalized(&mut memory, "PLT_ALT_METER_10000", 0.96);
        set_control_normalized(&mut memory, "PLT_ALT_METER_1000", 0.96);
        set_control_normalized(&mut memory, "PLT_ALT_METER_100", 0.96);
        assert_eq!(F14Telemetry::extract_altitude(&memory), Some(0.0));
    }
}
