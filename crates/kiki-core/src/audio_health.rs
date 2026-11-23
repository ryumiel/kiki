use serde::{Deserialize, Serialize};

/// Point-in-time snapshot of audio health for UI / debug surfaces.
///
/// Returned by `AudioCapture::health_snapshot()` and serialised into
/// `UnifiedStateResponse.audio` so the frontend can display audio status
/// without polling separate endpoints.
///
/// Capture-side fields are populated directly by `AudioCapture`. Mixer-side
/// fields (`mixer_error_flag`, `mixer_last_error`) default to healthy and
/// are filled in by the wiring layer (e.g., `watch_audio_health`,
/// `watch_world_model`, `get_core_state`) which has access to `AudioMixer`.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AudioHealthSnapshot {
    /// Whether the CPAL capture stream is currently open.
    pub capture_active: bool,
    /// Name of the currently selected input device, if any.
    pub device_name: Option<String>,
    /// Latest measured RMS (0.0–1.0) for the current capture stream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rms_level: Option<f32>,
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
    /// Defaults to `false`; populated by the wiring layer, not by capture.
    pub mixer_error_flag: bool,
    /// Last mixer error message, if any.
    /// Defaults to `None`; populated by the wiring layer, not by capture.
    pub mixer_last_error: Option<String>,
}
