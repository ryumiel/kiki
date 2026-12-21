//! Source-bound cockpit reconstruction. Animation coordinates are not readings.
//!
//! The profile retains unsupported channels so diagnostics explain missing
//! readings. Supported curves describe cockpit indications,
//! not independent flight telemetry or calibrated sensor accuracy.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use super::{generic_extract, json_loader, ControlDef, ControlValue, DcsBiosParser};

mod airspeed;
mod compass;
mod controls;
mod counters;
mod flags;
mod references;
mod rotation;
mod settings;
mod standby_pitch;
mod supplementary;

const PROFILE: &str = include_str!("../../../../contracts/aircraft/f-14/gauge-reconstruction.json");
#[cfg(test)]
const EVIDENCE: &str = include_str!("../../../../docs/knowledge/f14-gauge-evidence.json");

/// Legacy flat values have no validity/provenance carrier. Profile-controlled
/// non-boolean readings belong in the guarded API, which retains raw outputs.
/// Control enums retain their established decoded integer API; their reviewed
/// position names and source qualification are additionally exposed here.
pub(crate) fn requires_reconstruction(identifier: &str) -> bool {
    static PROFILE_DATA: OnceLock<Profile> = OnceLock::new();
    PROFILE_DATA
        .get_or_init(|| serde_json::from_str(PROFILE).expect("embedded reconstruction profile"))
        .channels
        .get(identifier)
        .is_some_and(|channel| {
            !matches!(
                channel.method.as_str(),
                "control" | "channel" | "radio_preset" | "setting"
            )
        })
}

#[derive(Debug, thiserror::Error)]
pub enum ReconstructionError {
    #[error("could not read reconstruction source {path}: {source}")]
    Io {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
    #[error("invalid reconstruction JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("could not load aircraft controls: {0}")]
    Catalog(#[from] json_loader::JsonLoaderError),
    #[error("invalid reconstruction profile: {0}")]
    Profile(String),
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(try_from = "ProfileDocument")]
struct Profile {
    aircraft: String,
    dcs_version: String,
    channels: BTreeMap<String, Channel>,
    sources: BTreeMap<String, SourceEvidence>,
}

/// On-disk runtime configuration. Investigation records are test-only evidence.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfileDocument {
    version: u32,
    aircraft: String,
    dcs_version: String,
    qualifications: BTreeMap<String, String>,
    channels: BTreeMap<String, Channel>,
    sources: BTreeMap<String, SourceEvidence>,
}

impl TryFrom<ProfileDocument> for Profile {
    type Error = String;

