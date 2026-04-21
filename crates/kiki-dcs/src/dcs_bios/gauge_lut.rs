use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use arc_swap::ArcSwap;
use serde::{Deserialize, Serialize};
use tracing::info;

const GAUGE_LUT_JSON: &str = include_str!("../../../../contracts/aircraft/f-14/gauge-luts.json");

// --- Error type ---

#[derive(Debug, thiserror::Error)]
pub enum GaugeLutError {
    #[error("failed to read gauge LUT file {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to parse gauge LUT JSON from {path}")]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    #[error("gauge LUT validation failed for {control_id}: {reason}")]
    Validation { control_id: String, reason: String },

    #[error("gauge LUT has no entry for control '{control_id}'")]
    ControlNotFound { control_id: String },

    #[error("no calibration point near normalized={normalized:.4} for '{control_id}'")]
    PointNotFound { control_id: String, normalized: f32 },

    #[error("operation not supported for '{control_id}': {reason}")]
    UnsupportedOperation { control_id: String, reason: String },

    #[error("failed to write gauge LUT file {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("cannot remove point: '{control_id}' would have fewer than 2 points")]
    TooFewPoints { control_id: String },

    #[error("failed to serialize gauge LUT JSON for {path}")]
    Serialize {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}

// --- Export types ---

/// Diff entry between two gauge LUT files.
#[derive(Debug)]
pub enum GaugeDiffEntry {
    Added {
        control_id: String,
        entry: GaugeExportEntry,
    },
    Removed {
        control_id: String,
        entry: GaugeExportEntry,
    },
    Changed {
        control_id: String,
        changes: Vec<String>,
    },
}

/// Exportable representation of a gauge LUT file.
#[derive(Debug, Serialize)]
pub struct GaugeLutExport {
    pub version: u32,
    pub aircraft: String,
    pub gauges: BTreeMap<String, GaugeExportEntry>,
}

/// Single gauge entry in an export.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type")]
pub enum GaugeExportEntry {
    #[serde(rename = "linear")]
    Linear {
        scale: f32,
        offset: f32,
        units: String,
    },
    #[serde(rename = "piecewise")]
    Piecewise {
        points: Vec<[f32; 2]>,
        units: String,
    },
}

// --- JSON deserialization types ---

#[derive(Debug, Deserialize, Serialize)]
struct GaugeLutFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    aircraft: String,
    gauges: BTreeMap<String, GaugeEntry>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type")]
enum GaugeEntry {
    #[serde(rename = "linear")]
    Linear {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        domain: String,
        scale: f32,
        offset: f32,
        #[serde(default)]
        units: String,
    },
    #[serde(rename = "piecewise")]
    Piecewise {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        domain: String,
        points: Vec<[f32; 2]>,
        #[serde(default)]
        units: String,
    },
}

// --- Resolved runtime types ---

#[derive(Debug, Clone, Serialize)]
pub enum LutType {
    Linear { scale: f32, offset: f32 },
    Piecewise { point_count: usize },
}

#[derive(Debug, Clone, Serialize)]
pub struct GaugeReading {
    pub control_id: String,
    pub raw: u16,
    pub normalized: f32,
    pub denormalized: f32,
    pub units: String,
    pub lut_type: LutType,
}

#[derive(Debug)]
enum ResolvedGauge {
    Linear {
        scale: f32,
        offset: f32,
        units: String,
    },
    Piecewise {
        points: Vec<[f32; 2]>,
        units: String,
    },
}

#[derive(Debug)]
#[allow(dead_code)] // File variant tracks provenance for diagnostics
enum LutSource {
    Embedded,
    File(PathBuf),
}

#[derive(Debug)]
pub struct GaugeLutStore {
    gauges: HashMap<String, ResolvedGauge>,
    source: LutSource,
}

impl GaugeLutStore {
    pub fn gauge_count(&self) -> usize {
        self.gauges.len()
    }

    pub(crate) fn has_lut(&self, control_id: &str) -> bool {
        self.gauges.contains_key(control_id)
    }

    pub(crate) fn denormalize(&self, control_id: &str, normalized: f32) -> f32 {
        if !normalized.is_finite() {
            return 0.0;
        }

        let gauge = self
            .gauges
            .get(control_id)
            .unwrap_or_else(|| panic!("gauge LUT: unknown control_id: {control_id}"));

        match gauge {
            ResolvedGauge::Linear { scale, offset, .. } => normalized * scale + offset,
            ResolvedGauge::Piecewise { points, .. } => interpolate_piecewise(points, normalized),
        }
    }

    pub(crate) fn denormalize_with_details(
        &self,
        control_id: &str,
        raw: u16,
        max_value: u16,
    ) -> Option<GaugeReading> {
        if max_value == 0 {
            return None;
        }

        let gauge = self.gauges.get(control_id)?;

        let normalized = raw as f32 / max_value as f32;
        let (denormalized, units, lut_type) = match gauge {
            ResolvedGauge::Linear {
                scale,
                offset,
                units,
            } => {
                let d = if normalized.is_finite() {
                    normalized * scale + offset
                } else {
                    0.0
                };
                (
                    d,
                    units.clone(),
                    LutType::Linear {
                        scale: *scale,
                        offset: *offset,
                    },
                )
            }
            ResolvedGauge::Piecewise { points, units } => {
                let d = if normalized.is_finite() {
                    interpolate_piecewise(points, normalized)
                } else {
                    0.0
                };
                (
                    d,
                    units.clone(),
                    LutType::Piecewise {
                        point_count: points.len(),
                    },
                )
            }
        };

        Some(GaugeReading {
            control_id: control_id.to_string(),
            raw,
            normalized,
            denormalized,
            units,
            lut_type,
        })
    }

    pub(crate) fn from_paths(
        gauge_lut_dir: Option<&Path>,
        repo_contracts_dir: Option<&Path>,
    ) -> Arc<Self> {
        let candidates = [gauge_lut_dir, repo_contracts_dir]
            .into_iter()
            .flatten()
            .map(|dir| dir.join("gauge-luts.json"))
            .filter(|p| p.is_file());

        let store_result =
            candidates
                .into_iter()
                .find_map(|path| match std::fs::read_to_string(&path) {
                    Ok(json) => match parse_and_validate_file(&json, &path) {
                        Ok(mut s) => {
                            s.source = LutSource::File(path.clone());
                            info!("Loaded gauge LUTs from: {}", path.display());
                            Some(Arc::new(s))
                        }
                        Err(e) => {
                            tracing::warn!(
                                "gauge LUT file {} failed validation: {e}, trying next",
                                path.display()
                            );
                            None
                        }
                    },
                    Err(e) => {
                        tracing::warn!(
                            "failed to read gauge LUT file {}: {e}, trying next",
                            path.display()
                        );
                        None
                    }
                });

        store_result.unwrap_or_else(|| {
            info!("Using embedded gauge LUTs (no runtime file found)");
            Arc::new(
                parse_and_validate(GAUGE_LUT_JSON)
                    .expect("embedded gauge-luts.json must be valid"),
            )
        })
    }

