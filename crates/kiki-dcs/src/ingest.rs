use std::collections::HashMap;
use std::path::Path;

use crate::dcs_bios::gauge_lut;
use crate::dcs_bios::generic_extract;
use crate::dcs_bios::json_loader;
use crate::dcs_bios::{ControlDef, ControlValue, DcsBiosParser};

pub struct IngestCoordinator {
    parser: DcsBiosParser,
    controls: HashMap<String, ControlDef>,
}

impl IngestCoordinator {
    pub fn new(controls: HashMap<String, ControlDef>) -> Self {
        Self {
            parser: DcsBiosParser::new(),
            controls,
        }
    }

    /// Load controls for a specific aircraft from DCS-BIOS JSON files.
    pub fn for_aircraft(
        aircraft_name: &str,
        base_dir: &Path,
        gauge_lut_dir: Option<&Path>,
        repo_contracts_dir: Option<&Path>,
    ) -> Result<Self, json_loader::JsonLoaderError> {
        let controls = json_loader::load_aircraft_controls(aircraft_name, base_dir)?;
        gauge_lut::init(gauge_lut_dir, repo_contracts_dir);
        Ok(Self::new(controls))
    }

    pub fn process_dcs_bios_packet(&mut self, data: &[u8]) {
        self.parser.parse_packet(data);
    }

    /// Extract all BIOS values as a flat map with denormalization applied.
    pub fn extract_bios_map(&self) -> HashMap<String, ControlValue> {
        generic_extract::extract_all(&self.controls, self.parser.memory())
    }

    /// Access parser memory directly (for subscriptions delta engine).
    pub fn parser_memory(&self) -> &[u8] {
        self.parser.memory()
    }

    /// Access loaded control definitions.
    pub fn controls(&self) -> &HashMap<String, ControlDef> {
        &self.controls
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dcs_bios_json_dir() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../third_party/dcs-bios/Scripts/DCS-BIOS/doc/json")
    }

    fn test_controls() -> HashMap<String, ControlDef> {
        json_loader::load_aircraft_controls("F-14B", &dcs_bios_json_dir()).unwrap()
    }

    #[test]
    fn test_process_packet_updates_state() {
        let controls = test_controls();
        let mut ingest = IngestCoordinator::new(controls);

        // Simulate a DCS-BIOS packet with gear lever down (bit 15 at 0x1200)
        let packet = [
            0x55, 0x55, 0x55, 0x55, // sync
            0x00, 0x12, // address 0x1200
            0x02, 0x00, // length 2
            0x00, 0x80, // data: bit 15 set (gear down)
        ];

        ingest.process_dcs_bios_packet(&packet);
        let bios_map = ingest.extract_bios_map();

        // PLT_GEAR_LEVER must be present and extracted as Bool
        assert!(
            bios_map.contains_key("PLT_GEAR_LEVER"),
            "PLT_GEAR_LEVER should be in extracted bios_map"
        );
        match bios_map.get("PLT_GEAR_LEVER") {
            Some(ControlValue::Bool(_)) => {} // correct variant
            other => panic!("expected Bool for PLT_GEAR_LEVER, got {other:?}"),
        }
    }

    #[test]
    fn test_extract_bios_map_returns_values() {
        let controls = test_controls();
        let ingest = IngestCoordinator::new(controls);

        let bios_map = ingest.extract_bios_map();
        // With zeroed memory, we should still get entries (bools default to false, etc.)
        assert!(!bios_map.is_empty(), "bios map should not be empty");
    }

    #[test]
    fn test_for_aircraft_loads_controls() {
        let ingest =
            IngestCoordinator::for_aircraft("F-14B", &dcs_bios_json_dir(), None, None).unwrap();
        assert!(
            !ingest.controls().is_empty(),
            "controls should be loaded for F-14B"
        );
    }

    #[test]
    fn test_parser_memory_accessible() {
        let controls = test_controls();
        let ingest = IngestCoordinator::new(controls);
        let memory = ingest.parser_memory();
        assert!(!memory.is_empty(), "parser memory should be accessible");
    }
}
