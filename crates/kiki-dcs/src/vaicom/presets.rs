//! Terrain preset data loaded from JSON contracts.
//!
//! Airfield channel data (callsign, frequency, role, modulation)
//! for DCS terrain maps, pre-extracted from VAICOM Lua radio files.

use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// A single airfield channel preset extracted from a terrain `radio.lua` file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelPreset {
    /// Radio identifier (e.g., `"airfield26_0"`)
    pub radio_id: String,
    /// Airfield callsign extracted from `_("name")` wrapper (e.g., `"ABR"`).
    /// Empty string when the entry has `callsign = {}`.
    pub callsign: String,
    /// ATC roles (e.g., `["ground", "tower", "approach"]`)
    pub roles: Vec<String>,
    /// Primary frequency in Hz, if assigned (e.g., `118_500_000.0`).
    /// `None` when the entry has `frequency = {}`.
    pub frequency_hz: Option<f64>,
    /// Modulation type (`"AM"` or `"FM"`), present when `frequency_hz` is `Some`.
    pub modulation: Option<String>,
}

static SINAI_PRESETS: OnceLock<Vec<ChannelPreset>> = OnceLock::new();
static KOLA_PRESETS: OnceLock<Vec<ChannelPreset>> = OnceLock::new();

/// Map theatre name to terrain radio filename.
pub fn map_theatre_to_filename(theatre: &str) -> Option<&'static str> {
    match theatre {
        "Sinai" => Some("Siani"),
        "Kola" => Some("Kola"),
        _ => None,
    }
}

/// Load terrain presets for a given theatre name.
pub fn load_presets_for_theatre(theatre: &str) -> Option<Vec<ChannelPreset>> {
    let filename = map_theatre_to_filename(theatre)?;
    match filename {
        "Siani" => {
            const SINAI_JSON: &str = include_str!("../../../../contracts/terrain/sinai.json");
            Some(
                SINAI_PRESETS
                    .get_or_init(|| {
                        serde_json::from_str(SINAI_JSON).expect("sinai.json contract must be valid")
                    })
                    .clone(),
            )
        }
        "Kola" => {
            const KOLA_JSON: &str = include_str!("../../../../contracts/terrain/kola.json");
            Some(
                KOLA_PRESETS
                    .get_or_init(|| {
                        serde_json::from_str(KOLA_JSON).expect("kola.json contract must be valid")
                    })
                    .clone(),
            )
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_theatre_sinai_to_siani() {
        assert_eq!(map_theatre_to_filename("Sinai"), Some("Siani"));
    }

    #[test]
    fn map_theatre_kola_to_kola() {
        assert_eq!(map_theatre_to_filename("Kola"), Some("Kola"));
    }

    #[test]
    fn map_theatre_caucasus_returns_none() {
        assert_eq!(map_theatre_to_filename("Caucasus"), None);
    }

    #[test]
    fn map_theatre_unknown_returns_none() {
        assert_eq!(map_theatre_to_filename("Unknown"), None);
    }

    #[test]
    fn load_presets_for_sinai() {
        let presets = load_presets_for_theatre("Sinai");
        assert!(presets.is_some());
        let presets = presets.unwrap();
        assert_eq!(presets.len(), 46);
    }

    #[test]
    fn load_presets_for_kola() {
        let presets = load_presets_for_theatre("Kola");
        assert!(presets.is_some());
        let presets = presets.unwrap();
        assert_eq!(presets.len(), 28);
    }

    #[test]
    fn load_presets_for_caucasus_returns_none() {
        let presets = load_presets_for_theatre("Caucasus");
        assert!(presets.is_none());
    }

    #[test]
    fn load_presets_for_unknown_returns_none() {
        let presets = load_presets_for_theatre("Unknown");
        assert!(presets.is_none());
    }

    #[test]
    fn sinai_json_abr_with_frequency() {
        let presets = load_presets_for_theatre("Sinai").unwrap();
        let abr = presets
            .iter()
            .find(|p| p.callsign == "ABR" && p.frequency_hz.is_some())
            .expect("ABR with frequency should exist");
        assert_eq!(abr.radio_id, "airfield26_0");
        assert_eq!(abr.frequency_hz, Some(118_500_000.0));
        assert_eq!(abr.modulation.as_deref(), Some("AM"));
    }

    #[test]
    fn kola_json_bas100_uhf() {
        let presets = load_presets_for_theatre("Kola").unwrap();
        let bas = presets
            .iter()
            .find(|p| p.callsign == "BAS100")
            .expect("BAS100 should exist");
        assert_eq!(bas.frequency_hz, Some(257_100_000.0));
        assert_eq!(bas.modulation.as_deref(), Some("AM"));
    }

    #[test]
    fn sinai_json_empty_frequency() {
        let presets = load_presets_for_theatre("Sinai").unwrap();
        let sharq = presets
            .iter()
            .find(|p| p.callsign == "Sharqiyah")
            .expect("Sharqiyah should exist");
        assert_eq!(sharq.radio_id, "0");
        assert!(sharq.frequency_hz.is_none());
        assert!(sharq.modulation.is_none());
    }

    #[test]
    fn sinai_json_duplicate_callsign_ram() {
        let presets = load_presets_for_theatre("Sinai").unwrap();
        let rams: Vec<_> = presets.iter().filter(|p| p.callsign == "RAM").collect();
        assert_eq!(rams.len(), 2, "Sinai has two RAM entries");
        assert!(rams.iter().any(|r| r.frequency_hz.is_some()));
        assert!(rams.iter().any(|r| r.frequency_hz.is_none()));
    }

    #[test]
    fn kola_json_empty_callsign() {
        let presets = load_presets_for_theatre("Kola").unwrap();
        let empty = presets
            .iter()
            .find(|p| p.radio_id == "airfield10_0")
            .expect("airfield10_0 should exist");
        assert_eq!(empty.callsign, "");
        assert!(empty.frequency_hz.is_none());
    }

    #[test]
    fn kola_json_hyphenated_callsign() {
        let presets = load_presets_for_theatre("Kola").unwrap();
        let sev1 = presets
            .iter()
            .find(|p| p.callsign == "Severomorsk-1")
            .expect("Severomorsk-1 should exist");
        assert_eq!(sev1.frequency_hz, Some(127_800_000.0));
    }
}
