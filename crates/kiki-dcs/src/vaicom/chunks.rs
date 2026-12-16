//! Typed payload structs for all 12 VAICOM state chunks.
//!
//! Based on the DCS Integration Guide specification.
//! See: VAICOM-Community docs/DCS-Integration-Guide.md for the original specification

use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashMap;

fn deserialize_string_or_number<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    use serde::de::Error;
    let value: Option<serde_json::Value> = Option::deserialize(deserializer)?;
    match value {
        Some(serde_json::Value::String(s)) => Ok(Some(s)),
        Some(serde_json::Value::Number(n)) => Ok(Some(n.to_string())),
        Some(serde_json::Value::Null) | None => Ok(None),
        Some(other) => Err(D::Error::custom(format!(
            "expected string or number, got {:?}",
            other
        ))),
    }
}

fn deserialize_string_or_number_f64<'de, D>(deserializer: D) -> Result<Option<f64>, D::Error>
where
    D: Deserializer<'de>,
{
    use serde::de::Error;
    let value: Option<serde_json::Value> = Option::deserialize(deserializer)?;
    match value {
        Some(serde_json::Value::Number(n)) => Ok(n.as_f64()),
        Some(serde_json::Value::String(s)) => s
            .parse::<f64>()
            .map(Some)
            .map_err(|e| D::Error::custom(format!("invalid number: {}", e))),
        Some(serde_json::Value::Null) | None => Ok(None),
        Some(other) => Err(D::Error::custom(format!(
            "expected string or number, got {:?}",
            other
        ))),
    }
}

/// Chunk 1: Client info, DCS version, theater, mission type, player country, game options
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chunk1Payload {
    pub client: String,
    pub clientversion: Option<String>,
    pub mode: Option<String>,
    #[serde(rename = "type")]
    pub mission_type: Option<String>,
    pub dcsversion: Option<String>,
    pub root: Option<String>,
    pub multiplayer: Option<bool>,
    pub vrmode: Option<bool>,
    pub easycomms: Option<bool>,
    pub pausebasestate: Option<bool>,
    pub theatre: Option<String>,
    #[serde(deserialize_with = "deserialize_string_or_number", default)]
    pub sortie: Option<String>,
    pub task: Option<String>,
    pub country: Option<String>,
    pub options: Option<serde_json::Value>,
}

/// Chunk 2: Timer, time of day, player info, radio states
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chunk2Payload {
    pub timer: Option<f64>,
    #[serde(deserialize_with = "deserialize_string_or_number", default)]
    pub tod: Option<String>,
    #[serde(deserialize_with = "deserialize_string_or_number", default)]
    pub id: Option<String>,
    pub playerusername: Option<String>,
    pub playercallsign: Option<String>,
    pub playercoalition: Option<String>,
    pub playerunitid: Option<u64>,
    pub playerunitcat: Option<String>,
    pub airborne: Option<bool>,
    #[serde(deserialize_with = "deserialize_string_or_number", default)]
    pub intercom: Option<String>,
    pub fsmstate: Option<String>,
    pub radios: Option<Vec<RadioInfo>>,
}

/// Radio state information from chunk 2
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RadioInfo {
    #[serde(alias = "displayName")]
    pub name: String,
    #[serde(alias = "frequency")]
    pub freq: f64,
    pub modulation: Option<String>,
    pub volume: Option<f64>,
    pub guard: Option<bool>,
    pub on: Option<bool>,
    pub intercom: Option<bool>,
    pub deviceid: Option<u32>,
    pub isavailable: Option<bool>,
    #[serde(rename = "AM")]
    pub am: Option<bool>,
    #[serde(rename = "FM")]
    pub fm: Option<bool>,
}

/// Chunk 3: Mission title, briefing, detailed mission information
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chunk3Payload {
    pub missiontitle: Option<String>,
    pub missionbriefing: Option<String>,
    pub missiondetails: Option<String>,
}

/// Chunk 4: Available recipients (Player, Flight, JTAC, AWACS, Tanker, Crew, Aux, Cargo)
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chunk4Payload {
    pub availablerecipients: Option<HashMap<String, Vec<Recipient>>>,
}

