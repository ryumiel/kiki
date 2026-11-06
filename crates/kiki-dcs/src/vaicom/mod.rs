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

    let radios = state
        .chunk2
        .as_ref()
        .and_then(|chunk| chunk.radios.as_ref())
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

    let presets = state.theatre().and_then(presets::load_presets_for_theatre);

    let aircraft_id = state.chunk2.as_ref().and_then(|c| c.id.clone());

    VaicomSnapshot {
        mission,
        player,
        radios,
        recipients,
        presets,
        aircraft_id,
    }
}
