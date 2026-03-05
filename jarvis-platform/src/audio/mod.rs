pub mod capture;
pub mod codec;
pub mod devices;
pub mod mixer;
pub mod sfx;

pub use capture::{AudioCapture, AudioCaptureStatus};
#[allow(unused_imports)]
pub use devices::{get_input_devices, get_output_devices, AudioDevice};
pub use mixer::{AudioLane, AudioMixer};
pub use sfx::{resample_to_device_rate, SfxBank, SfxId};

/// Abstraction over audio capture for testability.
///
/// Consumers that need audio (PTT event loop, bridge client) hold
/// `Arc<dyn AudioSource>` instead of a concrete `Arc<AudioCapture>`,
/// enabling deterministic integration tests with mock implementations.
pub trait AudioSource: Send + Sync {
    fn start(&self, device: Option<String>) -> Result<(), Box<dyn std::error::Error + Send + Sync>>;
    fn stop(&self);
    fn is_running(&self) -> bool;
    fn is_active(&self) -> bool;
    fn on_ptt_press(&self) -> Vec<i16>;
    fn on_ptt_release(&self) -> Vec<i16>;
    fn drain_pending_chunks(&self);
    fn take_chunk_receiver(&self) -> Option<tokio::sync::mpsc::Receiver<Vec<i16>>>;
    fn return_chunk_receiver(&self, rx: tokio::sync::mpsc::Receiver<Vec<i16>>);
    fn take_chunk_receiver_16k(&self) -> Option<tokio::sync::mpsc::Receiver<Vec<i16>>>;
    fn dropped_drain_chunks(&self) -> u32;
    fn dropped_drain_chunks_16k(&self) -> u32;
    fn get_rms_level(&self) -> f32;
    fn get_status(&self) -> crate::audio::AudioCaptureStatus;
    fn health_snapshot(&self) -> naval_aviation_core::speech::AudioHealthSnapshot;
}

/// Combined audio health + level payload for push-based updates.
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