    fn try_from(mut document: ProfileDocument) -> Result<Self, Self::Error> {
        if document.version != 2 {
            return Err("unsupported reconstruction profile version".into());
        }
        for (id, channel) in &mut document.channels {
            channel.reason = document
                .qualifications
                .get(&channel.qualification_id)
                .filter(|text| !text.trim().is_empty())
                .ok_or_else(|| {
                    format!(
                        "{id}: missing or empty qualification {}",
                        channel.qualification_id
                    )
                })?
                .clone();
        }
        Ok(Self {
            aircraft: document.aircraft,
            dcs_version: document.dcs_version,
            channels: document.channels,
            sources: document.sources,
        })
    }
}

#[derive(Debug, Deserialize, Serialize)]
struct SourceEvidence {
    #[serde(default)]
    normalized_fnv1a64: Option<u64>,
    #[serde(default)]
    dcs_relative_path: Option<String>,
    #[serde(default)]
    binary_fnv1a64: Option<u64>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Channel {
    component_id: String,
    role: String,
    role_status: String,
    /// Only assets whose geometry or artwork establishes this channel's interpretation.
    required_sources: Vec<String>,
    method: String,
    units: Option<String>,
    #[serde(skip_serializing)]
    qualification_id: String,
    #[serde(skip_deserializing)]
    reason: String,
    argument: Option<u32>,
    limits: Option<[f64; 2]>,
    outputs: Vec<serde_json::Value>,
    #[serde(default)]
    curve: Option<IndicationCurve>,
    #[serde(default)]
    empirical_evidence: Option<EmpiricalEvidence>,
}

#[derive(Debug, Deserialize, Serialize)]
struct EmpiricalEvidence {
    /// Raw counts covered by calibration; the curve may extend beyond them.
    raw_domain: [f64; 2],
}

#[derive(Debug, Deserialize, Serialize)]
struct IndicationCurve {
    /// Draw-argument coordinates, deliberately not export fractions.
    points: Vec<[f64; 2]>,
    #[serde(default)]
    wrap: Option<f64>,
    #[serde(default)]
    gates: Vec<RawGate>,
    #[serde(default)]
    add_argument: Option<ArgumentTerm>,
}

#[derive(Debug, Deserialize, Serialize)]
struct RawGate {
    identifier: String,
    equals: u64,
}

#[derive(Debug, Deserialize, Serialize)]
struct ArgumentTerm {
    identifier: String,
    multiplier: f64,
}

impl Profile {
    fn validate(&self) -> Result<(), ReconstructionError> {
        for (id, channel) in &self.channels {
            let invalid = |message: &str| ReconstructionError::Profile(format!("{id}: {message}"));
            for source_id in &channel.required_sources {
                if self.sources.get(source_id).is_none_or(|source| {
                    source.dcs_relative_path.is_none() || source.binary_fnv1a64.is_none()
                }) {
                    return Err(invalid("required source has no checked asset binding"));
                }
            }
            match channel.method.as_str() {
                "unavailable" | "direct_decoded" if channel.curve.is_none() => {}
                "airspeed" | "counter" | "standby" | "categorical" | "supplementary"
                    if channel.curve.is_none() =>
                {
                    if channel.outputs.len() != 1 || channel.outputs[0]["type"] != "integer" {
                        return Err(invalid("specialized reading needs one integer output"));
                    }
                }
                "control" if channel.curve.is_none() => {
                    let labels = controls::positions(id)
                        .ok_or_else(|| invalid("control has no reviewed position mapping"))?;
                    if channel.outputs.len() != 1
                        || channel.outputs[0]["type"] != "integer"
                        || channel.outputs[0]["max_value"].as_u64()
                            != Some((labels.len() - 1) as u64)
                    {
                        return Err(invalid(
                            "control output does not match its reviewed enum domain",
                        ));
                    }
                }
                "setting" if channel.curve.is_none() => {
                    let (maximum, units) = settings::spec(id)
                        .ok_or_else(|| invalid("setting has no reviewed mapping"))?;
                    if channel.outputs.len() != 1
                        || channel.outputs[0]["type"] != "integer"
                        || channel.outputs[0]["max_value"].as_u64() != Some(maximum)
                        || channel.units.as_deref() != Some(units)
                    {
                        return Err(invalid(
                            "setting output does not match its reviewed domain or units",
                        ));
                    }
                }
                "channel" if channel.curve.is_none() => {
                    let maximum = match id.as_str() {
                        "PLT_ARA63_CHAN" => 19,
                        "PLT_TACAN_DIAL_TENS" | "RIO_TACAN_DIAL_TENS" => 12,
                        _ => return Err(invalid("channel has no reviewed selector mapping")),
                    };
                    if channel.outputs.len() != 1
                        || channel.outputs[0]["type"] != "integer"
                        || channel.outputs[0]["max_value"].as_u64() != Some(maximum)
                        || channel.units.as_deref() != Some("channel")
                    {
                        return Err(invalid(
                            "channel output does not match its reviewed selector domain",
                        ));
                    }
                }
                "lamp" if channel.curve.is_none() => {
                    if channel.outputs.len() != 1
                        || channel.outputs[0]["type"] != "integer"
                        || channel.outputs[0]["max_value"].as_u64() != Some(1)
                    {
                        return Err(invalid("lamp needs one Boolean integer output"));
                    }
                }
                "radio_preset" if channel.curve.is_none() => {
                    if !matches!(id.as_str(), "PLT_UHF_DISP" | "RIO_VUHF_DISP")
                        || channel.outputs.len() != 1
                        || channel.outputs[0]["type"] != "string"
                        || channel.outputs[0]["max_length"].as_u64() != Some(7)
                        || channel.units.as_deref() != Some("channel")
                    {
                        return Err(invalid(
                            "radio preset needs a reviewed seven-character display",
                        ));
                    }
                }
                "indicated_curve" => {
                    let curve = channel
                        .curve
                        .as_ref()
                        .ok_or_else(|| invalid("missing curve"))?;
                    let [low, high] = channel
                        .limits
                        .ok_or_else(|| invalid("missing draw limits"))?;
                    if channel.role_status == "empirical-registered" {
                        let evidence = channel
                            .empirical_evidence
                            .as_ref()
                            .ok_or_else(|| invalid("missing empirical calibration domain"))?;
                        let [start, end] = evidence.raw_domain;
                        let maximum = channel
                            .outputs
                            .first()
                            .and_then(|o| o["max_value"].as_u64())
                            .unwrap_or(0) as f64;
                        if !start.is_finite()
                            || !end.is_finite()
                            || start < 0.0
                            || start >= end
                            || end > maximum
                        {
                            return Err(invalid("invalid empirical calibration domain"));
                        }
                    }
                    if !low.is_finite()
                        || !high.is_finite()
                        || low >= high
                        || channel.units.as_deref().is_none_or(str::is_empty)
                        || channel.outputs.len() != 1
                        || curve.points.len() < 2
                        || curve.points.iter().any(|p| {
                            !p[0].is_finite() || !p[1].is_finite() || p[0] < low || p[0] > high
                        })
                        || curve.points.windows(2).any(|p| p[0][0] >= p[1][0])
                        || curve.wrap.is_some_and(|v| !v.is_finite() || v <= 0.0)
                    {
                        return Err(invalid("invalid curve domain, units or knots"));
                    }
                    for gate in &curve.gates {
                        let dependency = self
                            .channels
                            .get(&gate.identifier)
                            .ok_or_else(|| invalid("unknown gate"))?;
                        if dependency.outputs.len() != 1
                            || dependency.outputs[0]["type"] != "integer"
                            || dependency.outputs[0]["max_value"]
                                .as_u64()
                                .is_none_or(|max| gate.equals > max)
                        {
                            return Err(invalid("invalid gate output"));
                        }
                    }
                    if let Some(term) = &curve.add_argument {
                        let dependency = self
                            .channels
                            .get(&term.identifier)
                            .ok_or_else(|| invalid("unknown argument dependency"))?;
                        if dependency.limits.is_none()
                            || dependency.outputs.len() != 1
                            || !term.multiplier.is_finite()
                        {
                            return Err(invalid("invalid argument dependency"));
                        }
                    }
                }
                _ => return Err(invalid("unsupported method or unexpected curve")),
            }
        }
        Ok(())
    }
}

pub use kiki_core::gauges::ReconstructedOutput;
use kiki_core::gauges::{GaugeSnapshot, GaugeSource};

/// The checks bind the inspected exporter/helper, catalog outputs, aircraft
/// version, model/artwork and BINGO digit associations. They do not certify live accuracy.
pub struct GaugeReconstructor {
    profile: Profile,
    outputs: BTreeMap<String, Vec<serde_json::Value>>,
    aircraft_control: Option<ControlDef>,
    exporter_matches: bool,
    aircraft_matches: bool,
    source_matches: BTreeMap<String, bool>,
    observed_fingerprints: BTreeMap<String, String>,
}

fn read(path: &Path) -> Result<String, ReconstructionError> {
    std::fs::read_to_string(path).map_err(|source| ReconstructionError::Io {
        path: path.to_owned(),
        source,
    })
}

// A deterministic non-security drift check, pinned independently of the moving
// submodule. SHA-256 provenance is recorded in the profile and capture manifest.
fn normalized_fingerprint(text: &str) -> u64 {
    text.replace("\r\n", "\n")
        .bytes()
        .fold(14695981039346656037u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(1099511628211)
        })
}

fn asset_fingerprint(path: &Path) -> std::io::Result<u64> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hash = 14695981039346656037u64;
    let mut buffer = [0u8; 65536];
    loop {
        let size = file.read(&mut buffer)?;
        if size == 0 {
            return Ok(hash);
        }
        for byte in &buffer[..size] {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(1099511628211);
        }
    }
}

impl GaugeReconstructor {
    /// `bios_root` is the active Scripts/DCS-BIOS directory. All inputs are read-only.
    pub fn load(bios_root: &Path, dcs_root: &Path) -> Result<Self, ReconstructionError> {
        let profile: Profile = serde_json::from_str(PROFILE)?;
        Self::load_profile(bios_root, dcs_root, profile)
    }

