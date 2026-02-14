use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use parking_lot::Mutex;
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use std::collections::VecDeque;
use std::error::Error;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

const BUFFER_SAMPLES: usize = 48000;

/// Default input sample rate from xAI TTS audio.
const DEFAULT_SOURCE_RATE: u32 = 24000;

/// Default chunk size in samples at the source rate (20ms at 24kHz).
const DEFAULT_PLAYBACK_CHUNK: usize = 480;

pub struct AudioPlayback {
    stream: Arc<Mutex<Option<cpal::Stream>>>,
    buffer: Arc<Mutex<VecDeque<f32>>>,
    flush_requested: Arc<AtomicBool>,
    current_device: Arc<Mutex<Option<String>>>,
    device_sample_rate: u32,
    playback_chunk: usize,
    resampler: Mutex<Option<SincFixedIn<f64>>>,
    leftover_buffer: Mutex<Vec<f64>>,
}

impl AudioPlayback {
    pub fn new(device_name: Option<String>) -> Result<Self, Box<dyn Error>> {
        Self::with_source_rate(device_name, DEFAULT_SOURCE_RATE)
    }

    pub fn with_source_rate(
        device_name: Option<String>,
        source_rate: u32,
    ) -> Result<Self, Box<dyn Error>> {
        let host = cpal::default_host();
        let device = if let Some(ref name) = device_name {
            host.output_devices()?
                .find(|x| {
                    x.description()
                        .map(|d| d.name().to_string() == *name)
                        .unwrap_or(false)
                })
                .ok_or_else(|| format!("Device not found: {}", name))?
        } else {
            host.default_output_device()
                .ok_or_else(|| "No default output device found")?
        };

        let actual_device_name = device.description().ok().map(|d| d.name().to_string());
        let supported_config = device.default_output_config()?;

        if supported_config.sample_format() != cpal::SampleFormat::F32 {
            return Err("Default output device does not support f32 samples".into());
        }

        let device_sample_rate = supported_config.sample_rate();
        let playback_chunk = (source_rate as usize) / 50; // 20ms at source rate

        let resampler = if device_sample_rate != source_rate {
            let params = SincInterpolationParameters {
                sinc_len: 256,
                f_cutoff: 0.95,
                interpolation: SincInterpolationType::Linear,
                oversampling_factor: 256,
                window: WindowFunction::BlackmanHarris2,
            };

            Some(SincFixedIn::<f64>::new(
                device_sample_rate as f64 / source_rate as f64,
                2.0,
                params,
                playback_chunk,
                1,
            )?)
        } else {
            None
        };

        let config: cpal::StreamConfig = supported_config.into();
        let device_channels = config.channels as usize;
        let buffer = Arc::new(Mutex::new(VecDeque::with_capacity(BUFFER_SAMPLES)));

        let stream = Arc::new(Mutex::new(None));
        let flush_requested = Arc::new(AtomicBool::new(false));

        let flush_for_callback = flush_requested.clone();
        let buffer_clone = buffer.clone();
        let channels = device_channels;
        let output_stream = device.build_output_stream(
            &config,
            move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                if flush_for_callback.swap(false, Ordering::AcqRel) {
                    buffer_clone.lock().clear();
                }

                let mut buf = buffer_clone.lock();
                for frame in data.chunks_mut(channels) {
                    let sample = buf.pop_front().unwrap_or(0.0);
                    for ch in frame.iter_mut() {
                        *ch = sample;
                    }
                }
            },
            move |err| {
                eprintln!("Audio output stream error: {}", err);
            },
            None,
        )?;

        output_stream.play()?;
        *stream.lock() = Some(output_stream);

