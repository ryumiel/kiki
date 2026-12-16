pub mod chunks;
pub mod client;
mod comm_types;
pub mod events;
mod intent_map;
pub mod intents;
pub mod jester;
pub mod mock;
pub mod presets;
pub mod protocol;
pub mod radio;
pub mod recipients;
pub mod state;

#[cfg(test)]
mod tests;

pub use client::VaicomClient;
pub use events::VaicomEventListener;
pub use intents::{execute_comm_intent, send_intent_direct, CommError, CommResult};
pub use jester::execute_jester_command;
pub use jester::{
    execute_command as execute_jester, IntentMatcher, JesterCommand, JesterError, JesterState,
};
pub use presets::ChannelPreset;
pub use radio::VaicomRadioState;
pub use recipients::RecipientRegistry;
pub use state::{StateBuffer, VaicomState, VaicomStateListener};

use kiki_core::comms::{CommsRadio, MissionContext, PlayerInfo, VaicomSnapshot};
use kiki_core::frequency::normalize_freq_to_mhz;

pub const VAICOM_DEFAULT_PORT: u16 = 33491;
pub const VAICOM_STATE_PORT: u16 = 33492;
pub const VAICOM_EVENTS_PORT: u16 = 44111;

/// Compatibility UDP has no owner authority. Version-marked traffic must use
/// the challenged bridge and cannot become a permissive legacy DTO.
pub(crate) fn parse_legacy_packet<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
) -> Result<Option<T>, serde_json::Error> {
    let value: serde_json::Value = serde_json::from_slice(bytes)?;
    if value.get("protocol").is_some() {
        return Ok(None);
    }
    serde_json::from_value(value).map(Some)
}

/// Mission lifecycle events parsed from VAICOM beacons
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissionLifecycleEvent {
    /// Mission start (beacon: "missiondata.update.beacon.lock")
    MissionStart,
    /// Mission end (beacon: "missiondata.update.beacon.unlock")
    MissionEnd,
}

/// Inputs from the legacy state listener, in simulator arrival order.
#[derive(Debug)]
pub enum VaicomStateUpdate {
    Snapshot(Box<VaicomState>),
    Lifecycle(MissionLifecycleEvent),
}

/// Convert a full `VaicomState` into a domain-level `VaicomSnapshot`.
///
/// Extracts mission context, player info, radios, recipients, presets,
/// and aircraft ID from the VAICOM chunk payloads. All frequencies are
/// normalized from Hz to MHz at the boundary.
pub fn vaicom_state_to_snapshot(state: &VaicomState) -> VaicomSnapshot {
    let mission = MissionContext {
        theatre: state.chunk1.as_ref().and_then(|c| c.theatre.clone()),
        title: state.chunk3.as_ref().and_then(|c| c.missiontitle.clone()),
        briefing: state
            .chunk3
            .as_ref()
            .and_then(|c| c.missionbriefing.clone()),
        details: state.chunk3.as_ref().and_then(|c| c.missiondetails.clone()),
        multiplayer: state.chunk1.as_ref().and_then(|c| c.multiplayer),
    };

    let player = PlayerInfo {
        callsign: state.chunk2.as_ref().and_then(|c| c.playercallsign.clone()),
        username: state.chunk2.as_ref().and_then(|c| c.playerusername.clone()),
        coalition: state
            .chunk2
            .as_ref()
            .and_then(|c| c.playercoalition.clone()),
        unit_id: state.chunk2.as_ref().and_then(|c| c.playerunitid),
        airborne: state.chunk2.as_ref().and_then(|c| c.airborne),
    };

    let radio_list = state
        .chunk2
        .as_ref()
        .and_then(|chunk| chunk.radios.as_ref());
    let radios = radio_list
        .map(|radios| {
            radios
                .iter()
                .map(|radio| CommsRadio {
                    name: radio.name.clone(),
                    frequency_mhz: normalize_freq_to_mhz(radio.freq),
                    modulation: radio.modulation.clone(),
                    volume: radio.volume,
                    guard: radio.guard,
                    intercom: radio.intercom,
                    device_id: radio.deviceid,
                })
                .collect()
        })
        .unwrap_or_default();

    let recipients = RecipientRegistry::from_state(state).to_domain_map();
    let roster_observed = state
        .chunk4
        .as_ref()
        .is_some_and(|c| c.availablerecipients.is_some())
        || state
            .chunk5
            .as_ref()
            .is_some_and(|c| c.availablerecipients.is_some())
        || state
            .chunk6
            .as_ref()
            .is_some_and(|c| c.availablerecipients.is_some())
        || state
            .chunk7
            .as_ref()
            .is_some_and(|c| c.availablerecipients.is_some())
        || state
            .chunk8
            .as_ref()
            .is_some_and(|c| c.availablerecipients.is_some());

    let presets = state.theatre().and_then(presets::load_presets_for_theatre);

    let aircraft_id = state.chunk2.as_ref().and_then(|c| c.id.clone());

    VaicomSnapshot {
        mission,
        player,
        radios,
        radios_observed: radio_list.is_some(),
        recipients,
        roster_observed,
        presets,
        aircraft_id,
    }
}

#[cfg(test)]
mod roster_observation_tests {
    use super::*;

    #[test]
    fn recipient_field_presence_distinguishes_absent_empty_and_populated() {
        let absent: VaicomState = serde_json::from_value(serde_json::json!({
            "chunk4": {}
        }))
        .unwrap();
        let empty: VaicomState = serde_json::from_value(serde_json::json!({
            "chunk4": { "availablerecipients": {} }
        }))
        .unwrap();
        let populated: VaicomState = serde_json::from_value(serde_json::json!({
            "chunk4": { "availablerecipients": { "AWACS": [{ "id_": 1, "callsign": "Darkstar" }] } }
        }))
        .unwrap();
        let a = vaicom_state_to_snapshot(&absent);
        let e = vaicom_state_to_snapshot(&empty);
        let p = vaicom_state_to_snapshot(&populated);
        assert!(!a.roster_observed);
        assert!(e.roster_observed && e.recipients.is_empty());
        assert!(p.roster_observed && !p.recipients.is_empty());
        for chunk in ["chunk4", "chunk5", "chunk6", "chunk7", "chunk8"] {
            let mut value = serde_json::Map::new();
            value.insert(
                chunk.into(),
                serde_json::json!({ "availablerecipients": {} }),
            );
            let state: VaicomState = serde_json::from_value(value.into()).unwrap();
            assert!(vaicom_state_to_snapshot(&state).roster_observed, "{chunk}");
        }
        assert!(!vaicom_state_to_snapshot(&VaicomState::default()).roster_observed);
    }
}
