use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::Stream;
use parking_lot::Mutex;
use ringbuf::traits::{Consumer, RingBuffer};
use ringbuf::HeapRb;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::{mpsc, Mutex as TokioMutex};

pub const CHUNK_SAMPLES: usize = 480;
pub const TARGET_SAMPLE_RATE: u32 = 24000;
pub const PREROLL_SAMPLES: usize = 12000;

/// Audio capture status for frontend display
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioCaptureStatus {
    pub is_running: bool,
    pub is_ptt_active: bool,
    pub device_name: Option<String>,
}

pub struct AudioCapture {
    stream: Mutex<Option<Stream>>,
    ring_buffer: Arc<Mutex<HeapRb<i16>>>,
    ptt_active: Arc<AtomicBool>,
    chunk_tx: mpsc::Sender<Vec<i16>>,
    chunk_rx: TokioMutex<mpsc::Receiver<Vec<i16>>>,
    chunk_accumulator: Arc<Mutex<Vec<i16>>>,
    current_device: Mutex<Option<String>>,
    error_flag: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
}

impl AudioCapture {
    pub fn new() -> Self {
        let (chunk_tx, chunk_rx) = mpsc::channel(100);
        Self {
            stream: Mutex::new(None),
            ring_buffer: Arc::new(Mutex::new(HeapRb::new(PREROLL_SAMPLES))),
            ptt_active: Arc::new(AtomicBool::new(false)),
            chunk_tx,
            chunk_rx: TokioMutex::new(chunk_rx),
            chunk_accumulator: Arc::new(Mutex::new(Vec::with_capacity(CHUNK_SAMPLES))),
            current_device: Mutex::new(None),
            error_flag: Arc::new(AtomicBool::new(false)),
            last_error: Arc::new(Mutex::new(None)),
        }
    }

    pub fn start(&self, device_name: Option<String>) -> Result<(), Box<dyn std::error::Error>> {
        self.stop();

        let host = cpal::default_host();
        let device = if let Some(ref name) = device_name {
            host.input_devices()?
                .find(|x| {
                    x.description()
                        .map(|d| d.name().to_string() == *name)
                        .unwrap_or(false)
                })
                .ok_or_else(|| format!("Device not found: {}", name))?
        } else {
            host.default_input_device()
                .ok_or_else(|| "No default input device found")?
        };

        let actual_device_name = device.description().ok().map(|d| d.name().to_string());

         let config = cpal::StreamConfig {
             channels: 1,
             sample_rate: TARGET_SAMPLE_RATE.into(),
             buffer_size: cpal::BufferSize::Default,
         };

        let ring_buffer = self.ring_buffer.clone();
        let ptt_active = self.ptt_active.clone();
        let chunk_tx = self.chunk_tx.clone();
        let chunk_accumulator = self.chunk_accumulator.clone();
        let error_flag = self.error_flag.clone();
        let last_error = self.last_error.clone();

        let stream = device.build_input_stream(
            &config,
            move |data: &[f32], _: &cpal::InputCallbackInfo| {
                let mut rb = ring_buffer.lock();
                let mut acc = chunk_accumulator.lock();

                for &s in data {
                    let sample = (s * 32767.0).clamp(-32768.0, 32767.0) as i16;

                    let _ = rb.push_overwrite(sample);

                    if ptt_active.load(Ordering::Acquire) {
                        acc.push(sample);
                        if acc.len() >= CHUNK_SAMPLES {
                            let chunk = acc.clone();
                            acc.clear();
                            let _ = chunk_tx.try_send(chunk);
                        }
                    } else if !acc.is_empty() {
                        acc.clear();
                    }
                }
            },
            move |err| {
                eprintln!("Audio input stream error: {}", err);
                error_flag.store(true, Ordering::Release);
                *last_error.lock() = Some(err.to_string());
            },
            None,
        )?;

        stream.play()?;
        *self.stream.lock() = Some(stream);
        *self.current_device.lock() = actual_device_name;

        Ok(())
    }

    pub fn stop(&self) {
        *self.stream.lock() = None;
        *self.current_device.lock() = None;
        self.ptt_active.store(false, Ordering::Release);
        self.chunk_accumulator.lock().clear();
        {
            let mut rb = self.ring_buffer.lock();
            rb.clear();
        }
        self.error_flag.store(false, Ordering::Release);
        *self.last_error.lock() = None;
    }

    pub fn is_running(&self) -> bool {
        self.stream.lock().is_some()
    }

