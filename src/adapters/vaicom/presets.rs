//! Terrain preset parser for VAICOM Lua radio files.
//!
//! Extracts airfield channel data (callsign, frequency, role, modulation)
//! from DCS terrain `radio.lua` files using regex extraction.
//! No Lua parser crate is needed — the file format is regular enough for regex.

use regex::Regex;
use serde::Serialize;
use std::sync::OnceLock;

/// A single airfield channel preset extracted from a terrain `radio.lua` file.
///
/// Mirrors the Lua table structure:
/// ```lua
/// {
///   radioId = 'airfield26_0';
///   role = {"ground", "tower", "approach"};
///   callsign = {{["common"] = {_("ABR"), "ABR"}}};
///   frequency = {[VHF_HI] = {MODULATIONTYPE_AM, 118500000.000000}};
///   sceneObjects = {'t:98616690'};
/// };
/// ```
#[derive(Debug, Clone, PartialEq, Serialize)]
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

/// Module-level cache for parsed Sinai terrain presets.
static SINAI_PRESETS: OnceLock<Vec<ChannelPreset>> = OnceLock::new();

/// Module-level cache for parsed Kola terrain presets.
static KOLA_PRESETS: OnceLock<Vec<ChannelPreset>> = OnceLock::new();

/// Cached regex for matching entry blocks in terrain radio.lua files.
fn get_block_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?s)\{\s*radioId\s*=.*?sceneObjects\s*=\s*\{[^}]*\}\s*;\s*\}")
            .expect("block regex should compile")
    })
}

/// Cached regex for extracting radioId field.
fn get_radio_id_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"radioId\s*=\s*'([^']+)'").expect("radioId regex"))
}

/// Cached regex for extracting role field.
fn get_role_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"role\s*=\s*\{([^}]*)\}"#).expect("role regex"))
}

/// Cached regex for extracting individual role items.
fn get_role_item_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#""([^"]+)""#).expect("role item regex"))
}

/// Cached regex for extracting callsign from localization wrapper _("name").
fn get_callsign_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"_\(\s*"([^"]+)"\s*\)"#).expect("callsign regex"))
}

/// Cached regex for extracting frequency and modulation type.
fn get_freq_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"MODULATIONTYPE_(\w+)\s*,\s*([0-9.]+)"#).expect("freq regex"))
}

/// Parse a VAICOM terrain `radio.lua` file and extract all channel presets.
///
/// Handles edge cases found across Sinai, Kola, and other theatre files:
/// - `_("callsign")` localization wrappers → extracts the inner string
/// - Empty `callsign = {}` → empty callsign string
/// - Empty `frequency = {}` → `frequency_hz: None`, `modulation: None`
/// - Symbolic band constants (`VHF_HI`, `UHF`) → frequency number extracted
/// - `MODULATIONTYPE_AM` / `MODULATIONTYPE_FM` → `"AM"` / `"FM"`
/// - Multiple entries sharing the same callsign (e.g., two "RAM" in Sinai)
/// - UTF-8 encoded callsign strings
pub fn parse_terrain_radio_lua(content: &str) -> Vec<ChannelPreset> {
    let block_re = get_block_re();
    let radio_id_re = get_radio_id_re();
    let role_re = get_role_re();
    let role_item_re = get_role_item_re();
    let callsign_re = get_callsign_re();
    let freq_re = get_freq_re();

    let mut presets = Vec::new();

    for block in block_re.find_iter(content) {
        let text = block.as_str();

        let radio_id = match radio_id_re.captures(text) {
            Some(caps) => caps[1].to_string(),
            None => continue,
        };

        let roles = role_re
            .captures(text)
            .map(|caps| {
                role_item_re
                    .captures_iter(&caps[1])
                    .map(|c| c[1].to_string())
                    .collect()
            })
            .unwrap_or_default();

        let callsign = callsign_re
            .captures(text)
            .map(|caps| caps[1].to_string())
            .unwrap_or_default();

        let (frequency_hz, modulation) = freq_re
            .captures(text)
            .map(|caps| {
                let mod_type = caps[1].to_string();
                let freq = caps[2].parse::<f64>().ok();
                (freq, Some(mod_type))
            })
            .unwrap_or((None, None));

        presets.push(ChannelPreset {
            radio_id,
            callsign,
            roles,
            frequency_hz,
            modulation,
        });
    }

    presets
}

