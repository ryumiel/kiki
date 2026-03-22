use serde::{Deserialize, Serialize};

/// Point-in-time snapshot of audio capture health for UI / debug surfaces.
///
/// Returned by `AudioCapture::health_snapshot()` and serialised into
/// `UnifiedStateResponse.audio` so the frontend can display capture status
/// without polling separate endpoints.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AudioHealthSnapshot {
    /// Whether the CPAL capture stream is currently open.
    pub capture_active: bool,
    /// Name of the currently selected input device, if any.
    pub device_name: Option<String>,
    /// Current RMS audio level (0.0-1.0 float stored as bit-cast u32).
    pub rms_level: f32,
    /// Whether PTT is pressed.
    pub ptt_active: bool,
    /// Per-sample overflow at the CPAL -> SPSC ring boundary (diagnostic only).
    pub dropped_spsc_samples: u64,
    /// Chunks lost at the drain thread -> speech actor mpsc boundary (24 kHz).
    pub dropped_drain_chunks: u64,
    /// Chunks lost at the drain thread -> speech actor mpsc boundary (16 kHz).
    pub dropped_drain_chunks_16k: u64,
    /// Whether a capture error has been recorded.
    pub error_flag: bool,
    /// Last error message, if any.
    pub last_error: Option<String>,
    /// Whether a mixer/output error has been recorded.
    pub mixer_error_flag: bool,
    /// Last mixer error message, if any.
    pub mixer_last_error: Option<String>,
}
