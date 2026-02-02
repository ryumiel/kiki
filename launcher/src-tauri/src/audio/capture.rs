use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::Stream;
use parking_lot::Mutex;
use ringbuf::traits::{Consumer, RingBuffer};
use ringbuf::HeapRb;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::{mpsc, Mutex as TokioMutex};

pub const CHUNK_SAMPLES: usize = 320;
pub const SAMPLE_RATE: u32 = 16000;
pub const PREROLL_SAMPLES: usize = 8000;

pub struct AudioCapture {
    pub stream: Option<Stream>,
    pub ring_buffer: Arc<Mutex<HeapRb<i16>>>,
    pub ptt_active: Arc<AtomicBool>,
    pub chunk_tx: mpsc::Sender<Vec<i16>>,
    pub chunk_rx: TokioMutex<mpsc::Receiver<Vec<i16>>>,
    pub chunk_accumulator: Arc<Mutex<Vec<i16>>>,
}

impl AudioCapture {
    pub fn new() -> Self {
        let (chunk_tx, chunk_rx) = mpsc::channel(100);
        Self {
            stream: None,
            ring_buffer: Arc::new(Mutex::new(HeapRb::new(PREROLL_SAMPLES))),
            ptt_active: Arc::new(AtomicBool::new(false)),
            chunk_tx,
            chunk_rx: TokioMutex::new(chunk_rx),
            chunk_accumulator: Arc::new(Mutex::new(Vec::with_capacity(CHUNK_SAMPLES))),
        }
    }

    pub fn start(&mut self, device_name: Option<String>) -> Result<(), Box<dyn std::error::Error>> {
        let host = cpal::default_host();
        let device = if let Some(name) = device_name {
            host.input_devices()?
                .find(|x| {
                    x.description()
                        .map(|d| d.name().to_string() == name)
                        .unwrap_or(false)
                })
                .ok_or_else(|| format!("Device not found: {}", name))?
        } else {
            host.default_input_device()
                .ok_or_else(|| "No default input device found")?
        };

        let config = cpal::StreamConfig {
            channels: 1,
            sample_rate: SAMPLE_RATE.into(),
            buffer_size: cpal::BufferSize::Default,
        };

        let ring_buffer = self.ring_buffer.clone();
        let ptt_active = self.ptt_active.clone();
        let chunk_tx = self.chunk_tx.clone();
        let chunk_accumulator = self.chunk_accumulator.clone();

        let stream = device.build_input_stream(
            &config,
            move |data: &[f32], _: &cpal::InputCallbackInfo| {
                let mut rb = ring_buffer.lock();
                let mut acc = chunk_accumulator.lock();

                for &s in data {
                    let sample = (s * 32767.0).clamp(-32768.0, 32767.0) as i16;

                    let _ = rb.push_overwrite(sample);

                    if ptt_active.load(Ordering::Relaxed) {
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
            },
            None,
        )?;

        stream.play()?;
        self.stream = Some(stream);

        Ok(())
    }

    pub fn on_ptt_press(&self) -> Vec<i16> {
        let preroll = self.ring_buffer.lock().iter().copied().collect();
        self.chunk_accumulator.lock().clear();
        self.ptt_active.store(true, Ordering::Relaxed);
        preroll
    }

    pub fn on_ptt_release(&self) -> Vec<i16> {
        self.ptt_active.store(false, Ordering::Relaxed);
        self.chunk_accumulator.lock().drain(..).collect()
    }

    pub fn is_active(&self) -> bool {
        self.ptt_active.load(Ordering::Relaxed)
    }
}

impl Drop for AudioCapture {
    fn drop(&mut self) {
        self.stream = None;
    }
}
