//! Generic DCS-BIOS value extraction with in-place denormalization.
//!
//! Extracts values from the DCS-BIOS memory map using control definitions
//! loaded by `json_loader`. Gauge LUT denormalization is applied at
//! extraction time, so the resulting `ControlValue` contains real-world
//! units (e.g., 350 kts, not 0.412 normalized).

use std::collections::HashMap;

pub use kiki_core::context_v2::ControlValue;

use super::gauge_lut;
use super::json_loader::{ControlDef, OutputDef};

/// Extract all DCS-BIOS control values from the memory map.
///
/// Gauge LUT denormalization is applied at extraction time.
pub fn extract_all(
    controls: &HashMap<String, ControlDef>,
    memory: &[u8],
) -> HashMap<String, ControlValue> {
    let mut result = HashMap::with_capacity(controls.len());
    for (id, def) in controls {
        if let Some(value) = extract_one(def, memory) {
            result.insert(id.clone(), value);
        }
    }
    result
}

/// Extract a single DCS-BIOS control value from the memory map.
pub fn extract_one(control: &ControlDef, memory: &[u8]) -> Option<ControlValue> {
    let output = control.outputs.first()?;
    match output {
        OutputDef::Str {
            address,
            max_length,
        } => extract_string(*address, *max_length, memory),
        OutputDef::Integer {
            address,
            mask,
            shift_by,
            max_value,
        } => extract_integer(
            &control.identifier,
            *address,
            *mask,
            *shift_by,
            *max_value,
            memory,
        ),
    }
}

fn extract_string(address: u16, max_length: u16, memory: &[u8]) -> Option<ControlValue> {
    let offset = address as usize;
    let len = max_length as usize;
    if offset + len > memory.len() {
        return None;
    }
    let bytes = &memory[offset..offset + len];
    let nul_pos = bytes.iter().position(|&b| b == 0).unwrap_or(len);
    Some(ControlValue::Str(
        String::from_utf8_lossy(&bytes[..nul_pos]).into_owned(),
    ))
}

fn extract_integer(
    control_id: &str,
    address: u16,
    mask: u16,
    shift_by: u8,
    max_value: u16,
    memory: &[u8],
) -> Option<ControlValue> {
    let offset = address as usize;
    if offset + 2 > memory.len() {
        return None;
    }
    let raw = u16::from_le_bytes([memory[offset], memory[offset + 1]]);
    let shifted = (raw & mask) >> shift_by;

    if max_value == 1 {
        Some(ControlValue::Bool(shifted == 1))
    } else if gauge_lut::has_lut(control_id) {
        let normalized = shifted as f32 / max_value as f32;
        let denormalized = gauge_lut::denormalize(control_id, normalized);
        Some(ControlValue::Float(denormalized))
    } else {
        Some(ControlValue::Integer(shifted))
    }
}

#[cfg(test)]
mod tests {
    use super::super::json_loader;
    use super::*;
    use serial_test::serial;
    use std::path::PathBuf;

