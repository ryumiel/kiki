pub mod chunks;
pub mod protocol;
pub mod events;
pub mod state;
pub mod client;
pub mod intents;
pub mod jester;
pub mod radio;
pub mod recipients;
pub mod mock;

#[cfg(test)]
mod tests;

pub use state::{StateBuffer, VaicomState, VaicomStateListener};
pub use client::VaicomClient;
pub use events::VaicomEventListener;
pub use intents::{execute_comm_intent, send_intent_direct, CommResult, CommError};
pub use jester::execute_jester_command;
pub use jester::{
    JesterCommand,
    JesterError,
    JesterState,
    execute_command as execute_jester,
    execute_from_intent,
    match_intent,
};
pub use radio::VaicomRadioState;
pub use recipients::RecipientRegistry;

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
