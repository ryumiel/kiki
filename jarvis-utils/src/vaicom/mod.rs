//! VAICOM types for jarvis-utils.
//!
//! This module duplicates the minimal set of types from naval-aviation-core
//! needed for the live test utilities, allowing jarvis-utils to be independent.

pub mod chunks;
pub mod protocol;
pub mod state;
pub mod client;
pub mod radio;
pub mod intents;

pub use state::{VaicomState, StateBuffer};
pub use client::VaicomClient;
pub use radio::VaicomRadioState;

pub const VAICOM_DEFAULT_PORT: u16 = 33491;
pub const VAICOM_STATE_PORT: u16 = 33492;
pub const VAICOM_EVENTS_PORT: u16 = 44111;
