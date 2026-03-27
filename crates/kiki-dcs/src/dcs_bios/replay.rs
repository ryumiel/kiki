use super::parser::DcsBiosParser;
use super::telemetry::F14Telemetry;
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
    messages: Vec<CapturedMessage>,
    current_index: usize,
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
            messages,
            current_index: 0,
        })
    }

    pub fn from_messages(messages: Vec<CapturedMessage>) -> Self {
        Self {
            parser: DcsBiosParser::new(),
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
        let telemetry = F14Telemetry::extract_from_memory(self.parser.memory());

        self.current_index += 1;

        Some(ReplayFrame {
            frame_index: self.current_index - 1,
            timing: msg.timing,
            update_count: updates.len(),
            telemetry,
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

    pub fn current_telemetry(&self) -> F14Telemetry {
        F14Telemetry::extract_from_memory(self.parser.memory())
    }
}

#[derive(Debug, Clone)]
pub struct ReplayFrame {
    pub frame_index: usize,
    pub timing: f64,
    pub update_count: usize,
    pub telemetry: F14Telemetry,
}

impl ReplayFrame {
    pub fn describe(&self) -> String {
        let t = &self.telemetry;
        let gear_ch = |down: bool| if down { "D" } else { "U" };
        let (nose, left, right) = t
            .gear
            .as_ref()
            .map(|g| {
                (
                    gear_ch(g.nose_down.into_inner()),
                    gear_ch(g.left_down.into_inner()),
                    gear_ch(g.right_down.into_inner()),
                )
            })
            .unwrap_or(("?", "?", "?"));
        format!(
            "Frame {} (t={:.3}s): WoW={:?}, Gear={}/{}/{}, AoA={}, IAS=N/A, Alt={:.0}ft, Fuel={}lbs",
            self.frame_index,
            self.timing,
            t.weight_on_wheels,
            nose,
            left,
            right,
            t.describe_aoa_status(),
            t.altitude_ft.unwrap_or(0.0),
            t.fuel_lbs.unwrap_or(0),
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

        let telemetry = harness.current_telemetry();
        println!("Telemetry after first frame: {:?}", telemetry);
    }
}
