use std::collections::HashMap;
use std::sync::LazyLock;

use kiki_core::indicated::Indicated;
use serde::Deserialize;

const F14_CATALOG_JSON: &str =
    include_str!("../../../../contracts/aircraft/f-14/dcs-bios-catalog.json");

const REQUIRED_CONTROL_IDS: [&str; 53] = [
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

static F14_CATALOG: LazyLock<HashMap<String, AddressDef>> = LazyLock::new(load_f14_catalog);

#[derive(Debug, Clone, Copy)]
pub struct AddressDef {
    pub address: u16,
    pub mask: u16,
    pub shift: u8,
    pub max_value: u16,
}

impl AddressDef {
    pub fn extract(&self, memory: &[u8]) -> Option<u16> {
        let offset = self.address as usize;
        if offset + 2 > memory.len() {
            return None;
        }

        let raw = u16::from_le_bytes([memory[offset], memory[offset + 1]]);
        let masked = raw & self.mask;
        let shifted = masked >> self.shift;
        Some(shifted)
    }

    pub fn extract_normalized(&self, memory: &[u8]) -> Option<f32> {
        self.extract(memory)
            .map(|v| v as f32 / self.max_value as f32)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogFile {
    controls: Vec<CatalogControl>,
}

#[derive(Debug, Deserialize)]
struct CatalogControl {
    id: String,
    #[serde(default)]
    read: Option<CatalogRead>,
    #[serde(default)]
    outputs: Vec<CatalogOutput>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogRead {
    address: u16,
    mask: Option<u16>,
    shift: Option<u8>,
    max_value: Option<u16>,
}

#[derive(Debug, Deserialize)]
struct CatalogOutput {
    address: u16,
    mask: Option<u16>,
    #[serde(alias = "shift")]
    shift_by: Option<u8>,
    max_value: Option<u16>,
}

impl CatalogControl {
    fn as_address_def(&self) -> Option<AddressDef> {
        if let Some(read) = &self.read {
            return Some(AddressDef {
                address: read.address,
                mask: read.mask.unwrap_or(u16::MAX),
                shift: read.shift.unwrap_or(0),
                max_value: read.max_value.unwrap_or(u16::MAX),
            });
        }

        let output = self.outputs.first()?;
        Some(AddressDef {
            address: output.address,
            mask: output.mask.unwrap_or(u16::MAX),
            shift: output.shift_by.unwrap_or(0),
            max_value: output.max_value.unwrap_or(u16::MAX),
        })
    }
}

fn load_f14_catalog() -> HashMap<String, AddressDef> {
    let catalog: CatalogFile = serde_json::from_str(F14_CATALOG_JSON)
        .expect("failed to parse contracts/f14-catalog.json for telemetry extraction");

    let mut map = HashMap::new();
    for control in catalog.controls {
        if let Some(address) = control.as_address_def() {
            map.insert(control.id, address);
        }
    }

    let mut missing = Vec::new();
    for control_id in REQUIRED_CONTROL_IDS {
        if !map.contains_key(control_id) {
            missing.push(control_id);
        }
    }

    assert!(
        missing.is_empty(),
        "missing required telemetry controls in catalog: {}",
        missing.join(", ")
    );

    map
}

fn catalog_address(control_id: &str) -> &'static AddressDef {
    F14_CATALOG
        .get(control_id)
        .unwrap_or_else(|| panic!("required telemetry control missing from catalog: {control_id}"))
}

#[derive(Debug, Clone, Default)]
pub struct F14Telemetry {
    pub airspeed_normalized: Option<f32>,
    pub altitude_ft: Option<f32>,
    pub aoa_units: Option<f32>,
    pub aoa_indexer: Option<AoaIndexer>,
    pub gear: Option<GearState>,
    pub hook_down: Option<bool>,
    pub flaps_position: Option<f32>,
    pub weight_on_wheels: Option<bool>,
    pub fuel_lbs: Option<u16>,
    pub radar_alt_normalized: Option<f32>,
    pub engine_rpm_l: Option<f32>,
    pub engine_rpm_r: Option<f32>,
    pub engine_tit_l: Option<f32>,
    pub engine_tit_r: Option<f32>,
    pub engine_nozzle_l: Option<f32>,
    pub engine_nozzle_r: Option<f32>,
    pub afterburner_zone_l: Option<u16>,
    pub afterburner_zone_r: Option<u16>,
    pub hyd_press_comb: Option<f32>,
    pub hyd_press_fly: Option<f32>,
    pub gen_l_sw: Option<bool>,
    pub gen_r_sw: Option<bool>,
    pub emerg_gen_sw: Option<bool>,
    pub afcs_pitch: Option<bool>,
    pub afcs_roll: Option<bool>,
    pub master_caution: Option<bool>,
    pub master_arm: Option<bool>,
    pub speedbrake_ind: Option<f32>,
    pub spoiler_ind_il: Option<f32>,
    pub spoiler_ind_ir: Option<f32>,
    pub warn_bingo: Option<bool>,
    pub warn_lgen: Option<bool>,
    pub warn_rgen: Option<bool>,
    pub warn_fuel_low_l: Option<bool>,
    pub warn_fuel_low_r: Option<bool>,
    pub gun_rate_high: Option<bool>,
    pub gun_rate_low: Option<bool>,
}

#[derive(Debug, Clone, Copy)]
pub struct AoaIndexer {
    pub fast: Indicated<bool>,
    pub on_speed: Indicated<bool>,
    pub slow: Indicated<bool>,
}

#[derive(Debug, Clone, Copy)]
pub struct GearState {
    pub lever_down: Indicated<bool>,
    pub nose_down: Indicated<bool>,
    pub left_down: Indicated<bool>,
    pub right_down: Indicated<bool>,
}

impl GearState {
    pub fn all_down(&self) -> bool {
        self.nose_down.into_inner() && self.left_down.into_inner() && self.right_down.into_inner()
    }

    pub fn all_up(&self) -> bool {
        !self.nose_down.into_inner()
            && !self.left_down.into_inner()
            && !self.right_down.into_inner()
    }
}

impl F14Telemetry {
    pub fn extract_from_memory(memory: &[u8]) -> Self {
        let gear_threshold = 0.9;
        let hook_threshold = 0.5;

        Self {
            airspeed_normalized: catalog_address("PLT_AIRSPEED_NEEDLE").extract_normalized(memory),
            altitude_ft: Self::extract_altitude(memory),
            aoa_units: catalog_address("PLT_AOA_UNITS").extract_normalized(memory),
            aoa_indexer: Some(Self::extract_aoa_indexer(memory)),
            gear: Some(Self::extract_gear_state(memory, gear_threshold)),
            hook_down: Self::extract_bool_threshold(
                catalog_address("PLT_HOOK_LEVER"),
                memory,
                hook_threshold,
            ),
            flaps_position: catalog_address("PLT_FLAPS_IND").extract_normalized(memory),
            weight_on_wheels: Self::extract_weight_on_wheels(memory),
            fuel_lbs: catalog_address("PLT_FUEL_TOTAL_DISP").extract(memory),
            radar_alt_normalized: catalog_address("PLT_RADARALTI_NEEDLE")
                .extract_normalized(memory),
            engine_rpm_l: catalog_address("PLT_ENGINE_RPM_L").extract_normalized(memory),
            engine_rpm_r: catalog_address("PLT_ENGINE_RPM_R").extract_normalized(memory),
            engine_tit_l: catalog_address("PLT_ENGINE_TIT_L").extract_normalized(memory),
            engine_tit_r: catalog_address("PLT_ENGINE_TIT_R").extract_normalized(memory),
            engine_nozzle_l: catalog_address("PLT_ENGINE_NOZZLE_L").extract_normalized(memory),
            engine_nozzle_r: catalog_address("PLT_ENGINE_NOZZLE_R").extract_normalized(memory),
            afterburner_zone_l: catalog_address("AFTERBURNER_ZONE_LEFT").extract(memory),
            afterburner_zone_r: catalog_address("AFTERBURNER_ZONE_RIGHT").extract(memory),
            hyd_press_comb: catalog_address("PLT_HYD_PRESS_COMB").extract_normalized(memory),
            hyd_press_fly: catalog_address("PLT_HYD_PRESS_FLY").extract_normalized(memory),
            gen_l_sw: catalog_address("PLT_L_GEN_SW")
                .extract(memory)
                .map(|v| v == 1),
            gen_r_sw: catalog_address("PLT_R_GEN_SW")
                .extract(memory)
                .map(|v| v == 1),
            emerg_gen_sw: catalog_address("PLT_EMERG_GEN_SW")
                .extract(memory)
                .map(|v| v == 1),
            afcs_pitch: catalog_address("PLT_AFCS_PITCH")
                .extract(memory)
                .map(|v| v == 1),
            afcs_roll: catalog_address("PLT_AFCS_ROLL")
                .extract(memory)
                .map(|v| v == 1),
            master_caution: catalog_address("PLT_MASTER_CAUTION")
                .extract(memory)
                .map(|v| v == 1),
            master_arm: catalog_address("PLT_MASTER_ARM_SW")
                .extract(memory)
                .map(|v| v == 1),
            speedbrake_ind: catalog_address("PLT_SPDBRK_IND").extract_normalized(memory),
            spoiler_ind_il: catalog_address("PLT_SPOILER_IND_IL").extract_normalized(memory),
            spoiler_ind_ir: catalog_address("PLT_SPOILER_IND_IR").extract_normalized(memory),
            warn_bingo: catalog_address("PLT_WARN_BINGO")
                .extract(memory)
                .map(|v| v == 1),
            warn_lgen: catalog_address("PLT_WARN_LGEN")
                .extract(memory)
                .map(|v| v == 1),
            warn_rgen: catalog_address("PLT_WARN_RGEN")
                .extract(memory)
                .map(|v| v == 1),
            warn_fuel_low_l: catalog_address("PLT_WARN_LFUELLOW")
                .extract(memory)
                .map(|v| v == 1),
            warn_fuel_low_r: catalog_address("PLT_WARN_RFUELLOW")
                .extract(memory)
                .map(|v| v == 1),
            gun_rate_high: catalog_address("PLT_GUN_RATE_HIGH")
                .extract(memory)
                .map(|v| v == 1),
            gun_rate_low: catalog_address("PLT_GUN_RATE_LOW")
                .extract(memory)
                .map(|v| v == 1),
        }
    }

    fn extract_altitude(memory: &[u8]) -> Option<f32> {
        let ten_k = catalog_address("PLT_ALT_METER_10000")
            .extract_normalized(memory)
            .unwrap_or(0.0)
            * 10.0;
        let one_k = catalog_address("PLT_ALT_METER_1000")
            .extract_normalized(memory)
            .unwrap_or(0.0)
            * 10.0;
        let hund = catalog_address("PLT_ALT_METER_100")
            .extract_normalized(memory)
            .unwrap_or(0.0)
            * 10.0;

        let altitude = (ten_k.round() % 10.0) * 10000.0
            + (one_k.round() % 10.0) * 1000.0
            + (hund.round() % 10.0) * 100.0;
        Some(altitude)
    }

    fn extract_aoa_indexer(memory: &[u8]) -> AoaIndexer {
        AoaIndexer {
            fast: Indicated::new(catalog_address("PLT_AOA_FAST").extract(memory) == Some(1)),
            on_speed: Indicated::new(catalog_address("PLT_AOA_OPT").extract(memory) == Some(1)),
            slow: Indicated::new(catalog_address("PLT_AOA_SLOW").extract(memory) == Some(1)),
        }
    }

    fn extract_gear_state(memory: &[u8], threshold: f32) -> GearState {
        GearState {
            lever_down: Indicated::new(
                catalog_address("PLT_GEAR_LEVER").extract(memory) == Some(1),
            ),
            nose_down: Indicated::new(
                catalog_address("PLT_GEAR_NOSE_IND")
                    .extract_normalized(memory)
                    .map(|v| v > threshold)
                    .unwrap_or(false),
            ),
            left_down: Indicated::new(
                catalog_address("PLT_GEAR_L_IND")
                    .extract_normalized(memory)
                    .map(|v| v > threshold)
                    .unwrap_or(false),
            ),
            right_down: Indicated::new(
                catalog_address("PLT_GEAR_R_IND")
                    .extract_normalized(memory)
                    .map(|v| v > threshold)
                    .unwrap_or(false),
            ),
        }
    }

    fn extract_bool_threshold(addr: &AddressDef, memory: &[u8], threshold: f32) -> Option<bool> {
        addr.extract_normalized(memory).map(|v| v > threshold)
    }

    fn extract_weight_on_wheels(memory: &[u8]) -> Option<bool> {
        let nose = catalog_address("EXT_WOW_NOSE")
            .extract(memory)
            .map(|v| v == 1)
            .unwrap_or(false);
        let left = catalog_address("EXT_WOW_LEFT")
            .extract(memory)
            .map(|v| v == 1)
            .unwrap_or(false);
        let right = catalog_address("EXT_WOW_RIGHT")
            .extract(memory)
            .map(|v| v == 1)
            .unwrap_or(false);
        Some(nose || left || right)
    }

    /// Build the F-14 instrument panel with denormalized gauge readings.
    pub fn to_instrument_panel(&self) -> kiki_core::instrument_panel::InstrumentPanel {
        use kiki_core::instrument_panel::{
            F14EngineInstruments, F14InstrumentPanel, InstrumentPanel,
        };

        InstrumentPanel::F14(F14InstrumentPanel {
            ias_kts: self
                .airspeed_normalized
                .map(|n| Indicated::new(super::gauge_lut::denormalize("PLT_AIRSPEED_NEEDLE", n))),
            altitude_ft: self.altitude_ft.map(Indicated::new),
            radar_alt_ft: self
                .radar_alt_normalized
                .map(|n| Indicated::new(super::gauge_lut::denormalize("PLT_RADARALTI_NEEDLE", n))),
            aoa_units: self
                .aoa_units
                .map(|n| Indicated::new(super::gauge_lut::denormalize("PLT_AOA_UNITS", n))),
            engine_l: F14EngineInstruments {
                rpm_pct: self
                    .engine_rpm_l
                    .map(|n| Indicated::new(super::gauge_lut::denormalize("PLT_ENGINE_RPM_L", n))),
                egt_c: self
                    .engine_tit_l
                    .map(|n| Indicated::new(super::gauge_lut::denormalize("PLT_ENGINE_TIT_L", n))),
                nozzle_pct: self.engine_nozzle_l.map(|n| {
                    Indicated::new(super::gauge_lut::denormalize("PLT_ENGINE_NOZZLE_L", n))
                }),
                ..Default::default()
            },
            engine_r: F14EngineInstruments {
                rpm_pct: self
                    .engine_rpm_r
                    .map(|n| Indicated::new(super::gauge_lut::denormalize("PLT_ENGINE_RPM_R", n))),
                egt_c: self
                    .engine_tit_r
                    .map(|n| Indicated::new(super::gauge_lut::denormalize("PLT_ENGINE_TIT_R", n))),
                nozzle_pct: self.engine_nozzle_r.map(|n| {
                    Indicated::new(super::gauge_lut::denormalize("PLT_ENGINE_NOZZLE_R", n))
                }),
                ..Default::default()
            },
            hyd_press_comb_psi: self
                .hyd_press_comb
                .map(|n| Indicated::new(super::gauge_lut::denormalize("PLT_HYD_PRESS_COMB", n))),
            hyd_press_fly_psi: self
                .hyd_press_fly
                .map(|n| Indicated::new(super::gauge_lut::denormalize("PLT_HYD_PRESS_FLY", n))),
            fuel_total_lbs: self.fuel_lbs.map(Indicated::new),
            flaps_pos: self.flaps_position.map(Indicated::new),
            speedbrake_pos: self.speedbrake_ind.map(Indicated::new),
            spoiler_il: self.spoiler_ind_il.map(Indicated::new),
            spoiler_ir: self.spoiler_ind_ir.map(Indicated::new),
            aoa_fast: self.aoa_indexer.as_ref().map(|a| a.fast),
            aoa_on_speed: self.aoa_indexer.as_ref().map(|a| a.on_speed),
            aoa_slow: self.aoa_indexer.as_ref().map(|a| a.slow),
            warn_bingo: self.warn_bingo.map(Indicated::new),
            warn_lgen: self.warn_lgen.map(Indicated::new),
            warn_rgen: self.warn_rgen.map(Indicated::new),
            warn_fuel_low_l: self.warn_fuel_low_l.map(Indicated::new),
            warn_fuel_low_r: self.warn_fuel_low_r.map(Indicated::new),
            gen_l: self.gen_l_sw.map(Indicated::new),
            gen_r: self.gen_r_sw.map(Indicated::new),
            emerg_gen: self.emerg_gen_sw.map(Indicated::new),
            afcs_pitch: self.afcs_pitch.map(Indicated::new),
            afcs_roll: self.afcs_roll.map(Indicated::new),
            master_caution: self.master_caution.map(Indicated::new),
            master_arm: self.master_arm.map(Indicated::new),
            gun_rate_high: self.gun_rate_high.map(Indicated::new),
            gun_rate_low: self.gun_rate_low.map(Indicated::new),
            ..Default::default()
        })
    }

    /// Apply BIOS telemetry to the shared snapshot.
    /// Only writes inherently-correct values (not gauge approximations)
    /// plus the instrument panel.
    pub fn apply_to_shared(&self, snapshot: &mut kiki_core::context_v2::ContextSnapshotV2) {
        use kiki_core::context_v2::{update_phase_v2, GearState as SnapshotGearState, SectionMeta};

        // Altitude from drum composition -- inherently correct
        if let Some(v) = self.altitude_ft {
            snapshot.kinematics.altitude_ft = Some(v);
        }

        // Fuel from integer display -- inherently correct
        if let Some(v) = self.fuel_lbs {
            snapshot.fuel.total_lbs = Some(v as f32);
        }

        // Flight controls -- discrete state (strip Indicated at boundary)
        if let Some(ref gear) = self.gear {
            snapshot.controls.gear = Some(SnapshotGearState {
                lever_down: gear.lever_down.into_inner(),
                nose_down: gear.nose_down.into_inner(),
                left_down: gear.left_down.into_inner(),
                right_down: gear.right_down.into_inner(),
            });
        }
        if let Some(v) = self.weight_on_wheels {
            snapshot.controls.weight_on_wheels = Some(v);
        }
        if let Some(v) = self.hook_down {
            snapshot.controls.hook_down = Some(v);
        }
        if let Some(v) = self.flaps_position {
            snapshot.controls.flaps_normalized = Some(v);
        }
        if let Some(v) = self.speedbrake_ind {
            snapshot.controls.speedbrake_normalized = Some(v);
        }

        // Afterburner zone from integer controls -- inherently correct
        if let Some(v) = self.afterburner_zone_l {
            snapshot.engine.left.afterburner_zone = Some(v);
        }
        if let Some(v) = self.afterburner_zone_r {
            snapshot.engine.right.afterburner_zone = Some(v);
        }

        // Power state from panel switches
        snapshot.power_state = determine_power_state(self.gun_rate_high, self.gun_rate_low);

        // Instrument panel
        snapshot.instrument_panel = Some(self.to_instrument_panel());
        let now = std::time::Instant::now();
        snapshot.instrument_panel_meta = SectionMeta {
            source: Some("dcs_bios".to_string()),
            updated_at: Some(now),
        };
        snapshot.controls_meta = SectionMeta {
            source: Some("dcs_bios".to_string()),
            updated_at: Some(now),
        };
        snapshot.kinematics_meta = SectionMeta {
            source: Some("dcs_bios".to_string()),
            updated_at: Some(now),
        };
        snapshot.engine_meta = SectionMeta {
            source: Some("dcs_bios".to_string()),
            updated_at: Some(now),
        };
        if self.fuel_lbs.is_some() {
            snapshot.fuel_meta = SectionMeta {
                source: Some("dcs_bios".to_string()),
                updated_at: Some(now),
            };
        }

        // Phase
        let (phase, confidence) = update_phase_v2(snapshot);
        snapshot.phase = phase;
        snapshot.phase_confidence = confidence;
    }

    pub fn describe_aoa_status(&self) -> &'static str {
        match &self.aoa_indexer {
            Some(aoa) if aoa.on_speed.into_inner() => "ON_SPEED",
            Some(aoa) if aoa.slow.into_inner() => "SLOW",
            Some(aoa) if aoa.fast.into_inner() => "FAST",
            _ => "UNKNOWN",
        }
    }
}

pub(crate) fn determine_power_state(
    gun_rate_high: Option<bool>,
    gun_rate_low: Option<bool>,
) -> kiki_core::context_v2::PowerState {
    use kiki_core::context_v2::PowerState;
    match (gun_rate_high, gun_rate_low) {
        (None, None) => PowerState::Unknown,
        (Some(high), Some(low)) => {
            if high || low {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn create_test_memory() -> Vec<u8> {
        vec![0u8; 0x10000]
    }

    fn set_control_value(memory: &mut [u8], address: AddressDef, value: u16) {
        let offset = address.address as usize;
        let current = u16::from_le_bytes([memory[offset], memory[offset + 1]]);
        let cleared = current & !address.mask;
        let shifted = (value << address.shift) & address.mask;
        let next = cleared | shifted;
        let bytes = next.to_le_bytes();
        memory[offset] = bytes[0];
        memory[offset + 1] = bytes[1];
    }

    fn set_control_normalized(memory: &mut [u8], control_id: &str, normalized: f32) {
        let address = *catalog_address(control_id);
        let clamped = normalized.clamp(0.0, 1.0);
        let raw = (clamped * address.max_value as f32).round() as u16;
        set_control_value(memory, address, raw);
    }

    fn set_control_raw(memory: &mut [u8], control_id: &str, value: u16) {
        let address = *catalog_address(control_id);
        set_control_value(memory, address, value);
    }

    #[test]
    fn test_telemetry_extraction_uses_catalog_addresses() {
        let mut memory = create_test_memory();

        set_control_normalized(&mut memory, "PLT_AIRSPEED_NEEDLE", 0.26);
        set_control_normalized(&mut memory, "PLT_ALT_METER_10000", 0.20);
        set_control_normalized(&mut memory, "PLT_ALT_METER_1000", 0.30);
        set_control_normalized(&mut memory, "PLT_ALT_METER_100", 0.40);
        set_control_raw(&mut memory, "PLT_HOOK_LEVER", 1);
        set_control_raw(&mut memory, "EXT_WOW_RIGHT", 1);

        let telemetry = F14Telemetry::extract_from_memory(&memory);

        assert_eq!(telemetry.weight_on_wheels, Some(true));
        assert_eq!(telemetry.hook_down, Some(true));
        assert!((telemetry.airspeed_normalized.unwrap_or_default() - 0.26).abs() < 0.001);
        assert_eq!(telemetry.altitude_ft, Some(23400.0));
    }

    #[test]
    fn test_extract_gear_lever() {
        let mut memory = create_test_memory();
        set_control_raw(&mut memory, "PLT_GEAR_LEVER", 1);

        let telemetry = F14Telemetry::extract_from_memory(&memory);
        assert!(telemetry.gear.unwrap().lever_down.into_inner());
    }

    #[test]
    fn test_extract_weight_on_wheels() {
        let mut memory = create_test_memory();
        set_control_raw(&mut memory, "EXT_WOW_RIGHT", 1);

        let telemetry = F14Telemetry::extract_from_memory(&memory);
        assert_eq!(telemetry.weight_on_wheels, Some(true));
    }

    #[test]
    fn test_extract_aoa_indexer() {
        let mut memory = create_test_memory();
        set_control_raw(&mut memory, "PLT_AOA_OPT", 1);

        let telemetry = F14Telemetry::extract_from_memory(&memory);
        assert!(telemetry.aoa_indexer.unwrap().on_speed.into_inner());
        assert!(!telemetry.aoa_indexer.unwrap().fast.into_inner());
        assert!(!telemetry.aoa_indexer.unwrap().slow.into_inner());
    }

    #[test]
    fn test_extract_altitude_standard_values() {
        let mut memory = create_test_memory();
        set_control_normalized(&mut memory, "PLT_ALT_METER_10000", 0.24);
        set_control_normalized(&mut memory, "PLT_ALT_METER_1000", 0.72);
        set_control_normalized(&mut memory, "PLT_ALT_METER_100", 0.24);
        assert_eq!(F14Telemetry::extract_altitude(&memory), Some(27200.0));

        set_control_normalized(&mut memory, "PLT_ALT_METER_10000", 0.00);
        set_control_normalized(&mut memory, "PLT_ALT_METER_1000", 0.00);
        set_control_normalized(&mut memory, "PLT_ALT_METER_100", 0.00);
        assert_eq!(F14Telemetry::extract_altitude(&memory), Some(0.0));

        set_control_normalized(&mut memory, "PLT_ALT_METER_10000", 0.30);
        set_control_normalized(&mut memory, "PLT_ALT_METER_1000", 0.50);
        set_control_normalized(&mut memory, "PLT_ALT_METER_100", 0.80);
        assert_eq!(F14Telemetry::extract_altitude(&memory), Some(35800.0));

        set_control_normalized(&mut memory, "PLT_ALT_METER_10000", 0.24);
        set_control_normalized(&mut memory, "PLT_ALT_METER_1000", 0.04);
        set_control_normalized(&mut memory, "PLT_ALT_METER_100", 0.04);
        assert_eq!(F14Telemetry::extract_altitude(&memory), Some(20000.0));
    }

    #[test]
    fn test_extract_altitude_empty() {
        let memory = create_test_memory();
        assert_eq!(F14Telemetry::extract_altitude(&memory), Some(0.0));
    }

    #[test]
    fn test_extract_altitude_rollover_uses_rounding() {
        let mut memory = create_test_memory();
        set_control_normalized(&mut memory, "PLT_ALT_METER_10000", 0.96);
        set_control_normalized(&mut memory, "PLT_ALT_METER_1000", 0.96);
        set_control_normalized(&mut memory, "PLT_ALT_METER_100", 0.96);
        assert_eq!(F14Telemetry::extract_altitude(&memory), Some(0.0));
    }

    #[test]
    fn test_extract_engine_rpm() {
        let mut memory = create_test_memory();
        set_control_normalized(&mut memory, "PLT_ENGINE_RPM_L", 0.85);
        set_control_normalized(&mut memory, "PLT_ENGINE_RPM_R", 0.70);

        let telemetry = F14Telemetry::extract_from_memory(&memory);
        assert!((telemetry.engine_rpm_l.unwrap_or_default() - 0.85).abs() < 0.01);
        assert!((telemetry.engine_rpm_r.unwrap_or_default() - 0.70).abs() < 0.01);
    }

    #[test]
    fn test_extract_engine_tit() {
        let mut memory = create_test_memory();
        set_control_normalized(&mut memory, "PLT_ENGINE_TIT_L", 0.6);

        let telemetry = F14Telemetry::extract_from_memory(&memory);
        assert!((telemetry.engine_tit_l.unwrap_or_default() - 0.6).abs() < 0.01);
    }

    #[test]
    fn test_extract_afterburner_zone() {
        let mut memory = create_test_memory();
        set_control_raw(&mut memory, "AFTERBURNER_ZONE_LEFT", 2);

        let telemetry = F14Telemetry::extract_from_memory(&memory);
        assert_eq!(telemetry.afterburner_zone_l, Some(2));
    }

    #[test]
    fn test_extract_generator_switches() {
        let mut memory = create_test_memory();
        set_control_raw(&mut memory, "PLT_L_GEN_SW", 1);
        set_control_raw(&mut memory, "PLT_R_GEN_SW", 0);

        let telemetry = F14Telemetry::extract_from_memory(&memory);
        assert_eq!(telemetry.gen_l_sw, Some(true));
        assert_eq!(telemetry.gen_r_sw, Some(false));
    }

    #[test]
    fn test_extract_hydraulic_pressure() {
        let mut memory = create_test_memory();
        set_control_normalized(&mut memory, "PLT_HYD_PRESS_COMB", 0.7);

        let telemetry = F14Telemetry::extract_from_memory(&memory);
        assert!((telemetry.hyd_press_comb.unwrap_or_default() - 0.7).abs() < 0.001);
    }

    #[test]
    fn test_extract_warning_lights() {
        let mut memory = create_test_memory();
        set_control_raw(&mut memory, "PLT_WARN_BINGO", 1);
        set_control_raw(&mut memory, "PLT_WARN_LFUELLOW", 1);

        let telemetry = F14Telemetry::extract_from_memory(&memory);
        assert_eq!(telemetry.warn_bingo, Some(true));
        assert_eq!(telemetry.warn_fuel_low_l, Some(true));
    }

    #[test]
    fn test_extract_gun_rate_leds() {
        let mut memory = create_test_memory();
        set_control_raw(&mut memory, "PLT_GUN_RATE_HIGH", 1);

        let telemetry = F14Telemetry::extract_from_memory(&memory);
        assert_eq!(telemetry.gun_rate_high, Some(true));
    }
}
