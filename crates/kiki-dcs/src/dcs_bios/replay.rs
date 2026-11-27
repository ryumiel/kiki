use std::collections::HashMap;

use super::generic_extract;
use super::json_loader::{self, ControlDef};
use super::parser::DcsBiosParser;
use crate::dcs_bios::ControlValue;
use crate::error::DcsError;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

use log::{debug, info};

#[derive(Debug, Deserialize, Serialize)]
pub struct CapturedMessage {
    pub timing: f64,
    pub data: String,
}

pub struct ReplayHarness {
    parser: DcsBiosParser,
    controls: HashMap<String, ControlDef>,
    messages: Vec<CapturedMessage>,
    current_index: usize,
}

pub(super) struct ReplayPacket {
    pub(super) frame_index: usize,
    pub(super) timing: f64,
    update_count: usize,
    raw_data: Vec<u8>,
}

fn dcs_bios_json_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../third_party/dcs-bios/Scripts/DCS-BIOS/doc/json")
}

fn load_default_controls() -> HashMap<String, ControlDef> {
    json_loader::load_aircraft_controls("F-14B", &dcs_bios_json_dir()).unwrap_or_default()
}

impl ReplayHarness {
    pub fn from_json_file<P: AsRef<Path>>(path: P) -> Result<Self, DcsError> {
        let path = path.as_ref();
        let content = fs::read_to_string(path).map_err(|source| DcsError::ReplayIo {
            path: path.to_path_buf(),
            source,
        })?;
        let messages: Vec<CapturedMessage> =
            serde_json::from_str(&content).map_err(|source| DcsError::ReplayParse {
                path: path.to_path_buf(),
                source,
            })?;

        Ok(Self {
            parser: DcsBiosParser::new(),
            controls: load_default_controls(),
            messages,
            current_index: 0,
        })
    }

    pub fn from_json_file_with_controls<P: AsRef<Path>>(
        path: P,
        controls: HashMap<String, ControlDef>,
    ) -> Result<Self, DcsError> {
        let path = path.as_ref();
        let content = fs::read_to_string(path).map_err(|source| DcsError::ReplayIo {
            path: path.to_path_buf(),
            source,
        })?;
        let messages: Vec<CapturedMessage> =
            serde_json::from_str(&content).map_err(|source| DcsError::ReplayParse {
                path: path.to_path_buf(),
                source,
            })?;

        Ok(Self {
            parser: DcsBiosParser::new(),
            controls,
            messages,
            current_index: 0,
        })
    }

    pub fn from_messages(messages: Vec<CapturedMessage>) -> Self {
        Self {
            parser: DcsBiosParser::new(),
            controls: load_default_controls(),
            messages,
            current_index: 0,
        }
    }

    pub fn message_count(&self) -> usize {
        self.messages.len()
    }

    pub fn current_index(&self) -> usize {
        self.current_index
    }

    pub fn step(&mut self) -> Option<ReplayFrame> {
        let packet = self.advance()?;
        Some(ReplayFrame {
            frame_index: packet.frame_index,
            timing: packet.timing,
            update_count: packet.update_count,
            bios_map: self.current_bios_map(),
            raw_data: packet.raw_data,
        })
    }

    /// Apply the next packet without extracting a snapshot of the current controls.
    pub(super) fn advance(&mut self) -> Option<ReplayPacket> {
        let frame_index = self.current_index;
        let msg = self.messages.get(frame_index)?;
        let raw_data = hex::decode(&msg.data).ok()?;
        let update_count = self.parser.parse_packet(&raw_data).len();
        self.current_index += 1;
        Some(ReplayPacket {
            frame_index,
            timing: msg.timing,
            update_count,
            raw_data,
        })
    }

    pub fn step_n(&mut self, n: usize) -> Vec<ReplayFrame> {
        (0..n).filter_map(|_| self.step()).collect()
    }

    pub fn step_all(&mut self) -> Vec<ReplayFrame> {
        let remaining = self.messages.len() - self.current_index;
        self.step_n(remaining)
    }

    pub fn reset(&mut self) {
        self.parser = DcsBiosParser::new();
        self.current_index = 0;
    }

    pub fn current_bios_map(&self) -> HashMap<String, ControlValue> {
        generic_extract::extract_all(&self.controls, self.parser.memory())
    }
}

