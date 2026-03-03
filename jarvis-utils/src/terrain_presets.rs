//! Terrain preset parser for VAICOM Lua radio files.
//!
//! Extracts airfield channel data (callsign, frequency, role, modulation)
//! from DCS terrain `radio.lua` files using regex extraction.

use naval_aviation_core::vaicom::presets::ChannelPreset;
use regex::Regex;
use std::sync::OnceLock;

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