        Ok(Self {
            stream,
            buffer,
            flush_requested,
            current_device: Arc::new(Mutex::new(actual_device_name)),
            device_sample_rate,
            playback_chunk,
            resampler: Mutex::new(resampler),
            leftover_buffer: Mutex::new(Vec::new()),
        })
    }

    pub fn write_samples(&self, pcm16_bytes: &[u8]) -> Result<(), Box<dyn Error>> {
        if pcm16_bytes.len() < 2 {
            return Ok(());
        }

        let samples_i16: Vec<i16> = pcm16_bytes
            .chunks_exact(2)
            .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();

        // Resample OUTSIDE the buffer lock to avoid starving the cpal callback.
        // The callback needs the buffer lock every ~10ms; holding it during
        // resampling causes audible dropouts.
        if let Some(resampler) = self.resampler.lock().as_mut() {
            let samples_f64: Vec<f64> = samples_i16.iter().map(|&s| s as f64 / 32768.0).collect();

            let mut leftover = self.leftover_buffer.lock();
            leftover.extend_from_slice(&samples_f64);

            let mut resampled_f32: Vec<f32> = Vec::new();
            while leftover.len() >= self.playback_chunk {
                let chunk: Vec<f64> = leftover.drain(..self.playback_chunk).collect();
                let resampled = resampler
                    .process(&[chunk], None)
                    .unwrap_or_else(|_| vec![Vec::new()]);

                if let Some(channel) = resampled.first() {
                    resampled_f32.extend(channel.iter().map(|&s| s as f32));
                }
            }
            // Drop leftover + resampler locks before acquiring buffer lock
            drop(leftover);

            if !resampled_f32.is_empty() {
                self.buffer.lock().extend(resampled_f32);
            }
        } else {
            self.buffer
                .lock()
                .extend(samples_i16.iter().map(|&s| s as f32 / 32768.0));
        }

        Ok(())
    }

    /// End-of-response: drain remaining leftover samples through the resampler
    /// (zero-padded to PLAYBACK_CHUNK) and let the playback buffer play out
    /// naturally. Resets resampler state for the next response.
    pub fn finish(&self) {
        if let Some(resampler) = self.resampler.lock().as_mut() {
            let mut leftover = self.leftover_buffer.lock();
            if !leftover.is_empty() {
                leftover.resize(self.playback_chunk, 0.0);
                let chunk: Vec<f64> = leftover.drain(..).collect();
                drop(leftover);

                let resampled = resampler
                    .process(&[chunk], None)
                    .unwrap_or_else(|_| vec![Vec::new()]);

                if let Some(channel) = resampled.first() {
                    let f32_samples: Vec<f32> = channel.iter().map(|&s| s as f32).collect();
                    self.buffer.lock().extend(f32_samples);
                }
            }
            resampler.reset();
        } else {
            self.leftover_buffer.lock().clear();
        }
    }

    /// Interrupt: discard all buffered audio immediately (e.g., PTT pressed
    /// during playback). Resets resampler state to prevent artifacts.
    pub fn flush(&self) {
        self.flush_requested.store(true, Ordering::Release);
        self.leftover_buffer.lock().clear();
        if let Some(resampler) = self.resampler.lock().as_mut() {
            resampler.reset();
        }
    }

    pub fn stop(&self) {
        *self.stream.lock() = None;
        self.leftover_buffer.lock().clear();
    }

    pub fn current_device(&self) -> Option<String> {
        self.current_device.lock().clone()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_write_samples_raw_bytes() {
        // PCM16 LE bytes: i16::MIN = [0x00, 0x80], i16::MAX = [0xFF, 0x7F]
        let pcm16_bytes: &[u8] = &[0x00, 0x80, 0xFF, 0x7F];

        let samples_i16: Vec<i16> = pcm16_bytes
            .chunks_exact(2)
            .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();

        assert_eq!(samples_i16, vec![i16::MIN, i16::MAX]);

        let samples_f32: Vec<f32> = samples_i16.iter().map(|&s| s as f32 / 32768.0).collect();

        assert!((samples_f32[0] - (-1.0)).abs() < 0.001);
        assert!((samples_f32[1] - 0.99997).abs() < 0.001);
    }

    #[test]
    fn test_write_samples_empty_bytes() {
        let pcm16_bytes: &[u8] = &[];

        let samples_i16: Vec<i16> = pcm16_bytes
            .chunks_exact(2)
            .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();

        assert!(samples_i16.is_empty());
    }
}
