use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::PathBuf;

use serde::Deserialize;

use super::f14_addresses::F14Addresses;
use super::telemetry::AddressDef;

const TELEMETRY_CONTROL_IDS: [&str; 26] = [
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
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RuntimeAddressDef {
    address: u16,
    mask: u16,
    shift: u8,
    max_value: u16,
}

type RuntimeWordSpec = (u16, u16, u8, u16);

#[derive(Debug, Deserialize)]
struct RuntimeControl {
    outputs: Vec<RuntimeOutput>,
}

#[derive(Debug, Deserialize)]
struct RuntimeOutput {
    address: u16,
    mask: Option<u16>,
    #[serde(rename = "shift_by")]
    shift: Option<u8>,
    max_value: Option<u16>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogFile {
    controls: Vec<CatalogControl>,
}

#[derive(Debug, Deserialize)]
struct CatalogControl {
    id: String,
    read: CatalogRead,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogRead {
    address: u16,
    mask: Option<u16>,
    shift: Option<u8>,
    max_value: Option<u16>,
}

fn runtime_fixture_path() -> PathBuf {
    if let Some(path) = env::var_os("DCS_BIOS_RUNTIME_JSON") {
        PathBuf::from(path)
    } else {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("test-data/dcs-bios/F-14-runtime.json")
    }
}

fn load_runtime_json() -> String {
    let path = runtime_fixture_path();
    fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!("failed to read runtime JSON at {}: {error}", path.display())
    })
}

fn load_catalog_json() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("contracts/f14-catalog.json");
    fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!("failed to read catalog JSON at {}: {error}", path.display())
    })
}

fn parse_runtime_control_map(json: &str) -> HashMap<String, RuntimeWordSpec> {
    let categories: HashMap<String, HashMap<String, RuntimeControl>> =
        serde_json::from_str(json).expect("runtime JSON fixture must be valid JSON");
    assert!(
        !categories.is_empty(),
        "runtime JSON must contain at least one category"
    );

    let mut controls = HashMap::new();
    for category_controls in categories.into_values() {
        for (control_id, control) in category_controls {
            let Some(output) = control.outputs.into_iter().next() else {
                continue;
            };

            controls.insert(
                control_id,
                (
                    output.address,
                    output.mask.unwrap_or(u16::MAX),
                    output.shift.unwrap_or(0),
                    output.max_value.unwrap_or(u16::MAX),
                ),
            );
        }
    }

    controls
}

fn load_runtime_control_map() -> HashMap<String, RuntimeAddressDef> {
    parse_runtime_control_map(&load_runtime_json())
        .into_iter()
        .map(|(control_id, (address, mask, shift, max_value))| {
            (
                control_id,
                RuntimeAddressDef {
                    address,
                    mask,
                    shift,
                    max_value,
                },
            )
        })
        .collect()
}

fn load_catalog_control_map() -> HashMap<String, RuntimeAddressDef> {
    let catalog: CatalogFile = serde_json::from_str(&load_catalog_json())
        .expect("catalog JSON fixture must be valid JSON");

    catalog
        .controls
        .into_iter()
        .map(|control| {
            (
                control.id,
                RuntimeAddressDef {
                    address: control.read.address,
                    mask: control.read.mask.unwrap_or(u16::MAX),
                    shift: control.read.shift.unwrap_or(0),
                    max_value: control.read.max_value.unwrap_or(u16::MAX),
                },
            )
        })
        .collect()
}

