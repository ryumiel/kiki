//! DCS-BIOS protocol parser and telemetry extraction.
//!
//! This module handles:
//! - Parsing the DCS-BIOS binary protocol (sync detection, frame parsing)
//! - Generic telemetry extraction from the memory map using DCS-BIOS JSON definitions
//! - Gauge denormalization via per-aircraft lookup tables

mod checkpoint;
mod cockpit_metadata;
mod control_catalog;
pub mod gauge_lut;
pub mod generic_extract;
pub mod json_loader;
mod parser;
pub mod reconstruction;
pub mod replay;
pub mod resolve;
mod udp;

pub use checkpoint::{run_checkpoint_test, CheckpointResult, FlightCheckpoint, CHECKPOINTS};
pub use control_catalog::DcsControlCatalog;
pub use gauge_lut::{
    GaugeDiffEntry, GaugeExportEntry, GaugeLutError, GaugeLutExport, GaugeReading, LutType,
};
pub use generic_extract::ControlValue;
pub use json_loader::{load_aircraft_controls, ControlDef, JsonLoaderError, OutputDef};
pub use parser::DcsBiosParser;
pub use replay::{run_replay_test, ReplayHarness};
pub use udp::{join_multicast_on_all, join_multicast_on_all_tokio, UdpListener};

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
