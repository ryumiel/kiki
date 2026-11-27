//! Generic DCS-BIOS JSON control definition loader.
//!
//! Loads control definitions directly from native DCS-BIOS JSON files
//! at runtime, eliminating the need for hand-maintained catalog JSONs.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use thiserror::Error;

/// Error type for DCS-BIOS JSON loading operations.
#[derive(Debug, Error)]
pub enum JsonLoaderError {
    #[error("failed to read DCS-BIOS JSON {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse DCS-BIOS JSON {path}")]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("unknown aircraft variant: {0}")]
    UnknownAircraft(String),
}

/// A single DCS-BIOS control definition loaded from native JSON.
#[derive(Debug, Clone)]
pub struct ControlDef {
    pub identifier: String,
    pub category: String,
    pub description: String,
    pub outputs: Vec<OutputDef>,
}

/// Output definition for a DCS-BIOS control.
#[derive(Debug, Clone)]
pub enum OutputDef {
    /// Integer output with address, mask, shift, and max value.
    Integer {
        address: u16,
        mask: u16,
        shift_by: u8,
        max_value: u16,
    },
    /// String output with address and max length in bytes.
    Str { address: u16, max_length: u16 },
}

// --- JSON deserialization types (internal) ---

/// Each module JSON: `{ "Category": { "CONTROL_ID": RawControl, ... }, ... }`
type ModuleFile = HashMap<String, HashMap<String, RawControl>>;

/// AircraftAliases.json: `{ "F-14B": ["CommonData", "F-14", "NS430"], ... }`
type AircraftAliases = HashMap<String, Vec<String>>;

#[derive(Deserialize)]
struct RawControl {
    identifier: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    outputs: Vec<RawOutput>,
}

#[derive(Deserialize)]
struct RawOutput {
    address: u16,
    #[serde(default)]
    mask: Option<u16>,
    #[serde(default)]
    max_value: Option<u16>,
    #[serde(default)]
    shift_by: Option<u8>,
    #[serde(default)]
    max_length: Option<u16>,
    #[serde(rename = "type", default)]
    output_type: Option<String>,
}

impl RawOutput {
    fn into_output_def(self) -> OutputDef {
        if self.output_type.as_deref() == Some("string") {
            OutputDef::Str {
                address: self.address,
                max_length: self.max_length.unwrap_or(1),
            }
        } else {
            OutputDef::Integer {
                address: self.address,
                mask: self.mask.unwrap_or(u16::MAX),
                shift_by: self.shift_by.unwrap_or(0),
                max_value: self.max_value.unwrap_or(u16::MAX),
            }
        }
    }
}

/// Load all DCS-BIOS controls for a given aircraft variant.
///
/// Resolves the variant via `AircraftAliases.json`, then loads
/// `MetadataStart.json` plus each module JSON, merging all controls
/// into a single flat `HashMap` keyed by control identifier.
pub fn load_aircraft_controls(
    aircraft_name: &str,
    base_dir: &Path,
) -> Result<HashMap<String, ControlDef>, JsonLoaderError> {
    let aliases_path = base_dir.join("AircraftAliases.json");
    let aliases_json =
        std::fs::read_to_string(&aliases_path).map_err(|source| JsonLoaderError::Io {
            path: aliases_path.clone(),
            source,
        })?;
    let aliases: AircraftAliases =
        serde_json::from_str(&aliases_json).map_err(|source| JsonLoaderError::Parse {
            path: aliases_path.clone(),
            source,
        })?;

    let modules = aliases
        .get(aircraft_name)
        .ok_or_else(|| JsonLoaderError::UnknownAircraft(aircraft_name.to_string()))?;

    let mut controls = HashMap::new();

    // Always load MetadataStart for _ACFT_NAME etc.
    load_module_file(base_dir, "MetadataStart", &mut controls)?;

    for module_name in modules {
        load_module_file(base_dir, module_name, &mut controls)?;
    }

    Ok(controls)
}

