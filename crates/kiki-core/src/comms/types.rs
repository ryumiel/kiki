//! Domain types for the comms subsystem and ingest boundary.

use std::collections::HashMap;

use serde::Serialize;

/// A single airfield channel preset extracted from a terrain `radio.lua` file.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
pub struct ChannelPreset {
    /// Radio identifier (e.g., `"airfield26_0"`)
    pub radio_id: String,
    /// Airfield callsign extracted from `_("name")` wrapper (e.g., `"ABR"`).
    /// Empty string when the entry has `callsign = {}`.
    pub callsign: String,
    /// ATC roles (e.g., `["ground", "tower", "approach"]`)
    pub roles: Vec<String>,
    /// Primary frequency in Hz, if assigned (e.g., `118_500_000.0`).
    /// `None` when the entry has `frequency = {}`.
    pub frequency_hz: Option<f64>,
    /// Modulation type (`"AM"` or `"FM"`), present when `frequency_hz` is `Some`.
    pub modulation: Option<String>,
}

/// Recipient information from the VAICOM available-recipients data.
///
/// Serialize-only DTO — never deserialized from external input.
#[derive(Debug, Clone, Default, Serialize)]
pub struct CommsRecipient {
    #[serde(rename = "id_")]
    pub id: u64,
    pub callsign: String,
    pub fullname: Option<String>,
    #[serde(rename = "type")]
    pub unit_type: Option<String>,
    pub freq: Option<f64>,
    pub coalition: Option<String>,
    pub ishuman: Option<bool>,
    #[serde(rename = "mod")]
    pub modulation: Option<String>,
    pub index: Option<u32>,
    pub range: Option<f64>,
    pub pos: Option<serde_json::Value>,
    pub altfreq: Option<Vec<f64>>,
    pub playerid: Option<String>,
}

/// Domain-level radio transmission event.
///
/// Distilled from the VAICOM `RadioEvent` wire type, carrying only the
/// fields needed by upper layers.
#[derive(Debug, Clone, Default, Serialize)]
pub struct TransmissionEvent {
    pub sender_id: u64,
    pub receiver_id: u64,
    pub text: String,
    pub event_id: u32,
}

/// Mission-level metadata from the DCS server.
#[derive(Debug, Clone, Default, Serialize)]
pub struct MissionContext {
    pub theatre: Option<String>,
    pub title: Option<String>,
    pub briefing: Option<String>,
    pub details: Option<String>,
    pub multiplayer: Option<bool>,
}

/// Player identity and status within the current mission.
#[derive(Debug, Clone, Default, Serialize)]
pub struct PlayerInfo {
    pub callsign: Option<String>,
    pub username: Option<String>,
    pub coalition: Option<String>,
    pub unit_id: Option<u64>,
    pub airborne: Option<bool>,
}

/// A single radio entry from the player's aircraft.
#[derive(Debug, Clone, Serialize)]
pub struct CommsRadio {
    pub name: String,
    pub frequency_mhz: f64,
    pub modulation: Option<String>,
    pub volume: Option<f64>,
    pub guard: Option<bool>,
    /// True when this entry is an intercom (ICS), not an actual radio.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub intercom: Option<bool>,
    /// DCS device ID for this radio entry, propagated from VAICOM RadioInfo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_id: Option<u32>,
}

/// Aggregate snapshot of all VAICOM-sourced comms state.
#[derive(Debug, Clone, Default)]
pub struct VaicomSnapshot {
    pub mission: MissionContext,
    pub player: PlayerInfo,
    pub radios: Vec<CommsRadio>,
    /// VAICOM explicitly supplied the list, including an empty one.
    pub radios_observed: bool,
    pub recipients: HashMap<String, HashMap<u64, CommsRecipient>>,
    /// At least one VAICOM recipient field was present in this snapshot.
    pub roster_observed: bool,
    pub presets: Option<Vec<ChannelPreset>>,
    pub aircraft_id: Option<String>,
}

/// Trait abstracting access to the DCS-BIOS shared-memory buffer.
///
/// Implementors own the raw memory block and know how to apply
/// incoming DCS-BIOS UDP packets to update it.
pub trait BiosMemorySource: Send {
    /// Return the current memory contents.
    fn memory(&self) -> &[u8];
    /// Apply a raw DCS-BIOS UDP packet to the internal buffer.
    fn parse_packet(&mut self, data: &[u8]);
}