    pub(crate) fn from_file(path: &Path) -> Result<Arc<Self>, GaugeLutError> {
        let json = std::fs::read_to_string(path).map_err(|source| GaugeLutError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let mut s = parse_and_validate_file(&json, path)?;
        s.source = LutSource::File(path.to_path_buf());
        Ok(Arc::new(s))
    }
}

// --- Static store ---

static LUTS: OnceLock<ArcSwap<GaugeLutStore>> = OnceLock::new();

fn store() -> &'static ArcSwap<GaugeLutStore> {
    LUTS.get_or_init(|| {
        let s = parse_and_validate(GAUGE_LUT_JSON).expect("embedded gauge-luts.json must be valid");
        ArcSwap::from(Arc::new(s))
    })
}

/// Initialize the gauge LUT store from file paths.
///
/// Resolution order:
/// 1. `gauge_lut_dir` / `gauge-luts.json` (user override from AppPaths)
/// 2. `repo_contracts_dir` / `gauge-luts.json` (repo-relative dev path)
/// 3. Embedded fallback via `include_str!()`
pub(crate) fn init(gauge_lut_dir: Option<&Path>, repo_contracts_dir: Option<&Path>) {
    let new_store = GaugeLutStore::from_paths(gauge_lut_dir, repo_contracts_dir);

    match LUTS.set(ArcSwap::from(new_store.clone())) {
        Ok(()) => {}
        Err(_) => {
            tracing::warn!("Gauge LUT store already initialized; swapping to new data");
            store().store(new_store);
        }
    }
}

/// Hot-swap the gauge LUT store from a specific file path.
///
/// On validation failure, the previous good store remains active.
pub fn reload(path: &Path) -> Result<(), GaugeLutError> {
    let s = GaugeLutStore::from_file(path)?;
    store().store(s);
    info!("Reloaded gauge LUTs from: {}", path.display());
    Ok(())
}

/// Snapshot the current gauge LUT store for inspection.
pub fn current_config() -> Arc<GaugeLutStore> {
    store().load_full()
}

/// Read a gauge LUT file and return a structured export.
pub fn export_lut_file(path: &Path) -> Result<GaugeLutExport, GaugeLutError> {
    let json = std::fs::read_to_string(path).map_err(|source| GaugeLutError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let file: GaugeLutFile =
        serde_json::from_str(&json).map_err(|source| GaugeLutError::Parse {
            path: path.to_path_buf(),
            source,
        })?;
    let gauges = file
        .gauges
        .into_iter()
        .map(|(id, entry)| {
            let export_entry = match entry {
                GaugeEntry::Linear {
                    scale,
                    offset,
                    units,
                    ..
                } => GaugeExportEntry::Linear {
                    scale,
                    offset,
                    units,
                },
                GaugeEntry::Piecewise { points, units, .. } => {
                    GaugeExportEntry::Piecewise { points, units }
                }
            };
            (id, export_entry)
        })
        .collect();
    Ok(GaugeLutExport {
        version: file.version,
        aircraft: file.aircraft,
        gauges,
    })
}

/// Compare two gauge LUT files and return a list of differences.
///
/// Reports added, removed, and changed gauges. For piecewise gauges,
/// changes are reported at the individual point level.
pub fn diff_lut_files(path_a: &Path, path_b: &Path) -> Result<Vec<GaugeDiffEntry>, GaugeLutError> {
    let export_a = export_lut_file(path_a)?;
    let export_b = export_lut_file(path_b)?;
    let mut diffs = Vec::new();

    for (id, entry_b) in &export_b.gauges {
        if !export_a.gauges.contains_key(id) {
            diffs.push(GaugeDiffEntry::Added {
                control_id: id.clone(),
                entry: entry_b.clone(),
            });
        }
    }

    for (id, entry_a) in &export_a.gauges {
        if !export_b.gauges.contains_key(id) {
            diffs.push(GaugeDiffEntry::Removed {
                control_id: id.clone(),
                entry: entry_a.clone(),
            });
            continue;
        }
        let entry_b = &export_b.gauges[id];
        let changes = diff_entries(entry_a, entry_b);
        if !changes.is_empty() {
            diffs.push(GaugeDiffEntry::Changed {
                control_id: id.clone(),
                changes,
            });
        }
    }

    diffs.sort_by(|a, b| {
        let id_a = match a {
            GaugeDiffEntry::Added { control_id, .. }
            | GaugeDiffEntry::Removed { control_id, .. }
            | GaugeDiffEntry::Changed { control_id, .. } => control_id,
        };
        let id_b = match b {
            GaugeDiffEntry::Added { control_id, .. }
            | GaugeDiffEntry::Removed { control_id, .. }
            | GaugeDiffEntry::Changed { control_id, .. } => control_id,
        };
        id_a.cmp(id_b)
    });

    Ok(diffs)
}

fn diff_entries(a: &GaugeExportEntry, b: &GaugeExportEntry) -> Vec<String> {
    let mut changes = Vec::new();
    match (a, b) {
        (
            GaugeExportEntry::Linear {
                scale: sa,
                offset: oa,
                units: ua,
            },
            GaugeExportEntry::Linear {
                scale: sb,
                offset: ob,
                units: ub,
            },
        ) => {
            if (sa - sb).abs() > f32::EPSILON {
                changes.push(format!("scale: {sa} -> {sb}"));
            }
            if (oa - ob).abs() > f32::EPSILON {
                changes.push(format!("offset: {oa} -> {ob}"));
            }
            if ua != ub {
                changes.push(format!("units: {ua} -> {ub}"));
            }
        }
        (
            GaugeExportEntry::Piecewise {
                points: pa,
                units: ua,
            },
            GaugeExportEntry::Piecewise {
                points: pb,
                units: ub,
            },
        ) => {
            if ua != ub {
                changes.push(format!("units: {ua} -> {ub}"));
            }
            let set_a: HashMap<u32, f32> = pa.iter().map(|p| (p[0].to_bits(), p[1])).collect();
            let set_b: HashMap<u32, f32> = pb.iter().map(|p| (p[0].to_bits(), p[1])).collect();
            for p in pb {
                let key = p[0].to_bits();
                match set_a.get(&key) {
                    None => changes.push(format!("+ [{:.4}, {:.1}]", p[0], p[1])),
                    Some(old_y) if (old_y - p[1]).abs() > f32::EPSILON => {
                        changes.push(format!(
                            "~ [{:.4}, {:.1}] -> [{:.4}, {:.1}]",
                            p[0], old_y, p[0], p[1]
                        ));
                    }
                    _ => {}
                }
            }
            for p in pa {
                let key = p[0].to_bits();
                if !set_b.contains_key(&key) {
                    changes.push(format!("- [{:.4}, {:.1}]", p[0], p[1]));
                }
            }
        }
        _ => {
            changes.push("type changed".to_string());
        }
    }
    changes
}

// --- Parsing and validation ---

fn parse_and_validate_file(json: &str, path: &Path) -> Result<GaugeLutStore, GaugeLutError> {
    serde_json::from_str::<GaugeLutFile>(json)
        .map_err(|source| GaugeLutError::Parse {
            path: path.to_path_buf(),
            source,
        })
        .and_then(|file| validate_gauges(file.gauges))
}

fn parse_and_validate(json: &str) -> Result<GaugeLutStore, GaugeLutError> {
    let file: GaugeLutFile = serde_json::from_str(json).map_err(|source| GaugeLutError::Parse {
        path: PathBuf::from("<embedded>"),
        source,
    })?;
    validate_gauges(file.gauges)
}

fn validate_gauges(entries: BTreeMap<String, GaugeEntry>) -> Result<GaugeLutStore, GaugeLutError> {
    let mut gauges = HashMap::new();

    for (control_id, entry) in entries {
        let resolved = match entry {
            GaugeEntry::Linear {
                scale,
                offset,
                units,
                ..
            } => ResolvedGauge::Linear {
                scale,
                offset,
                units,
            },
            GaugeEntry::Piecewise { points, units, .. } => {
                if points.len() < 2 {
                    return Err(GaugeLutError::Validation {
                        control_id,
                        reason: format!("need at least 2 points, got {}", points.len()),
                    });
                }
                for point in &points {
                    if !point[0].is_finite() || !point[1].is_finite() {
                        return Err(GaugeLutError::Validation {
                            control_id,
                            reason: "point coordinates must be finite".into(),
                        });
                    }
                }
                for window in points.windows(2) {
                    if window[1][0] <= window[0][0] {
                        return Err(GaugeLutError::Validation {
                            control_id,
                            reason: format!(
                                "points must be strictly increasing in x, but {:.4} >= {:.4}",
                                window[0][0], window[1][0]
                            ),
                        });
                    }
                }
                ResolvedGauge::Piecewise { points, units }
            }
        };
        gauges.insert(control_id, resolved);
    }

    Ok(GaugeLutStore {
        gauges,
        source: LutSource::Embedded,
    })
}

// --- Public API ---

const POINT_TOLERANCE: f32 = 0.001;

fn read_lut_file(path: &Path) -> Result<GaugeLutFile, GaugeLutError> {
    let json = std::fs::read_to_string(path).map_err(|source| GaugeLutError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    serde_json::from_str(&json).map_err(|source| GaugeLutError::Parse {
        path: path.to_path_buf(),
        source,
    })
}

fn atomic_write_lut(path: &Path, file: &GaugeLutFile) -> Result<(), GaugeLutError> {
    let json = serde_json::to_string_pretty(file).map_err(|source| GaugeLutError::Serialize {
        path: path.to_path_buf(),
        source,
    })?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, format!("{json}\n")).map_err(|source| GaugeLutError::Write {
        path: tmp.clone(),
        source,
    })?;
    std::fs::rename(&tmp, path).map_err(|source| GaugeLutError::Write {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(())
}

/// Add or update a calibration point in a piecewise gauge LUT file.
///
/// Only works on piecewise gauges. For an existing point within `POINT_TOLERANCE`
/// of `normalized`, the indicated value is updated. Otherwise a new point is
/// inserted at the correct sorted position.
pub fn set_calibration_point(
    path: &Path,
    control_id: &str,
    normalized: f32,
    indicated: f32,
) -> Result<(), GaugeLutError> {
    if !normalized.is_finite() || !indicated.is_finite() {
        return Err(GaugeLutError::Validation {
            control_id: control_id.to_string(),
            reason: "normalized and indicated values must be finite".into(),
        });
    }
    let mut file = read_lut_file(path)?;
    let entry = file
        .gauges
        .get_mut(control_id)
        .ok_or_else(|| GaugeLutError::ControlNotFound {
            control_id: control_id.to_string(),
        })?;
    match entry {
        GaugeEntry::Piecewise { points, .. } => {
            if let Some(idx) = points
                .iter()
                .position(|p| (p[0] - normalized).abs() < POINT_TOLERANCE)
            {
                points[idx] = [normalized, indicated];
            } else {
                let insert_idx = points
                    .iter()
                    .position(|p| p[0] > normalized)
                    .unwrap_or(points.len());
                points.insert(insert_idx, [normalized, indicated]);
            }
        }
        GaugeEntry::Linear { .. } => {
            return Err(GaugeLutError::UnsupportedOperation {
                control_id: control_id.to_string(),
                reason: "calibration points can only be set on piecewise gauges".to_string(),
            });
        }
    }
    atomic_write_lut(path, &file)
}

/// Remove a calibration point from a piecewise gauge LUT file.
///
/// Finds the point closest to `normalized` within `POINT_TOLERANCE`.
/// Rejects removal if fewer than 2 points would remain.
pub fn remove_calibration_point(
    path: &Path,
    control_id: &str,
    normalized: f32,
) -> Result<(), GaugeLutError> {
    if !normalized.is_finite() {
        return Err(GaugeLutError::Validation {
            control_id: control_id.to_string(),
            reason: "normalized value must be finite".into(),
        });
    }
    let mut file = read_lut_file(path)?;
    let entry = file
        .gauges
        .get_mut(control_id)
        .ok_or_else(|| GaugeLutError::ControlNotFound {
            control_id: control_id.to_string(),
        })?;
    match entry {
        GaugeEntry::Piecewise { points, .. } => {
            let idx = points
                .iter()
                .position(|p| (p[0] - normalized).abs() < POINT_TOLERANCE)
                .ok_or_else(|| GaugeLutError::PointNotFound {
                    control_id: control_id.to_string(),
                    normalized,
                })?;
            if points.len() <= 2 {
                return Err(GaugeLutError::TooFewPoints {
                    control_id: control_id.to_string(),
                });
            }
            points.remove(idx);
        }
        GaugeEntry::Linear { .. } => {
            return Err(GaugeLutError::UnsupportedOperation {
                control_id: control_id.to_string(),
                reason: "calibration points can only be removed from piecewise gauges".to_string(),
            });
        }
    }
    atomic_write_lut(path, &file)
}

/// Reverse lookup: given an indicated (real-world) value, compute the
/// normalized value that maps to it.
///
/// For linear gauges: `(indicated - offset) / scale`.
/// For piecewise gauges: inverse interpolation on the point table, clamped
/// to endpoint normalized values if `indicated` is outside the range.
///
/// Piecewise inverse assumes y-values are monotonically increasing, which
/// holds for all physical cockpit gauges (airspeed, altitude, RPM, etc.).
pub fn inverse_lookup(path: &Path, control_id: &str, indicated: f32) -> Result<f32, GaugeLutError> {
    if !indicated.is_finite() {
        return Ok(0.0);
    }
    let file = read_lut_file(path)?;
    let entry = file
        .gauges
        .get(control_id)
        .ok_or_else(|| GaugeLutError::ControlNotFound {
            control_id: control_id.to_string(),
        })?;
    match entry {
        GaugeEntry::Linear { scale, offset, .. } => {
            if scale.abs() < f32::EPSILON {
                return Err(GaugeLutError::UnsupportedOperation {
                    control_id: control_id.to_string(),
                    reason: "linear gauge has zero scale".to_string(),
                });
            }
            Ok((indicated - offset) / scale)
        }
        GaugeEntry::Piecewise { points, .. } => Ok(inverse_piecewise(points, indicated)),
    }
}

fn inverse_piecewise(points: &[[f32; 2]], y: f32) -> f32 {
    if y <= points[0][1] {
        return points[0][0];
    }
    let last = points.len() - 1;
    if y >= points[last][1] {
        return points[last][0];
    }
    for i in 1..points.len() {
        let (x0, y0) = (points[i - 1][0], points[i - 1][1]);
        let (x1, y1) = (points[i][0], points[i][1]);
        if (y - y0).abs() < f32::EPSILON {
            return x0;
        }
        if y0 <= y && y <= y1 {
            if (y1 - y0).abs() < f32::EPSILON {
                return x0;
            }
            let t = (y - y0) / (y1 - y0);
            return x0 + t * (x1 - x0);
        }
    }
    points[last][0]
}

/// Check if a control has a gauge LUT entry.
pub fn has_lut(control_id: &str) -> bool {
    store().load().has_lut(control_id)
}

/// Denormalize a 0.0-1.0 normalized gauge reading to real-world units.
///
/// # Panics
///
/// Panics if `control_id` is not found in the gauge LUT.
pub fn denormalize(control_id: &str, normalized: f32) -> f32 {
    store().load().denormalize(control_id, normalized)
}

/// Detailed extraction with raw/normalized/denormalized values and metadata.
pub fn denormalize_with_details(
    control_id: &str,
    raw: u16,
    max_value: u16,
) -> Option<GaugeReading> {
    store()
        .load()
        .denormalize_with_details(control_id, raw, max_value)
}

fn interpolate_piecewise(points: &[[f32; 2]], x: f32) -> f32 {
    if x <= points[0][0] {
        return points[0][1];
    }
    let last = points.len() - 1;
    if x >= points[last][0] {
        return points[last][1];
    }

    let idx = match points.binary_search_by(|p| p[0].partial_cmp(&x).unwrap()) {
        Ok(i) => return points[i][1],
        Err(i) => i,
    };

    let (x0, y0) = (points[idx - 1][0], points[idx - 1][1]);
    let (x1, y1) = (points[idx][0], points[idx][1]);
    let t = (x - x0) / (x1 - x0);
    y0 + t * (y1 - y0)
}

#[cfg(test)]
fn reset_for_test() {
    let fresh = Arc::new(
        parse_and_validate(GAUGE_LUT_JSON).expect("embedded gauge-luts.json must be valid"),
    );
    match LUTS.set(ArcSwap::from(fresh.clone())) {
        Ok(()) => {}
        Err(_) => {
            store().store(fresh);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::{parallel, serial};

    // Tests that touch the global gauge LUT store must use the keyed group
    // `gauge_lut_store`:
    //   - #[serial(gauge_lut_store)]   for tests that call init() or reload()
    //   - #[parallel(gauge_lut_store)] for tests that read the store via
    //                                  denormalize() / has_lut() / etc.
    // Unannotated tests are outside this lock — per serial_test 3.3.1 docs,
    // "Tests with neither attribute may run at any time."

    #[test]
    #[parallel(gauge_lut_store)]
    fn test_lut_loads_successfully() {
        assert!(!store().load().gauges.is_empty());
    }

    #[test]
    #[parallel(gauge_lut_store)]
    fn test_linear_denormalize() {
        let result = denormalize("PLT_ENGINE_RPM_L", 0.5);
        assert!((result - 55.0).abs() < 0.01, "got {result}");
    }

    #[test]
    #[parallel(gauge_lut_store)]
    fn test_linear_with_offset() {
        let result = denormalize("PLT_HYD_PRESS_COMB", 0.75);
        assert!((result - 3000.0).abs() < 0.01, "got {result}");
    }

    #[test]
    #[parallel(gauge_lut_store)]
    fn test_piecewise_endpoint_clamp_low() {
        let result = denormalize("PLT_AIRSPEED_NEEDLE", 0.0);
        assert!((result - 0.0).abs() < 0.01, "got {result}");
    }

    #[test]
    #[parallel(gauge_lut_store)]
    fn test_piecewise_endpoint_clamp_high() {
        let result = denormalize("PLT_AIRSPEED_NEEDLE", 1.0);
        assert!((result - 850.0).abs() < 0.01, "got {result}");
    }

    #[test]
    #[parallel(gauge_lut_store)]
    fn test_piecewise_interpolation_midpoint() {
        let result = denormalize("PLT_AIRSPEED_NEEDLE", 0.0825);
        assert!((result - 80.0).abs() < 1.0, "got {result}");
    }

    #[test]
    #[parallel(gauge_lut_store)]
    fn test_piecewise_exact_point() {
        let result = denormalize("PLT_AIRSPEED_NEEDLE", 0.440);
        assert!((result - 300.0).abs() < 0.01, "got {result}");
    }

    #[test]
    #[parallel(gauge_lut_store)]
    fn test_radar_alt_nonlinear() {
        let result = denormalize("PLT_RADARALTI_NEEDLE", 0.50);
        assert!((result - 500.0).abs() < 0.01, "got {result}");
    }

    #[test]
    #[parallel(gauge_lut_store)]
    fn test_tit_nonlinear() {
        let result = denormalize("PLT_ENGINE_TIT_L", 0.50);
        assert!((result - 650.0).abs() < 0.01, "got {result}");
    }

    #[test]
    #[parallel(gauge_lut_store)]
    fn test_aoa_linear() {
        let result = denormalize("PLT_AOA_UNITS", 0.5);
        assert!((result - 15.0).abs() < 0.01, "got {result}");
    }

    #[test]
    #[parallel(gauge_lut_store)]
    fn test_nozzle_linear() {
        let result = denormalize("PLT_ENGINE_NOZZLE_L", 0.6);
        assert!((result - 60.0).abs() < 0.01, "got {result}");
    }

    #[test]
    #[parallel(gauge_lut_store)]
    fn test_nan_returns_zero() {
        assert_eq!(denormalize("PLT_ENGINE_RPM_L", f32::NAN), 0.0);
        assert_eq!(denormalize("PLT_AIRSPEED_NEEDLE", f32::NAN), 0.0);
    }

    #[test]
    #[parallel(gauge_lut_store)]
    fn test_infinity_returns_zero() {
        assert_eq!(denormalize("PLT_ENGINE_RPM_L", f32::INFINITY), 0.0);
        assert_eq!(denormalize("PLT_ENGINE_RPM_L", f32::NEG_INFINITY), 0.0);
    }

    // --- New tests: parse_and_validate ---

    #[test]
    fn test_parse_and_validate_valid_json() {
        let json = r#"{
            "version": 1,
            "aircraft": "TEST",
            "gauges": {
                "TEST_LINEAR": {
                    "type": "linear",
                    "domain": "normalized_0_1",
                    "units": "pct",
                    "scale": 100.0,
                    "offset": 5.0
                },
                "TEST_PIECEWISE": {
                    "type": "piecewise",
                    "domain": "normalized_0_1",
                    "units": "kts",
                    "points": [[0.0, 0.0], [0.5, 250.0], [1.0, 500.0]]
                }
            }
        }"#;
        let store = parse_and_validate(json).unwrap();
        assert_eq!(store.gauges.len(), 2);
        match &store.gauges["TEST_LINEAR"] {
            ResolvedGauge::Linear {
                scale,
                offset,
                units,
            } => {
                assert_eq!(*scale, 100.0);
                assert_eq!(*offset, 5.0);
                assert_eq!(units, "pct");
            }
            _ => panic!("expected Linear"),
        }
        match &store.gauges["TEST_PIECEWISE"] {
            ResolvedGauge::Piecewise { points, units } => {
                assert_eq!(points.len(), 3);
                assert_eq!(units, "kts");
            }
            _ => panic!("expected Piecewise"),
        }
    }

    #[test]
    fn test_parse_and_validate_rejects_single_point() {
        let json = r#"{
            "version": 1,
            "aircraft": "TEST",
            "gauges": {
                "BAD": {
                    "type": "piecewise",
                    "domain": "normalized_0_1",
                    "units": "kts",
                    "points": [[0.0, 0.0]]
                }
            }
        }"#;
        let err = parse_and_validate(json).unwrap_err();
        assert!(matches!(err, GaugeLutError::Validation { .. }));
    }

    #[test]
    fn test_parse_and_validate_rejects_non_monotonic() {
        let json = r#"{
            "version": 1,
            "aircraft": "TEST",
            "gauges": {
                "BAD": {
                    "type": "piecewise",
                    "domain": "normalized_0_1",
                    "units": "kts",
                    "points": [[0.0, 0.0], [0.5, 250.0], [0.3, 500.0]]
                }
            }
        }"#;
        let err = parse_and_validate(json).unwrap_err();
        assert!(matches!(err, GaugeLutError::Validation { .. }));
    }

    // --- New tests: init, reload, current_config ---

    #[test]
    #[serial(gauge_lut_store)]
    fn test_fallback_to_embedded_when_no_file() {
        reset_for_test();
        init(None, None);
        assert!(has_lut("PLT_AIRSPEED_NEEDLE"));
        let result = denormalize("PLT_AIRSPEED_NEEDLE", 0.440);
        assert!((result - 300.0).abs() < 0.01);
    }

    #[test]
    #[serial(gauge_lut_store)]
    fn test_init_from_file() {
        reset_for_test();
        let dir = tempfile::tempdir().unwrap();
        let lut_file = dir.path().join("gauge-luts.json");
        std::fs::write(
            &lut_file,
            r#"{
            "version": 1, "aircraft": "TEST",
            "gauges": {
                "MY_GAUGE": {
                    "type": "linear", "domain": "normalized_0_1",
                    "units": "psi", "scale": 200.0, "offset": 10.0
                }
            }
        }"#,
        )
        .unwrap();
        init(Some(dir.path()), None);
        assert!(has_lut("MY_GAUGE"));
        let result = denormalize("MY_GAUGE", 0.5);
        assert!((result - 110.0).abs() < 0.01);
        reset_for_test();
    }

    #[test]
    #[serial(gauge_lut_store)]
    fn test_reload_swaps_store() {
        reset_for_test();
        let dir = tempfile::tempdir().unwrap();
        let lut_file = dir.path().join("gauge-luts.json");
        std::fs::write(
            &lut_file,
            r#"{
            "version": 1, "aircraft": "TEST",
            "gauges": {
                "G": { "type": "linear", "domain": "normalized_0_1",
                        "units": "x", "scale": 100.0, "offset": 0.0 }
            }
        }"#,
        )
        .unwrap();
        init(Some(dir.path()), None);
        assert!((denormalize("G", 0.5) - 50.0).abs() < 0.01);

        std::fs::write(
            &lut_file,
            r#"{
            "version": 1, "aircraft": "TEST",
            "gauges": {
                "G": { "type": "linear", "domain": "normalized_0_1",
                        "units": "x", "scale": 200.0, "offset": 0.0 }
            }
        }"#,
        )
        .unwrap();
        reload(&lut_file).unwrap();
        assert!((denormalize("G", 0.5) - 100.0).abs() < 0.01);
        reset_for_test();
    }