    fn load_profile(
        bios_root: &Path,
        dcs_root: &Path,
        profile: Profile,
    ) -> Result<Self, ReconstructionError> {
        profile.validate()?;
        let module = read(&bios_root.join("lib/modules/aircraft_modules/F-14.lua"))?;
        let helper = read(&bios_root.join("lib/modules/Module.lua"))?;
        let allocation = read(&bios_root.join("lib/modules/memory_map/MemoryAllocation.lua"))?;
        let mut observed_fingerprints = BTreeMap::from([
            (
                "bios_module".into(),
                format!("fnv1a64:{:016x}", normalized_fingerprint(&module)),
            ),
            (
                "bios_helper".into(),
                format!("fnv1a64:{:016x}", normalized_fingerprint(&helper)),
            ),
            (
                "bios_memory_allocation".into(),
                format!("fnv1a64:{:016x}", normalized_fingerprint(&allocation)),
            ),
        ]);
        let exporter_matches = Some(normalized_fingerprint(&module))
            == profile.sources["bios_module"].normalized_fnv1a64
            && Some(normalized_fingerprint(&helper))
                == profile.sources["bios_helper"].normalized_fnv1a64
            && Some(normalized_fingerprint(&allocation))
                == profile
                    .sources
                    .get("bios_memory_allocation")
                    .and_then(|source| source.normalized_fnv1a64);
        let catalog_text = read(&bios_root.join("doc/json/F-14.json"))?;
        observed_fingerprints.insert(
            "catalog".into(),
            format!("fnv1a64:{:016x}", normalized_fingerprint(&catalog_text)),
        );
        let catalog: BTreeMap<String, BTreeMap<String, serde_json::Value>> =
            serde_json::from_str(&catalog_text)?;
        let outputs = catalog
            .into_values()
            .flatten()
            .map(|(id, value)| (id, value["outputs"].as_array().cloned().unwrap_or_default()))
            .collect();
        let version: serde_json::Value =
            serde_json::from_str(&read(&dcs_root.join("autoupdate.cfg"))?)?;
        let args = read(&dcs_root.join("Mods/aircraft/F14/Cockpit/draw_args.lua"))?;
        observed_fingerprints.insert(
            "draw_args".into(),
            format!("fnv1a64:{:016x}", normalized_fingerprint(&args)),
        );
        observed_fingerprints.insert(
            "dcs_version".into(),
            version["version"].as_str().unwrap_or("unknown").into(),
        );
        let bingo_bindings = [
            ("FUEL_BingoFuel10k", 6020),
            ("FUEL_BingoFuel1k", 6021),
            ("FUEL_BingoFuel100", 6022),
            ("FUEL_BingoFuel10", 6023),
            ("FUEL_BingoFuel1", 6024),
        ];
        let aircraft_matches = version["version"].as_str() == Some(&profile.dcs_version)
            && Some(normalized_fingerprint(&args))
                == profile.sources["draw_args"].normalized_fnv1a64
            && bingo_bindings.iter().all(|(name, argument)| {
                let pattern = format!(r"(?m)^\s*{}\s*=\s*{},", name, argument);
                regex::Regex::new(&pattern)
                    .expect("fixed binding regex")
                    .is_match(&args)
            });
        // Assets fail closed only for channels that use them. Missing unrelated
        // artwork must not discard otherwise usable reconstruction sources.
        let mut source_matches = BTreeMap::new();
        for (source_id, source) in &profile.sources {
            if let Some(relative) = &source.dcs_relative_path {
                let path = dcs_root.join(relative);
                match asset_fingerprint(&path) {
                    Ok(hash) => {
                        observed_fingerprints
                            .insert(source_id.clone(), format!("fnv1a64:{hash:016x}"));
                        source_matches
                            .insert(source_id.clone(), source.binary_fnv1a64 == Some(hash));
                    }
                    Err(error) => {
                        observed_fingerprints
                            .insert(source_id.clone(), format!("unavailable:{:?}", error.kind()));
                        source_matches.insert(source_id.clone(), false);
                    }
                }
            }
        }
        let controls =
            json_loader::load_aircraft_controls(&profile.aircraft, &bios_root.join("doc/json"))?;
        Ok(Self {
            profile,
            outputs,
            aircraft_control: controls.get("_ACFT_NAME").cloned(),
            exporter_matches,
            aircraft_matches,
            source_matches,
            observed_fingerprints,
        })
    }

    fn provenance(&self) -> GaugeSource {
        GaugeSource {
            profile_fingerprint: {
                static FINGERPRINT: OnceLock<String> = OnceLock::new();
                FINGERPRINT
                    .get_or_init(|| format!("fnv1a64:{:016x}", normalized_fingerprint(PROFILE)))
                    .clone()
            },
            expected_aircraft: self.profile.aircraft.clone(),
            expected_dcs_version: self.profile.dcs_version.clone(),
            expected_sources: {
                static SOURCES: OnceLock<serde_json::Value> = OnceLock::new();
                SOURCES
                    .get_or_init(|| {
                        serde_json::from_str::<serde_json::Value>(PROFILE)
                            .expect("embedded profile")["sources"]
                            .clone()
                    })
                    .clone()
            },
            observed_fingerprints: self.observed_fingerprints.clone(),
            exporter_matches: self.exporter_matches,
            aircraft_matches: self.aircraft_matches,
        }
    }

    pub fn snapshot(&self, parser: &DcsBiosParser) -> GaugeSnapshot {
        GaugeSnapshot {
            source: Some(self.provenance()),
            outputs: self.observe(parser),
            unavailable_reason: None,
        }
    }

    /// Diagnostic-only fallback binds raw decoding to the loaded catalog. It
    /// never permits engineering readings when source validation could not run.
    pub(crate) fn diagnostic(controls: &std::collections::HashMap<String, ControlDef>) -> Self {
        let outputs: BTreeMap<String, Vec<serde_json::Value>> = controls.iter().map(|(id, control)| {
            let specs = control.outputs.iter().map(|output| match output {
                super::OutputDef::Integer { address, mask, shift_by, max_value } => serde_json::json!({"type":"integer","address":address,"mask":mask,"shift_by":shift_by,"max_value":max_value}),
                super::OutputDef::Str {address, max_length} => serde_json::json!({"type":"string","address":address,"max_length":max_length}),
            }).collect();
            (id.clone(), specs)
        }).collect();
        let catalog_fingerprint = format!(
            "fnv1a64:{:016x}",
            normalized_fingerprint(&serde_json::to_string(&outputs).expect("output specs"))
        );
        Self {
            profile: serde_json::from_str(PROFILE).expect("embedded profile"),
            outputs,
            aircraft_control: controls.get("_ACFT_NAME").cloned(),
            exporter_matches: false,
            aircraft_matches: false,
            source_matches: BTreeMap::new(),
            observed_fingerprints: BTreeMap::from([(
                "loaded_output_specs".into(),
                catalog_fingerprint,
            )]),
        }
    }

    pub fn source_checks(&self) -> (bool, bool) {
        (self.exporter_matches, self.aircraft_matches)
    }

