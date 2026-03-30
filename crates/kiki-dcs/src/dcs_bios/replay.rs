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
        if self.current_index >= self.messages.len() {
            return None;
        }

        let msg = &self.messages[self.current_index];
        let bytes = hex::decode(&msg.data).ok()?;

        let updates = self.parser.parse_packet(&bytes);
        let bios_map = generic_extract::extract_all(&self.controls, self.parser.memory());

        self.current_index += 1;

        Some(ReplayFrame {
            frame_index: self.current_index - 1,
            timing: msg.timing,
            update_count: updates.len(),
            bios_map,
            raw_data: bytes,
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