    #[test]
    #[serial(gauge_lut_store)]
    fn test_reload_validation_error_keeps_old() {
        reset_for_test();
        let dir = tempfile::tempdir().unwrap();
        let lut_file = dir.path().join("gauge-luts.json");
        std::fs::write(
            &lut_file,
            r#"{
            "version": 1, "aircraft": "TEST",
            "gauges": {
                "G": { "type": "linear", "domain": "normalized_0_1",
                        "units": "x", "scale": 100.0, "offset": 0.0 }
            }
        }"#,
        )
        .unwrap();
        init(Some(dir.path()), None);
        let old_val = denormalize("G", 0.5);

        let bad_file = dir.path().join("bad.json");
        std::fs::write(
            &bad_file,
            r#"{
            "version": 1, "aircraft": "TEST",
            "gauges": {
                "G": { "type": "piecewise", "domain": "normalized_0_1",
                        "units": "x", "points": [[0.0, 0.0]] }
            }
        }"#,
        )
        .unwrap();
        assert!(reload(&bad_file).is_err());
        assert!((denormalize("G", 0.5) - old_val).abs() < 0.01);
        reset_for_test();
    }

    #[test]
    #[serial(gauge_lut_store)]
    fn test_current_config_returns_snapshot() {
        reset_for_test();
        init(None, None);
        let config = current_config();
        assert!(!config.gauges.is_empty());
    }

    // --- New tests: denormalize_with_details ---

    #[test]
    #[parallel(gauge_lut_store)]
    fn test_denormalize_with_details_linear() {
        let reading =
            denormalize_with_details("PLT_ENGINE_RPM_L", 32768, 65535).expect("should find LUT");
        assert_eq!(reading.raw, 32768);
        assert!((reading.normalized - 0.5).abs() < 0.001);
        assert!((reading.denormalized - 55.0).abs() < 0.5);
        assert_eq!(reading.units, "pct");
        assert!(matches!(reading.lut_type, LutType::Linear { .. }));
    }

    #[test]
    #[parallel(gauge_lut_store)]
    fn test_denormalize_with_details_piecewise() {
        let reading =
            denormalize_with_details("PLT_AIRSPEED_NEEDLE", 28836, 65535).expect("should find LUT");
        assert_eq!(reading.raw, 28836);
        assert!(reading.normalized > 0.0);
        assert!(reading.denormalized > 0.0);
        assert_eq!(reading.units, "kts");
        assert!(matches!(reading.lut_type, LutType::Piecewise { .. }));
    }

    #[test]
    #[parallel(gauge_lut_store)]
    fn test_denormalize_with_details_unknown_control() {
        let reading = denormalize_with_details("DOES_NOT_EXIST", 100, 65535);
        assert!(reading.is_none());
    }

    #[test]
    #[parallel(gauge_lut_store)]
    fn test_denormalize_with_details_zero_max_value() {
        let reading = denormalize_with_details("PLT_ENGINE_RPM_L", 100, 0);
        assert!(reading.is_none());
    }

    #[test]
    fn test_parse_and_validate_rejects_nan_points() {
        let json = r#"{
            "version": 1,
            "aircraft": "TEST",
            "gauges": {
                "BAD": {
                    "type": "piecewise",
                    "domain": "normalized_0_1",
                    "units": "kts",
                    "points": [[0.0, 0.0], [null, 250.0], [1.0, 500.0]]
                }
            }
        }"#;
        assert!(parse_and_validate(json).is_err());
    }

    #[test]
    fn test_round_trip_serialization() {
        let json = r#"{
            "version": 1,
            "aircraft": "TEST",
            "gauges": {
                "TEST_LINEAR": {
                    "type": "linear",
                    "domain": "normalized_0_1",
                    "units": "pct",
                    "scale": 100.0,
                    "offset": 5.0
                },
                "TEST_PIECEWISE": {
                    "type": "piecewise",
                    "domain": "normalized_0_1",
                    "units": "kts",
                    "points": [[0.0, 0.0], [0.5, 250.0], [1.0, 500.0]]
                }
            }
        }"#;
        let file: GaugeLutFile = serde_json::from_str(json).unwrap();
        assert_eq!(file.version, 1);
        assert_eq!(file.aircraft, "TEST");
        assert_eq!(file.gauges.len(), 2);
        let re_serialized = serde_json::to_string_pretty(&file).unwrap();
        let re_parsed: GaugeLutFile = serde_json::from_str(&re_serialized).unwrap();
        assert_eq!(re_parsed.version, 1);
        assert_eq!(re_parsed.aircraft, "TEST");
        assert_eq!(re_parsed.gauges.len(), 2);
    }

    #[test]
    fn test_export_lut_file() {
        let dir = tempfile::tempdir().unwrap();
        let lut_file = dir.path().join("gauge-luts.json");
        std::fs::write(
            &lut_file,
            r#"{
        "version": 1, "aircraft": "TEST",
        "gauges": {
            "B_GAUGE": {
                "type": "linear", "domain": "normalized_0_1",
                "units": "psi", "scale": 200.0, "offset": 10.0
            },
            "A_GAUGE": {
                "type": "piecewise", "domain": "normalized_0_1",
                "units": "kts", "points": [[0.0, 0.0], [0.5, 250.0], [1.0, 500.0]]
            }
        }
    }"#,
        )
        .unwrap();
        let export = export_lut_file(&lut_file).unwrap();
        assert_eq!(export.version, 1);
        assert_eq!(export.aircraft, "TEST");
        assert_eq!(export.gauges.len(), 2);
        let keys: Vec<&String> = export.gauges.keys().collect();
        assert_eq!(keys, vec!["A_GAUGE", "B_GAUGE"]);
        match &export.gauges["A_GAUGE"] {
            GaugeExportEntry::Piecewise { points, units } => {
                assert_eq!(points.len(), 3);
                assert_eq!(units, "kts");
            }
            _ => panic!("expected Piecewise"),
        }
        match &export.gauges["B_GAUGE"] {
            GaugeExportEntry::Linear {
                scale,
                offset,
                units,
            } => {
                assert_eq!(*scale, 200.0);
                assert_eq!(*offset, 10.0);
                assert_eq!(units, "psi");
            }
            _ => panic!("expected Linear"),
        }
    }

    #[test]
    fn test_export_lut_file_not_found() {
        let result = export_lut_file(Path::new("/nonexistent/gauge-luts.json"));
        assert!(result.is_err());
        assert!(matches!(result.unwrap_err(), GaugeLutError::Io { .. }));
    }

    #[test]
    fn test_set_calibration_point_insert() {
        let dir = tempfile::tempdir().unwrap();
        let lut_file = dir.path().join("gauge-luts.json");
        std::fs::write(
            &lut_file,
            r#"{
        "version": 1, "aircraft": "TEST",
        "gauges": {
            "G": {
                "type": "piecewise", "domain": "normalized_0_1",
                "units": "kts",
                "points": [[0.0, 0.0], [0.5, 250.0], [1.0, 500.0]]
            }
        }
    }"#,
        )
        .unwrap();
        set_calibration_point(&lut_file, "G", 0.25, 125.0).unwrap();
        let export = export_lut_file(&lut_file).unwrap();
        match &export.gauges["G"] {
            GaugeExportEntry::Piecewise { points, .. } => {
                assert_eq!(points.len(), 4);
                assert!((points[1][0] - 0.25).abs() < 0.001);
                assert!((points[1][1] - 125.0).abs() < 0.01);
            }
            _ => panic!("expected Piecewise"),
        }
    }

    #[test]
    fn test_set_calibration_point_update_existing() {
        let dir = tempfile::tempdir().unwrap();
        let lut_file = dir.path().join("gauge-luts.json");
        std::fs::write(
            &lut_file,
            r#"{
        "version": 1, "aircraft": "TEST",
        "gauges": {
            "G": {
                "type": "piecewise", "domain": "normalized_0_1",
                "units": "kts",
                "points": [[0.0, 0.0], [0.5, 250.0], [1.0, 500.0]]
            }
        }
    }"#,
        )
        .unwrap();
        set_calibration_point(&lut_file, "G", 0.5, 260.0).unwrap();
        let export = export_lut_file(&lut_file).unwrap();
        match &export.gauges["G"] {
            GaugeExportEntry::Piecewise { points, .. } => {
                assert_eq!(points.len(), 3);
                assert!((points[1][1] - 260.0).abs() < 0.01);
            }
            _ => panic!("expected Piecewise"),
        }
    }

    #[test]
    fn test_set_calibration_point_rejects_linear() {
        let dir = tempfile::tempdir().unwrap();
        let lut_file = dir.path().join("gauge-luts.json");
        std::fs::write(
            &lut_file,
            r#"{
        "version": 1, "aircraft": "TEST",
        "gauges": {
            "G": {
                "type": "linear", "domain": "normalized_0_1",
                "units": "psi", "scale": 100.0, "offset": 0.0
            }
        }
    }"#,
        )
        .unwrap();
        let err = set_calibration_point(&lut_file, "G", 0.5, 50.0).unwrap_err();
        assert!(matches!(err, GaugeLutError::UnsupportedOperation { .. }));
    }

    #[test]
    fn test_set_calibration_point_rejects_unknown_control() {
        let dir = tempfile::tempdir().unwrap();
        let lut_file = dir.path().join("gauge-luts.json");
        std::fs::write(
            &lut_file,
            r#"{
        "version": 1, "aircraft": "TEST",
        "gauges": {
            "G": {
                "type": "piecewise", "domain": "normalized_0_1",
                "units": "kts",
                "points": [[0.0, 0.0], [0.5, 250.0], [1.0, 500.0]]
            }
        }
    }"#,
        )
        .unwrap();
        let err = set_calibration_point(&lut_file, "NONEXISTENT", 0.5, 50.0).unwrap_err();
        assert!(matches!(err, GaugeLutError::ControlNotFound { .. }));
    }

    #[test]
    fn test_remove_calibration_point() {
        let dir = tempfile::tempdir().unwrap();
        let lut_file = dir.path().join("gauge-luts.json");
        std::fs::write(
            &lut_file,
            r#"{
        "version": 1, "aircraft": "TEST",
        "gauges": {
            "G": {
                "type": "piecewise", "domain": "normalized_0_1",
                "units": "kts",
                "points": [[0.0, 0.0], [0.5, 250.0], [1.0, 500.0]]
            }
        }
    }"#,
        )
        .unwrap();
        remove_calibration_point(&lut_file, "G", 0.5).unwrap();
        let export = export_lut_file(&lut_file).unwrap();
        match &export.gauges["G"] {
            GaugeExportEntry::Piecewise { points, .. } => {
                assert_eq!(points.len(), 2);
                assert!((points[0][0] - 0.0).abs() < 0.001);
                assert!((points[1][0] - 1.0).abs() < 0.001);
            }
            _ => panic!("expected Piecewise"),
        }
    }

    #[test]
    fn test_remove_calibration_point_rejects_too_few() {
        let dir = tempfile::tempdir().unwrap();
        let lut_file = dir.path().join("gauge-luts.json");
        std::fs::write(
            &lut_file,
            r#"{
        "version": 1, "aircraft": "TEST",
        "gauges": {
            "G": {
                "type": "piecewise", "domain": "normalized_0_1",
                "units": "kts",
                "points": [[0.0, 0.0], [1.0, 500.0]]
            }
        }
    }"#,
        )
        .unwrap();
        let err = remove_calibration_point(&lut_file, "G", 0.0).unwrap_err();
        assert!(matches!(err, GaugeLutError::TooFewPoints { .. }));
    }

    #[test]
    fn test_remove_calibration_point_rejects_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let lut_file = dir.path().join("gauge-luts.json");
        std::fs::write(
            &lut_file,
            r#"{
        "version": 1, "aircraft": "TEST",
        "gauges": {
            "G": {
                "type": "piecewise", "domain": "normalized_0_1",
                "units": "kts",
                "points": [[0.0, 0.0], [0.5, 250.0], [1.0, 500.0]]
            }
        }
    }"#,
        )
        .unwrap();
        let err = remove_calibration_point(&lut_file, "G", 0.75).unwrap_err();
        assert!(matches!(err, GaugeLutError::PointNotFound { .. }));
    }

    #[test]
    fn test_remove_calibration_point_rejects_linear() {
        let dir = tempfile::tempdir().unwrap();
        let lut_file = dir.path().join("gauge-luts.json");
        std::fs::write(
            &lut_file,
            r#"{
        "version": 1, "aircraft": "TEST",
        "gauges": {
            "G": {
                "type": "linear", "domain": "normalized_0_1",
                "units": "psi", "scale": 100.0, "offset": 0.0
            }
        }
    }"#,
        )
        .unwrap();
        let err = remove_calibration_point(&lut_file, "G", 0.5).unwrap_err();
        assert!(matches!(err, GaugeLutError::UnsupportedOperation { .. }));
    }

    #[test]
    fn test_inverse_lookup_linear() {
        let dir = tempfile::tempdir().unwrap();
        let lut_file = dir.path().join("gauge-luts.json");
        std::fs::write(
            &lut_file,
            r#"{
        "version": 1, "aircraft": "TEST",
        "gauges": {
            "G": {
                "type": "linear", "domain": "normalized_0_1",
                "units": "psi", "scale": 200.0, "offset": 10.0
            }
        }
    }"#,
        )
        .unwrap();
        let norm = inverse_lookup(&lut_file, "G", 110.0).unwrap();
        assert!((norm - 0.5).abs() < 0.001, "got {norm}");
    }

    #[test]
    fn test_inverse_lookup_piecewise_midpoint() {
        let dir = tempfile::tempdir().unwrap();
        let lut_file = dir.path().join("gauge-luts.json");
        std::fs::write(
            &lut_file,
            r#"{
        "version": 1, "aircraft": "TEST",
        "gauges": {
            "G": {
                "type": "piecewise", "domain": "normalized_0_1",
                "units": "kts",
                "points": [[0.0, 0.0], [0.5, 250.0], [1.0, 500.0]]
            }
        }
    }"#,
        )
        .unwrap();
        let norm = inverse_lookup(&lut_file, "G", 125.0).unwrap();
        assert!((norm - 0.25).abs() < 0.001, "got {norm}");
    }

    #[test]
    fn test_inverse_lookup_piecewise_clamp_low() {
        let dir = tempfile::tempdir().unwrap();
        let lut_file = dir.path().join("gauge-luts.json");
        std::fs::write(
            &lut_file,
            r#"{
        "version": 1, "aircraft": "TEST",
        "gauges": {
            "G": {
                "type": "piecewise", "domain": "normalized_0_1",
                "units": "kts",
                "points": [[0.0, 0.0], [0.5, 250.0], [1.0, 500.0]]
            }
        }
    }"#,
        )
        .unwrap();
        let norm = inverse_lookup(&lut_file, "G", -10.0).unwrap();
        assert!((norm - 0.0).abs() < 0.001, "got {norm}");
    }

    #[test]
    fn test_inverse_lookup_piecewise_clamp_high() {
        let dir = tempfile::tempdir().unwrap();
        let lut_file = dir.path().join("gauge-luts.json");
        std::fs::write(
            &lut_file,
            r#"{
        "version": 1, "aircraft": "TEST",
        "gauges": {
            "G": {
                "type": "piecewise", "domain": "normalized_0_1",
                "units": "kts",
                "points": [[0.0, 0.0], [0.5, 250.0], [1.0, 500.0]]
            }
        }
    }"#,
        )
        .unwrap();
        let norm = inverse_lookup(&lut_file, "G", 600.0).unwrap();
        assert!((norm - 1.0).abs() < 0.001, "got {norm}");
    }

    #[test]
    fn test_inverse_lookup_piecewise_exact_point() {
        let dir = tempfile::tempdir().unwrap();
        let lut_file = dir.path().join("gauge-luts.json");
        std::fs::write(
            &lut_file,
            r#"{
        "version": 1, "aircraft": "TEST",
        "gauges": {
            "G": {
                "type": "piecewise", "domain": "normalized_0_1",
                "units": "kts",
                "points": [[0.0, 0.0], [0.5, 250.0], [1.0, 500.0]]
            }
        }
    }"#,
        )
        .unwrap();
        let norm = inverse_lookup(&lut_file, "G", 250.0).unwrap();
        assert!((norm - 0.5).abs() < 0.001, "got {norm}");
    }

    #[test]
    fn test_inverse_lookup_unknown_control() {
        let dir = tempfile::tempdir().unwrap();
        let lut_file = dir.path().join("gauge-luts.json");
        std::fs::write(
            &lut_file,
            r#"{"version": 1, "aircraft": "TEST", "gauges": {}}"#,
        )
        .unwrap();
        let err = inverse_lookup(&lut_file, "NOPE", 100.0).unwrap_err();
        assert!(matches!(err, GaugeLutError::ControlNotFound { .. }));
    }

    #[test]
    fn test_diff_identical_files() {
        let dir = tempfile::tempdir().unwrap();
        let file_a = dir.path().join("a.json");
        let json = r#"{
            "version": 1, "aircraft": "TEST",
            "gauges": {
                "G": {
                    "type": "piecewise", "domain": "normalized_0_1",
                    "units": "kts",
                    "points": [[0.0, 0.0], [1.0, 500.0]]
                }
            }
        }"#;
        std::fs::write(&file_a, json).unwrap();
        let file_b = dir.path().join("b.json");
        std::fs::write(&file_b, json).unwrap();
        let diffs = diff_lut_files(&file_a, &file_b).unwrap();
        assert!(diffs.is_empty());
    }

    #[test]
    fn test_diff_added_gauge() {
        let dir = tempfile::tempdir().unwrap();
        let file_a = dir.path().join("a.json");
        std::fs::write(&file_a, r#"{"version":1,"aircraft":"TEST","gauges":{}}"#).unwrap();
        let file_b = dir.path().join("b.json");
        std::fs::write(
            &file_b,
            r#"{"version":1,"aircraft":"TEST","gauges":{
            "NEW": {"type":"linear","units":"psi","scale":100.0,"offset":0.0}
        }}"#,
        )
        .unwrap();
        let diffs = diff_lut_files(&file_a, &file_b).unwrap();
        assert_eq!(diffs.len(), 1);
        assert!(
            matches!(&diffs[0], GaugeDiffEntry::Added { control_id, .. } if control_id == "NEW")
        );
    }

    #[test]
    fn test_diff_removed_gauge() {
        let dir = tempfile::tempdir().unwrap();
        let file_a = dir.path().join("a.json");
        std::fs::write(
            &file_a,
            r#"{"version":1,"aircraft":"TEST","gauges":{
            "OLD": {"type":"linear","units":"psi","scale":100.0,"offset":0.0}
        }}"#,
        )
        .unwrap();
        let file_b = dir.path().join("b.json");
        std::fs::write(&file_b, r#"{"version":1,"aircraft":"TEST","gauges":{}}"#).unwrap();
        let diffs = diff_lut_files(&file_a, &file_b).unwrap();
        assert_eq!(diffs.len(), 1);
        assert!(
            matches!(&diffs[0], GaugeDiffEntry::Removed { control_id, .. } if control_id == "OLD")
        );
    }

    #[test]
    fn test_diff_changed_piecewise_points() {
        let dir = tempfile::tempdir().unwrap();
        let file_a = dir.path().join("a.json");
        std::fs::write(
            &file_a,
            r#"{"version":1,"aircraft":"TEST","gauges":{
            "G": {"type":"piecewise","units":"kts","points":[[0.0,0.0],[0.5,250.0],[1.0,500.0]]}
        }}"#,
        )
        .unwrap();
        let file_b = dir.path().join("b.json");
        std::fs::write(
            &file_b,
            r#"{"version":1,"aircraft":"TEST","gauges":{
            "G": {"type":"piecewise","units":"kts","points":[[0.0,0.0],[0.5,260.0],[1.0,500.0]]}
        }}"#,
        )
        .unwrap();
        let diffs = diff_lut_files(&file_a, &file_b).unwrap();
        assert_eq!(diffs.len(), 1);
        assert!(
            matches!(&diffs[0], GaugeDiffEntry::Changed { control_id, .. } if control_id == "G")
        );
    }
}
