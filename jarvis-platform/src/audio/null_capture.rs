//! Null audio capture — used when the `audio-hardware` feature is disabled.
//! Implements `AudioSource` with no-op methods returning silence/defaults.

use crate::audio::{AudioCaptureStatus, AudioSource};
use naval_aviation_core::speech::AudioHealthSnapshot;

pub struct NullAudioCapture;

impl Default for NullAudioCapture {
    fn default() -> Self {
        Self::new()
    }
}

impl NullAudioCapture {
    pub fn new() -> Self {
        log::info!("[audio] Audio hardware disabled — using NullAudioCapture");
        Self
    }
}

impl AudioSource for NullAudioCapture {
    fn start(
        &self,
        _device: Option<String>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        log::warn!("[audio] start() called on NullAudioCapture (no-op)");
        Ok(())
    }

    fn stop(&self) {}
    fn is_running(&self) -> bool {
        false
    }
    fn is_active(&self) -> bool {
        false
    }
    fn on_ptt_press(&self) -> Vec<i16> {
        Vec::new()
    }
    fn on_ptt_release(&self) -> Vec<i16> {
        Vec::new()
    }
    fn drain_pending_chunks(&self) {}

    fn take_chunk_receiver(&self) -> Option<tokio::sync::mpsc::Receiver<Vec<i16>>> {
        None
    }
    fn return_chunk_receiver(&self, _rx: tokio::sync::mpsc::Receiver<Vec<i16>>) {}
    fn take_chunk_receiver_16k(&self) -> Option<tokio::sync::mpsc::Receiver<Vec<i16>>> {
        None
    }

    fn dropped_drain_chunks(&self) -> u32 {
        0
    }
    fn dropped_drain_chunks_16k(&self) -> u32 {
        0
    }
    fn get_rms_level(&self) -> f32 {
        0.0
    }

    fn get_status(&self) -> AudioCaptureStatus {
        AudioCaptureStatus {
            is_running: false,
            is_ptt_active: false,
            device_name: None,
        }
    }

    fn health_snapshot(&self) -> AudioHealthSnapshot {
        AudioHealthSnapshot {
            capture_active: false,
            device_name: None,
            rms_level: 0.0,
            ptt_active: false,
            dropped_spsc_samples: 0,
            dropped_drain_chunks: 0,
            dropped_drain_chunks_16k: 0,
            error_flag: false,
            last_error: None,
        }
    }
}