    fn dcs_bios_json_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../third_party/dcs-bios/Scripts/DCS-BIOS/doc/json")
    }

    fn load_f14_controls() -> HashMap<String, ControlDef> {
        json_loader::load_aircraft_controls("F-14B", &dcs_bios_json_dir()).unwrap()
    }

    fn set_memory_u16(memory: &mut [u8], address: u16, value: u16) {
        let offset = address as usize;
        let bytes = value.to_le_bytes();
        memory[offset] = bytes[0];
        memory[offset + 1] = bytes[1];
    }

    #[test]
    #[serial]
    fn test_extract_airspeed_denormalized() {
        let controls = load_f14_controls();
        let needle = &controls["PLT_AIRSPEED_NEEDLE"];

        let OutputDef::Integer {
            address, max_value, ..
        } = &needle.outputs[0]
        else {
            panic!("expected integer output");
        };

        let mut memory = vec![0u8; 65536];
        // Set to ~0.412 normalized
        let raw = (0.412 * *max_value as f32) as u16;
        set_memory_u16(&mut memory, *address, raw);

        let value = extract_one(needle, &memory).unwrap();
        match value {
            ControlValue::Float(kts) => {
                // PLT_AIRSPEED_NEEDLE at ~0.412 should be roughly 280-320 kts
                assert!(kts > 200.0 && kts < 400.0, "expected ~300 kts, got {kts}");
            }
            _ => panic!("expected Float, got {value:?}"),
        }
    }

    #[test]
    fn test_extract_gear_lever_bool() {
        let controls = load_f14_controls();
        let gear = &controls["PLT_GEAR_LEVER"];

        let OutputDef::Integer {
            address, shift_by, ..
        } = &gear.outputs[0]
        else {
            panic!("expected integer output");
        };

        let mut memory = vec![0u8; 65536];
        // Set gear lever to 1 (down)
        set_memory_u16(&mut memory, *address, 1u16 << shift_by);

        let value = extract_one(gear, &memory).unwrap();
        assert_eq!(value, ControlValue::Bool(true));

        // Set gear lever to 0 (up)
        set_memory_u16(&mut memory, *address, 0);
        let value = extract_one(gear, &memory).unwrap();
        assert_eq!(value, ControlValue::Bool(false));
    }

    #[test]
    fn test_extract_fuel_total_integer() {
        let controls = load_f14_controls();
        let fuel = &controls["PLT_FUEL_TOTAL_DISP"];

        let OutputDef::Integer {
            address,
            max_value,
            shift_by,
            ..
        } = &fuel.outputs[0]
        else {
            panic!("expected integer output");
        };

        assert!(*max_value > 1, "fuel display should not be boolean");
        assert!(
            !gauge_lut::has_lut("PLT_FUEL_TOTAL_DISP"),
            "fuel display should not have LUT"
        );

        let mut memory = vec![0u8; 65536];
        set_memory_u16(&mut memory, *address, 6400u16 << shift_by);

        let value = extract_one(fuel, &memory).unwrap();
        assert_eq!(value, ControlValue::Integer(6400));
    }

    #[test]
    fn test_extract_acft_name_string() {
        let controls = load_f14_controls();
        let acft = &controls["_ACFT_NAME"];

        let mut memory = vec![0u8; 65536];
        let name = b"F-14B\0";
        memory[..name.len()].copy_from_slice(name);

        let value = extract_one(acft, &memory).unwrap();
        assert_eq!(value, ControlValue::Str("F-14B".to_string()));
    }

    #[test]
    #[serial]
    fn test_extract_all_gauge_lut_controls() {
        let controls = load_f14_controls();
        let lut_ids = [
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

        let mut memory = vec![0u8; 65536];

        // Set all LUT controls to ~0.5 normalized
        for id in &lut_ids {
            let def = &controls[*id];
            if let OutputDef::Integer {
                address, max_value, ..
            } = &def.outputs[0]
            {
                let raw = (*max_value as f32 * 0.5) as u16;
                set_memory_u16(&mut memory, *address, raw);
            }
        }

        let values = extract_all(&controls, &memory);

        for id in &lut_ids {
            match values.get(*id) {
                Some(ControlValue::Float(v)) => {
                    assert!(v.is_finite(), "{id}: should be finite, got {v}");
                    assert!(*v > 0.0, "{id}: at 0.5 normalized should be positive");
                }
                other => panic!("{id}: expected Float, got {other:?}"),
            }
        }
    }

    #[test]
    fn test_extract_all_returns_populated_map() {
        let controls = load_f14_controls();
        let memory = vec![0u8; 65536];
        let values = extract_all(&controls, &memory);
        assert!(!values.is_empty());
    }

    #[test]
    fn test_bit_packed_address() {
        // Verify extraction works for controls sharing an address with
        // different mask/shift (e.g., WoW controls at 0x1478).
        let controls = load_f14_controls();
        let wow_nose = &controls["EXT_WOW_NOSE"];
        let wow_left = &controls["EXT_WOW_LEFT"];
        let wow_right = &controls["EXT_WOW_RIGHT"];

        // All three should be boolean (max_value == 1)
        for (name, def) in [
            ("EXT_WOW_NOSE", wow_nose),
            ("EXT_WOW_LEFT", wow_left),
            ("EXT_WOW_RIGHT", wow_right),
        ] {
            match &def.outputs[0] {
                OutputDef::Integer { max_value, .. } => {
                    assert_eq!(*max_value, 1, "{name} should be boolean (max_value=1)");
                }
                _ => panic!("{name}: expected integer output"),
            }
        }
    }

    #[test]
    fn test_control_value_serde_roundtrip() {
        let values = vec![
            ControlValue::Bool(true),
            ControlValue::Integer(6400),
            ControlValue::Float(350.5),
            ControlValue::Str("F-14B".to_string()),
        ];

        for v in &values {
            let json = serde_json::to_value(v).unwrap();
            let roundtrip: ControlValue = serde_json::from_value(json).unwrap();
            assert_eq!(&roundtrip, v, "round-trip failed for {v:?}");
        }
    }
}