fn catalog_control_map() -> HashMap<&'static str, AddressDef> {
    HashMap::from([
        ("PLT_AIRSPEED_NEEDLE", F14Addresses::PLT_AIRSPEED_NEEDLE),
        ("PLT_AIRSPEED_INNER", F14Addresses::PLT_AIRSPEED_INNER),
        ("PLT_ALTIMETER_NEEDLE", F14Addresses::PLT_ALTIMETER_NEEDLE),
        ("PLT_ALT_METER_10000", F14Addresses::PLT_ALT_METER_10000),
        ("PLT_ALT_METER_1000", F14Addresses::PLT_ALT_METER_1000),
        ("PLT_ALT_METER_100", F14Addresses::PLT_ALT_METER_100),
        ("PLT_AOA_UNITS", F14Addresses::PLT_AOA_UNITS),
        ("PLT_AOA_FAST", F14Addresses::PLT_AOA_FAST),
        ("PLT_AOA_OPT", F14Addresses::PLT_AOA_OPT),
        ("PLT_AOA_SLOW", F14Addresses::PLT_AOA_SLOW),
        ("PLT_GEAR_LEVER", F14Addresses::PLT_GEAR_LEVER),
        ("PLT_GEAR_NOSE_IND", F14Addresses::PLT_GEAR_NOSE_IND),
        ("PLT_GEAR_L_IND", F14Addresses::PLT_GEAR_L_IND),
        ("PLT_GEAR_R_IND", F14Addresses::PLT_GEAR_R_IND),
        ("PLT_GEAR_NOSE_IND_L", F14Addresses::PLT_GEAR_NOSE_IND_L),
        ("PLT_GEAR_L_IND_L", F14Addresses::PLT_GEAR_L_IND_L),
        ("PLT_GEAR_R_IND_L", F14Addresses::PLT_GEAR_R_IND_L),
        ("PLT_HOOK_LEVER", F14Addresses::PLT_HOOK_LEVER),
        ("EXT_HOOK", F14Addresses::EXT_HOOK),
        ("PLT_FLAPS_LEVER", F14Addresses::PLT_FLAPS_LEVER),
        ("PLT_FLAPS_IND", F14Addresses::PLT_FLAPS_IND),
        ("EXT_WOW_NOSE", F14Addresses::EXT_WOW_NOSE),
        ("EXT_WOW_LEFT", F14Addresses::EXT_WOW_LEFT),
        ("EXT_WOW_RIGHT", F14Addresses::EXT_WOW_RIGHT),
        ("PLT_FUEL_TOTAL_DISP", F14Addresses::PLT_FUEL_TOTAL_DISP),
        ("PLT_RADARALTI_NEEDLE", F14Addresses::PLT_RADARALTI_NEEDLE),
    ])
}

#[test]
fn test_runtime_json_wow_addresses() {
    let runtime = load_runtime_control_map();

    let hook = runtime
        .get("EXT_HOOK")
        .expect("EXT_HOOK missing from runtime");
    let nose = runtime
        .get("EXT_WOW_NOSE")
        .expect("EXT_WOW_NOSE missing from runtime");
    let left = runtime
        .get("EXT_WOW_LEFT")
        .expect("EXT_WOW_LEFT missing from runtime");
    let right = runtime
        .get("EXT_WOW_RIGHT")
        .expect("EXT_WOW_RIGHT missing from runtime");

    println!(
        "EXT_HOOK runtime => addr={:#06X} mask={:#06X} shift={} max={} ",
        hook.address, hook.mask, hook.shift, hook.max_value
    );
    println!(
        "EXT_WOW_NOSE runtime => addr={:#06X} mask={:#06X} shift={} max={}",
        nose.address, nose.mask, nose.shift, nose.max_value
    );
    println!(
        "EXT_WOW_LEFT runtime => addr={:#06X} mask={:#06X} shift={} max={}",
        left.address, left.mask, left.shift, left.max_value
    );
    println!(
        "EXT_WOW_RIGHT runtime => addr={:#06X} mask={:#06X} shift={} max={}",
        right.address, right.mask, right.shift, right.max_value
    );
    println!("Known wrong hardcoded nose WOW address: 0x143C");

    assert_eq!(
        *hook,
        RuntimeAddressDef {
            address: 0x14B8,
            mask: 0xFFFF,
            shift: 0,
            max_value: 65535,
        }
    );
    assert_eq!(
        *nose,
        RuntimeAddressDef {
            address: 0x1478,
            mask: 0x0200,
            shift: 9,
            max_value: 1,
        }
    );
    assert_eq!(
        *left,
        RuntimeAddressDef {
            address: 0x1478,
            mask: 0x0800,
            shift: 11,
            max_value: 1,
        }
    );
    assert_eq!(
        *right,
        RuntimeAddressDef {
            address: 0x1478,
            mask: 0x0400,
            shift: 10,
            max_value: 1,
        }
    );

    assert_ne!(
        nose.address, 0x143C,
        "runtime nose WOW must not use wrong hardcoded address"
    );
    assert_ne!(
        left.mask, 0x0200,
        "runtime left WOW mask must not use wrong hardcoded mask"
    );
    assert_ne!(
        right.mask, 0x0100,
        "runtime right WOW mask must not use wrong hardcoded mask"
    );
}

