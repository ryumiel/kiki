pub mod protocol;
pub mod events;
pub mod state;
pub mod client;

pub use state::{VaicomState, VaicomStateListener};
pub use client::VaicomClient;

pub const VAICOM_DEFAULT_PORT: u16 = 33491;
pub const VAICOM_STATE_PORT: u16 = 33492;
pub const VAICOM_EVENTS_PORT: u16 = 44111;
