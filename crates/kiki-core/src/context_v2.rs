use std::collections::HashMap;
use std::time::Instant;

use serde::{Deserialize, Serialize};

#[allow(deprecated)]
use crate::context::{AircraftConfig, ContextSnapshot, FlightPhase, Kinematics};

/// Extracted value from a DCS-BIOS control.
///
/// Variant is determined by the control's output definition:
/// - `max_value == 1` → `Bool`
/// - Has gauge LUT entry → denormalized `Float` (real-world units)
/// - Integer with no LUT → `Integer` (raw u16)
/// - String output → `Str`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ControlValue {
    Bool(bool),
    Integer(u16),
    Float(f32),
    Str(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct WeaponStation {
    pub index: u16,
    pub count: u16,
    pub weapon_name: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub enum PowerState {
    #[default]
    Unknown,
    Unpowered,
    Running,
}

/// WGS84 coordinates converted by DCS from the player's own local position.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct OwnshipPosition {
    pub latitude_deg: f64,
    pub longitude_deg: f64,
    /// Meters MSL, or absent when the source reference has not been verified.
    pub altitude_m: Option<f64>,
}

impl OwnshipPosition {
    pub fn validated(self) -> Option<Self> {
        (self.latitude_deg.is_finite()
            && (-90.0..=90.0).contains(&self.latitude_deg)
            && self.longitude_deg.is_finite()
            && (-180.0..=180.0).contains(&self.longitude_deg)
            && self.altitude_m.is_none_or(f64::is_finite))
        .then_some(self)
    }
}

/// Normalize DCS magnetic yaw, independently of the legacy self-data Heading.
pub fn magnetic_yaw_degrees(radians: f64) -> Option<f64> {
    if !radians.is_finite() {
        return None;
    }
    // Reduce before conversion to avoid overflow. Floating point rounding of a
    // tiny negative yaw can produce 360; collapse that endpoint back to north.
    let degrees = radians.rem_euclid(std::f64::consts::TAU).to_degrees();
    Some(if degrees >= 360.0 { 0.0 } else { degrees })
}

/// Snapshot of values from the DCS Lua Export API.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct LuaSnapshot {
    // Attitude/position (only Lua provides these)
    pub pitch_rad: Option<f32>,
    pub bank_rad: Option<f32>,
    pub heading_rad: Option<f32>,
    #[serde(default)]
    pub ownship_position: Option<OwnshipPosition>,
    #[serde(default)]
    pub magnetic_heading_deg: Option<f64>,

    // Engine actuals (truth values, not gauge indications)
    pub engine_rpm_pct_l: Option<f32>,
    pub engine_rpm_pct_r: Option<f32>,
    pub engine_tit_c_l: Option<f32>,
    pub engine_tit_c_r: Option<f32>,
    pub engine_ff_kgs_l: Option<f32>,
    pub engine_ff_kgs_r: Option<f32>,
    pub afterburner_l: Option<bool>,
    pub afterburner_r: Option<bool>,

    // Kinematics (truth values)
    pub ias_kts: Option<f32>,
    pub altitude_ft: Option<f32>,
    pub vs_fpm: Option<f32>,
    pub mach_number: Option<f32>,
    pub tas_ms: Option<f32>,
    pub g_force: Option<f32>,
    pub radar_alt_ft: Option<f32>,
    pub slip_ball: Option<f32>,
    pub aoa_deg: Option<f32>,

    // Fuel
    pub fuel_internal_kg: Option<f32>,
    pub fuel_external_kg: Option<f32>,

    // Identity
    pub aircraft_type: Option<String>,
    pub pilot_name: Option<String>,
    pub mission_start_s: Option<f64>,

    // Armament
    pub weapon_stations: Vec<WeaponStation>,
    pub cannon_shells: Option<u16>,

    // Provenance
    #[serde(skip)]
    pub updated_at: Option<Instant>,

    /// Fallback altitude from Lua — only merged when primary altitude is absent.
    #[serde(skip)]
    pub altitude_ft_fallback: Option<f32>,
}

