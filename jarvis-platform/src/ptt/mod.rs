//! PTT subsystem — handler, joystick, channel, event loop.
//!
//! Populated in Step 2 (module moves).

/// Serializable snapshot of the PTT subsystem state.
/// Placeholder — replaced when `ptt/handler.rs` moves in Step 2.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct PttState {
    pub active_channel: Option<String>,
    pub is_listening: bool,
    pub listening_channel: Option<String>,
}
