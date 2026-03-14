use std::collections::HashMap;
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

const F14_DEFINITION_JSON: &str =
    include_str!("../../../../contracts/aircraft/f-14/definition.json");

static F14_DEFINITION: LazyLock<AircraftDefinition> = LazyLock::new(|| {
    serde_json::from_str(F14_DEFINITION_JSON)
        .expect("failed to parse contracts/aircraft/f-14/definition.json")
});

/// A named DCS device entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceEntry {
    pub id: u32,
    pub name: String,
    pub role: Option<String>,
    pub am: Option<bool>,
    pub fm: Option<bool>,
}

/// A TX slot assignment (maps a PTT slot to a device).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TxSlotEntry {
    pub device_id: u32,
    pub label: String,
}

/// Intercom device configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntercomConfig {
    pub device_id: u32,
    pub label: String,
    pub recipients: Vec<String>,
}

/// Aircraft-specific behavioural properties.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AircraftProperties {
    pub theme: Option<String>,
    pub single_hotkey: Option<bool>,
    pub radio_delay_ms: Option<u32>,
    pub has_copilot: Option<bool>,
    pub copilot_name: Option<String>,
    pub copilot_recipient_class: Option<String>,
}

/// Definition contract for a supported DCS aircraft.
///
/// Loaded from `contracts/aircraft/<id>/definition.json` at compile time
/// via [`AircraftDefinition::load`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AircraftDefinition {
    /// Canonical aircraft identifier (e.g. `"F-14"`).
    pub id: String,
    /// Known variant IDs as reported by VAICOM (e.g. `"F-14B"`).
    pub variants: Vec<String>,
    /// Human-readable name (e.g. `"F-14 Tomcat"`).
    pub display_name: String,
    /// Aircraft-specific behavioural properties.
    #[serde(default)]
    pub properties: AircraftProperties,
    /// Named DCS devices for this aircraft.
    #[serde(default)]
    pub devices: HashMap<String, DeviceEntry>,
    /// PTT TX slot to device mapping.
    #[serde(default)]
    pub tx_assignment: HashMap<String, TxSlotEntry>,
    /// Intercom device and recipient list.
    pub intercom: Option<IntercomConfig>,
}

impl AircraftDefinition {
    /// Return all available aircraft definitions.
    pub fn available() -> Vec<&'static AircraftDefinition> {
        vec![&*F14_DEFINITION]
    }

    /// Load aircraft definition by canonical ID (e.g., `"F-14"`).
    ///
    /// Returns `None` if no definition with that ID exists.
    pub fn load_by_id(id: &str) -> Option<Self> {
        Self::available()
            .into_iter()
            .find(|d| d.id.eq_ignore_ascii_case(id))
            .cloned()
    }

    /// Load aircraft definition for a given aircraft type ID (e.g., `"F-14B"`).
    ///
    /// Matches case-insensitively against the `variants` list.
    /// Returns `None` if no matching definition is found.
    pub fn load(aircraft_type_id: &str) -> Option<Self> {
        let def = &*F14_DEFINITION;
        if def.matches_variant(aircraft_type_id) {
            Some(def.clone())
        } else {
            None
        }
    }

    /// Resolve TX slot to device ID.
    ///
    /// e.g., `"tx1"` → `Some(3)`, `"tx2"` → `Some(4)`, `"tx3"` → `Some(2)`
    pub fn resolve_tx_device_id(&self, slot: &str) -> Option<u32> {
        self.tx_assignment.get(slot).map(|entry| entry.device_id)
    }

    /// Check if a given aircraft type ID matches this definition's variants list
    /// (case-insensitive exact match).
    pub fn matches_variant(&self, aircraft_type_id: &str) -> bool {
        let lower = aircraft_type_id.to_lowercase();
        self.variants.iter().any(|v| v.to_lowercase() == lower)
    }
}