/// Computed state derived from BIOS + Lua after merge.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct DerivedState {
    pub power_state: PowerState,
    #[serde(default)]
    pub phase: FlightPhase,
    #[serde(default)]
    pub phase_confidence: f32,
}

/// V2 context snapshot: flat BIOS map + Lua snapshot + derived state.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ContextSnapshotV2 {
    /// Flat map of all DCS-BIOS values, denormalized via gauge LUT.
    pub bios: HashMap<String, ControlValue>,
    /// Source-bound indicated readings, separate from raw BIOS and Lua truth.
    #[serde(default)]
    pub gauges: crate::gauges::GaugeSnapshot,
    /// Values from DCS Lua Export API.
    pub lua: LuaSnapshot,
    /// Computed state derived after merging BIOS + Lua.
    pub derived: DerivedState,
}

// --- BIOS map access helpers (public for use by checkpoint, runtime, etc.) ---

pub fn bios_bool(bios: &HashMap<String, ControlValue>, key: &str) -> Option<bool> {
    match bios.get(key) {
        Some(ControlValue::Bool(b)) => Some(*b),
        _ => None,
    }
}

pub fn bios_float(bios: &HashMap<String, ControlValue>, key: &str) -> Option<f32> {
    match bios.get(key) {
        Some(ControlValue::Float(f)) => Some(*f),
        Some(ControlValue::Integer(n)) => Some(*n as f32),
        _ => None,
    }
}

/// Gear-down from BIOS indicator lights (boolean controls).
pub fn gear_down_from_bios(bios: &HashMap<String, ControlValue>) -> bool {
    let lever = bios_bool(bios, "PLT_GEAR_LEVER").unwrap_or(false);
    let nose = bios_bool(bios, "PLT_GEAR_NOSE_IND_L").unwrap_or(false);
    let left = bios_bool(bios, "PLT_GEAR_L_IND_L").unwrap_or(false);
    let right = bios_bool(bios, "PLT_GEAR_R_IND_L").unwrap_or(false);
    lever || (nose && left && right)
}

/// Weight-on-wheels from BIOS WoW sensors.
pub fn wow_from_bios(bios: &HashMap<String, ControlValue>) -> Option<bool> {
    let nose = bios_bool(bios, "EXT_WOW_NOSE");
    let left = bios_bool(bios, "EXT_WOW_LEFT");
    let right = bios_bool(bios, "EXT_WOW_RIGHT");
    match (nose, left, right) {
        (Some(n), Some(l), Some(r)) => Some(n || l || r),
        _ => None,
    }
}

/// Derive power state from gun rate indicator LEDs in the BIOS map.
pub fn derive_power_state(bios: &HashMap<String, ControlValue>) -> PowerState {
    let gun_high = bios_bool(bios, "PLT_GUN_RATE_HIGH");
    let gun_low = bios_bool(bios, "PLT_GUN_RATE_LOW");
    match (gun_high, gun_low) {
        (None, None) => PowerState::Unknown,
        (Some(h), Some(l)) => {
            if h || l {
                PowerState::Running
            } else {
                PowerState::Unpowered
            }
        }
        (Some(v), None) | (None, Some(v)) => {
            if v {
                PowerState::Running
            } else {
                PowerState::Unknown
            }
        }
    }
}

/// Extract altitude from BIOS drum dials (PLT_ALT_METER_10000/1000/100).
/// Falls back to None if drums are not in the bios map.
fn altitude_from_bios_drums(bios: &HashMap<String, ControlValue>) -> Option<f32> {
    let ten_k = drum_digit(bios, "PLT_ALT_METER_10000")?;
    let one_k = drum_digit(bios, "PLT_ALT_METER_1000")?;
    let hund = drum_digit(bios, "PLT_ALT_METER_100")?;
    Some(ten_k * 10000.0 + one_k * 1000.0 + hund * 100.0)
}

