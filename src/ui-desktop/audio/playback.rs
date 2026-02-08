use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::error::Error;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

const BUFFER_SAMPLES: usize = 48000;

pub struct AudioPlayback {
    stream: Arc<Mutex<Option<cpal::Stream>>>,
    buffer: Arc<Mutex<VecDeque<f32>>>,
    flush_requested: Arc<AtomicBool>,
    current_device: Arc<Mutex<Option<String>>>,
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
        })
    }

    pub fn write_samples(&self, pcm16_base64: &str) -> Result<(), Box<dyn Error>> {
        let bytes = STANDARD.decode(pcm16_base64)?;
        let mut buf = self.buffer.lock();
        for chunk in bytes.chunks_exact(2) {
            let sample = i16::from_le_bytes([chunk[0], chunk[1]]);
            let float_sample = sample as f32 / 32768.0;
            buf.push_back(float_sample);
        }
        Ok(())
    }

    pub fn flush(&self) {
        self.flush_requested.store(true, Ordering::Release);
    }

    pub fn stop(&self) {
        *self.stream.lock() = None;
    }

    pub fn current_device(&self) -> Option<String> {
        self.current_device.lock().clone()
    }
}