    pub fn get_status(&self) -> AudioCaptureStatus {
        AudioCaptureStatus {
            is_running: self.stream.lock().is_some(),
            is_ptt_active: self.ptt_active.load(Ordering::Acquire),
            device_name: self.current_device.lock().clone(),
        }
    }

    pub fn ptt_active_flag(&self) -> Arc<AtomicBool> {
        self.ptt_active.clone()
    }

    pub async fn recv_chunk(&self) -> Option<Vec<i16>> {
        self.chunk_rx.lock().await.recv().await
    }

    pub fn on_ptt_press(&self) -> Vec<i16> {
        let preroll = self.ring_buffer.lock().iter().copied().collect();
        self.chunk_accumulator.lock().clear();
        self.ptt_active.store(true, Ordering::Release);
        preroll
    }

    pub fn on_ptt_release(&self) -> Vec<i16> {
        self.ptt_active.store(false, Ordering::Release);
        self.chunk_accumulator.lock().drain(..).collect()
    }

    pub fn is_active(&self) -> bool {
        self.ptt_active.load(Ordering::Acquire)
    }

    pub fn has_error(&self) -> bool {
        self.error_flag.load(Ordering::Acquire)
    }

    pub fn get_last_error(&self) -> Option<String> {
        self.last_error.lock().clone()
    }
}

impl Drop for AudioCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_audio_capture_initial_state() {
        let capture = AudioCapture::new();
        assert!(!capture.is_running());
        assert!(!capture.is_active());
    }

    #[test]
    fn test_audio_capture_status() {
        let capture = AudioCapture::new();
        let status = capture.get_status();
        assert!(!status.is_running);
        assert!(!status.is_ptt_active);
        assert!(status.device_name.is_none());
    }

    #[test]
    fn test_ptt_press_returns_preroll() {
        let capture = AudioCapture::new();
        let preroll = capture.on_ptt_press();
        // Ring buffer should be empty initially
        assert!(preroll.is_empty());
        assert!(capture.is_active());
    }

    #[test]
    fn test_ptt_release_clears_active() {
        let capture = AudioCapture::new();
        capture.on_ptt_press();
        let remaining = capture.on_ptt_release();
        assert!(!capture.is_active());
        assert!(remaining.is_empty());
    }

     #[test]
     fn test_audio_capture_status_after_press() {
         let capture = AudioCapture::new();
         capture.on_ptt_press();
         let status = capture.get_status();
         assert!(status.is_ptt_active);
     }

      #[test]
      fn test_target_sample_rate_is_24khz() {
          assert_eq!(TARGET_SAMPLE_RATE, 24000);
      }

      #[test]
      fn test_chunk_samples_is_480() {
          assert_eq!(CHUNK_SAMPLES, 480);
      }

      #[test]
      fn test_preroll_samples_is_12000() {
          assert_eq!(PREROLL_SAMPLES, 12000);
      }

    #[test]
    fn test_has_error_returns_false_initially() {
        let capture = AudioCapture::new();
        assert!(!capture.has_error());
    }

    #[test]
    fn test_get_last_error_returns_none_initially() {
        let capture = AudioCapture::new();
        assert!(capture.get_last_error().is_none());
    }

    #[test]
    fn test_stop_clears_all_state() {
        let capture = AudioCapture::new();
        capture.on_ptt_press();
        assert!(capture.is_active());

        {
            let mut rb = capture.ring_buffer.lock();
            let _ = rb.push_overwrite(42i16);
        }

        capture.stop();

        assert!(!capture.is_active());
        assert!(!capture.has_error());
        assert!(capture.get_last_error().is_none());
        assert!(capture.chunk_accumulator.lock().is_empty());
        assert_eq!(capture.ring_buffer.lock().iter().count(), 0);
    }

    #[test]
    fn test_double_stop_does_not_panic() {
        let capture = AudioCapture::new();
        capture.stop();
        capture.stop();
    }

    #[test]
    fn test_drop_calls_stop() {
        let capture = AudioCapture::new();
        capture.on_ptt_press();
        drop(capture);
    }

    #[test]
    fn test_error_flag_can_be_set_and_cleared() {
        let capture = AudioCapture::new();
        capture.error_flag.store(true, Ordering::Release);
        {
            let mut err = capture.last_error.lock();
            *err = Some("test error".to_string());
        }
        assert!(capture.has_error());
        assert_eq!(capture.get_last_error(), Some("test error".to_string()));

        capture.stop();
        assert!(!capture.has_error());
        assert!(capture.get_last_error().is_none());
    }
 }