/// Read a single drum digit from a raw u16 BIOS value.
/// DCS-BIOS drum dials use the full u16 range (max_value = 65535).
fn drum_digit(bios: &HashMap<String, ControlValue>, key: &str) -> Option<f32> {
    match bios.get(key) {
        Some(ControlValue::Integer(raw)) => {
            let normalized = *raw as f32 / 65535.0 * 10.0;
            Some(normalized.round() % 10.0)
        }
        _ => None,
    }
}

// --- Phase computation ---

fn calculate_confidence_v2(snapshot: &ContextSnapshotV2) -> f32 {
    let mut confidence: f32 = 0.5;
    if snapshot.derived.power_state != PowerState::Unknown {
        confidence += 0.2;
    }
    if snapshot.bios.contains_key("PLT_GEAR_LEVER") {
        confidence += 0.15;
    }
    if snapshot.lua.ias_kts.is_some() {
        confidence += 0.15;
    }
    confidence.min(1.0)
}

pub fn update_phase_v2(snapshot: &ContextSnapshotV2) -> (FlightPhase, f32) {
    if snapshot.derived.power_state == PowerState::Unpowered {
        return (FlightPhase::Startup, 1.0);
    }

    if snapshot.derived.power_state == PowerState::Unknown {
        let phase = calculate_phase_heuristic(snapshot);
        return (phase, 0.3);
    }

    let gear_down = gear_down_from_bios(&snapshot.bios);
    let radar_alt = snapshot
        .lua
        .radar_alt_ft
        .or_else(|| bios_float(&snapshot.bios, "PLT_RADARALTI_NEEDLE"));

    if radar_alt.map(|r| r < 1500.0).unwrap_or(false)
        && gear_down
        && snapshot.lua.ias_kts.map(|i| i < 200.0).unwrap_or(false)
    {
        let confidence = calculate_confidence_v2(snapshot);
        return (FlightPhase::Approach, confidence);
    }

    let phase = calculate_phase_heuristic(snapshot);
    let confidence = calculate_confidence_v2(snapshot);
    (phase, confidence)
}

/// Consume the producer's qualified display category; only genuine legacy
/// snapshots without reconstruction ownership may use the old raw field.
fn phase_flaps_position(snapshot: &ContextSnapshotV2) -> Option<String> {
    let gauges = &snapshot.gauges;
    let managed = gauges.source.is_some()
        || gauges
            .outputs
            .iter()
            .any(|output| output.identifier == "PLT_FLAPS_IND");
    if managed {
        let source = gauges.source.as_ref()?;
        if gauges.unavailable_reason.is_some()
            || !source.exporter_matches
            || !source.aircraft_matches
        {
            return None;
        }
        let output = gauges
            .outputs
            .iter()
            .find(|output| output.identifier == "PLT_FLAPS_IND" && output.output_index == 0)?;
        if output.status != "source-derived-categorical" {
            return None;
        }
        return match output.categorical_state.as_deref() {
            Some("UP_indication") => Some("UP".into()),
            Some("DN_indication") => Some("FULL".into()),
            _ => None,
        };
    }
    match snapshot.bios.get("PLT_FLAPS_IND") {
        Some(ControlValue::Integer(0)) => Some("UP".into()),
        Some(ControlValue::Integer(_)) => Some("FULL".into()),
        Some(ControlValue::Float(v)) if *v < 0.1 => Some("UP".into()),
        Some(ControlValue::Float(_)) => Some("FULL".into()),
        _ => None,
    }
}