#[derive(Debug, Clone)]
pub struct ReplayFrame {
    pub frame_index: usize,
    pub timing: f64,
    pub update_count: usize,
    pub bios_map: HashMap<String, ControlValue>,
    pub raw_data: Vec<u8>,
}

impl ReplayFrame {
    pub fn describe(&self) -> String {
        let bios = &self.bios_map;

        let gear_ch = |key: &str| match bios.get(key) {
            Some(ControlValue::Bool(true)) => "D",
            Some(ControlValue::Bool(false)) => "U",
            _ => "?",
        };
        let nose = gear_ch("PLT_GEAR_NOSE_IND_L");
        let left = gear_ch("PLT_GEAR_L_IND_L");
        let right = gear_ch("PLT_GEAR_R_IND_L");

        let wow = match (
            bios.get("EXT_WOW_NOSE"),
            bios.get("EXT_WOW_LEFT"),
            bios.get("EXT_WOW_RIGHT"),
        ) {
            (
                Some(ControlValue::Bool(n)),
                Some(ControlValue::Bool(l)),
                Some(ControlValue::Bool(r)),
            ) => Some(*n || *l || *r),
            _ => None,
        };

        let fuel = match bios.get("PLT_FUEL_TOTAL_DISP") {
            Some(ControlValue::Integer(v)) => *v,
            _ => 0,
        };

        format!(
            "Frame {} (t={:.3}s): WoW={:?}, Gear={}/{}/{}, Fuel={}lbs",
            self.frame_index, self.timing, wow, nose, left, right, fuel,
        )
    }
}

pub fn run_replay_test<P: AsRef<Path>>(path: P) -> Result<(), DcsError> {
    let mut harness = ReplayHarness::from_json_file(path)?;

    info!("Loaded {} messages", harness.message_count());

    let first = harness.step().ok_or(DcsError::ReplayEmpty)?;
    debug!("Initial: {}", first.describe());

    let frames = harness.step_n(9);
    for frame in frames {
        debug!("{}", frame.describe());
    }

    let remaining = harness.step_all();
    if let Some(last) = remaining.last() {
        debug!("Final: {}", last.describe());
    }

    info!("Replay complete: {} total frames", harness.message_count());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deferred_snapshot_retains_updates_from_earlier_packets() {
        let control = ControlDef {
            identifier: "FIXTURE".into(),
            category: String::new(),
            description: String::new(),
            outputs: vec![json_loader::OutputDef::Integer {
                address: 0x1200,
                mask: 0xffff,
                shift_by: 0,
                max_value: u16::MAX,
            }],
        };
        let mut harness = ReplayHarness {
            parser: DcsBiosParser::new(),
            controls: HashMap::from([(control.identifier.clone(), control)]),
            messages: vec![
                CapturedMessage {
                    timing: 0.25,
                    data: "55555555001202000700".into(),
                },
                CapturedMessage {
                    timing: 0.5,
                    data: "55555555021202000900".into(),
                },
            ],
            current_index: 0,
        };

        let first = harness.advance().unwrap();
        assert_eq!((first.frame_index, first.timing), (0, 0.25));
        let frame = harness.step().unwrap();
        assert_eq!((frame.frame_index, frame.timing), (1, 0.5));
        assert_eq!(frame.update_count, 1);
        assert_eq!(
            frame.raw_data,
            [0x55, 0x55, 0x55, 0x55, 2, 0x12, 2, 0, 9, 0]
        );
        assert!(matches!(
            frame.bios_map.get("FIXTURE"),
            Some(ControlValue::Integer(7))
        ));
        assert!(harness.advance().is_none());
    }

    #[test]
    fn test_replay_from_captured_data() {
        let test_path = "D:/workspace/kiki/test-data/dcs-bios/dcsbios_data.json";
        if !Path::new(test_path).exists() {
            println!("Skipping test: {} not found", test_path);
            return;
        }

        let mut harness = ReplayHarness::from_json_file(test_path).unwrap();
        assert!(harness.message_count() > 0);

        let frame = harness.step().unwrap();
        assert!(frame.update_count > 0);

        let bios_map = harness.current_bios_map();
        println!("BIOS map after first frame: {} entries", bios_map.len());
    }
}
