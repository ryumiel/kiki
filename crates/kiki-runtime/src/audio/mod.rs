#[cfg(feature = "audio-hardware")]
pub mod capture;
#[cfg(feature = "audio-hardware")]
pub mod codec;
#[cfg(feature = "audio-hardware")]
pub mod devices;
#[cfg(feature = "audio-hardware")]
pub mod mixer;
#[cfg(feature = "audio-hardware")]
mod playback_diagnostics;
#[cfg(feature = "audio-hardware")]
pub mod sfx;

#[cfg(all(feature = "audio-hardware", windows))]
mod capture_test;
#[cfg(all(feature = "audio-hardware", windows))]
mod discovery;
#[cfg(feature = "audio-hardware")]
mod lifecycle;
#[cfg(all(feature = "audio-hardware", windows))]
mod sample;
#[cfg(all(feature = "audio-hardware", windows))]
mod sample_playback;
#[cfg(all(feature = "audio-hardware", windows))]
pub use discovery::{AudioDirection, IntegrationAudio, SelectedAudioDevice, SelectionError};
#[cfg(all(feature = "audio-hardware", windows))]
pub use lifecycle::AudioClaim;
#[cfg(feature = "audio-hardware")]
pub(crate) use lifecycle::{AudioAdmission, DesktopAdmission};
#[cfg(feature = "audio-hardware")]
pub use lifecycle::{DesktopAudioLifecycle, OutputReplacementError};

#[cfg(feature = "audio-hardware")]
pub(crate) trait NativeStream: Send + Sync + 'static {
    fn stop_confirmed(&self) -> bool {
        true
    }
}

#[cfg(feature = "audio-hardware")]
impl NativeStream for cpal::Stream {
    #[cfg(target_os = "macos")]
    fn stop_confirmed(&self) -> bool {
        use cpal::traits::StreamTrait;

        // CoreAudio's destructor discards stop errors. Its explicit pause
        // reports the synchronous AudioUnit stop result.
        self.pause()
            .inspect_err(|error| log::error!("[audio] native stream stop failed: {error}"))
            .is_ok()
    }
}

#[cfg(feature = "audio-hardware")]
fn release_native_stream(stream: Option<Box<dyn NativeStream>>, confirm_stop: bool) -> bool {
    use std::panic::{catch_unwind, AssertUnwindSafe};

    stream.is_none_or(|stream| {
        let stopped = !confirm_stop
            || catch_unwind(AssertUnwindSafe(|| stream.stop_confirmed())).unwrap_or(false);
        let released = catch_unwind(AssertUnwindSafe(|| drop(stream))).is_ok();
        if !released {
            log::error!("[audio] native stream panicked during release");
        }
        stopped && released
    })
}

#[cfg(not(feature = "audio-hardware"))]
pub mod null_capture;
#[cfg(not(feature = "audio-hardware"))]
pub mod null_mixer;

#[cfg(feature = "audio-hardware")]
pub use capture::{AudioCapture, AudioCaptureStatus};
#[cfg(feature = "audio-hardware")]
#[allow(unused_imports)]
pub use devices::{get_input_devices, get_output_devices, AudioDevice};
#[cfg(feature = "audio-hardware")]
pub mod mixer_handle;
#[cfg(feature = "audio-hardware")]
mod owner;
#[cfg(feature = "audio-hardware")]
pub use mixer::{AudioLane, AudioMixer, RioWriteState};
#[cfg(feature = "audio-hardware")]
pub use mixer_handle::MixerHandle;
#[cfg(feature = "audio-hardware")]
pub use sfx::{resample_to_device_rate, SfxBank, SfxId};

#[cfg(not(feature = "audio-hardware"))]
pub use null_capture::NullAudioCapture as AudioCapture;
#[cfg(not(feature = "audio-hardware"))]
pub use null_mixer::{AudioLane, NullAudioMixer as AudioMixer};

/// When audio-hardware is disabled, provide a default `AudioCaptureStatus`.
#[cfg(not(feature = "audio-hardware"))]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AudioCaptureStatus {
    pub is_running: bool,
    pub is_ptt_active: bool,
    pub device_name: Option<String>,
}

// ── Null SFX stubs when audio-hardware is disabled ──

/// Sound effect identifiers (always available for PTT event loop references).
#[cfg(not(feature = "audio-hardware"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SfxId {
    PttPushed,
    PttReleased,
    Error,
    Confirmed,
    EarconConfirmed,
    EarconBlocked,
    EarconWarning,
}

/// Null SFX bank — `get()` always returns `None`.
#[cfg(not(feature = "audio-hardware"))]
pub struct SfxBank;

#[cfg(not(feature = "audio-hardware"))]
impl SfxBank {
    pub fn get(&self, _id: SfxId) -> Option<&[f32]> {
        None
    }

    #[cfg(test)]
    pub fn empty() -> Self {
        Self
    }
}

/// No-op resample when audio-hardware is disabled.
#[cfg(not(feature = "audio-hardware"))]
pub fn resample_to_device_rate(_pcm16: &[u8], _source_rate: u32, _target_rate: u32) -> Vec<f32> {
    Vec::new()
}

/// Abstraction over audio capture for testability.
///
/// Consumers that need audio (PTT event loop, bridge client) hold
/// `Arc<dyn AudioSource>` instead of a concrete `Arc<AudioCapture>`,
/// enabling deterministic integration tests with mock implementations.
pub trait AudioSource: Send + Sync {
    fn allows_capture(&self) -> bool {
        true
    }
    fn start(&self, device: Option<String>) -> Result<(), crate::RuntimeError>;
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
    fn health_snapshot(&self) -> kiki_speech::AudioHealthSnapshot;
}

/// Sample capture first so its locks never overlap the mixer lock.
pub fn health_snapshot(
    capture: &AudioCapture,
    mixer: &parking_lot::Mutex<AudioMixer>,
) -> kiki_speech::AudioHealthSnapshot {
    let mut health = capture.health_snapshot();
    let mixer = mixer.lock();
    health.mixer_error_flag = mixer.has_mixer_error();
    health.mixer_last_error = mixer.mixer_last_error();
    health
}

/// Combined audio health + level payload for push-based updates.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct AudioHealthPayload {
    pub is_running: bool,
    pub is_ptt_active: bool,
    pub device_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rms_level: Option<f32>,
    pub capture_active: bool,
    pub dropped_drain_chunks: u64,
    pub dropped_drain_chunks_16k: u64,
    pub error_flag: bool,
    pub last_error: Option<String>,
    pub mixer_error_flag: bool,
    pub mixer_last_error: Option<String>,
}

/// Resolves the path to the sound effects directory.
pub fn resolve_sfx_dir() -> std::path::PathBuf {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest_dir.join("../../sound_effect_source")
}