/// Chunk 5: Available recipients - ATC (first batch)
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chunk5Payload {
    pub availablerecipients: Option<HashMap<String, Vec<Recipient>>>,
}

/// Chunk 6: Available recipients - ATC (second batch)
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chunk6Payload {
    pub availablerecipients: Option<HashMap<String, Vec<Recipient>>>,
}

/// Chunk 7: Available recipients - Allies (first batch)
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chunk7Payload {
    pub availablerecipients: Option<HashMap<String, Vec<Recipient>>>,
}

/// Chunk 8: Available recipients - Allies (second batch)
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chunk8Payload {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roster_count: Option<usize>,
    pub availablerecipients: Option<HashMap<String, Vec<Recipient>>>,
}

/// Recipient information in available recipients
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Recipient {
    #[serde(rename = "id_", default)]
    pub id: u64,
    #[serde(default)]
    pub callsign: String,
    #[serde(default)]
    pub fullname: Option<String>,
    #[serde(rename = "type", default)]
    pub unit_type: Option<String>,
    #[serde(deserialize_with = "deserialize_string_or_number_f64", default)]
    pub freq: Option<f64>,
    #[serde(default)]
    pub coalition: Option<String>,
    #[serde(default)]
    pub ishuman: Option<bool>,
    #[serde(rename = "mod", default)]
    pub modulation: Option<String>,
    #[serde(default)]
    pub index: Option<u32>,
    #[serde(default)]
    pub range: Option<f64>,
    #[serde(default)]
    pub pos: Option<serde_json::Value>,
    #[serde(default)]
    pub altfreq: Option<Vec<f64>>,
    #[serde(default)]
    pub playerid: Option<String>,
}

/// Chunk 9: Menu auxiliary data, cargo menu data
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chunk9Payload {
    pub menuauxdata: Option<serde_json::Value>,
    pub cargodata: Option<serde_json::Value>,
}

/// Tomcat RIO state from Chunk 10 (F-14 specific)
///
/// Field names match VAICOM MessageTypes.cs TomcatState
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TomcatState {
    pub canopy: Option<bool>,
    pub rdr: Option<bool>,
    pub pdstt: Option<bool>,
    pub pstt: Option<bool>,
    pub amt: Option<bool>,
    pub tcn: Option<f64>,
    pub ics: Option<bool>,
    pub sngl: Option<bool>,
    pub jmr: Option<bool>,
    #[serde(rename = "AM182")]
    pub am182: Option<bool>,
    pub ejsn: Option<bool>,
    pub markers: Option<i32>,
}

/// Chunk 10: RIO state, player position, camera position, external view flag, audio settings
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chunk10Payload {
    pub riostate: Option<TomcatState>, // NEW - RIO state from Chunk 10
    pub bpos: Option<Position>,
    pub cpos: Option<Position>,
    pub viewexternal: Option<bool>,
    pub audio: Option<serde_json::Value>,
}

/// Position data from DCS (may be lat/lon/alt or DCS-native x/y/z)
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Position {
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub alt: Option<f64>,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub z: Option<f64>,
    #[serde(rename = "type")]
    pub cam_type: Option<f64>,
    pub loc: Option<serde_json::Value>,
}

/// Chunk 11: Aircraft payload information
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chunk11Payload {
    pub payload: Option<serde_json::Value>,
}

