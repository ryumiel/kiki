//! Cockpit indication transport types shared by ingestion and world state.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// One catalog output, with separate protocol, animation and indication domains.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReconstructedOutput {
    pub identifier: String,
    pub component_id: String,
    pub output_index: usize,
    pub output_spec: serde_json::Value,
    pub role: String,
    pub role_status: String,
    pub raw: Option<serde_json::Value>,
    pub export_fraction: Option<f64>,
    pub draw_argument: Option<f64>,
    pub argument_number: Option<u32>,
    pub reading: Option<f64>,
    /// Named display state, separate from numeric readings and protocol raw values.
    #[serde(default)]
    pub categorical_state: Option<String>,
    /// Adjacent painted marks, not a physical measurement confidence interval.
    #[serde(default)]
    pub reading_bracket: Option<[f64; 2]>,
    pub units: Option<String>,
    pub status: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GaugeSource {
    pub profile_fingerprint: String,
    pub expected_aircraft: String,
    pub expected_dcs_version: String,
    /// Declared source hashes from the inspected evidence profile.
    pub expected_sources: serde_json::Value,
    /// Actually loaded source fingerprints (non-security drift identities).
    pub observed_fingerprints: BTreeMap<String, String>,
    pub exporter_matches: bool,
    /// Shared aircraft version and argument bindings match. Individual output
    /// status/reason additionally checks its required geometry/artwork sources.
    pub aircraft_matches: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GaugeSnapshot {
    pub source: Option<GaugeSource>,
    pub outputs: Vec<ReconstructedOutput>,
    pub unavailable_reason: Option<String>,
}

impl Default for GaugeSnapshot {
    fn default() -> Self {
        Self {
            source: None,
            outputs: Vec::new(),
            unavailable_reason: Some("Gauge reconstruction is not configured".into()),
        }
    }
}

impl GaugeSnapshot {
    /// Preserve diagnostic raw values, but withdraw engineering readings.
    pub fn invalidate(&mut self, reason: &str) {
        self.unavailable_reason = Some(reason.into());
        for output in &mut self.outputs {
            output.reading = None;
            output.categorical_state = None;
            output.reading_bracket = None;
            output.status = "unavailable".into();
            output.reason = reason.into();
        }
    }
}
