use serde::{Deserialize, Serialize};

use crate::indicated::Indicated;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct F14InstrumentPanel {
    // Flight instruments (populated from BIOS; None if not yet extracted)
    pub ias_kts: Option<Indicated<f32>>,
    pub altitude_ft: Option<Indicated<f32>>,
    pub radar_alt_ft: Option<Indicated<f32>>,
    pub aoa_units: Option<Indicated<f32>>,
    pub vs_fpm: Option<Indicated<f32>>,
    pub g_load: Option<Indicated<f32>>,
    pub heading_deg: Option<Indicated<f32>>,
    pub mach_number: Option<Indicated<f32>>,

    // Engine instruments (per-side)
    pub engine_l: F14EngineInstruments,
    pub engine_r: F14EngineInstruments,

    // Hydraulic
    pub hyd_press_comb_psi: Option<Indicated<f32>>,
    pub hyd_press_fly_psi: Option<Indicated<f32>>,

    // Fuel displays
    pub fuel_total_lbs: Option<Indicated<u16>>,
    pub fuel_left_lbs: Option<Indicated<u16>>,
    pub fuel_right_lbs: Option<Indicated<u16>>,
    pub fuel_bingo_lbs: Option<Indicated<u16>>,

    // Control indicators
    pub flaps_pos: Option<Indicated<f32>>,
    pub speedbrake_pos: Option<Indicated<f32>>,
    pub wing_sweep_deg: Option<Indicated<f32>>,
    pub spoiler_il: Option<Indicated<f32>>,
    pub spoiler_ir: Option<Indicated<f32>>,

    // AOA indexer lights
    pub aoa_fast: Option<Indicated<bool>>,
    pub aoa_on_speed: Option<Indicated<bool>>,
    pub aoa_slow: Option<Indicated<bool>>,

    // Warning lights
    pub warn_bingo: Option<Indicated<bool>>,
    pub warn_lgen: Option<Indicated<bool>>,
    pub warn_rgen: Option<Indicated<bool>>,
    pub warn_fuel_low_l: Option<Indicated<bool>>,
    pub warn_fuel_low_r: Option<Indicated<bool>>,

    // Switches and discrete state
    pub gen_l: Option<Indicated<bool>>,
    pub gen_r: Option<Indicated<bool>>,
    pub emerg_gen: Option<Indicated<bool>>,
    pub afcs_pitch: Option<Indicated<bool>>,
    pub afcs_roll: Option<Indicated<bool>>,
    pub master_caution: Option<Indicated<bool>>,
    pub master_arm: Option<Indicated<bool>>,
    pub gun_rate_high: Option<Indicated<bool>>,
    pub gun_rate_low: Option<Indicated<bool>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct F14EngineInstruments {
    pub rpm_pct: Option<Indicated<f32>>,
    /// F-14B cockpit gauge reads "EGT"; DCS-BIOS control is PLT_ENGINE_TIT_*;
    /// Lua truth field is tit_c.
    pub egt_c: Option<Indicated<f32>>,
    pub ff_pph: Option<Indicated<f32>>,
    pub nozzle_pct: Option<Indicated<f32>>,
    pub oil_press_psi: Option<Indicated<f32>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "aircraft")]
pub enum InstrumentPanel {
    #[serde(rename = "F-14")]
    F14(F14InstrumentPanel),
}

impl Default for InstrumentPanel {
    fn default() -> Self {
        InstrumentPanel::F14(F14InstrumentPanel::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_has_none_fields() {
        let panel = F14InstrumentPanel::default();
        assert_eq!(panel.ias_kts, None);
        assert_eq!(panel.engine_l.rpm_pct, None);
        assert_eq!(panel.aoa_fast, None);
        assert_eq!(panel.aoa_on_speed, None);
        assert_eq!(panel.aoa_slow, None);
    }

    #[test]
    fn test_serde_roundtrip_tagged() {
        let panel = InstrumentPanel::F14(F14InstrumentPanel {
            ias_kts: Some(Indicated::new(350.0)),
            altitude_ft: Some(Indicated::new(15000.0)),
            ..Default::default()
        });

        let json = serde_json::to_value(&panel).unwrap();
        assert_eq!(json["aircraft"], "F-14");
        assert_eq!(json["ias_kts"], 350.0);

        let roundtrip: InstrumentPanel = serde_json::from_value(json).unwrap();
        assert_eq!(roundtrip, panel);
    }

    #[test]
    fn test_default_instrument_panel_is_f14() {
        let panel = InstrumentPanel::default();
        match panel {
            InstrumentPanel::F14(inner) => {
                assert_eq!(inner, F14InstrumentPanel::default());
            }
        }
    }
}