/// Map theatre name from VAICOM state to terrain radio.lua filename.
///
/// Theatre names from VAICOM chunk1 don't always match the filename exactly.
/// Known mappings:
/// - `"Sinai"` → `"Siani"` (typo in VAICOM terrain file)
/// - `"Kola"` → `"Kola"` (exact match)
/// - `"Caucasus"` → `None` (no terrain file available)
///
/// Returns `None` if no terrain file exists for the given theatre.
pub fn map_theatre_to_filename(theatre: &str) -> Option<&'static str> {
    match theatre {
        "Sinai" => Some("Siani"),
        "Kola" => Some("Kola"),
        _ => None,
    }
}

/// Load terrain presets for a given theatre name.
///
/// Returns `None` if the theatre has no terrain file or if parsing fails.
pub fn load_presets_for_theatre(theatre: &str) -> Option<Vec<ChannelPreset>> {
    let filename = map_theatre_to_filename(theatre)?;

    match filename {
        "Siani" => {
            const SINAI_LUA: &str = include_str!(
                "../../../third_party/VAICOM-Community/VAICOM/Resources/Files/Orig.Terrain.Siani.radio.lua"
            );
            Some(
                SINAI_PRESETS
                    .get_or_init(|| parse_terrain_radio_lua(SINAI_LUA))
                    .clone(),
            )
        }
        "Kola" => {
            const KOLA_LUA: &str = include_str!(
                "../../../third_party/VAICOM-Community/VAICOM/Resources/Files/Orig.Terrain.Kola.radio.lua"
            );
            Some(
                KOLA_PRESETS
                    .get_or_init(|| parse_terrain_radio_lua(KOLA_LUA))
                    .clone(),
            )
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SINAI_LUA: &str = include_str!(
        "../../../third_party/VAICOM-Community/VAICOM/Resources/Files/Orig.Terrain.Siani.radio.lua"
    );
    const KOLA_LUA: &str = include_str!(
        "../../../third_party/VAICOM-Community/VAICOM/Resources/Files/Orig.Terrain.Kola.radio.lua"
    );

    #[test]
    fn sinai_entry_count() {
        let presets = parse_terrain_radio_lua(SINAI_LUA);
        assert_eq!(presets.len(), 46, "Sinai has 46 airfield entries");
    }

    #[test]
    fn sinai_abr_with_frequency() {
        let presets = parse_terrain_radio_lua(SINAI_LUA);
        let abr = presets
            .iter()
            .find(|p| p.callsign == "ABR" && p.frequency_hz.is_some())
            .expect("ABR with frequency should exist");
        assert_eq!(abr.radio_id, "airfield26_0");
        assert_eq!(abr.frequency_hz, Some(118_500_000.0));
        assert_eq!(abr.modulation.as_deref(), Some("AM"));
        assert_eq!(abr.roles, vec!["ground", "tower", "approach"]);
    }

    #[test]
    fn sinai_empty_frequency() {
        let presets = parse_terrain_radio_lua(SINAI_LUA);
        let sharq = presets
            .iter()
            .find(|p| p.callsign == "Sharqiyah")
            .expect("Sharqiyah should exist");
        assert_eq!(sharq.radio_id, "0");
        assert!(sharq.frequency_hz.is_none());
        assert!(sharq.modulation.is_none());
    }

    #[test]
    fn sinai_frequency_count() {
        let presets = parse_terrain_radio_lua(SINAI_LUA);
        let with_freq: Vec<_> = presets
            .iter()
            .filter(|p| p.frequency_hz.is_some())
            .collect();
        assert_eq!(
            with_freq.len(),
            16,
            "Sinai has 16 entries with assigned frequencies"
        );
    }

    #[test]
    fn sinai_duplicate_callsign_ram() {
        let presets = parse_terrain_radio_lua(SINAI_LUA);
        let rams: Vec<_> = presets.iter().filter(|p| p.callsign == "RAM").collect();
        assert_eq!(rams.len(), 2, "Sinai has two RAM entries");
        assert!(rams.iter().any(|r| r.frequency_hz.is_some()));
        assert!(rams.iter().any(|r| r.frequency_hz.is_none()));
    }

    #[test]
    fn kola_entry_count() {
        let presets = parse_terrain_radio_lua(KOLA_LUA);
        assert_eq!(presets.len(), 28, "Kola has 28 airfield entries");
    }

    #[test]
    fn kola_uhf_band() {
        let presets = parse_terrain_radio_lua(KOLA_LUA);
        let bas = presets
            .iter()
            .find(|p| p.callsign == "BAS100")
            .expect("BAS100 should exist");
        assert_eq!(bas.frequency_hz, Some(257_100_000.0));
        assert_eq!(bas.modulation.as_deref(), Some("AM"));
    }

    #[test]
    fn kola_kalixfors_uhf() {
        let presets = parse_terrain_radio_lua(KOLA_LUA);
        let kal = presets
            .iter()
            .find(|p| p.callsign == "Kalixfors")
            .expect("Kalixfors should exist");
        assert_eq!(kal.frequency_hz, Some(301_100_000.0));
        assert_eq!(kal.modulation.as_deref(), Some("AM"));
    }

    #[test]
    fn kola_empty_callsign() {
        let presets = parse_terrain_radio_lua(KOLA_LUA);
        let empty = presets
            .iter()
            .find(|p| p.radio_id == "airfield10_0")
            .expect("airfield10_0 should exist");
        assert_eq!(empty.callsign, "");
        assert!(empty.frequency_hz.is_none());
    }

    #[test]
    fn kola_hyphenated_callsign() {
        let presets = parse_terrain_radio_lua(KOLA_LUA);
        let sev1 = presets
            .iter()
            .find(|p| p.callsign == "Severomorsk-1")
            .expect("Severomorsk-1 should exist");
        assert_eq!(sev1.frequency_hz, Some(127_800_000.0));
    }

    #[test]
    fn callsign_from_localization_wrapper() {
        let lua = r#"
radio = {
    {
        radioId = 'test_1';
        role = {"tower"};
        callsign = {{["common"] = {_("TestField"), "TestField"}}};
        frequency = {[VHF_HI] = {MODULATIONTYPE_FM, 30000000.000000}};
        sceneObjects = {'t:12345'};
    };
}
"#;
        let presets = parse_terrain_radio_lua(lua);
        assert_eq!(presets.len(), 1);
        assert_eq!(presets[0].callsign, "TestField");
        assert_eq!(presets[0].modulation.as_deref(), Some("FM"));
        assert_eq!(presets[0].frequency_hz, Some(30_000_000.0));
    }

    #[test]
    fn utf8_callsign_no_panic() {
        let lua = r#"
radio = {
    {
        radioId = 'utf8_test';
        role = {"ground", "tower"};
        callsign = {{["common"] = {_("Ürümqi"), "Ürümqi"}}};
        frequency = {};
        sceneObjects = {'t:99999'};
    };
}
"#;
        let presets = parse_terrain_radio_lua(lua);
        assert_eq!(presets.len(), 1);
        assert_eq!(presets[0].callsign, "Ürümqi");
        assert!(presets[0].frequency_hz.is_none());
    }

    #[test]
    fn handles_empty_input() {
        let presets = parse_terrain_radio_lua("");
        assert!(presets.is_empty());
    }

    #[test]
    fn handles_header_only() {
        let lua = r#"
dofile('Scripts/World/Radio/ModulationTypes.lua')
dofile('Scripts/World/Radio/FrequencyBands.lua')
local gettext = require("i_18n")
local _ = gettext.translate
radioTableFormat = 3
radio = {
}
"#;
        let presets = parse_terrain_radio_lua(lua);
        assert!(presets.is_empty());
    }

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
}
