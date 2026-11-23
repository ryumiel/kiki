//! Null audio capture — used when the `audio-hardware` feature is disabled.
//! Implements `AudioSource` with no-op methods returning silence/defaults.

use crate::audio::{AudioCaptureStatus, AudioSource};
use crate::RuntimeError;
use kiki_speech::AudioHealthSnapshot;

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
    fn start(&self, _device: Option<String>) -> Result<(), RuntimeError> {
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
            rms_level: None,
            ptt_active: false,
            dropped_spsc_samples: 0,
            dropped_drain_chunks: 0,
            dropped_drain_chunks_16k: 0,
            error_flag: false,
            last_error: None,
            mixer_error_flag: false,
            mixer_last_error: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_capture_start_succeeds() {
        let cap = NullAudioCapture::new();
        assert!(cap.start(None).is_ok());
        assert!(cap.start(Some("fake-device".into())).is_ok());
    }

    #[test]
    fn null_capture_reports_inactive() {
        let cap = NullAudioCapture::new();
        assert!(!cap.is_running());
        assert!(!cap.is_active());
    }

    #[test]
    fn null_capture_ptt_returns_empty() {
        let cap = NullAudioCapture::new();
        assert!(cap.on_ptt_press().is_empty());
        assert!(cap.on_ptt_release().is_empty());
    }

    #[test]
    fn null_capture_drain_is_noop() {
        let cap = NullAudioCapture::new();
        cap.drain_pending_chunks(); // should not panic
    }

    #[test]
    fn null_capture_chunk_receivers_are_none() {
        let cap = NullAudioCapture::new();
        assert!(cap.take_chunk_receiver().is_none());
        assert!(cap.take_chunk_receiver_16k().is_none());
    }

    #[test]
    fn null_capture_counters_are_zero() {
        let cap = NullAudioCapture::new();
        assert_eq!(cap.dropped_drain_chunks(), 0);
        assert_eq!(cap.dropped_drain_chunks_16k(), 0);
        assert_eq!(cap.get_rms_level(), 0.0);
    }

    #[test]
    fn null_capture_status_reflects_inactive() {
        let cap = NullAudioCapture::new();
        let status = cap.get_status();
        assert!(!status.is_running);
        assert!(!status.is_ptt_active);
        assert!(status.device_name.is_none());
    }

    #[test]
    fn null_capture_health_snapshot_all_defaults() {
        let cap = NullAudioCapture::new();
        let snap = cap.health_snapshot();
        assert!(!snap.capture_active);
        assert!(!snap.ptt_active);
        assert!(!snap.error_flag);
        assert!(snap.last_error.is_none());
        assert!(!snap.mixer_error_flag);
        assert!(snap.mixer_last_error.is_none());
        assert_eq!(snap.rms_level, None);
    }

    #[test]
    fn null_audio_capture_is_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<NullAudioCapture>();
    }
}