    fn failed_source<'a>(&self, channel: &'a Channel) -> Option<&'a str> {
        channel
            .required_sources
            .iter()
            .find(|id| self.source_matches.get(*id) != Some(&true))
            .map(String::as_str)
    }

    /// Dependencies pass the same exact catalog and receipt checks as the primary.
    /// Receipts are latest completed records, not an atomic simulator frame.
    fn dependent_raw(&self, parser: &DcsBiosParser, id: &str) -> Option<u64> {
        let channel = self.profile.channels.get(id)?;
        let specs = self.outputs.get(id)?;
        if !self.exporter_matches
            || !self.aircraft_matches
            || self.failed_source(channel).is_some()
            || specs.len() != 1
            || *specs != channel.outputs
        {
            return None;
        }
        decode_output(parser, &specs[0])?.as_u64()
    }

    fn indicated_reading(
        &self,
        parser: &DcsBiosParser,
        curve: &IndicationCurve,
        argument: f64,
    ) -> Result<f64, &'static str> {
        for gate in &curve.gates {
            if self.dependent_raw(parser, &gate.identifier) != Some(gate.equals) {
                return Err(
                    "Required flag/test input is missing, incompatible, exposed or intermediate",
                );
            }
        }
        let mut value = interpolate(&curve.points, argument)
            .ok_or("Outside the registered indication scale; no extrapolation")?;
        if let Some(term) = &curve.add_argument {
            let raw = self
                .dependent_raw(parser, &term.identifier)
                .ok_or("Coupled display input is missing, stale or incompatible")?;
            let channel = &self.profile.channels[&term.identifier];
            let [low, high] = channel
                .limits
                .ok_or("Coupled input has no draw-argument domain")?;
            let maximum = channel.outputs[0]["max_value"]
                .as_u64()
                .filter(|v| *v > 0)
                .ok_or("Coupled input has no output maximum")?;
            value += (low + raw as f64 / maximum as f64 * (high - low)) * term.multiplier;
        }
        if let Some(period) = curve.wrap {
            value = value.rem_euclid(period);
        }
        value
            .is_finite()
            .then_some(value)
            .ok_or("Non-finite reconstruction")
    }

    fn counter_reading(
        &self,
        parser: &DcsBiosParser,
        id: &str,
        result: &mut ReconstructedOutput,
    ) -> Result<f64, &'static str> {
        // Reuse the instrument algorithm, while resolving every dependency in
        // the same cockpit as the requested output. Never borrow pilot receipts.
        let rio = id.starts_with("RIO_");
        let raw = |name: &str| {
            let dependency = if rio {
                name.replacen("PLT_", "RIO_", 1)
            } else {
                name.into()
            };
            self.dependent_raw(parser, &dependency)
        };
        let algorithm_id = id.replacen("RIO_", "PLT_", 1);
        if rio {
            result.reason.push_str(" RIO-only dependencies; shared scale and carry convention transferred from the reviewed pilot instrument.");
            result.status = "source-derived-transferred-carry-estimate".into();
        }
        match algorithm_id.as_str() {
            "PLT_AMMO_DISP" | "PLT_GUN_LEAD_DISP" => {
                let prefix = if id == "PLT_AMMO_DISP" { "PLT_AMMO" } else { "PLT_GUN_LEAD" };
                let drums = [raw(&format!("{prefix}_100")), raw(&format!("{prefix}_10")), raw(&format!("{prefix}_1"))];
                let (magnitude, mut bounds) = counters::decimal_count(&drums, 999)?;
                // The exporter getter is unsigned and may reject/clamp values
                // beyond its declared bound; the complete drums own the display.
                match raw(id) {
                    Some(getter) if getter as f64 != magnitude => result.reason.push_str(&format!(" Raw unsigned getter {getter} differs from drum magnitude {magnitude}; retained as diagnostic data.")),
                    None => result.reason.push_str(" Raw getter unavailable; display reconstructed independently from drums."),
                    _ => {}
                }
                let value = if id == "PLT_GUN_LEAD_DISP" {
                    match raw("PLT_GUN_LEAD_PLUSMINUS") {
                        Some(0) => magnitude,
                        Some(65535) => {
                            bounds = [-bounds[1], -bounds[0]];
                            -magnitude
                        }
                        _ => return Err("Gun-lead sign is missing, incompatible or between registered endpoints"),
                    }
                } else {
                    magnitude
                };
                if id == "PLT_GUN_LEAD_DISP" && !(-263.0..=87.0).contains(&value) {
                    result.reason.push_str(" Display lies outside the manual's normal -263 to +87 mil adjustment range; not a validated operational setting.");
                }
                result.status = "source-derived-transferred-carry-estimate".into();
                qualify_rounding(result, bounds, if id == "PLT_AMMO_DISP" { "rounds" } else { "mils" });
                qualify_carry_overlap(result, &drums, false);
                Ok(value)
            }
            "PLT_RECORD_MIN_HI" => {
                let drums = [raw("RIO_RECORD_MIN_HI"), raw("RIO_RECORD_MIN_MED"), raw("RIO_RECORD_MIN_LOW")];
                let (value, bounds) = counters::decimal_count(&drums, 999)?;
                qualify_rounding(result, bounds, "minutes");
                qualify_carry_overlap(result, &drums, false);
                Ok(value)
            }
            "PLT_CMDS_CHAFFCNT_DISPLAY" | "PLT_CMDS_FLARECNT_DISPLAY" | "PLT_CMDS_JAMMCNT_DISPLAY" => {
                let group = match id {
                    "RIO_CMDS_CHAFFCNT_DISPLAY" => "CHAFF",
                    "RIO_CMDS_FLARECNT_DISPLAY" => "FLARE",
                    "RIO_CMDS_JAMMCNT_DISPLAY" => "JAMM",
                    _ => return Err("Unsupported countermeasure channel"),
                };
                let drums = [
                    raw(&format!("RIO_CMDS_{group}_COUNT_10")),
                    raw(&format!("RIO_CMDS_{group}_COUNT_1")),
                ];
                let (value, bounds) = counters::countermeasure_count(drums)?;
                match raw(id) {
                    Some(getter) if getter as f64 != value => result.reason.push_str(&format!(" Raw getter {getter} differs from reconstructed count {value}; retained as diagnostic data.")),
                    None => result.reason.push_str(" Raw getter unavailable; count reconstructed independently from drums."),
                    _ => {}
                }
                qualify_rounding(result, bounds, "count");
                qualify_carry_overlap(result, &drums, false);
                Ok(value)
            }
            "PLT_ALT_METER_10000" => counters::barometric_altitude(
                [
                    raw("PLT_ALT_METER_10000"),
                    raw("PLT_ALT_METER_1000"),
                    raw("PLT_ALT_METER_100"),
                ],
                raw("PLT_ALTIMETER_NEEDLE"),
            )
            .inspect(|_| {
                let pointer = raw("PLT_ALTIMETER_NEEDLE");
                let hundreds = raw("PLT_ALT_METER_100");
                let drum_fine = counters::altimeter_uses_drum_fine(pointer, hundreds);
                let fine = if drum_fine { hundreds } else { pointer };
                if counters::has_offcenter_drums(&[raw("PLT_ALT_METER_10000")], false)
                    || counters::extends_observed_forward_sector(&[raw("PLT_ALT_METER_1000"), fine]) {
                    result.status = "source-derived-transferred-carry-estimate".into();
                }
                if drum_fine {
                    if result.status != "unavailable" {
                        result.reason.push_str(&format!(" Prior qualification: {}.", result.status));
                    }
                    let difference = counters::altimeter_pointer_difference_ft(pointer, hundreds)
                        .map(|feet| format!("Separate pointer differs by {feet:.3} ft"))
                        .unwrap_or_else(|| "Separate pointer is missing, stale or incompatible".into());
                    result.reason.push_str(&format!(" {difference}; altitude uses the complete drums independently, without averaging across a rollover or claiming pointer agreement."));
                    result.status = "source-derived-drum-altitude-estimate".into();
                } else if let Some(difference) = counters::altimeter_pointer_difference_ft(pointer, hundreds) {
                    if difference > 2.0 * 1000.0 / 65535.0 {
                        result.reason.push_str(&format!(" Pointer/hundreds difference {difference:.3} ft is within the observed 1 ft agreement window."));
                    }
                }
                qualify_carry_overlap(result, &[raw("PLT_ALT_METER_10000"), raw("PLT_ALT_METER_1000"), fine], false);
            }),
            "PLT_ALT_METER_SMALL_1" => {
                let drums = [raw("PLT_ALT_METER_SMALL_1"), raw("PLT_ALT_METER_SMALL_2"), raw("PLT_ALT_METER_SMALL_3"), raw("PLT_ALT_METER_SMALL_4")];
                let value = counters::pressure_setting(drums)?;
                if counters::extends_observed_forward_sector(&drums) {
                    result.status = "source-derived-transferred-carry-estimate".into();
                }
                let bounds = counters::pressure_setting_bracket(drums)?;
                qualify_rounding(result, bounds, "inHg");
                qualify_carry_overlap(result, &drums, false);
                Ok(value)
            }
            "PLT_COMP_ROLLER3" => counters::bdhi_range(
                [
                    raw("PLT_COMP_ROLLER3"),
                    raw("PLT_COMP_ROLLER2"),
                    raw("PLT_COMP_ROLLER1"),
                ],
                raw("PLT_COMP_FLAG"),
            )
            .map_err(|reason| {
                if rio && raw("PLT_COMP_FLAG").is_some_and(|value| value != 0) {
                    "RIO source-declared range OFF input is nonzero; rendered flag visibility is unverified"
                } else {
                    reason
                }
            })
            .inspect(|_| {
                if counters::has_offcenter_drums(
                    &[raw("PLT_COMP_ROLLER3"), raw("PLT_COMP_ROLLER2")],
                    true,
                ) {
                    result.status = "source-derived-transferred-carry-estimate".into();
                }
                qualify_carry_overlap(result, &[raw("PLT_COMP_ROLLER3"), raw("PLT_COMP_ROLLER2"), raw("PLT_COMP_ROLLER1")], true);
            }),
            "PLT_FUEL_TOTAL_DISP" | "RIO_FUEL_TOTAL_DISP" | "PLT_FUEL_BINGO_DISP" => {
                let station = if id.starts_with("RIO_") { "RIO" } else { "PLT" };
                let group = if id != "PLT_FUEL_BINGO_DISP" {
                    "TOTAL"
                } else {
                    "BINGO"
                };
                let drums = [
                    raw(&format!("{station}_FUEL_{group}_10K")),
                    raw(&format!("{station}_FUEL_{group}_1K")),
                    raw(&format!("{station}_FUEL_{group}_100")),
                ];
                let value = if group == "TOTAL" {
                    counters::total_fuel(drums, raw(id))?
                } else {
                    counters::bingo_fuel(drums, raw(id))?
                };
                if group == "BINGO" {
                    result.status = if counters::extends_observed_forward_sector(&drums) {
                        "source-derived-transferred-carry-estimate"
                    } else { "source-derived-display-estimate" }.into();
                } else if station == "RIO" || counters::has_offcenter_drums(&drums[..2], false) {
                    result.status = "source-derived-transferred-carry-estimate".into();
                }
                if let Some(reason) =
                    counters::fuel_correction_reason(&drums, raw(id), value, 25000)
                {
                    result.reason = reason;
                }
                if station == "RIO" {
                    result.reason.push_str(" RIO-only drums; carry convention transferred from pilot/BINGO evidence, not independently validated RIO carry timing.");
                }
                qualify_rounding(result, counters::fuel_bracket(&drums, 25000)?, "lb");
                qualify_carry_overlap(result, &drums, false);
                Ok(value)
            }
            "PLT_FUEL_LEFT_DISP" | "PLT_FUEL_RIGHT_DISP" => {
                let side = if id == "PLT_FUEL_LEFT_DISP" {
                    "LEFT"
                } else {
                    "RIGHT"
                };
                let drums = [
                    raw(&format!("PLT_FUEL_{side}_1K")),
                    raw(&format!("PLT_FUEL_{side}_100")),
                ];
                let value = counters::selected_fuel(drums, raw(id), raw("PLT_FUEL_QUANT_SEL"))?;
                if counters::has_offcenter_drums(&drums[..1], false) {
                    result.status = "source-derived-transferred-carry-estimate".into();
                }
                if let Some(reason) =
                    counters::fuel_correction_reason(&drums, raw(id), value.pounds, 2500)
                {
                    result.reason = reason;
                }
                result.categorical_state =
                    Some(format!("selected_{}", value.group.to_ascii_lowercase()));
                if value.group == "UNKNOWN" {
                    result.reason.push_str(" Tank group is unknown because selector context is missing or incompatible; this is only the displayed side quantity.");
                }
                qualify_rounding(result, counters::fuel_bracket(&drums, 2500)?, "lb");
                qualify_carry_overlap(result, &drums, false);
                Ok(value.pounds)
            }
            _ => Err("Unsupported counter channel"),
        }
    }

    fn specialized(
        &self,
        parser: &DcsBiosParser,
        id: &str,
        channel: &Channel,
        result: &mut ReconstructedOutput,
    ) {
        let raw = |name: &str| self.dependent_raw(parser, name);
        let value: Result<f64, &str> = match channel.method.as_str() {
            "setting" => {
                let value = settings::evaluate(id, raw);
                if value.is_ok() {
                    result.status = "source-derived-selected-setting".into();
                }
                value
            }
            "radio_preset" => {
                let (preset_selected, maximum) = match id {
                    "PLT_UHF_DISP" => (
                        raw("PLT_UHF1_FREQ_MODE") == Some(0)
                            && matches!(raw("PLT_UHF1_FUNCTION"), Some(1..=3))
                            && raw("PLT_UHF1_SHOW_PRESET_FREQ") == Some(0),
                        20,
                    ),
                    "RIO_VUHF_DISP" => (
                        raw("RIO_VUHF_FREQ_MODE") == Some(3)
                            && matches!(raw("RIO_VUHF_MODE"), Some(1..=3)),
                        30,
                    ),
                    _ => (false, 0),
                };
                if !preset_selected {
                    Err("Radio is not in a fresh compatible powered PRESET display state; UHF READ, programming, OFF and TEST states do not establish a displayed preset")
                } else if let Some(selected) = result
                    .raw
                    .as_ref()
                    .and_then(|value| value.as_str())
                    .and_then(|text| displayed_radio_preset(text, maximum))
                {
                    result.status = "source-derived-displayed-preset".into();
                    Ok(f64::from(selected))
                } else {
                    Err("Radio display is blank, non-numeric, frequency-like or outside the supported displayed preset range")
                }
            }
            "channel" => {
                let selected = match id {
                    "PLT_ARA63_CHAN" => raw(id).filter(|value| *value <= 19).map(|value| value + 1),
                    "PLT_TACAN_DIAL_TENS" | "RIO_TACAN_DIAL_TENS" => {
                        let ones = if id.starts_with("RIO_") {
                            "RIO_TACAN_DIAL_ONES"
                        } else {
                            "PLT_TACAN_DIAL_ONES"
                        };
                        match (raw(id), raw(ones)) {
                            (Some(tens @ 0..=12), Some(ones @ 0..=9)) => Some(10 * tens + ones),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                if let Some(selected) = selected {
                    result.status = "source-derived-selected-channel".into();
                    Ok(selected as f64)
                } else {
                    Err("Channel selector input is missing, stale, incompatible or outside its reviewed enum domain")
                }
            }
            "airspeed" => {
                let (needle, card) = if id.starts_with("RIO_") {
                    ("RIO_AIRSPEED_NEEDLE", "RIO_AIRSPEED_INNER")
                } else {
                    ("PLT_AIRSPEED_NEEDLE", "PLT_AIRSPEED_INNER")
                };
                let reading = airspeed::interpret(raw(needle), raw(card));
                if id == needle {
                    result.reading_bracket = reading.ias_bracket_knots;
                    result.status = reading.ias_quality.into();
                    reading
                        .ias_knots
                        .ok_or("IAS outside registered scale or dependency unavailable")
                } else if id == card {
                    if reading.displayed_mach.is_some() {
                        result.status = reading.mach_quality.into();
                        if reading.mach_quality == "registered-geometry-visibility-edge-estimate" {
                            result.reason.push_str(" Inside registered mesh visibility but within the former two-degree margin: geometry-qualified edge estimate, not a new rendered visibility check.");
                        }
                    }
                    reading.displayed_mach.ok_or(
                        reading
                            .mach_unavailable_reason
                            .unwrap_or("Mach unavailable"),
                    )
                } else {
                    Err("Unsupported airspeed channel")
                }
            }
            "standby" => {
                let rio = id.starts_with("RIO_");
                let off_id = if rio {
                    "RIO_STDBYAI_OFF_FLAG"
                } else {
                    "PLT_STDBYAI_OFF_FLAG"
                };
                if raw(off_id) != Some(65535) {
                    Err("Standby OFF exposed, intermediate or unreceived")
                } else if raw(id).is_none() {
                    Err("Standby attitude input unavailable")
                } else if id == "PLT_STDBYAI_ROLL" {
                    Ok(180.0 * (2.0 * raw(id).unwrap() as f64 / 65535.0 - 1.0))
                } else if id == "RIO_STDBYAI_ROLL" {
                    Ok(-180.0 * (2.0 * raw(id).unwrap() as f64 / 65535.0 - 1.0))
                } else if id == "RIO_STDBYAI_PITCH" {
                    result.categorical_state = Some("trim_context_unknown".into());
                    result.status = "source-derived-neutral-reference-pitch".into();
                    Ok(70.0 * (2.0 * raw(id).unwrap() as f64 / 65535.0 - 1.0))
                } else if id == "PLT_STDBYAI_PITCH" {
                    let trim = raw("KIKI_PLT_STDBYAI_PITCH_TRIM");
                    let context = match trim {
                        Some(32767 | 32768) => "trim_neutral",
                        Some(_) => "trim_non_neutral",
                        None => "trim_context_unknown",
                    };
                    result.categorical_state = Some(context.into());
                    let base = 70.0 * (2.0 * raw(id).unwrap() as f64 / 65535.0 - 1.0);
                    if context == "trim_neutral" {
                        Ok(base)
                    } else if let (Some(roll), Some(trim)) = (raw("PLT_STDBYAI_ROLL"), trim) {
                        match standby_pitch::compensated_pitch(raw(id).unwrap(), roll, trim) {
                            Ok(value) => {
                                result.status = "source-model-orthographic-trim-estimate".into();
                                result.reason.push_str(" Relative symbol-trim displacement is read from posed sphere triangles and registered pitch paint under an orthographic source-axis view, then added to the established base pitch. Near-level and two banked rendered pairs support the correction at coarse readable precision; this is not an exact perspective-correct visual inverse.");
                                Ok(value)
                            }
                            Err(reason) => {
                                result.status = "source-derived-neutral-reference-pitch".into();
                                result.reason.push_str(&format!(" Trim geometry unavailable ({reason}); retaining the neutral-reference base pitch without symbol compensation."));
                                Ok(base)
                            }
                        }
                    } else {
                        result.status = "source-derived-neutral-reference-pitch".into();
                        result.reason.push_str(" Fresh compatible roll or trim is unavailable; retaining the neutral-reference base pitch without symbol compensation.");
                        Ok(base)
                    }
                } else {
                    Err("Unsupported standby channel")
                }
            }
            "control" => {
                match raw(id).and_then(|value| controls::classify(id, value)) {
                    Some(state) => {
                        result.categorical_state = Some(state.into());
                        result.status = "source-derived-control-position".into();
                    }
                    None => result.reason = "Control input is missing, incompatible or outside its reviewed enum domain".into(),
                }
                return;
            }
            "lamp" => {
                match raw(id) {
                    Some(value @ 0..=1) => {
                        result.categorical_state =
                            Some(if value == 1 { "lamp_lit" } else { "lamp_unlit" }.into());
                        result.status = "source-derived-categorical".into();
                    }
                    _ => {
                        result.reason =
                            "Lamp input is missing, incompatible or outside its Boolean domain"
                                .into()
                    }
                }
                return;
            }
            "categorical" => {
                match raw(id).and_then(|v| flags::classify(id, v, raw)) {
                    Some(Ok(state)) => {
                        result.categorical_state = Some(state.into());
                        result.status = if id == "RIO_COMP_FLAG" {
                            "source-declared-transferred-OFF-context"
                        } else {
                            "source-derived-categorical"
                        }
                        .into();
                    }
                    Some(Err(reason)) => result.reason = reason.into(),
                    None => result.reason = "Unsupported or unreceived categorical input".into(),
                }
                return;
            }
            "supplementary" => {
                if matches!(id, "PLT_AIRSPEED_POINTER2" | "RIO_AIRSPEED_POINTER1") {
                    result.status = "source-model-selected-reference".into();
                    references::selected_mach(raw(id))
                } else if id == "PLT_AHRS_LAT_DIAL" {
                    result.status = "source-model-selected-reference".into();
                    let value = references::selected_latitude(raw(id));
                    if value.is_ok() {
                        result.categorical_state = Some(
                            match raw("PLT_AHRS_HEMISPHERE") {
                                Some(0) => "selected_hemisphere_N",
                                Some(1) => "selected_hemisphere_S",
                                _ => "selected_hemisphere_unknown",
                            }
                            .into(),
                        );
                    }
                    value
                } else if id == "PLT_COMPBALL_HORIZONTAL" {
                    let roll = raw("PLT_COMPBALL_ROLL");
                    if raw("PLT_COMPBALL_VERTICAL").is_some_and(|v| !matches!(v, 32767 | 32768)) {
                        result.status = "source-model-orthographic-heading-estimate".into();
                        result.categorical_state = Some("fixed_index_reference_row".into());
                        result.reason.push_str(" Renderer-confirmed rotation order; baseline-relative fixed-index tilt correction at the same roll and painted row 145, with five-degree paint precision and an estimated north seam endpoint. This is an orthographic source-axis estimate, not an exact pilot-eye perspective reading.");
                    } else {
                        result.status = "source-model-axis-heading-estimate".into();
                        result.categorical_state = Some(
                            if matches!(roll, Some(32767 | 32768)) {
                                "roll_neutral"
                            } else if roll.is_some() {
                                "roll_non_neutral"
                            } else {
                                "roll_context_unknown"
                            }
                            .into(),
                        );
                        result.reason.push_str(" Neutral tilt retains the established central-axis phase heading; assembly-roll invariance of that ray does not establish the reading against the actual fixed index.");
                    }
                    let heading =
                        supplementary::compass_heading(raw(id), raw("PLT_COMPBALL_VERTICAL"), roll);
                    if heading.is_err() {
                        result.status = "unavailable".into();
                        result.categorical_state = None;
                        result.reading_bracket = None;
                    }
                    heading
                } else {
                    match supplementary::brake_band(id, raw(id)) {
                        Ok(state) => {
                            result.categorical_state = Some(state.into());
                            result.status = "source-model-categorical".into();
                        }
                        Err(reason) => result.reason = reason.into(),
                    }
                    return;
                }
            }
            "counter" => self.counter_reading(parser, id, result),
            _ => Err("Unsupported specialized method"),
        };
        match value {
            Ok(value) if value.is_finite() => {
                result.reading = Some(value);
                if result.status == "unavailable" {
                    result.status = if matches!(
                        id,
                        "PLT_ALT_METER_10000" | "PLT_ALT_METER_SMALL_1" | "PLT_COMP_ROLLER3"
                    ) {
                        "source-derived-display-estimate"
                    } else {
                        "source-derived-qualified"
                    }
                    .into();
                }
            }
            Ok(_) => result.reason = "Non-finite reading".into(),
            Err(reason) => {
                result.reason = reason.into();
                result.status = "unavailable".into();
                result.reading_bracket = None;
            }
        }
    }

    /// Every candidate is returned, including unavailable outputs. No LUT estimate
    /// is substituted for a missing calibration or an incompatible aircraft getter.
    pub fn observe(&self, parser: &DcsBiosParser) -> Vec<ReconstructedOutput> {
        let aircraft_is_f14b = self.received_f14b(parser);
        self.profile
            .channels
            .iter()
            .flat_map(|(id, channel)| {
                let actual_outputs = self.outputs.get(id).filter(|outputs| !outputs.is_empty());
                let output_count = actual_outputs.unwrap_or(&channel.outputs).len();
                (0..output_count).map(move |index| {
                    let actual = actual_outputs.and_then(|outputs| outputs.get(index));
                    self.evaluate_output(parser, aircraft_is_f14b, id, channel, index, actual)
                })
            })
            .collect()
    }

    fn received_f14b(&self, parser: &DcsBiosParser) -> bool {
        self.aircraft_control.as_ref().is_some_and(|control| {
            let Some(super::OutputDef::Str {
                address,
                max_length,
            }) = control.outputs.first()
            else {
                return false;
            };
            parser.has_observed_bytes(*address, *max_length as usize)
                && generic_extract::extract_one(control, parser.memory())
                    == Some(ControlValue::Str(self.profile.aircraft.clone()))
        })
    }

    fn evaluate_output(
        &self,
        parser: &DcsBiosParser,
        aircraft_is_f14b: bool,
        id: &str,
        channel: &Channel,
        index: usize,
        actual: Option<&serde_json::Value>,
    ) -> ReconstructedOutput {
        let expected = channel.outputs.get(index);
        let spec = actual.or(expected).expect("enumerated output has a spec");
        let mut result = ReconstructedOutput {
            identifier: id.into(),
            component_id: channel.component_id.clone(),
            output_index: index,
            output_spec: spec.clone(),
            role: channel.role.clone(),
            role_status: channel.role_status.clone(),
            raw: actual.and_then(|actual| decode_output(parser, actual)),
            export_fraction: None,
            draw_argument: None,
            argument_number: channel.argument,
            reading: None,
            categorical_state: None,
            reading_bracket: None,
            units: channel.units.clone(),
            status: "unavailable".into(),
            reason: channel.reason.clone(),
        };
        let independent_composite = index == 0
            && channel.method == "counter"
            && matches!(
                id,
                "PLT_FUEL_TOTAL_DISP"
                    | "RIO_FUEL_TOTAL_DISP"
                    | "PLT_FUEL_BINGO_DISP"
                    | "PLT_FUEL_LEFT_DISP"
                    | "PLT_FUEL_RIGHT_DISP"
                    | "RIO_CMDS_CHAFFCNT_DISPLAY"
                    | "RIO_CMDS_FLARECNT_DISPLAY"
                    | "RIO_CMDS_JAMMCNT_DISPLAY"
                    | "PLT_AMMO_DISP"
                    | "PLT_GUN_LEAD_DISP"
            );
        if result.raw.is_none() && !independent_composite {
            result.reason = "Output is unreceived, stale, or outside the catalog domain".into();
            return result;
        }
        let catalog_matches = actual == expected;
        if !self.exporter_matches || (!catalog_matches && !independent_composite) {
            result.reason =
                "Exporter/helper or catalog does not match the inspected source profile".into();
            return result;
        }
        if !aircraft_is_f14b {
            result.reason = "Received aircraft identity is not F-14B".into();
            return result;
        }
        if let (Some(raw), Some([low, high])) =
            (result.raw.as_ref().and_then(|v| v.as_u64()), channel.limits)
        {
            let maximum = spec["max_value"].as_u64().unwrap_or(0);
            if maximum > 0 {
                let fraction = raw as f64 / maximum as f64;
                result.export_fraction = Some(fraction);
                result.draw_argument = Some(low + fraction * (high - low));
            }
        }
        if let Some(source_id) = self.failed_source(channel) {
            result.reason = format!("Required instrument source {source_id} is missing, unreadable or does not match the inspected profile");
            return result;
        }
        if matches!(
            channel.method.as_str(),
            "airspeed"
                | "counter"
                | "standby"
                | "categorical"
                | "supplementary"
                | "lamp"
                | "control"
                | "channel"
                | "radio_preset"
                | "setting"
        ) {
            if !self.aircraft_matches {
                result.reason =
                    "Aircraft version, draw bindings or model/artwork does not match".into();
            } else {
                self.specialized(parser, id, channel, &mut result);
                if !catalog_matches && independent_composite {
                    result.reason.push_str(" Optional getter catalog is missing or incompatible; its raw output is diagnostic only. Required drums retain their independent catalog checks.");
                }
            }
            return result;
        }
        if channel.method == "direct_decoded" && self.aircraft_matches {
            result.reading = result.raw.as_ref().and_then(|v| v.as_f64());
            result.status = "source-derived-awaiting-live".into();
        } else if channel.method == "direct_decoded" {
            result.reason =
                "Installed aircraft version or BINGO digit bindings do not match".into();
        } else if channel.method == "indicated_curve" {
            if !self.aircraft_matches {
                result.reason =
                    "Installed aircraft version, draw bindings or model/artwork does not match"
                        .into();
            } else if let (Some(curve), Some(argument)) = (&channel.curve, result.draw_argument) {
                if channel.role_status == "empirical-registered" {
                    let context = match (
                        self.dependent_raw(parser, "PLT_BIT_SWITCH"),
                        self.dependent_raw(parser, "PLT_BIT_SWITCH_PUSH"),
                    ) {
                        (Some(3), Some(1)) => {
                            result.reason = "INST test selected and pulled; outside the empirical normal-operation mapping evidence".into();
                            result.categorical_state = Some("inst_test_selected_and_pulled".into());
                            return result;
                        }
                        (Some(0), Some(0)) => "calibrated_off_unpulled",
                        (Some(_), Some(_)) => "other_test_context",
                        _ => "test_context_unknown",
                    };
                    result.categorical_state = Some(context.into());
                    if context != "calibrated_off_unpulled" {
                        result.reason.push_str(" Master-test context differs from or is missing relative to calibration; this estimate does not establish current display visibility or validity.");
                    }
                }
                // Export floors the normalized value. The interval represented
                // by one raw count may overlap the first registered tick.
                let first = curve.points[0][0];
                let bin = channel
                    .limits
                    .map(|[low, high]| {
                        (high - low) / spec["max_value"].as_u64().unwrap_or(0) as f64
                    })
                    .unwrap_or(0.0);
                let endpoint_overlap =
                    argument < first && bin.is_finite() && argument + bin > first;
                let scale_argument = if endpoint_overlap { first } else { argument };
                match self.indicated_reading(parser, curve, scale_argument) {
                    Ok(value) => {
                        result.reading = Some(value);
                        result.status = match channel.role_status.as_str() {
                            "empirical-registered" => "empirical-display-estimate",
                            "source-model-registered" => "source-model-display-estimate",
                            _ => "source-derived-renderer-checked",
                        }
                        .into();
                        if endpoint_overlap {
                            result.reason.push_str(" Export quantization overlaps the first registered scale endpoint; reading uses that endpoint without extrapolation.");
                        }
                        if let Some(evidence) = &channel.empirical_evidence {
                            let raw = result
                                .raw
                                .as_ref()
                                .and_then(|value| value.as_f64())
                                .unwrap_or(f64::NAN);
                            if raw < evidence.raw_domain[0] || raw > evidence.raw_domain[1] {
                                result.status = "extrapolated-display-estimate".into();
                                result.reason.push_str(" Outside captured calibration range: continued controller linearity is untested; this is an extrapolated estimate, not a verified reading or accuracy bound.");
                            }
                        }
                        if id == "PLT_LIQU_OXY_NEEDLE" {
                            result.categorical_state = Some(
                                match (
                                    self.dependent_raw(parser, "PLT_BIT_SWITCH"),
                                    self.dependent_raw(parser, "PLT_BIT_SWITCH_PUSH"),
                                ) {
                                    (Some(3), Some(1)) => "inst_test_selected_and_pulled",
                                    (Some(3), Some(0)) => "inst_test_selected",
                                    (Some(_), Some(_)) => "inst_test_not_selected",
                                    _ => "test_context_unknown",
                                }
                                .into(),
                            );
                        }
                        if id == "RIO_ELEVATION_TCS" {
                            result.categorical_state = Some(
                                match (
                                    self.dependent_raw(parser, "RIO_HCU_TCS"),
                                    self.dependent_raw(parser, "RIO_HCU_RADAR"),
                                ) {
                                    (Some(1), Some(0)) => "TCS_elevation_indication",
                                    (Some(0), Some(1)) => "commanded_radar_elevation_indication",
                                    _ => "elevation_source_context_unknown",
                                }
                                .into(),
                            );
                        }
                        if id == "PLT_COMP_SYNC_NEEDLE" {
                            result.status = "source-model-normalized-position".into();
                            result.categorical_state = Some(
                                match self.dependent_raw(parser, "PLT_AHRS_MODE") {
                                    Some(0) => "sync_inactive_COMP",
                                    Some(1) => "sync_SLAVED_context",
                                    Some(2) => "sync_inactive_DG",
                                    _ => "sync_mode_context_unknown",
                                }
                                .into(),
                            );
                        }
                    }
                    Err(reason) => result.reason = reason.into(),
                }
            }
        }
        result
    }
}

fn qualify_carry_overlap(result: &mut ReconstructedOutput, drums: &[Option<u64>], reverse: bool) {
    if counters::carry_phase_overlap(drums, reverse) {
        result.reason.push_str(" Carry phases overlap within export quantization; the preceding-numeral estimate is compatible with that overlap, not proven exact ordering.");
        if result.status != "unavailable" {
            result
                .reason
                .push_str(&format!(" Prior qualification: {}.", result.status));
        }
        result.status = "source-derived-carry-phase-overlap-estimate".into();
    }
}

fn qualify_rounding(result: &mut ReconstructedOutput, bounds: [f64; 2], units: &str) {
    if bounds[0] != bounds[1] {
        result.reason.push_str(&format!(" Quantization spans rounded display values {}–{} {units}; the reading uses the rounded interval midpoint.", bounds[0], bounds[1]));
        if result.status != "unavailable" {
            result
                .reason
                .push_str(&format!(" Prior qualification: {}.", result.status));
        }
        result.status = "source-derived-quantization-boundary-estimate".into();
    }
}

fn interpolate(points: &[[f64; 2]], argument: f64) -> Option<f64> {
    if !argument.is_finite() || argument < points.first()?[0] || argument > points.last()?[0] {
        return None;
    }
    if argument == points.last()?[0] {
        return Some(points.last()?[1]);
    }
    let pair = points
        .windows(2)
        .find(|pair| pair[0][0] <= argument && argument < pair[1][0])?;
    Some(
        pair[0][1]
            + (argument - pair[0][0]) / (pair[1][0] - pair[0][0]) * (pair[1][1] - pair[0][1]),
    )
}

fn displayed_radio_preset(text: &str, maximum: u8) -> Option<u8> {
    let digits = text.trim_matches(' ');
    if !(1..=2).contains(&digits.len()) || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let selected = digits.parse::<u8>().ok()?;
    (1..=maximum).contains(&selected).then_some(selected)
}

fn decode_output(parser: &DcsBiosParser, spec: &serde_json::Value) -> Option<serde_json::Value> {
    let address = u16::try_from(spec["address"].as_u64()?).ok()?;
    let offset = usize::from(address);
    match spec["type"].as_str()? {
        "integer" => {
            if !parser.has_observed_bytes(address, 2) {
                return None;
            }
            let mask = u16::try_from(spec["mask"].as_u64()?).ok()?;
            let shift = u32::try_from(spec["shift_by"].as_u64()?).ok()?;
            let maximum = spec["max_value"].as_u64()?;
            let word = u16::from_le_bytes([parser.memory()[offset], parser.memory()[offset + 1]]);
            let raw = (word & mask).checked_shr(shift)?;
            (maximum > 0 && u64::from(raw) <= maximum).then(|| raw.into())
        }
        "string" => {
            let length = usize::try_from(spec["max_length"].as_u64()?).ok()?;
            if !parser.has_observed_bytes(address, length) {
                return None;
            }
            let bytes = &parser.memory()[offset..offset + length];
            let end = bytes.iter().position(|&b| b == 0).unwrap_or(length);
            Some(String::from_utf8_lossy(&bytes[..end]).into_owned().into())
        }
        _ => None,
    }
}

/// Potential interpretation only; actual readings still require all live source
/// and aircraft gates in GaugeReconstructor::observe. No value is decoded here.
pub(super) fn metadata_semantics(
    id: &str,
    index: usize,
    output: &super::OutputDef,
) -> Option<(
    kiki_core::cockpit_metadata::Interpretation,
    Option<String>,
    Vec<kiki_core::cockpit_metadata::EnumLabel>,
)> {
    use kiki_core::cockpit_metadata::{EnumLabel, Interpretation};
    static METADATA_PROFILE: OnceLock<Profile> = OnceLock::new();
    let profile =
        METADATA_PROFILE.get_or_init(|| serde_json::from_str(PROFILE).expect("embedded profile"));
    let channel = profile.channels.get(id)?;
    let spec = channel.outputs.get(index)?;
    let matches = match output {
        super::OutputDef::Integer {
            address,
            mask,
            shift_by,
            max_value,
        } => {
            spec["type"] == "integer"
                && spec["address"].as_u64() == Some(u64::from(*address))
                && spec["mask"].as_u64() == Some(u64::from(*mask))
                && spec["shift_by"].as_u64() == Some(u64::from(*shift_by))
                && spec["max_value"].as_u64() == Some(u64::from(*max_value))
        }
        super::OutputDef::Str {
            address,
            max_length,
        } => {
            spec["type"] == "string"
                && spec["address"].as_u64() == Some(u64::from(*address))
                && spec["max_length"].as_u64() == Some(u64::from(*max_length))
        }
    };
    if !matches {
        return None;
    }
    match channel.method.as_str() {
        "control" => {
            let (_, positions) = controls::POSITIONS.iter().find(|(key, _)| *key == id)?;
            let labels = positions
                .iter()
                .enumerate()
                .map(|(i, label)| EnumLabel {
                    value: i as u16,
                    label: (*label).into(),
                })
                .collect();
            Some((Interpretation::Enum, None, labels))
        }
        "lamp" => Some((Interpretation::Boolean, None, Vec::new())),
        "indicated_curve" | "counter" | "setting" => {
            Some((Interpretation::Number, channel.units.clone(), Vec::new()))
        }
        _ => None,
    }
}

pub(super) fn metadata_profile_fingerprint() -> u64 {
    normalized_fingerprint(PROFILE)
}

#[cfg(test)]
mod tests;