fn load_module_file(
    base_dir: &Path,
    module_name: &str,
    controls: &mut HashMap<String, ControlDef>,
) -> Result<(), JsonLoaderError> {
    let path = base_dir.join(format!("{module_name}.json"));
    let json = std::fs::read_to_string(&path).map_err(|source| JsonLoaderError::Io {
        path: path.clone(),
        source,
    })?;
    let module: ModuleFile =
        serde_json::from_str(&json).map_err(|source| JsonLoaderError::Parse {
            path: path.clone(),
            source,
        })?;

    for (_category, category_controls) in module {
        for (_id, raw) in category_controls {
            let def = ControlDef {
                identifier: raw.identifier.clone(),
                category: raw.category,
                description: raw.description,
                outputs: raw
                    .outputs
                    .into_iter()
                    .map(|o| o.into_output_def())
                    .collect(),
            };
            controls.insert(raw.identifier, def);
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn dcs_bios_json_dir() -> PathBuf {
        std::env::current_dir()
            .expect("test package directory")
            .join("../../third_party/dcs-bios/Scripts/DCS-BIOS/doc/json")
    }

    #[test]
    fn test_load_f14b_has_all_required_controls() {
        let controls = load_aircraft_controls("F-14B", &dcs_bios_json_dir()).unwrap();

        let required = [
            "PLT_AIRSPEED_NEEDLE",
            "PLT_AIRSPEED_INNER",
            "PLT_ALTIMETER_NEEDLE",
            "PLT_ALT_METER_10000",
            "PLT_ALT_METER_1000",
            "PLT_ALT_METER_100",
            "PLT_AOA_UNITS",
            "PLT_AOA_FAST",
            "PLT_AOA_OPT",
            "PLT_AOA_SLOW",
            "PLT_GEAR_LEVER",
            "PLT_GEAR_NOSE_IND",
            "PLT_GEAR_L_IND",
            "PLT_GEAR_R_IND",
            "PLT_GEAR_NOSE_IND_L",
            "PLT_GEAR_L_IND_L",
            "PLT_GEAR_R_IND_L",
            "PLT_HOOK_LEVER",
            "EXT_HOOK",
            "PLT_FLAPS_LEVER",
            "PLT_FLAPS_IND",
            "EXT_WOW_NOSE",
            "EXT_WOW_LEFT",
            "EXT_WOW_RIGHT",
            "PLT_FUEL_TOTAL_DISP",
            "PLT_RADARALTI_NEEDLE",
            "PLT_ENGINE_RPM_L",
            "PLT_ENGINE_RPM_R",
            "PLT_ENGINE_TIT_L",
            "PLT_ENGINE_TIT_R",
            "PLT_ENGINE_NOZZLE_L",
            "PLT_ENGINE_NOZZLE_R",
            "AFTERBURNER_ZONE_LEFT",
            "AFTERBURNER_ZONE_RIGHT",
            "PLT_HYD_PRESS_COMB",
            "PLT_HYD_PRESS_FLY",
            "PLT_L_GEN_SW",
            "PLT_R_GEN_SW",
            "PLT_EMERG_GEN_SW",
            "PLT_AFCS_PITCH",
            "PLT_AFCS_ROLL",
            "PLT_MASTER_CAUTION",
            "PLT_MASTER_ARM_SW",
            "PLT_SPDBRK_IND",
            "PLT_SPOILER_IND_IL",
            "PLT_SPOILER_IND_IR",
            "PLT_WARN_BINGO",
            "PLT_WARN_LGEN",
            "PLT_WARN_RGEN",
            "PLT_WARN_LFUELLOW",
            "PLT_WARN_RFUELLOW",
            "PLT_GUN_RATE_HIGH",
            "PLT_GUN_RATE_LOW",
        ];

        for id in &required {
            assert!(controls.contains_key(*id), "missing required control: {id}");
        }
    }

    #[test]
    fn test_airspeed_needle_output_def() {
        let controls = load_aircraft_controls("F-14B", &dcs_bios_json_dir()).unwrap();
        let needle = controls
            .get("PLT_AIRSPEED_NEEDLE")
            .expect("PLT_AIRSPEED_NEEDLE missing");

        match &needle.outputs[0] {
            OutputDef::Integer {
                address,
                mask,
                shift_by,
                max_value,
            } => {
                assert!(*address > 0, "address should be nonzero");
                assert!(*max_value > 0, "max_value should be nonzero");
                assert_eq!(*shift_by, 0);
                assert_eq!(*mask, u16::MAX);
            }
            _ => panic!("PLT_AIRSPEED_NEEDLE should be an integer output"),
        }
    }

    #[test]
    fn test_acft_name_is_string_output() {
        let controls = load_aircraft_controls("F-14B", &dcs_bios_json_dir()).unwrap();
        let acft = controls.get("_ACFT_NAME").expect("_ACFT_NAME missing");

        match &acft.outputs[0] {
            OutputDef::Str {
                address,
                max_length,
            } => {
                assert_eq!(*address, 0);
                assert_eq!(*max_length, 24);
            }
            _ => panic!("_ACFT_NAME should be a string output"),
        }
    }

    #[test]
    fn test_aliases_resolve_f14b() {
        let aliases_path = dcs_bios_json_dir().join("AircraftAliases.json");
        let json = std::fs::read_to_string(&aliases_path).unwrap();
        let aliases: AircraftAliases = serde_json::from_str(&json).unwrap();
        let modules = aliases.get("F-14B").expect("F-14B should be in aliases");
        assert!(modules.contains(&"CommonData".to_string()));
        assert!(modules.contains(&"F-14".to_string()));
    }

    #[test]
    fn test_commondata_controls_present() {
        let controls = load_aircraft_controls("F-14B", &dcs_bios_json_dir()).unwrap();
        assert!(
            controls.contains_key("ALT_MSL_FT"),
            "missing CommonData control ALT_MSL_FT"
        );
        assert!(
            controls.contains_key("HDG_DEG"),
            "missing CommonData control HDG_DEG"
        );
    }

    #[test]
    fn test_unknown_aircraft_returns_error() {
        let result = load_aircraft_controls("NONEXISTENT_AIRCRAFT_XYZ", &dcs_bios_json_dir());
        assert!(result.is_err());
        match result.unwrap_err() {
            JsonLoaderError::UnknownAircraft(name) => {
                assert_eq!(name, "NONEXISTENT_AIRCRAFT_XYZ");
            }
            e => panic!("expected UnknownAircraft, got: {e}"),
        }
    }

    #[test]
    fn test_io_error_preserves_path() {
        let missing_dir = PathBuf::from("nonexistent-directory-for-test-io-path-context");
        let result = load_aircraft_controls("F-14B", &missing_dir);
        match result.unwrap_err() {
            JsonLoaderError::Io { path, source: _ } => {
                assert!(
                    path.to_string_lossy().contains("AircraftAliases.json"),
                    "expected path to include AircraftAliases.json, got: {path:?}"
                );
            }
            e => panic!("expected Io, got: {e}"),
        }
    }

    #[test]
    fn test_parse_error_on_invalid_aliases_file() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("AircraftAliases.json"), "not json").unwrap();

        let result = load_aircraft_controls("F-14B", dir.path());
        match result.unwrap_err() {
            JsonLoaderError::Parse { path, source: _ } => {
                assert!(
                    path.to_string_lossy().contains("AircraftAliases.json"),
                    "expected path to include AircraftAliases.json, got: {path:?}"
                );
            }
            e => panic!("expected Parse, got: {e}"),
        }
    }

    #[test]
    fn test_parse_error_on_invalid_module_file() {
        let dir = tempdir().unwrap();
        std::fs::write(
            dir.path().join("AircraftAliases.json"),
            r#"{"TestAircraft": []}"#,
        )
        .unwrap();
        std::fs::write(dir.path().join("MetadataStart.json"), "not json").unwrap();

        let result = load_aircraft_controls("TestAircraft", dir.path());
        match result.unwrap_err() {
            JsonLoaderError::Parse { path, source: _ } => {
                assert!(
                    path.to_string_lossy().contains("MetadataStart.json"),
                    "expected path to include MetadataStart.json, got: {path:?}"
                );
            }
            e => panic!("expected Parse, got: {e}"),
        }
    }
}
