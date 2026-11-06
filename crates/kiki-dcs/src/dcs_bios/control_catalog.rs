use std::collections::HashMap;

use kiki_core::control_catalog::{ControlCatalog, ControlValue};

use super::{ControlDef, OutputDef};

/// DCS-BIOS-backed implementation of the domain control catalog.
pub struct DcsControlCatalog {
    controls: HashMap<String, ControlDef>,
    metadata: Option<std::sync::Arc<kiki_core::cockpit_metadata::CockpitCatalog>>,
}

impl DcsControlCatalog {
    /// Creates a catalog from control definitions already loaded by the runtime.
    pub fn new(controls: HashMap<String, ControlDef>) -> Self {
        Self {
            controls,
            metadata: None,
        }
    }
}

impl DcsControlCatalog {
    /// Compose read-only metadata for the exact loaded aircraft definitions.
    pub fn for_aircraft(aircraft: &str, controls: HashMap<String, ControlDef>) -> Self {
        let metadata = super::cockpit_metadata::build(aircraft, &controls);
        Self { controls, metadata }
    }
}

impl ControlCatalog for DcsControlCatalog {
    fn cockpit_metadata(
        &self,
    ) -> Option<std::sync::Arc<kiki_core::cockpit_metadata::CockpitCatalog>> {
        self.metadata.clone()
    }

    fn contains(&self, id: &str) -> bool {
        self.controls.contains_key(id)
    }

    fn read_value(&self, id: &str, memory: &[u8]) -> Option<ControlValue> {
        let output = self.controls.get(id)?.outputs.first()?;

        match output {
            OutputDef::Integer {
                address,
                mask,
                shift_by,
                max_value,
            } => {
                let raw = read_word(*address, *mask, *shift_by, memory)?;
                if *max_value == 1 {
                    Some(ControlValue::Bool(raw != 0))
                } else {
                    Some(ControlValue::Integer(raw))
                }
            }
            OutputDef::Str {
                address,
                max_length,
            } => read_string(*address, *max_length, memory).map(ControlValue::String),
        }
    }
}

fn read_word(address: u16, mask: u16, shift: u8, memory: &[u8]) -> Option<u16> {
    let offset = usize::from(address);
    if offset + 2 > memory.len() {
        return None;
    }

    let raw = u16::from_le_bytes([memory[offset], memory[offset + 1]]);
    Some((raw & mask) >> shift)
}

fn read_string(address: u16, max_length: u16, memory: &[u8]) -> Option<String> {
    let length = usize::from(max_length);
    if length == 0 {
        return Some(String::new());
    }

    let start = usize::from(address);
    let end = start.checked_add(length)?;
    let bytes = memory.get(start..end)?;
    let nul = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    Some(String::from_utf8_lossy(&bytes[..nul]).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dcs_bios::load_aircraft_controls;
    use std::path::PathBuf;

    fn catalog(controls: Vec<ControlDef>) -> DcsControlCatalog {
        DcsControlCatalog::new(
            controls
                .into_iter()
                .map(|control| (control.identifier.clone(), control))
                .collect(),
        )
    }

    fn control(id: &str, outputs: Vec<OutputDef>) -> ControlDef {
        ControlDef {
            identifier: id.to_string(),
            category: String::new(),
            description: String::new(),
            outputs,
        }
    }

    #[test]
    fn loader_controls_decode_integer_and_string_values() {
        let base_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../third_party/dcs-bios/Scripts/DCS-BIOS/doc/json");
        let catalog = DcsControlCatalog::new(
            load_aircraft_controls("F-14B", &base_dir).expect("F-14B controls should load"),
        );
        let mut memory = vec![0; 64];
        memory[..6].copy_from_slice(b"F-14B\0");

        assert_eq!(
            catalog.read_value("_ACFT_NAME", &memory),
            Some(ControlValue::String("F-14B".to_string()))
        );

        let integer_id = "PLT_AIRSPEED_NEEDLE";
        let control = catalog
            .controls
            .get(integer_id)
            .expect("control should load");
        let OutputDef::Integer { address, .. } = control.outputs[0] else {
            panic!("PLT_AIRSPEED_NEEDLE should be an integer");
        };
        let needed = usize::from(address) + 2;
        let mut memory = vec![0; needed];
        memory[usize::from(address)..needed].copy_from_slice(&0x1234u16.to_le_bytes());
        assert_eq!(
            catalog.read_value(integer_id, &memory),
            Some(ControlValue::Integer(0x1234))
        );
    }

    #[test]
    fn decodes_first_output_with_dcs_bios_edge_rules() {
        let catalog = catalog(vec![
            control(
                "INT",
                vec![OutputDef::Integer {
                    address: 2,
                    mask: 0x00F0,
                    shift_by: 4,
                    max_value: 15,
                }],
            ),
            control(
                "BOOL",
                vec![OutputDef::Integer {
                    address: 4,
                    mask: 0x0003,
                    shift_by: 0,
                    max_value: 1,
                }],
            ),
            control(
                "TEXT",
                vec![
                    OutputDef::Str {
                        address: 6,
                        max_length: 4,
                    },
                    OutputDef::Integer {
                        address: 0,
                        mask: u16::MAX,
                        shift_by: 0,
                        max_value: u16::MAX,
                    },
                ],
            ),
            control(
                "EMPTY",
                vec![OutputDef::Str {
                    address: u16::MAX,
                    max_length: 0,
                }],
            ),
            control("INPUT_ONLY", vec![]),
        ]);
        let memory = [0, 0, 0xB0, 0x12, 2, 0, b'a', 0xFF, 0, b'z'];

        assert_eq!(
            catalog.read_value("INT", &memory),
            Some(ControlValue::Integer(11))
        );
        assert_eq!(
            catalog.read_value("BOOL", &memory),
            Some(ControlValue::Bool(true))
        );
        assert_eq!(
            catalog.read_value("TEXT", &memory),
            Some(ControlValue::String("a�".to_string()))
        );
        assert_eq!(
            catalog.read_value("EMPTY", &memory),
            Some(ControlValue::String(String::new()))
        );
        assert!(catalog.contains("INPUT_ONLY"));
        assert_eq!(catalog.read_value("INPUT_ONLY", &memory), None);
        assert_eq!(catalog.read_value("UNKNOWN", &memory), None);
        assert_eq!(catalog.read_value("INT", &memory[..3]), None);
    }
}