#[test]
fn test_all_telemetry_controls_in_runtime_json() {
    let runtime = load_runtime_control_map();
    let catalog = catalog_control_map();

    let mut missing = Vec::new();
    for control_id in TELEMETRY_CONTROL_IDS {
        if !runtime.contains_key(control_id) {
            missing.push(control_id.to_string());
        }
    }

    assert!(
        missing.is_empty(),
        "missing telemetry controls in runtime JSON: {}",
        missing.join(", ")
    );

    println!(
        "control_id,runtime_address,runtime_mask,runtime_shift,catalog_address,catalog_mask,catalog_shift,match_status"
    );

    for control_id in TELEMETRY_CONTROL_IDS {
        let runtime_def = runtime
            .get(control_id)
            .unwrap_or_else(|| panic!("{control_id} missing from runtime"));
        let catalog_def = catalog
            .get(control_id)
            .unwrap_or_else(|| panic!("{control_id} missing from catalog map"));

        let matches = runtime_def.address == catalog_def.address
            && runtime_def.mask == catalog_def.mask
            && runtime_def.shift == catalog_def.shift;

        let status = if matches { "MATCH" } else { "MISMATCH" };

        println!(
            "{},{:#06X},{:#06X},{},{:#06X},{:#06X},{},{}",
            control_id,
            runtime_def.address,
            runtime_def.mask,
            runtime_def.shift,
            catalog_def.address,
            catalog_def.mask,
            catalog_def.shift,
            status
        );
    }
}

#[test]
fn test_catalog_addresses_match_runtime_json() {
    let runtime = load_runtime_control_map();
    let catalog = load_catalog_control_map();

    let mut mismatches = Vec::new();

    for control_id in TELEMETRY_CONTROL_IDS {
        let runtime_def = runtime
            .get(control_id)
            .unwrap_or_else(|| panic!("{control_id} missing from runtime JSON"));
        let catalog_def = catalog
            .get(control_id)
            .unwrap_or_else(|| panic!("{control_id} missing from contracts/f14-catalog.json"));

        if runtime_def != catalog_def {
            mismatches.push(format!(
                "{control_id}: runtime=({:#06X},{:#06X},{},{}) catalog=({:#06X},{:#06X},{},{})",
                runtime_def.address,
                runtime_def.mask,
                runtime_def.shift,
                runtime_def.max_value,
                catalog_def.address,
                catalog_def.mask,
                catalog_def.shift,
                catalog_def.max_value
            ));
        }
    }

    let runtime_wow_nose = runtime
        .get("EXT_WOW_NOSE")
        .expect("EXT_WOW_NOSE missing from runtime JSON");
    let runtime_hook = runtime
        .get("EXT_HOOK")
        .expect("EXT_HOOK missing from runtime JSON");
    let catalog_wow_nose = catalog
        .get("EXT_WOW_NOSE")
        .expect("EXT_WOW_NOSE missing from catalog JSON");
    let catalog_hook = catalog
        .get("EXT_HOOK")
        .expect("EXT_HOOK missing from catalog JSON");

    assert_eq!(runtime_wow_nose.address, 0x1478);
    assert_eq!(runtime_hook.address, 0x14B8);
    assert_ne!(catalog_wow_nose.address, 0x1472);
    assert_eq!(catalog_hook.address, 0x14B8);

    println!("catalog/runtime mismatch count: {}", mismatches.len());

    assert!(
        mismatches.is_empty(),
        "catalog/runtime mismatches ({}):\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
}