/// Chunk 12: Reserved for future use (heartbeat marker)
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chunk12Payload {
    // Empty - just a heartbeat marker
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_chunk1_deserialization() {
        let json = r#"{
            "cid": 1,
            "client": "VAICOMPRO",
            "clientversion": "3.0.6.9",
            "mode": "mission",
            "type": "singleplayer",
            "dcsversion": "2.9.1",
            "root": "C:\\Program Files\\Eagle Dynamics\\DCS World",
            "multiplayer": false,
            "vrmode": false,
            "easycomms": true,
            "pausebasestate": false,
            "theatre": "PersianGulf",
            "sortie": "F/A-18C_hornet",
            "task": "CAP",
            "country": "USA",
            "options": {
                "sound": {
                    "headphones_on_external_views": true
                }
            }
        }"#;
        let payload: Chunk1Payload = serde_json::from_str(json).unwrap();
        assert_eq!(payload.client, "VAICOMPRO");
        assert_eq!(payload.clientversion, Some("3.0.6.9".to_string()));
        assert_eq!(payload.mode, Some("mission".to_string()));
        assert_eq!(payload.mission_type, Some("singleplayer".to_string()));
        assert_eq!(payload.dcsversion, Some("2.9.1".to_string()));
        assert_eq!(payload.theatre, Some("PersianGulf".to_string()));
        assert_eq!(payload.sortie, Some("F/A-18C_hornet".to_string()));
        assert_eq!(payload.task, Some("CAP".to_string()));
        assert_eq!(payload.country, Some("USA".to_string()));
        assert_eq!(payload.multiplayer, Some(false));
        assert_eq!(payload.vrmode, Some(false));
        assert_eq!(payload.easycomms, Some(true));
        assert!(payload.options.is_some());
    }

    #[test]
    fn test_chunk1_minimal() {
        // Test with only required field
        let json = r#"{"client": "VAICOMPRO"}"#;
        let payload: Chunk1Payload = serde_json::from_str(json).unwrap();
        assert_eq!(payload.client, "VAICOMPRO");
        assert!(payload.theatre.is_none());
    }

    #[test]
    fn test_chunk2_deserialization() {
        let json = r#"{
            "cid": 2,
            "timer": 3456.78,
            "tod": "day",
            "id": 67890,
            "playerusername": "Pilot123",
            "playercallsign": "Viper 1-1",
            "playercoalition": "blue",
            "playerunitid": 12345,
            "playerunitcat": "airplane",
            "airborne": true,
            "intercom": "ALL",
            "fsmstate": "flight",
            "radios": [
                {
                    "name": "AN/ARC-210",
                    "freq": 251.0,
                    "modulation": "AM",
                    "volume": 0.8,
                    "guard": false
                }
            ]
        }"#;
        let payload: Chunk2Payload = serde_json::from_str(json).unwrap();
        assert_eq!(payload.timer, Some(3456.78));
        assert_eq!(payload.tod, Some("day".to_string()));
        assert_eq!(payload.id, Some("67890".to_string()));
        assert_eq!(payload.playerusername, Some("Pilot123".to_string()));
        assert_eq!(payload.playercallsign, Some("Viper 1-1".to_string()));
        assert_eq!(payload.playercoalition, Some("blue".to_string()));
        assert_eq!(payload.playerunitid, Some(12345));
        assert_eq!(payload.playerunitcat, Some("airplane".to_string()));
        assert_eq!(payload.airborne, Some(true));
        assert_eq!(payload.intercom, Some("ALL".to_string()));
        assert_eq!(payload.fsmstate, Some("flight".to_string()));

        let radios = payload.radios.unwrap();
        assert_eq!(radios.len(), 1);
        assert_eq!(radios[0].name, "AN/ARC-210");
        assert_eq!(radios[0].freq, 251.0);
        assert_eq!(radios[0].modulation, Some("AM".to_string()));
        assert_eq!(radios[0].volume, Some(0.8));
        assert_eq!(radios[0].guard, Some(false));
    }

    #[test]
    fn test_chunk2_with_multiple_radios() {
        let json = r#"{
            "radios": [
                {"name": "UHF1", "freq": 251.0, "modulation": "AM", "volume": 1.0, "guard": true},
                {"name": "VHF/AM", "freq": 127.5, "modulation": "AM", "volume": 0.5, "guard": false},
                {"name": "VHF/FM", "freq": 30.0, "modulation": "FM", "volume": 0.75}
            ]
        }"#;
        let payload: Chunk2Payload = serde_json::from_str(json).unwrap();
        let radios = payload.radios.unwrap();
        assert_eq!(radios.len(), 3);
        assert_eq!(radios[0].freq, 251.0);
        assert_eq!(radios[0].guard, Some(true));
        assert_eq!(radios[1].freq, 127.5);
        assert_eq!(radios[2].modulation, Some("FM".to_string()));
        // guard not present on third radio
        assert!(radios[2].guard.is_none());
    }

    #[test]
    fn test_radio_info_all_fields() {
        let json = r#"{
            "name": "AN/ARC-210",
            "freq": 251.0,
            "modulation": "AM",
            "volume": 0.8,
            "guard": false
        }"#;
        let radio: RadioInfo = serde_json::from_str(json).unwrap();
        assert_eq!(radio.name, "AN/ARC-210");
        assert_eq!(radio.freq, 251.0);
        assert_eq!(radio.modulation, Some("AM".to_string()));
        assert_eq!(radio.volume, Some(0.8));
        assert_eq!(radio.guard, Some(false));
    }

    #[test]
    fn test_radio_info_minimal() {
        // Only required fields
        let json = r#"{"name": "Radio1", "freq": 123.45}"#;
        let radio: RadioInfo = serde_json::from_str(json).unwrap();
        assert_eq!(radio.name, "Radio1");
        assert_eq!(radio.freq, 123.45);
        assert!(radio.modulation.is_none());
        assert!(radio.volume.is_none());
        assert!(radio.guard.is_none());
    }

    #[test]
    fn test_chunk4_deserialization() {
        let json = r#"{
            "cid": 4,
            "availablerecipients": {
                "Player": [
                    {
                        "id_": 12345,
                        "callsign": "Viper 1-1",
                        "fullname": "F/A-18C Hornet",
                        "type": "FA-18C_hornet",
                        "freq": 251.0
                    }
                ],
                "Flight": [
                    {
                        "id_": 12346,
                        "callsign": "Viper 1-2",
                        "fullname": "F/A-18C Hornet",
                        "type": "FA-18C_hornet",
                        "freq": 251.0
                    }
                ],
                "AWACS": [
                    {
                        "id_": 20001,
                        "callsign": "Overlord",
                        "fullname": "E-3A Sentry",
                        "type": "E-3A",
                        "freq": 251.0
                    }
                ]
            }
        }"#;
        let payload: Chunk4Payload = serde_json::from_str(json).unwrap();
        let recipients = payload.availablerecipients.unwrap();

        assert!(recipients.contains_key("Player"));
        assert!(recipients.contains_key("Flight"));
        assert!(recipients.contains_key("AWACS"));

        let player = &recipients["Player"][0];
        assert_eq!(player.id, 12345);
        assert_eq!(player.callsign, "Viper 1-1");
        assert_eq!(player.fullname, Some("F/A-18C Hornet".to_string()));
        assert_eq!(player.unit_type, Some("FA-18C_hornet".to_string()));
        assert_eq!(player.freq, Some(251.0));

        let awacs = &recipients["AWACS"][0];
        assert_eq!(awacs.id, 20001);
        assert_eq!(awacs.callsign, "Overlord");
    }

    #[test]
    fn test_recipient_with_freq() {
        let json = r#"{
            "id_": 12345,
            "callsign": "Texaco",
            "fullname": "KC-135 Stratotanker",
            "type": "KC-135",
            "freq": 265.0
        }"#;
        let recipient: Recipient = serde_json::from_str(json).unwrap();
        assert_eq!(recipient.id, 12345);
        assert_eq!(recipient.callsign, "Texaco");
        assert_eq!(recipient.fullname, Some("KC-135 Stratotanker".to_string()));
        assert_eq!(recipient.unit_type, Some("KC-135".to_string()));
        assert_eq!(recipient.freq, Some(265.0));
    }

    #[test]
    fn test_recipient_minimal() {
        // Only required fields
        let json = r#"{"id_": 999, "callsign": "Alpha"}"#;
        let recipient: Recipient = serde_json::from_str(json).unwrap();
        assert_eq!(recipient.id, 999);
        assert_eq!(recipient.callsign, "Alpha");
        assert!(recipient.fullname.is_none());
        assert!(recipient.unit_type.is_none());
        assert!(recipient.freq.is_none());
    }

    #[test]
    fn test_chunk10_deserialization() {
        let json = r#"{
            "cid": 10,
            "bpos": {
                "lat": 41.12345,
                "lon": 41.54321,
                "alt": 5000.0
            },
            "cpos": {
                "lat": 41.12340,
                "lon": 41.54320,
                "alt": 5100.0
            },
            "viewexternal": false,
            "audio": {"volume": 0.8}
        }"#;
        let payload: Chunk10Payload = serde_json::from_str(json).unwrap();

        let bpos = payload.bpos.unwrap();
        assert_eq!(bpos.lat, Some(41.12345));
        assert_eq!(bpos.lon, Some(41.54321));
        assert_eq!(bpos.alt, Some(5000.0));

        let cpos = payload.cpos.unwrap();
        assert_eq!(cpos.lat, Some(41.12340));
        assert_eq!(cpos.lon, Some(41.54320));
        assert_eq!(cpos.alt, Some(5100.0));

        assert_eq!(payload.viewexternal, Some(false));
        assert!(payload.audio.is_some());
    }

    #[test]
    fn test_position_deserialization() {
        let json = r#"{"lat": 36.123, "lon": -115.456, "alt": 1234.5}"#;
        let pos: Position = serde_json::from_str(json).unwrap();
        assert_eq!(pos.lat, Some(36.123));
        assert_eq!(pos.lon, Some(-115.456));
        assert_eq!(pos.alt, Some(1234.5));
    }

    #[test]
    fn test_position_dcs_native_xyz() {
        let json = r#"{"x": 100.0, "y": 200.0, "z": 300.0}"#;
        let pos: Position = serde_json::from_str(json).unwrap();
        assert_eq!(pos.x, Some(100.0));
        assert_eq!(pos.y, Some(200.0));
        assert_eq!(pos.z, Some(300.0));
        assert_eq!(pos.lat, None);
    }

    #[test]
    fn test_chunk3_deserialization() {
        let json = r#"{
            "missiontitle": "Operation Red Flag",
            "missionbriefing": "CAP over the Persian Gulf",
            "missiondetails": "Detailed mission info here"
        }"#;
        let payload: Chunk3Payload = serde_json::from_str(json).unwrap();
        assert_eq!(payload.missiontitle, Some("Operation Red Flag".to_string()));
        assert_eq!(
            payload.missionbriefing,
            Some("CAP over the Persian Gulf".to_string())
        );
    }

    #[test]
    fn test_chunk9_deserialization() {
        let json = r#"{"menuauxdata": {"key": "value"}, "cargodata": null}"#;
        let payload: Chunk9Payload = serde_json::from_str(json).unwrap();
        assert!(payload.menuauxdata.is_some());
        // cargodata is null, so it will be None after deserialization
    }

    #[test]
    fn test_chunk11_deserialization() {
        let json = r#"{"payload": {"weapons": ["AIM-9X", "AIM-120C"]}}"#;
        let payload: Chunk11Payload = serde_json::from_str(json).unwrap();
        assert!(payload.payload.is_some());
    }

    #[test]
    fn test_chunk12_deserialization() {
        // Empty payload - heartbeat
        let json = r#"{}"#;
        let payload: Chunk12Payload = serde_json::from_str(json).unwrap();
        // Just verify it deserializes without error
        let _ = payload;
    }

    #[test]
    fn test_empty_available_recipients() {
        let json = r#"{"availablerecipients": {}}"#;
        let payload: Chunk4Payload = serde_json::from_str(json).unwrap();
        let recipients = payload.availablerecipients.unwrap();
        assert!(recipients.is_empty());
    }

    #[test]
    fn test_tomcat_state_deserialization() {
        let json = r#"{
        "canopy": false,
        "rdr": true,
        "pdstt": false,
        "pstt": false,
        "amt": true,
        "tcn": 71.0,
        "ics": true,
        "sngl": false,
        "jmr": false,
        "AM182": false,
        "ejsn": true,
        "markers": 0
    }"#;
        let state: TomcatState = serde_json::from_str(json).unwrap();
        assert_eq!(state.rdr, Some(true));
        assert_eq!(state.amt, Some(true));
        assert_eq!(state.am182, Some(false));
    }

    #[test]
    fn test_chunk10_with_riostate() {
        let json = r#"{
        "cid": 10,
        "riostate": {"rdr": true, "amt": true},
        "bpos": {"lat": 36.0, "lon": -115.0, "alt": 5000.0}
    }"#;
        let payload: Chunk10Payload = serde_json::from_str(json).unwrap();
        assert!(payload.riostate.is_some());
        assert_eq!(payload.riostate.unwrap().rdr, Some(true));
    }
}