#[allow(deprecated)]
fn calculate_phase_heuristic(snapshot: &ContextSnapshotV2) -> FlightPhase {
    let ias = snapshot.lua.ias_kts;
    let radar_alt_ft = snapshot
        .lua
        .radar_alt_ft
        .or_else(|| bios_float(&snapshot.bios, "PLT_RADARALTI_NEEDLE"));

    let weight_on_wheels = wow_from_bios(&snapshot.bios).or(match (ias, radar_alt_ft) {
        (Some(ias), _) if ias < 5.0 => Some(true),
        (Some(ias), _) if ias >= 40.0 => Some(false),
        (_, Some(radar_alt)) if radar_alt > 50.0 => Some(false),
        _ => None,
    });

    let gear_down = gear_down_from_bios(&snapshot.bios);
    let hook_down = bios_bool(&snapshot.bios, "PLT_HOOK_LEVER");

    let flaps_position = phase_flaps_position(snapshot);

    let altitude_ft = snapshot
        .lua
        .altitude_ft
        .or_else(|| altitude_from_bios_drums(&snapshot.bios));

    let mut fallback = ContextSnapshot {
        timestamp: None,
        kinematics: Kinematics {
            indicated_airspeed_kt: ias,
            altitude_ft: altitude_ft.or(radar_alt_ft),
            vertical_speed_fpm: snapshot.lua.vs_fpm,
            aoa_units: snapshot.lua.aoa_deg,
            mach_number: snapshot.lua.mach_number,
            radar_alt_ft,
        },
        config: AircraftConfig {
            weight_on_wheels,
            gear_down: Some(gear_down),
            flaps_position,
            hook_down,
            dlc_armed: None,
        },
        radio: None,
        phase: FlightPhase::Startup,
        phase_confidence: 0.3,
    };

    fallback.update_phase();
    fallback.phase
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::FlightPhase;

    fn flap_snapshot() -> ContextSnapshotV2 {
        let gauges = serde_json::from_value(serde_json::json!({
            "source": {"profile_fingerprint":"fixture", "expected_aircraft":"F-14B",
                "expected_dcs_version":"fixture", "expected_sources":{}, "observed_fingerprints":{},
                "exporter_matches":true, "aircraft_matches":true},
            "unavailable_reason":null, "outputs":[{
                "identifier":"PLT_FLAPS_IND", "component_id":"flaps", "output_index":0,
                "output_spec":{}, "role":"indication", "role_status":"verified",
                "raw":null, "export_fraction":null, "draw_argument":null, "argument_number":null,
                "reading":null, "units":null, "categorical_state":"DN_indication",
                "status":"source-derived-categorical", "reason":"fixture"
            }]
        }))
        .unwrap();
        ContextSnapshotV2 {
            gauges,
            lua: LuaSnapshot {
                ias_kts: Some(180.0),
                altitude_ft: Some(5000.0),
                ..Default::default()
            },
            derived: DerivedState {
                power_state: PowerState::Running,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn qualified_flap_category_drives_existing_phase() {
        let mut snapshot = flap_snapshot();
        assert_eq!(update_phase_v2(&snapshot).0, FlightPhase::Approach);
        snapshot.gauges.outputs[0].categorical_state = Some("UP_indication".into());
        assert_eq!(update_phase_v2(&snapshot).0, FlightPhase::Enroute);
    }

    #[test]
    fn managed_flaps_cannot_fall_back_to_raw_when_unqualified() {
        let valid = flap_snapshot();
        for dimension in 0..11 {
            let mut snapshot = valid.clone();
            snapshot
                .bios
                .insert("PLT_FLAPS_IND".into(), ControlValue::Integer(65535));
            match dimension {
                0 => snapshot.gauges.source = None,
                1 => snapshot.gauges.source.as_mut().unwrap().exporter_matches = false,
                2 => snapshot.gauges.source.as_mut().unwrap().aircraft_matches = false,
                3 => snapshot.gauges.unavailable_reason = Some("unavailable".into()),
                4 => snapshot.gauges.outputs[0].output_index = 1,
                5 => {
                    snapshot.gauges.outputs[0].status = "unavailable".into();
                    snapshot.gauges.outputs[0].categorical_state = None;
                }
                6 => {
                    snapshot.gauges.outputs[0].categorical_state =
                        Some("intermediate_indication".into())
                }
                7 => snapshot.gauges.outputs[0].categorical_state = None,
                8 => snapshot.gauges.outputs.clear(),
                9 => snapshot.gauges.outputs[0].categorical_state = Some("unknown".into()),
                // Deliberately malformed transport: a retained category cannot
                // bypass the producer's required categorical status.
                _ => snapshot.gauges.outputs[0].status = "source-derived-renderer-checked".into(),
            }
            assert_eq!(
                update_phase_v2(&snapshot).0,
                FlightPhase::Enroute,
                "dimension {dimension}"
            );
        }
    }

    #[test]
    fn genuine_legacy_flaps_preserve_phase_behavior() {
        let mut snapshot = flap_snapshot();
        snapshot.gauges = Default::default();
        snapshot
            .bios
            .insert("PLT_FLAPS_IND".into(), ControlValue::Integer(65535));
        assert_eq!(update_phase_v2(&snapshot).0, FlightPhase::Approach);
    }

    #[test]
    fn test_v2_default_is_safe() {
        let snapshot = ContextSnapshotV2::default();
        assert!(snapshot.bios.is_empty());
        assert_eq!(snapshot.derived.power_state, PowerState::Unknown);
        assert_eq!(snapshot.derived.phase, FlightPhase::Startup);
        assert_eq!(snapshot.derived.phase_confidence, 0.0);
        assert_eq!(snapshot.lua.ias_kts, None);
        assert_eq!(snapshot.lua.altitude_ft, None);
        assert!(snapshot.lua.weapon_stations.is_empty());
    }

    #[test]
    fn test_v2_serde_roundtrip() {
        let mut bios = HashMap::new();
        bios.insert(
            "PLT_AIRSPEED_NEEDLE".to_string(),
            ControlValue::Float(350.0),
        );
        bios.insert("PLT_GEAR_LEVER".to_string(), ControlValue::Bool(true));
        bios.insert(
            "PLT_FUEL_TOTAL_DISP".to_string(),
            ControlValue::Integer(6400),
        );

        let snapshot = ContextSnapshotV2 {
            bios,
            gauges: Default::default(),
            lua: LuaSnapshot {
                ias_kts: Some(300.0),
                altitude_ft: Some(15000.0),
                aircraft_type: Some("F-14B".to_string()),
                ..Default::default()
            },
            derived: DerivedState {
                power_state: PowerState::Running,
                phase: FlightPhase::Enroute,
                phase_confidence: 0.85,
            },
        };

        let json = serde_json::to_value(&snapshot).unwrap();
        assert!(json.get("bios").is_some());
        assert!(json.get("lua").is_some());
        assert!(json.get("derived").is_some());

        let roundtrip: ContextSnapshotV2 = serde_json::from_value(json).unwrap();
        assert_eq!(roundtrip, snapshot);
    }

    #[test]
    fn test_phase_v2_cold_dark_is_startup() {
        let snapshot = ContextSnapshotV2 {
            derived: DerivedState {
                power_state: PowerState::Unpowered,
                ..Default::default()
            },
            ..Default::default()
        };

        let (phase, confidence) = update_phase_v2(&snapshot);
        assert_eq!(phase, FlightPhase::Startup);
        assert_eq!(confidence, 1.0);
    }

    #[test]
    fn test_phase_v2_approach_with_radar_alt() {
        let mut bios = HashMap::new();
        bios.insert("PLT_GEAR_LEVER".to_string(), ControlValue::Bool(true));

        let snapshot = ContextSnapshotV2 {
            bios,
            gauges: Default::default(),
            lua: LuaSnapshot {
                radar_alt_ft: Some(800.0),
                ias_kts: Some(150.0),
                ..Default::default()
            },
            derived: DerivedState {
                power_state: PowerState::Running,
                ..Default::default()
            },
        };

        let (phase, confidence) = update_phase_v2(&snapshot);
        assert_eq!(phase, FlightPhase::Approach);
        assert!(confidence > 0.0 && confidence <= 1.0);
    }

    #[test]
    fn test_v2_derived_defaults() {
        let derived = DerivedState::default();
        assert_eq!(derived.power_state, PowerState::Unknown);
        assert_eq!(derived.phase, FlightPhase::Startup);
        assert_eq!(derived.phase_confidence, 0.0);
    }

    #[test]
    fn test_v2_serde_includes_derived() {
        let snapshot = ContextSnapshotV2 {
            derived: DerivedState {
                phase: FlightPhase::Approach,
                phase_confidence: 0.75,
                power_state: PowerState::Running,
            },
            ..Default::default()
        };

        let json = serde_json::to_value(&snapshot).unwrap();
        let derived = json.get("derived").unwrap();
        assert!(derived.get("phase").is_some());
        assert!(derived.get("phase_confidence").is_some());
        assert!(derived.get("power_state").is_some());
    }

    #[test]
    fn test_control_value_serde_roundtrip() {
        let values = vec![
            ControlValue::Bool(true),
            ControlValue::Bool(false),
            ControlValue::Integer(0),
            ControlValue::Integer(1),
            ControlValue::Integer(6400),
            ControlValue::Float(0.0),
            ControlValue::Float(1.0),
            ControlValue::Float(350.5),
            ControlValue::Str("F-14B".to_string()),
        ];
        for v in &values {
            let json = serde_json::to_value(v).unwrap();
            let roundtrip: ControlValue = serde_json::from_value(json).unwrap();
            assert_eq!(&roundtrip, v, "round-trip failed for {v:?}");
        }
    }

    #[test]
    fn test_weapon_station_serde_roundtrip() {
        let ws = WeaponStation {
            index: 1,
            count: 2,
            weapon_name: Some("AIM-54C".to_string()),
        };
        let json = serde_json::to_value(&ws).unwrap();
        let roundtrip: WeaponStation = serde_json::from_value(json).unwrap();
        assert_eq!(roundtrip, ws);
    }

    #[test]
    fn test_update_phase_v2_returns_confidence() {
        let mut bios = HashMap::new();
        bios.insert("PLT_GEAR_LEVER".to_string(), ControlValue::Bool(true));

        let snapshot = ContextSnapshotV2 {
            bios,
            gauges: Default::default(),
            lua: LuaSnapshot {
                ias_kts: Some(150.0),
                radar_alt_ft: Some(800.0),
                ..Default::default()
            },
            derived: DerivedState {
                power_state: PowerState::Running,
                ..Default::default()
            },
        };

        let (phase, confidence) = update_phase_v2(&snapshot);
        assert_eq!(phase, FlightPhase::Approach);
        assert!((0.0..=1.0).contains(&confidence));
    }

    #[test]
    fn test_gear_down_from_indicator_lights() {
        let mut bios = HashMap::new();
        bios.insert("PLT_GEAR_LEVER".to_string(), ControlValue::Bool(false));
        bios.insert("PLT_GEAR_NOSE_IND_L".to_string(), ControlValue::Bool(true));
        bios.insert("PLT_GEAR_L_IND_L".to_string(), ControlValue::Bool(true));
        bios.insert("PLT_GEAR_R_IND_L".to_string(), ControlValue::Bool(true));
        assert!(gear_down_from_bios(&bios));

        // One light off → not down
        bios.insert("PLT_GEAR_R_IND_L".to_string(), ControlValue::Bool(false));
        assert!(!gear_down_from_bios(&bios));
    }

    #[test]
    fn test_wow_from_bios() {
        let mut bios = HashMap::new();
        bios.insert("EXT_WOW_NOSE".to_string(), ControlValue::Bool(false));
        bios.insert("EXT_WOW_LEFT".to_string(), ControlValue::Bool(false));
        bios.insert("EXT_WOW_RIGHT".to_string(), ControlValue::Bool(false));
        assert_eq!(wow_from_bios(&bios), Some(false));

        bios.insert("EXT_WOW_LEFT".to_string(), ControlValue::Bool(true));
        assert_eq!(wow_from_bios(&bios), Some(true));
    }
}
