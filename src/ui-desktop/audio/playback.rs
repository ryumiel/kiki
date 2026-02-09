use base64::engine::general_purpose::STANDARD;
use base64::Engine;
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

/// Input sample rate from xAI TTS audio.
const SOURCE_RATE: u32 = 24000;

/// Chunk size in samples at the source rate (20ms at 24kHz).
const PLAYBACK_CHUNK: usize = 480;

pub struct AudioPlayback {
    stream: Arc<Mutex<Option<cpal::Stream>>>,
    buffer: Arc<Mutex<VecDeque<f32>>>,
    flush_requested: Arc<AtomicBool>,
    current_device: Arc<Mutex<Option<String>>>,
    device_sample_rate: u32,
    resampler: Mutex<Option<SincFixedIn<f64>>>,
    leftover_buffer: Mutex<Vec<f64>>,
}

impl AudioPlayback {
    pub fn new(device_name: Option<String>) -> Result<Self, Box<dyn Error>> {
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

        let resampler = if device_sample_rate != SOURCE_RATE {
            let params = SincInterpolationParameters {
                sinc_len: 256,
                f_cutoff: 0.95,
                interpolation: SincInterpolationType::Linear,
                oversampling_factor: 256,
                window: WindowFunction::BlackmanHarris2,
            };

            Some(SincFixedIn::<f64>::new(
                device_sample_rate as f64 / SOURCE_RATE as f64,
                2.0,
                params,
                PLAYBACK_CHUNK,
                1,
            )?)
        } else {
            None
        };

        let config: cpal::StreamConfig = supported_config.into();
        let buffer = Arc::new(Mutex::new(VecDeque::with_capacity(BUFFER_SAMPLES)));

        let stream = Arc::new(Mutex::new(None));
        let flush_requested = Arc::new(AtomicBool::new(false));

        let flush_for_callback = flush_requested.clone();
        let buffer_clone = buffer.clone();
        let output_stream = device.build_output_stream(
            &config,
            move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                if flush_for_callback.swap(false, Ordering::AcqRel) {
                    buffer_clone.lock().clear();
                }

                let mut buf = buffer_clone.lock();
                for sample in data.iter_mut() {
                    *sample = buf.pop_front().unwrap_or(0.0);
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
            resampler: Mutex::new(resampler),
            leftover_buffer: Mutex::new(Vec::new()),
        })
    }

    pub fn write_samples(&self, pcm16_base64: &str) -> Result<(), Box<dyn Error>> {
        if pcm16_base64.is_empty() {
            return Ok(());
        }

        let bytes = STANDARD.decode(pcm16_base64)?;
        if bytes.len() < 2 {
            return Ok(());
        }

        let samples_i16: Vec<i16> = bytes
            .chunks_exact(2)
            .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();

        let mut buf = self.buffer.lock();

        if let Some(resampler) = self.resampler.lock().as_mut() {
            let samples_f64: Vec<f64> = samples_i16.iter().map(|&s| s as f64 / 32768.0).collect();

            let mut leftover = self.leftover_buffer.lock();
            leftover.extend_from_slice(&samples_f64);

            while leftover.len() >= PLAYBACK_CHUNK {
                let chunk: Vec<f64> = leftover.drain(..PLAYBACK_CHUNK).collect();
                let resampled = resampler
                    .process(&[chunk], None)
                    .unwrap_or_else(|_| vec![Vec::new()]);

                if let Some(channel) = resampled.first() {
                    for &sample in channel {
                        buf.push_back(sample as f32);
                    }
                }
            }
        } else {
            for sample in samples_i16 {
                buf.push_back(sample as f32 / 32768.0);
            }
        }

        Ok(())
    }

    pub fn flush(&self) {
        self.flush_requested.store(true, Ordering::Release);
        self.leftover_buffer.lock().clear();
    }

    pub fn stop(&self) {
        *self.stream.lock() = None;
        self.leftover_buffer.lock().clear();
    }

    pub fn current_device(&self) -> Option<String> {
        self.current_device.lock().clone()
    }
}
