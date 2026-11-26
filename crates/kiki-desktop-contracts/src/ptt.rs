use serde::{Deserialize, Serialize};

/// Identifies which TX slot a PTT binding controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum PttTxSlot {
    TX1,
    TX2,
    TX3,
    TX4,
}

impl PttTxSlot {
    /// All TX slot variants for iteration.
    #[allow(dead_code)]
    pub const ALL: [PttTxSlot; 4] = [
        PttTxSlot::TX1,
        PttTxSlot::TX2,
        PttTxSlot::TX3,
        PttTxSlot::TX4,
    ];
}

/// A physical joystick button identifier.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct JoystickButton {
    /// UUID from the HID/gilrs layer (None if not yet resolved).
    pub device_uuid: Option<String>,
    /// Human-readable device name (e.g. "Thrustmaster Warthog Throttle").
    pub device_name: String,
    /// Button index on the device.
    pub button_code: u32,
}

/// A PTT binding: which joystick button is mapped and how to display it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct PttBinding {
    pub button: JoystickButton,
    pub display_name: String,
}
