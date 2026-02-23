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
    execute_command as execute_jester, execute_from_intent, match_intent, JesterCommand,
    JesterError, JesterState,
};
pub use presets::{parse_terrain_radio_lua, ChannelPreset};
pub use radio::VaicomRadioState;
pub use recipients::RecipientRegistry;
pub use state::{StateBuffer, VaicomState, VaicomStateListener};

pub const VAICOM_DEFAULT_PORT: u16 = 33491;
pub const VAICOM_STATE_PORT: u16 = 33492;
pub const VAICOM_EVENTS_PORT: u16 = 44111;

/// Mission lifecycle events parsed from VAICOM beacons
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissionLifecycleEvent {
    /// Mission start (beacon: "missiondata.update.beacon.lock")
    MissionStart,
    /// Mission end (beacon: "missiondata.update.beacon.unlock")
    MissionEnd,
}
