use std::collections::HashMap;
use std::path::Path;

use crate::dcs_bios::gauge_lut;
use crate::dcs_bios::generic_extract;
use crate::dcs_bios::json_loader;
use crate::dcs_bios::{ControlDef, ControlValue, DcsBiosParser, OutputDef};

pub struct IngestCoordinator {
    parser: DcsBiosParser,
    received_ranges: kiki_core::bios_receipts::BiosReceipts,
    updated_controls: Vec<String>,
    f14_observed_controls: Vec<(u16, usize, String)>,
    controls: HashMap<String, ControlDef>,
    reconstruction: Option<crate::dcs_bios::reconstruction::GaugeReconstructor>,
    reconstruction_error: String,
    aircraft_identity: Option<String>,
    source_paths: Option<(std::path::PathBuf, std::path::PathBuf)>,
    diagnostic: crate::dcs_bios::reconstruction::GaugeReconstructor,
}

impl IngestCoordinator {
    pub fn new(controls: HashMap<String, ControlDef>) -> Self {
        let diagnostic = crate::dcs_bios::reconstruction::GaugeReconstructor::diagnostic(&controls);
        let names = [
            "RIO_CAP_CATRGORY",
            "RIO_TID_SRC_ROLLER",
            "RIO_TID_MODE_NAV",
            "RIO_TID_MODE_DEST",
            "RIO_TID_READY_LIGHT_1",
            "RIO_TID_STBY_LIGHT_1",
            "PLT_STEER_MODE",
            "PLT_HUD_MODE",
            "PLT_TACAN_COMAND_PLT",
            "PLT_TACAN_COMAND_NFO",
            "PLT_TACAN_MODE",
            "PLT_TACAN_DIAL_TENS",
            "PLT_TACAN_DIAL_ONES",
            "PLT_TACAN_CHANNEL",
            "PLT_TACAN_GO",
            "PLT_GUN_RATE_HIGH",
            "PLT_GUN_RATE_LOW",
            "EXT_WOW_NOSE",
            "EXT_WOW_LEFT",
            "EXT_WOW_RIGHT",
            "RIO_TACAN_MODE",
            "RIO_TACAN_DIAL_TENS",
            "RIO_TACAN_DIAL_ONES",
            "RIO_TACAN_CHANNEL",
            "RIO_TACAN_GO",
            "RIO_RADAR_AZI_SCAN",
            "RIO_RADAR_ELE_BARS",
            "RIO_RADAR_AZI_CENTER",
            "RIO_RADAR_ELE_CENTER",
            "RIO_DDD_LIGHT_RWS_2",
            "RIO_DDD_LIGHT_TWS_AUTO_2",
            "RIO_DDD_LIGHT_TWS_MAN_2",
            "RIO_DDD_LIGHT_PSEARCH_2",
            "RIO_DDD_LIGHT_PDSEARCH_2",
            "RIO_DDD_LIGHT_PSTT_2",
            "RIO_DDD_LIGHT_PDSTT_2",
        ];
        let mut f14_observed_controls: Vec<_> = names
            .into_iter()
            .map(str::to_owned)
            .chain((1..=10).map(|index| format!("RIO_CAP_LIGHT_BTN{index}")))
            .chain(
                controls
                    .keys()
                    .filter(|name| {
                        name.starts_with("PLT_WARN_") || name.as_str() == "PLT_MASTER_CAUTION"
                    })
                    .filter(|name| {
                        matches!(
                            controls[*name].outputs.first(),
                            Some(OutputDef::Integer { max_value: 1, .. })
                        )
                    })
                    .cloned(),
            )
            .filter_map(|name| match controls.get(&name)?.outputs.first()? {
                OutputDef::Integer { address, .. } => Some((*address, 2, name)),
                OutputDef::Str {
                    address,
                    max_length,
                } => Some((*address, usize::from(*max_length), name)),
            })
            .collect();
        f14_observed_controls.sort_unstable();
        Self {
            diagnostic,
            received_ranges: Default::default(),
            updated_controls: Vec::new(),
            f14_observed_controls,
            aircraft_identity: None,
            source_paths: None,
            parser: DcsBiosParser::with_receipt_timeout(std::time::Duration::from_secs(
                kiki_core::world_model_types::SOURCE_STALE_AFTER_SECS,
            )),
            controls,
            reconstruction: None,
            reconstruction_error: "DCS installation/source paths are not configured".into(),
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

    /// Configure once at startup from the same active BIOS tree as the parser catalog.
    pub fn configure_reconstruction(&mut self, bios_root: &Path, dcs_root: &Path) {
        self.source_paths = Some((bios_root.to_owned(), dcs_root.to_owned()));
        match crate::dcs_bios::reconstruction::GaugeReconstructor::load(bios_root, dcs_root) {
            Ok(value) => self.reconstruction = Some(value),
            Err(error) => {
                self.reconstruction = None;
                self.reconstruction_error = error.to_string();
                log::warn!("Gauge reconstruction unavailable: {error}");
            }
        }
    }

    pub fn reconstructed_gauges(&self) -> kiki_core::gauges::GaugeSnapshot {
        match &self.reconstruction {
            Some(reconstruction) => reconstruction.snapshot(&self.parser),
            None => {
                let mut snapshot = self.diagnostic.snapshot(&self.parser);
                snapshot.invalidate(&self.reconstruction_error);
                snapshot
            }
        }
    }

    pub fn process_dcs_bios_packet(&mut self, data: &[u8]) -> usize {
        self.updated_controls.clear();
        let updates = self.parser.parse_packet(data);
        let mut first = 0;
        if let Some(ControlValue::Str(identity)) = self.observed_control_value("_ACFT_NAME") {
            if self
                .aircraft_identity
                .as_ref()
                .is_some_and(|previous| previous != &identity)
            {
                // Never combine a new airframe identity with the old cockpit's receipts.
                let identity_range = self
                    .controls
                    .get("_ACFT_NAME")
                    .and_then(|control| control.outputs.first())
                    .and_then(|output| match output {
                        OutputDef::Str {
                            address,
                            max_length,
                        } => Some((
                            usize::from(*address),
                            usize::from(*address) + usize::from(*max_length),
                        )),
                        _ => None,
                    });
                let start = identity_range.and_then(|(low, high)| {
                    updates.iter().position(|update| {
                        usize::from(update.address) < high
                            && usize::from(update.address) + update.data.len() > low
                    })
                });
                first = start.unwrap_or(updates.len());
                self.parser.retain_completed_updates(&updates[first..]);
                self.received_ranges = Default::default();
            }
            self.aircraft_identity = Some(identity);
        }
        let mut completed = 0;
        for update in updates[first..]
            .iter()
            .filter(|update| update.valid_receipt)
        {
            // The parser only emits nonempty records wholly inside the 16-bit image.
            let last_address = (usize::from(update.address) + update.data.len() - 1) as u16;
            self.received_ranges.record(update.address, last_address);
            for (address, length, name) in &self.f14_observed_controls {
                if *address >= update.address
                    && usize::from(*address) + length
                        <= usize::from(update.address) + update.data.len()
                {
                    self.updated_controls.push(name.clone());
                }
            }
            completed += 1;
        }
        completed
    }

    pub fn bios_receipts(&self) -> kiki_core::bios_receipts::BiosReceipts {
        self.received_ranges.clone()
    }

    /// Controls whose full integer output arrived in completed records in the last packet.
    pub fn last_updated_controls(&self) -> Vec<String> {
        self.updated_controls.clone()
    }

    /// Raw packed F-14 display controls are private classifier evidence, not
    /// physical readings in the legacy gauge projection.
    pub fn last_updated_f14_values(&self) -> HashMap<String, ControlValue> {
        self.updated_controls
            .iter()
            .filter_map(|name| {
                if matches!(
                    self.controls.get(name)?.outputs.first()?,
                    OutputDef::Str { .. }
                ) {
                    return self
                        .observed_control_value(name)
                        .map(|value| (name.clone(), value));
                }
                let OutputDef::Integer {
                    address,
                    mask,
                    shift_by,
                    max_value,
                } = self.controls.get(name)?.outputs.first()?
                else {
                    return None;
                };
                if *shift_by >= 16 || !self.parser.has_observed_bytes(*address, 2) {
                    return None;
                }
                let offset = usize::from(*address);
                let memory = self.parser.memory();
                let raw = u16::from_le_bytes([*memory.get(offset)?, *memory.get(offset + 1)?]);
                let value = (raw & mask) >> shift_by;
                (value <= *max_value).then(|| (name.clone(), ControlValue::Integer(value)))
            })
            .collect()
    }

    /// Start a fresh local UDP stream. Bytes from the previous socket cannot
    /// supply a sync marker, header or prefix on the replacement receiver.
    pub fn restart_receiver(&mut self) {
        self.parser.restart_receiver();
        self.invalidate_receipts();
    }

    pub fn invalidate_receipts(&mut self) {
        self.received_ranges = Default::default();
        self.expire_projection();
    }

    pub fn expire_projection(&mut self) {
        self.parser.invalidate_receipts();
        // A simulator/export restart may also replace sources. Never carry cached
        // match flags across reconnect without rereading the pinned sources.
        if let Some((bios, dcs)) = self.source_paths.clone() {
            self.configure_reconstruction(&bios, &dcs);
        }
    }

    /// Extract received BIOS values; uninitialized or invalidated outputs are absent.
    pub fn extract_bios_map(&self) -> HashMap<String, ControlValue> {
        self.controls
            .keys()
            .filter_map(|id| {
                self.observed_control_value(id)
                    .map(|value| (id.clone(), value))
            })
            .collect()
    }

    /// Extract an output only when its source bytes have been received in a
    /// completed DCS-BIOS update since the parser's most recent memory reset
    /// or receipt invalidation.
    pub fn observed_control_value(&self, id: &str) -> Option<ControlValue> {
        let control = self.controls.get(id)?;
        let output = control.outputs.first()?;
        let (address, length) = match output {
            OutputDef::Integer { address, .. } => (*address, 2),
            OutputDef::Str {
                address,
                max_length,
            } => (*address, *max_length as usize),
        };

        if !self.parser.has_observed_bytes(address, length) {
            return None;
        }

        generic_extract::extract_one(control, self.parser.memory())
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

    fn packet(address: u16, data: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0x55; 4];
        bytes.extend(address.to_le_bytes());
        bytes.extend((data.len() as u16).to_le_bytes());
        bytes.extend(data);
        bytes
    }

    #[test]
    fn unavailable_reconstruction_keeps_catalog_raw_and_expires_receipts() {
        let id = "PLT_HYD_PRESS_COMB";
        let mut ingest = IngestCoordinator::new(HashMap::from([(
            id.into(),
            ControlDef {
                identifier: id.into(),
                category: "test".into(),
                description: "test".into(),
                outputs: vec![OutputDef::Integer {
                    address: 0x1000,
                    mask: 65535,
                    shift_by: 0,
                    max_value: 65535,
                }],
            },
        )]));
        ingest.process_dcs_bios_packet(&packet(0x1000, &32768u16.to_le_bytes()));
        let batch = ingest.reconstructed_gauges();
        let gauge = batch.outputs.iter().find(|g| g.identifier == id).unwrap();
        assert_eq!(gauge.raw, Some(32768.into()));
        assert!(gauge.reading.is_none());
        assert!(batch.unavailable_reason.is_some());
        assert!(!ingest.extract_bios_map().contains_key(id));
        ingest.invalidate_receipts();
        assert!(ingest
            .reconstructed_gauges()
            .outputs
            .iter()
            .all(|g| g.raw.is_none() && g.reading.is_none()));
    }

    #[test]
    fn changed_aircraft_cannot_reuse_previous_cockpit_receipts() {
        let mut controls = HashMap::from([(
            "_ACFT_NAME".into(),
            ControlDef {
                identifier: "_ACFT_NAME".into(),
                category: "test".into(),
                description: "test".into(),
                outputs: vec![OutputDef::Str {
                    address: 0,
                    max_length: 8,
                }],
            },
        )]);
        controls.insert("SWITCH".into(), bool_control("SWITCH", 0x1000));
        let mut ingest = IngestCoordinator::new(controls);
        ingest.process_dcs_bios_packet(&packet(0, b"F-14B\0\0\0"));
        ingest.process_dcs_bios_packet(&packet(0x1000, &[1, 0]));
        assert!(ingest.observed_control_value("SWITCH").is_some());
        ingest.process_dcs_bios_packet(&packet(0, b"F-18C\0\0\0"));
        assert!(ingest.observed_control_value("SWITCH").is_none());
        ingest.process_dcs_bios_packet(&packet(0, b"F-14B\0\0\0"));
        assert!(ingest.observed_control_value("SWITCH").is_none());
    }

    fn dcs_bios_json_dir() -> std::path::PathBuf {
        std::env::current_dir()
            .expect("test package directory")
            .join("../../third_party/dcs-bios/Scripts/DCS-BIOS/doc/json")
    }

    fn test_controls() -> HashMap<String, ControlDef> {
        json_loader::load_aircraft_controls("F-14B", &dcs_bios_json_dir()).unwrap()
    }

    #[test]
    fn scan_controls_require_complete_records() {
        let controls = test_controls();
        for name in [
            "RIO_RADAR_AZI_SCAN",
            "RIO_RADAR_ELE_BARS",
            "RIO_RADAR_AZI_CENTER",
            "RIO_RADAR_ELE_CENTER",
        ] {
            let OutputDef::Integer {
                address, shift_by, ..
            } = controls[name].outputs[0]
            else {
                panic!("{name}")
            };
            let mut ingest = IngestCoordinator::new(controls.clone());
            let frame = packet(address, &(2u16 << shift_by).to_le_bytes());
            ingest.process_dcs_bios_packet(&frame[..frame.len() - 1]);
            assert!(!ingest.last_updated_f14_values().contains_key(name));
            ingest.process_dcs_bios_packet(&frame[frame.len() - 1..]);
            assert_eq!(
                ingest.last_updated_f14_values().get(name),
                Some(&ControlValue::Integer(2)),
                "{name}"
            );
        }
    }

    #[test]
    fn categorical_source_roller_uses_completed_raw_receipt_without_legacy_projection() {
        let controls = test_controls();
        let OutputDef::Integer { address, .. } = controls["RIO_TID_SRC_ROLLER"].outputs[0] else {
            panic!("roller must be integer")
        };
        let mut ingest = IngestCoordinator::new(controls);
        let frame = packet(address, &16383u16.to_le_bytes());
        ingest.process_dcs_bios_packet(&frame[..frame.len() - 1]);
        assert!(ingest.last_updated_f14_values().is_empty());
        ingest.process_dcs_bios_packet(&frame[frame.len() - 1..]);
        assert_eq!(
            ingest.last_updated_f14_values().get("RIO_TID_SRC_ROLLER"),
            Some(&ControlValue::Integer(16383))
        );
        assert!(!ingest.extract_bios_map().contains_key("RIO_TID_SRC_ROLLER"));
        ingest.process_dcs_bios_packet(&packet(0x100, &[0, 0]));
        assert!(ingest.last_updated_f14_values().is_empty());
    }

    #[test]
    fn warning_lamps_are_tracked_only_after_complete_receipts() {
        let controls = test_controls();
        for name in [
            "PLT_WARN_LFUELLOW",
            "PLT_WARN_HYDPRESS",
            "PLT_MASTER_CAUTION",
        ] {
            let OutputDef::Integer {
                address,
                shift_by,
                max_value: 1,
                ..
            } = controls[name].outputs[0]
            else {
                panic!("{name} must be a boolean output")
            };
            let mut ingest = IngestCoordinator::new(controls.clone());
            let active = 1_u16 << shift_by;
            let frame = packet(address, &active.to_le_bytes());
            ingest.process_dcs_bios_packet(&frame[..frame.len() - 1]);
            assert!(!ingest
                .last_updated_controls()
                .iter()
                .any(|item| item == name));
            assert!(!ingest.last_updated_f14_values().contains_key(name));
            ingest.process_dcs_bios_packet(&frame[frame.len() - 1..]);
            assert!(ingest
                .last_updated_controls()
                .iter()
                .any(|item| item == name));
            assert_eq!(
                ingest.last_updated_f14_values().get(name),
                Some(&ControlValue::Integer(1))
            );
            ingest.process_dcs_bios_packet(&packet(address, &[0, 0]));
            assert_eq!(
                ingest.last_updated_f14_values().get(name),
                Some(&ControlValue::Integer(0))
            );
            ingest.restart_receiver();
            assert!(ingest.last_updated_f14_values().is_empty());
        }
    }

    #[test]
    fn wheel_contact_fields_require_complete_bios_receipts() {
        let controls = test_controls();
        for name in ["EXT_WOW_NOSE", "EXT_WOW_LEFT", "EXT_WOW_RIGHT"] {
            let OutputDef::Integer {
                address,
                shift_by,
                max_value: 1,
                ..
            } = controls[name].outputs[0]
            else {
                panic!("{name} must be a boolean output")
            };
            let mut ingest = IngestCoordinator::new(controls.clone());
            let frame = packet(address, &(1_u16 << shift_by).to_le_bytes());
            ingest.process_dcs_bios_packet(&frame[..frame.len() - 1]);
            assert!(!ingest.last_updated_f14_values().contains_key(name));
            ingest.process_dcs_bios_packet(&frame[frame.len() - 1..]);
            assert_eq!(
                ingest.last_updated_f14_values().get(name),
                Some(&ControlValue::Integer(1))
            );
            ingest.process_dcs_bios_packet(&packet(address, &[0, 0]));
            assert_eq!(
                ingest.last_updated_f14_values().get(name),
                Some(&ControlValue::Integer(0))
            );
        }
    }

    #[test]
    fn navigation_receipts_include_string_steering_and_raw_ins_selectors() {
        let controls = test_controls();
        let OutputDef::Str { address: steer, .. } = controls["PLT_STEER_MODE"].outputs[0] else {
            panic!("steering indication must be a string")
        };
        let OutputDef::Integer { address: ins, .. } = controls["RIO_TID_MODE_NAV"].outputs[0]
        else {
            panic!("INS selector must be an integer")
        };
        let mut ingest = IngestCoordinator::new(controls);
        ingest.process_dcs_bios_packet(&packet(steer, b"2\0"));
        assert_eq!(
            ingest.last_updated_f14_values().get("PLT_STEER_MODE"),
            Some(&ControlValue::Str("2".into()))
        );
        ingest.process_dcs_bios_packet(&packet(ins, &[0, 0]));
        assert!(ingest
            .last_updated_f14_values()
            .contains_key("RIO_TID_MODE_NAV"));
        assert!(!ingest
            .last_updated_f14_values()
            .contains_key("PLT_STEER_MODE"));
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
        assert!(
            bios_map.is_empty(),
            "unreceived memory is not cockpit state"
        );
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

    fn bool_control(id: &str, address: u16) -> ControlDef {
        ControlDef {
            identifier: id.to_string(),
            category: "test".to_string(),
            description: "test control".to_string(),
            outputs: vec![crate::dcs_bios::OutputDef::Integer {
                address,
                mask: 1,
                shift_by: 0,
                max_value: 1,
            }],
        }
    }

    #[test]
    fn observed_control_value_requires_complete_received_output_bytes() {
        let mut controls = HashMap::new();
        controls.insert("GEAR_LAMP".to_string(), bool_control("GEAR_LAMP", 0x1200));
        let mut ingest = IngestCoordinator::new(controls);

        ingest.process_dcs_bios_packet(&[0x55, 0x55, 0x55, 0x55, 0x00, 0x12, 0x02, 0x00, 0x01]);
        assert_eq!(ingest.observed_control_value("GEAR_LAMP"), None);

        ingest.process_dcs_bios_packet(&[0x00]);
        assert_eq!(
            ingest.observed_control_value("GEAR_LAMP"),
            Some(ControlValue::Bool(true))
        );
    }

    #[test]
    fn observed_control_value_rejects_unknown_and_unobserved_controls() {
        let mut controls = HashMap::new();
        controls.insert("GEAR_LAMP".to_string(), bool_control("GEAR_LAMP", 0x1200));
        controls.insert(
            "NO_OUTPUT".to_string(),
            ControlDef {
                identifier: "NO_OUTPUT".to_string(),
                category: "test".to_string(),
                description: "test control".to_string(),
                outputs: Vec::new(),
            },
        );
        let ingest = IngestCoordinator::new(controls);

        assert_eq!(ingest.observed_control_value("UNKNOWN"), None);
        assert_eq!(ingest.observed_control_value("NO_OUTPUT"), None);
        assert_eq!(ingest.observed_control_value("GEAR_LAMP"), None);
    }

    #[test]
    fn invalidating_receipts_preserves_raw_memory_but_hides_published_values() {
        let mut controls = HashMap::new();
        controls.insert("GEAR_LAMP".to_string(), bool_control("GEAR_LAMP", 0x1200));
        let mut ingest = IngestCoordinator::new(controls);

        ingest
            .process_dcs_bios_packet(&[0x55, 0x55, 0x55, 0x55, 0x00, 0x12, 0x02, 0x00, 0x01, 0x00]);
        assert_eq!(
            ingest.observed_control_value("GEAR_LAMP"),
            Some(ControlValue::Bool(true))
        );

        ingest.invalidate_receipts();

        assert!(ingest.extract_bios_map().is_empty());
        assert_eq!(ingest.parser_memory()[0x1200], 1);
        assert_eq!(ingest.observed_control_value("GEAR_LAMP"), None);
    }
}
