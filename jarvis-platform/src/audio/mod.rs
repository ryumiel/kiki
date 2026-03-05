//! Audio subsystem — capture, mixer, codec, sfx, devices.
//!
//! Populated in Step 2 (module moves). Feature-gated in Step 3.

/// Combined audio health + level payload for push-based updates.
/// Placeholder — replaced when `wiring.rs` moves in Step 5.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct AudioHealthPayload {
    pub is_running: bool,
    pub is_ptt_active: bool,
    pub device_name: Option<String>,
    pub rms_level: f32,
    pub capture_active: bool,
    pub dropped_drain_chunks: u64,
    pub dropped_drain_chunks_16k: u64,
    pub error_flag: bool,
    pub last_error: Option<String>,
}
