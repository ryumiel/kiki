//! DCS-BIOS protocol parser and telemetry extraction.
//!
//! This module handles:
//! - Parsing the DCS-BIOS binary protocol (sync detection, frame parsing)
//! - Extracting F-14B telemetry values from the memory map
//! - Converting raw values to meaningful units

mod checkpoint;
pub(crate) mod gauge_lut;
mod parser;
pub mod replay;
#[cfg(test)]
mod runtime_json_tests;
mod telemetry;
mod udp;

pub use checkpoint::{run_checkpoint_test, CheckpointResult, FlightCheckpoint, CHECKPOINTS};
pub use parser::DcsBiosParser;
pub use replay::{run_replay_test, ReplayHarness};
pub use telemetry::{AoaIndexer, F14Telemetry, GearState};
pub use udp::UdpListener;

/// DCS-BIOS protocol constants
pub mod protocol {
    /// Sync sequence: 4 bytes of 0x55
    pub const SYNC_BYTES: [u8; 4] = [0x55, 0x55, 0x55, 0x55];

    /// Default multicast group for DCS-BIOS UDP export
    pub const MULTICAST_GROUP: &str = "239.255.50.10";

    /// Default UDP port
    pub const UDP_PORT: u16 = 5010;

    /// F-14 module base address
    pub const F14_BASE_ADDRESS: u16 = 0x1200;
}
