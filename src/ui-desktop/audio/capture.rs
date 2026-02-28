use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::Stream;
use parking_lot::Mutex;
use ringbuf::traits::{Consumer, Producer, RingBuffer, Split};
use ringbuf::HeapRb;
use std::thread;
use std::time::Duration;
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc;

pub const CHUNK_SAMPLES: usize = 480;
pub const TARGET_SAMPLE_RATE: u32 = 24000;
pub const PREROLL_SAMPLES: usize = 12000;
/// Chunk size for 16 kHz output: 320 samples = 20 ms, matching the 24 kHz
/// chunk timing (480 samples / 24 kHz = 20 ms).
pub const CHUNK_SAMPLES_16K: usize = 320;

pub struct AudioResampler {
    resampler: Option<SincFixedIn<f64>>,
    source_channels: u16,
    source_rate: u32,
    target_rate: u32,
}

impl AudioResampler {
    pub fn new(
        source_rate: u32,
        source_channels: u16,
        target_rate: u32,
    ) -> Result<Self, rubato::ResamplerConstructionError> {
        if source_rate == target_rate {
            return Ok(Self {
                resampler: None,
                source_channels,
                source_rate,
                target_rate,
            });
        }

        let params = SincInterpolationParameters {
            sinc_len: 256,
            f_cutoff: 0.95,
            interpolation: SincInterpolationType::Linear,
            oversampling_factor: 256,
            window: WindowFunction::BlackmanHarris2,
        };

        let resampler = SincFixedIn::<f64>::new(
            target_rate as f64 / source_rate as f64,
            2.0,
            params,
            CHUNK_SAMPLES,
            1,
        )?;

        Ok(Self {
            resampler: Some(resampler),
            source_channels,
            source_rate,
            target_rate,
        })
    }

    pub fn process_samples(&mut self, input: &[f32]) -> Vec<i16> {
        if input.is_empty() {
            return Vec::new();
        }

        let channels = self.source_channels as usize;
        let frames = input.len() / channels;
        if frames == 0 {
            return Vec::new();
        }

        if let Some(resampler) = self.resampler.as_mut() {
            let mut output = Vec::new();
            let mut offset = 0;
            while frames - offset >= CHUNK_SAMPLES {
                let mut mono = Vec::with_capacity(CHUNK_SAMPLES);
                for frame in 0..CHUNK_SAMPLES {
                    let mut sum = 0.0f32;
                    let base = (offset + frame) * channels;
                    for ch in 0..channels {
                        sum += input[base + ch];
                    }
                    mono.push(sum / channels as f32);
                }

                let mono_f64: Vec<f64> = mono.into_iter().map(f64::from).collect();
                let mut resampled = resampler
                    .process(&[mono_f64], None)
                    .unwrap_or_else(|_| vec![Vec::new()]);
                if let Some(channel) = resampled.first_mut() {
                    let expected_out = ((CHUNK_SAMPLES as f64)
                        * (self.target_rate as f64 / self.source_rate as f64))
                        .round() as usize;
                    if channel.len() < expected_out {
                        channel.resize(expected_out, 0.0);
                    } else if channel.len() > expected_out {
                        channel.truncate(expected_out);
                    }
                    output.extend(channel.iter().copied());
                }
                offset += CHUNK_SAMPLES;
            }

            output
        } else {
            let mut mono = Vec::with_capacity(frames);
            for frame in 0..frames {
                let mut sum = 0.0f32;
                let base = frame * channels;
                for ch in 0..channels {
                    sum += input[base + ch];
                }
                mono.push(sum / channels as f32);
            }

            mono.into_iter().map(f64::from).collect()
        }
        .into_iter()
        .map(|sample| {
            if sample <= -1.0 {
                -32768
            } else if sample >= 1.0 {
                32767
            } else {
                (sample * 32767.0) as i16
            }
        })
        .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleFormatTag {
    F32,
    I16,
    I32,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfigRangeSpec {
    pub min_rate: u32,
    pub max_rate: u32,
    pub channels: u16,
    pub format: SampleFormatTag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfigSelection {
    pub range_index: usize,
    pub sample_rate: u32,
    pub channels: u16,
    pub format: SampleFormatTag,
    pub needs_resampling: bool,
}

fn format_rank(format: SampleFormatTag) -> u8 {
    match format {
        SampleFormatTag::F32 => 3,
        SampleFormatTag::I16 => 2,
        SampleFormatTag::I32 => 1,
        SampleFormatTag::Other => 0,
    }
}

fn channel_rank(channels: u16) -> u8 {
    match channels {
        1 => 2,
        2 => 1,
        _ => 0,
    }
}

/// Pick the best configuration range using a three-tier fallback chain.
///
/// Tier 1: Target sample rate, mono, f32
/// Tier 2: Target sample rate, any channels, prefer f32
/// Tier 3: Highest max sample rate, prefer f32
pub fn pick_best_config(ranges: &[ConfigRangeSpec]) -> Result<ConfigSelection, String> {
    if ranges.is_empty() {
        return Err("No supported input configurations found".to_string());
    }

    let contains_target = |spec: &ConfigRangeSpec| {
        spec.min_rate <= TARGET_SAMPLE_RATE && TARGET_SAMPLE_RATE <= spec.max_rate
    };

    let tier1 = ranges
        .iter()
        .enumerate()
        .filter(|(_, spec)| {
            contains_target(spec) && spec.channels == 1 && spec.format == SampleFormatTag::F32
        })
        .max_by_key(|(idx, spec)| (spec.max_rate, *idx));

    if let Some((range_index, spec)) = tier1 {
        return Ok(ConfigSelection {
            range_index,
            sample_rate: TARGET_SAMPLE_RATE,
            channels: spec.channels,
            format: spec.format,
            needs_resampling: false,
        });
    }

    let tier2 = ranges
        .iter()
        .enumerate()
        .filter(|(_, spec)| contains_target(spec))
        .max_by_key(|(idx, spec)| {
            (
                format_rank(spec.format),
                channel_rank(spec.channels),
                spec.max_rate,
                *idx,
            )
        });

    if let Some((range_index, spec)) = tier2 {
        return Ok(ConfigSelection {
            range_index,
            sample_rate: TARGET_SAMPLE_RATE,
            channels: spec.channels,
            format: spec.format,
            needs_resampling: false,
        });
    }

    let tier3 = ranges.iter().enumerate().max_by_key(|(idx, spec)| {
        (
            spec.max_rate,
            format_rank(spec.format),
            channel_rank(spec.channels),
            *idx,
        )
    });

    let (range_index, spec) =
        tier3.ok_or_else(|| "No supported input configurations found".to_string())?;

    Ok(ConfigSelection {
        range_index,
        sample_rate: spec.max_rate,
        channels: spec.channels,
        format: spec.format,
        needs_resampling: spec.max_rate != TARGET_SAMPLE_RATE,
    })
}

fn sample_format_tag(format: cpal::SampleFormat) -> SampleFormatTag {
    match format {
        cpal::SampleFormat::F32 => SampleFormatTag::F32,
        cpal::SampleFormat::I16 => SampleFormatTag::I16,
        cpal::SampleFormat::I32 => SampleFormatTag::I32,
        _ => SampleFormatTag::Other,
    }
}

/// Convert CPAL device ranges into a negotiated stream config.
pub fn select_device_config(
    device: &cpal::Device,
) -> Result<(cpal::SupportedStreamConfig, bool), String> {
    let ranges: Vec<cpal::SupportedStreamConfigRange> = device
        .supported_input_configs()
        .map_err(|e| e.to_string())?
        .collect();

    let specs: Vec<ConfigRangeSpec> = ranges
        .iter()
        .map(|range| ConfigRangeSpec {
            min_rate: range.min_sample_rate(),
            max_rate: range.max_sample_rate(),
            channels: range.channels(),
            format: sample_format_tag(range.sample_format()),
        })
        .collect();

    let selection = pick_best_config(&specs)?;
    let range = ranges
        .get(selection.range_index)
        .ok_or_else(|| "Selected configuration index out of bounds".to_string())?;
    let config = (*range)
        .try_with_sample_rate(selection.sample_rate)
        .ok_or_else(|| "Selected sample rate not supported by device".to_string())?;

    Ok((config, selection.needs_resampling))
}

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
    rms_level: Arc<AtomicU32>,
    chunk_tx: mpsc::Sender<Vec<i16>>,
    chunk_rx: std::sync::Mutex<Option<mpsc::Receiver<Vec<i16>>>>,
    chunk_accumulator: Arc<Mutex<Vec<i16>>>,
    current_device: Mutex<Option<String>>,
    error_flag: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
    /// Per-sample overflow at the CPAL callback → lock-free SPSC ring boundary.
    ///
    /// Incremented once per sample that `try_push` rejects.  A single buffer
    /// underrun at 48 kHz stereo can therefore show as hundreds of increments.
    /// Diagnostic only -- not surfaced in `SessionMetrics`.
    dropped_spsc_samples: Arc<AtomicU32>,
    /// Chunks lost at the drain thread `try_send` → speech actor mpsc boundary.
    ///
    /// Feeds `SessionMetrics.dropped_capture_chunks` via the PTT event loop.
    dropped_drain_chunks: Arc<AtomicU32>,
    /// Sender for 16 kHz audio chunks (direct device→16kHz path for Vosk).
    chunk_tx_16k: mpsc::Sender<Vec<i16>>,
    /// Receiver for 16 kHz audio chunks (taken by the PTT event loop).
    #[allow(dead_code)]
    chunk_rx_16k: std::sync::Mutex<Option<mpsc::Receiver<Vec<i16>>>>,
    /// Accumulator for building 16 kHz chunks from resampled output.
    chunk_accumulator_16k: Arc<Mutex<Vec<i16>>>,
    /// Chunks lost at the drain thread 16 kHz `try_send` boundary.
    dropped_drain_chunks_16k: Arc<AtomicU32>,
    drain_stop: Arc<AtomicBool>,
    drain_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl AudioCapture {
    pub fn new() -> Self {
        let (chunk_tx, chunk_rx) = mpsc::channel(100);
        let (chunk_tx_16k, chunk_rx_16k) = mpsc::channel(100);
        Self {
            stream: Mutex::new(None),
            ring_buffer: Arc::new(Mutex::new(HeapRb::new(PREROLL_SAMPLES))),
            ptt_active: Arc::new(AtomicBool::new(false)),
            rms_level: Arc::new(AtomicU32::new(0.0f32.to_bits())),
            chunk_tx,
            chunk_rx: std::sync::Mutex::new(Some(chunk_rx)),
            chunk_accumulator: Arc::new(Mutex::new(Vec::with_capacity(CHUNK_SAMPLES))),
            current_device: Mutex::new(None),
            error_flag: Arc::new(AtomicBool::new(false)),
            last_error: Arc::new(Mutex::new(None)),
            dropped_spsc_samples: Arc::new(AtomicU32::new(0)),
            dropped_drain_chunks: Arc::new(AtomicU32::new(0)),
            chunk_tx_16k,
            chunk_rx_16k: std::sync::Mutex::new(Some(chunk_rx_16k)),
            chunk_accumulator_16k: Arc::new(Mutex::new(Vec::with_capacity(CHUNK_SAMPLES_16K))),
            dropped_drain_chunks_16k: Arc::new(AtomicU32::new(0)),
            drain_stop: Arc::new(AtomicBool::new(false)),
            drain_thread: Mutex::new(None),
        }
    }

    pub fn start(&self, device_name: Option<String>) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.stop();

        let host = cpal::default_host();
        let device = if let Some(ref name) = device_name {
            host.input_devices()?
                .find(|x| {
                    x.description()
                        .map(|d| d.name() == name.as_str())
                        .unwrap_or(false)
                })
                .ok_or_else(|| format!("Device not found: {}", name))?
        } else {
            host.default_input_device()
                .ok_or("No default input device found")?
        };

        let actual_device_name = device.description().ok().map(|d| d.name().to_string());

        let (supported_config, _needs_resampling) = select_device_config(&device)?;
        let device_rate = supported_config.sample_rate();
        let device_channels = supported_config.channels();

        let resampler = AudioResampler::new(device_rate, device_channels, TARGET_SAMPLE_RATE)?;
        let resampler_16k = AudioResampler::new(device_rate, device_channels, 16000)?;

        let config: cpal::StreamConfig = supported_config.clone().into();

        let ring_buffer = self.ring_buffer.clone();
        let ptt_active = self.ptt_active.clone();
        let chunk_tx = self.chunk_tx.clone();
        let chunk_accumulator = self.chunk_accumulator.clone();
        let rms_level = self.rms_level.clone();
        let error_flag = self.error_flag.clone();
        let last_error = self.last_error.clone();
        let spsc_drop_counter = self.dropped_spsc_samples.clone();

        // Lock-free SPSC ring buffer between the cpal callback and the drain thread.
        // ~125 ms at 48 kHz stereo, ~250 ms mono.
        let raw_rb = HeapRb::<f32>::new(12000);
        let (mut raw_producer, raw_consumer) = raw_rb.split();

        // Drain thread: resamples raw f32 frames from the SPSC buffer, feeds the
        // preroll ring buffer, and accumulates recognition chunks while PTT is active.
        // The stop flag allows clean shutdown from stop().
        //
        // Spawned before build_input_stream so we can capture its Thread handle
        // into the CPAL callback for zero-cost unpark wakeups.
        self.drain_stop.store(false, Ordering::Release);
        // Reset per-session drop counters.
        self.dropped_spsc_samples.store(0, Ordering::Relaxed);
        self.dropped_drain_chunks.store(0, Ordering::Relaxed);
        self.dropped_drain_chunks_16k.store(0, Ordering::Relaxed);

        // sync_channel(0) rendezvous: the drain thread sends its handle exactly
        // once at startup, then this channel is dropped.
        let (drain_thread_tx, drain_thread_rx) =
            std::sync::mpsc::sync_channel::<std::thread::Thread>(0);

        let chunk_tx_16k = self.chunk_tx_16k.clone();
        let chunk_accumulator_16k = self.chunk_accumulator_16k.clone();
        let drain_drop_counter_16k = self.dropped_drain_chunks_16k.clone();

        let drain_handle = {
            let drain_rb = ring_buffer.clone();
            let drain_acc = chunk_accumulator.clone();
            let drain_acc_16k = chunk_accumulator_16k.clone();
            let drain_ptt = ptt_active.clone();
            let drain_tx = chunk_tx.clone();
            let drain_tx_16k = chunk_tx_16k;
            let drain_drop_counter = self.dropped_drain_chunks.clone();
            let stop_flag = self.drain_stop.clone();
            let mut consumer = raw_consumer;
            // Move resamplers as owned values — they are only ever accessed
            // inside this closure, so Arc<Mutex<>> was unnecessary overhead.
            let mut drain_resampler = resampler;
            let mut drain_resampler_16k = resampler_16k;
            let channels = device_channels as usize;

            thread::Builder::new()
                .name("audio-drain".to_string())
                .spawn(move || {
                    // Publish our thread handle so the CPAL callback can unpark us.
                    let _ = drain_thread_tx.send(thread::current());

                    let mut raw_buf: Vec<f32> = Vec::with_capacity(4096);
                    // Carry-over buffers for tail frames that don't fill a
                    // complete CHUNK_SAMPLES block.  Without these, 1–479
                    // frames would be silently dropped every drain iteration
                    // whose sample count isn't a multiple of
                    // channels * CHUNK_SAMPLES.
                    let mut leftover_24k: Vec<f32> = Vec::new();
                    let mut leftover_16k: Vec<f32> = Vec::new();
                    loop {
                        if stop_flag.load(Ordering::Acquire) {
                            break;
                        }

                        raw_buf.clear();
                        while let Some(sample) = consumer.try_pop() {
                            raw_buf.push(sample);
                        }

                        if raw_buf.is_empty() {
                            // Park with a timeout so we still wake periodically even
                            // if an unpark is missed.  The CPAL callback calls unpark()
                            // after pushing samples, giving sub-millisecond wake latency
                            // under normal conditions.
                            thread::park_timeout(Duration::from_millis(5));
                            continue;
                        }

                        // 24 kHz path — prepend leftover samples from the
                        // previous iteration so tail frames are not lost.
                        leftover_24k.extend_from_slice(&raw_buf);
                        let resampled = drain_resampler.process_samples(&leftover_24k);
                        let consumed_frames_24k =
                            (leftover_24k.len() / channels) / CHUNK_SAMPLES * CHUNK_SAMPLES;
                        let consumed_samples_24k = consumed_frames_24k * channels;
                        leftover_24k.drain(..consumed_samples_24k);

                        {
                            let mut rb = drain_rb.lock();
                            for &sample in &resampled {
                                let _ = rb.push_overwrite(sample);
                            }
                        }

                        if drain_ptt.load(Ordering::Acquire) {
                            let mut acc = drain_acc.lock();
                            for &sample in &resampled {
                                acc.push(sample);
                                if acc.len() >= CHUNK_SAMPLES {
                                    let chunk = acc.clone();
                                    acc.clear();
                                    if drain_tx.try_send(chunk).is_err() {
                                        drain_drop_counter.fetch_add(1, Ordering::Relaxed);
                                    }
                                }
                            }
                        } else {
                            let mut acc = drain_acc.lock();
                            if !acc.is_empty() {
                                acc.clear();
                            }
                        }

                        // 16 kHz path — same carry-over treatment.
                        leftover_16k.extend_from_slice(&raw_buf);
                        let resampled_16k = drain_resampler_16k.process_samples(&leftover_16k);
                        let consumed_frames_16k =
                            (leftover_16k.len() / channels) / CHUNK_SAMPLES * CHUNK_SAMPLES;
                        let consumed_samples_16k = consumed_frames_16k * channels;
                        leftover_16k.drain(..consumed_samples_16k);

                        if drain_ptt.load(Ordering::Acquire) {
                            let mut acc16 = drain_acc_16k.lock();
                            for &sample in &resampled_16k {
                                acc16.push(sample);
                                if acc16.len() >= CHUNK_SAMPLES_16K {
                                    let chunk = acc16.clone();
                                    acc16.clear();
                                    if drain_tx_16k.try_send(chunk).is_err() {
                                        drain_drop_counter_16k.fetch_add(1, Ordering::Relaxed);
                                    }
                                }
                            }
                        } else {
                            let mut acc16 = drain_acc_16k.lock();
                            if !acc16.is_empty() {
                                acc16.clear();
                            }
                        }
                    }
                })
                .expect("failed to spawn audio drain thread")
        };

        // Block until the drain thread publishes its handle (rendezvous channel).
        let drain_thread_handle =
            Arc::new(drain_thread_rx.recv().expect("drain thread handle"));

        *self.drain_thread.lock() = Some(drain_handle);

        let stream = device.build_input_stream(
            &config,
            move |data: &[f32], _: &cpal::InputCallbackInfo| {
                // Zero mutex acquisitions on the hot audio thread.
                let rms = compute_rms(data);
                rms_level.store(rms.to_bits(), Ordering::Relaxed);

                for &sample in data {
                    if raw_producer.try_push(sample).is_err() {
                        spsc_drop_counter.fetch_add(1, Ordering::Relaxed);
                    }
                }

                // Wake the drain thread immediately so it processes the new
                // samples without waiting for the park_timeout to expire.
                // Thread::unpark() is lock-free and a no-op if not parked.
                drain_thread_handle.unpark();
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
        // Signal drain thread to exit, then join it to avoid thread leaks.
        self.drain_stop.store(true, Ordering::Release);
        if let Some(handle) = self.drain_thread.lock().take() {
            let _ = handle.join();
        }
        *self.current_device.lock() = None;
        self.ptt_active.store(false, Ordering::Release);
        self.chunk_accumulator.lock().clear();
        self.chunk_accumulator_16k.lock().clear();
        {
            let mut rb = self.ring_buffer.lock();
            rb.clear();
        }
        self.error_flag.store(false, Ordering::Release);
        *self.last_error.lock() = None;
        self.rms_level.store(0.0f32.to_bits(), Ordering::Relaxed);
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

    #[allow(dead_code)]
    pub fn ptt_active_flag(&self) -> Arc<AtomicBool> {
        self.ptt_active.clone()
    }

    /// Take ownership of the audio chunk receiver. Returns `None` if already taken.
    /// Caller must return it via `return_chunk_receiver` when done.
    pub fn take_chunk_receiver(&self) -> Option<mpsc::Receiver<Vec<i16>>> {
        self.chunk_rx.lock().unwrap().take()
    }

    /// Return the audio chunk receiver after use.
    pub fn return_chunk_receiver(&self, rx: mpsc::Receiver<Vec<i16>>) {
        *self.chunk_rx.lock().unwrap() = Some(rx);
    }

    /// Drain any pending audio chunks from the channel without processing.
    pub fn drain_pending_chunks(&self) {
        if let Some(ref mut rx) = *self.chunk_rx.lock().unwrap() {
            while rx.try_recv().is_ok() {}
        }
    }

    pub fn on_ptt_press(&self) -> Vec<i16> {
        let preroll = self.ring_buffer.lock().iter().copied().collect();
        self.chunk_accumulator.lock().clear();
        self.ptt_active.store(true, Ordering::Release);
        preroll
    }

    pub fn on_ptt_release(&self) -> Vec<i16> {
        self.ptt_active.store(false, Ordering::Release);
        self.chunk_accumulator_16k.lock().clear();
        self.chunk_accumulator.lock().drain(..).collect()
    }

    #[allow(dead_code)]
    pub fn is_active(&self) -> bool {
        self.ptt_active.load(Ordering::Acquire)
    }

    #[allow(dead_code)]
    pub fn has_error(&self) -> bool {
        self.error_flag.load(Ordering::Acquire)
    }

    #[allow(dead_code)]
    pub fn get_last_error(&self) -> Option<String> {
        self.last_error.lock().clone()
    }

    pub fn get_rms_level(&self) -> f32 {
        f32::from_bits(self.rms_level.load(Ordering::Relaxed))
    }

    /// Returns the number of raw f32 samples dropped at the CPAL callback → SPSC
    /// ring boundary due to the lock-free buffer being full.
    ///
    /// This is a per-sample counter -- a single buffer underrun at 48 kHz stereo
    /// can show as hundreds of increments.  Diagnostic only; not surfaced in
    /// `SessionMetrics`.  Reset on each `start()` call.
    #[allow(dead_code)]
    pub fn dropped_spsc_samples(&self) -> u32 {
        self.dropped_spsc_samples.load(Ordering::Relaxed)
    }

    /// Returns the number of 24 kHz chunks lost at the drain thread `try_send`
    /// boundary (drain thread → speech actor mpsc channel backpressure).
    ///
    /// Used by the PTT event loop to populate
    /// `SessionMetrics.dropped_capture_chunks`.  Reset on each `start()` call.
    pub fn dropped_drain_chunks(&self) -> u32 {
        self.dropped_drain_chunks.load(Ordering::Relaxed)
    }

    /// Take ownership of the 16 kHz audio chunk receiver.
    /// Caller must return it via `return_chunk_receiver_16k` when done.
    pub fn take_chunk_receiver_16k(&self) -> Option<mpsc::Receiver<Vec<i16>>> {
        self.chunk_rx_16k.lock().unwrap().take()
    }

    /// Return the 16 kHz audio chunk receiver after use.
    #[allow(dead_code)]
    pub fn return_chunk_receiver_16k(&self, rx: mpsc::Receiver<Vec<i16>>) {
        *self.chunk_rx_16k.lock().unwrap() = Some(rx);
    }

    /// Returns the number of 16 kHz chunks lost at the drain thread `try_send`
    /// boundary. Reset on each `start()` call.
    pub fn dropped_drain_chunks_16k(&self) -> u32 {
        self.dropped_drain_chunks_16k.load(Ordering::Relaxed)
    }

    /// Snapshot the current audio capture health state for UI / debug surfaces.
    ///
    /// All atomic loads here use `Relaxed` ordering intentionally: this is a
    /// point-in-time diagnostic snapshot with no ordering dependency on any
    /// prior store.  Stale-by-one-iteration values are acceptable for a health
    /// display; acquiring full sequential consistency would add cost with no
    /// observable benefit.
    pub fn health_snapshot(&self) -> naval_aviation_core::speech::AudioHealthSnapshot {
        naval_aviation_core::speech::AudioHealthSnapshot {
            capture_active: self.stream.lock().is_some(),
            device_name: self.current_device.lock().clone(),
            // Relaxed ordering: point-in-time diagnostic snapshot, no ordering dependency
            rms_level: f32::from_bits(self.rms_level.load(Ordering::Relaxed)),
            // Relaxed ordering: point-in-time diagnostic snapshot, no ordering dependency
            ptt_active: self.ptt_active.load(Ordering::Relaxed),
            // Relaxed ordering: point-in-time diagnostic snapshot, no ordering dependency
            dropped_spsc_samples: self.dropped_spsc_samples.load(Ordering::Relaxed) as u64,
            // Relaxed ordering: point-in-time diagnostic snapshot, no ordering dependency
            dropped_drain_chunks: self.dropped_drain_chunks.load(Ordering::Relaxed) as u64,
            // Relaxed ordering: point-in-time diagnostic snapshot, no ordering dependency
            dropped_drain_chunks_16k: self.dropped_drain_chunks_16k.load(Ordering::Relaxed) as u64,
            // Relaxed ordering: point-in-time diagnostic snapshot, no ordering dependency
            error_flag: self.error_flag.load(Ordering::Relaxed),
            last_error: self.last_error.lock().clone(),
        }
    }
}

impl super::AudioSource for AudioCapture {
    fn start(&self, device: Option<String>) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        AudioCapture::start(self, device)
    }

    fn stop(&self) {
        AudioCapture::stop(self);
    }

    fn is_running(&self) -> bool {
        AudioCapture::is_running(self)
    }

    fn is_active(&self) -> bool {
        AudioCapture::is_active(self)
    }

    fn on_ptt_press(&self) -> Vec<i16> {
        AudioCapture::on_ptt_press(self)
    }

    fn on_ptt_release(&self) -> Vec<i16> {
        AudioCapture::on_ptt_release(self)
    }

    fn drain_pending_chunks(&self) {
        AudioCapture::drain_pending_chunks(self);
    }

    fn take_chunk_receiver(&self) -> Option<mpsc::Receiver<Vec<i16>>> {
        AudioCapture::take_chunk_receiver(self)
    }

    fn return_chunk_receiver(&self, rx: mpsc::Receiver<Vec<i16>>) {
        AudioCapture::return_chunk_receiver(self, rx);
    }

    fn take_chunk_receiver_16k(&self) -> Option<mpsc::Receiver<Vec<i16>>> {
        AudioCapture::take_chunk_receiver_16k(self)
    }

    fn dropped_drain_chunks(&self) -> u32 {
        AudioCapture::dropped_drain_chunks(self)
    }

    fn dropped_drain_chunks_16k(&self) -> u32 {
        AudioCapture::dropped_drain_chunks_16k(self)
    }

    fn get_rms_level(&self) -> f32 {
        AudioCapture::get_rms_level(self)
    }

    fn get_status(&self) -> AudioCaptureStatus {
        AudioCapture::get_status(self)
    }

    fn health_snapshot(&self) -> naval_aviation_core::speech::AudioHealthSnapshot {
        AudioCapture::health_snapshot(self)
    }
}

fn compute_rms(samples: &[f32]) -> f32 {
    if !samples.is_empty() {
        let sum: f32 = samples.iter().map(|sample| sample * sample).sum();
        (sum / samples.len() as f32).sqrt().clamp(0.0, 1.0)
    } else {
        0.0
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
    fn test_rms_silence() {
        let samples = vec![0.0f32; 1024];
        let rms = compute_rms(&samples);
        assert_eq!(rms, 0.0);
    }

    #[test]
    fn test_rms_full_scale() {
        let samples = vec![1.0f32; 1024];
        let rms = compute_rms(&samples);
        assert_eq!(rms, 1.0);
    }

    #[test]
    fn test_atomic_roundtrip() {
        let atomic = AtomicU32::new(0);
        let val = 0.707f32;
        atomic.store(val.to_bits(), Ordering::Relaxed);
        let retrieved = f32::from_bits(atomic.load(Ordering::Relaxed));
        assert_eq!(retrieved, val);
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

    #[test]
    fn test_pick_best_config_returns_error_on_empty_ranges() {
        let result = pick_best_config(&[]);
        assert!(result.is_err());
    }

    #[test]
    fn test_pick_best_config_prefers_exact_24khz_mono() {
        let ranges = vec![
            ConfigRangeSpec {
                min_rate: 8000,
                max_rate: 48000,
                channels: 2,
                format: SampleFormatTag::F32,
            },
            ConfigRangeSpec {
                min_rate: 24000,
                max_rate: 24000,
                channels: 1,
                format: SampleFormatTag::F32,
            },
        ];

        let selection = pick_best_config(&ranges).expect("selection");
        assert_eq!(selection.sample_rate, 24000);
        assert_eq!(selection.channels, 1);
        assert_eq!(selection.format, SampleFormatTag::F32);
        assert!(!selection.needs_resampling);
    }

    #[test]
    fn test_pick_best_config_needs_resampling_for_48khz_only() {
        let ranges = vec![ConfigRangeSpec {
            min_rate: 48000,
            max_rate: 48000,
            channels: 2,
            format: SampleFormatTag::F32,
        }];

        let selection = pick_best_config(&ranges).expect("selection");
        assert_eq!(selection.sample_rate, 48000);
        assert_eq!(selection.channels, 2);
        assert!(selection.needs_resampling);
    }

    #[test]
    fn test_pick_best_config_prefers_f32_over_i16() {
        let ranges = vec![
            ConfigRangeSpec {
                min_rate: 24000,
                max_rate: 24000,
                channels: 1,
                format: SampleFormatTag::I16,
            },
            ConfigRangeSpec {
                min_rate: 24000,
                max_rate: 24000,
                channels: 2,
                format: SampleFormatTag::F32,
            },
        ];

        let selection = pick_best_config(&ranges).expect("selection");
        assert_eq!(selection.format, SampleFormatTag::F32);
    }

    #[test]
    fn test_pick_best_config_prefers_mono_over_stereo_at_target() {
        let ranges = vec![
            ConfigRangeSpec {
                min_rate: 24000,
                max_rate: 24000,
                channels: 2,
                format: SampleFormatTag::F32,
            },
            ConfigRangeSpec {
                min_rate: 24000,
                max_rate: 24000,
                channels: 1,
                format: SampleFormatTag::F32,
            },
        ];

        let selection = pick_best_config(&ranges).expect("selection");
        assert_eq!(selection.channels, 1);
    }

    #[test]
    fn test_resamp() {
        let mut resampler = AudioResampler::new(48_000, 1, TARGET_SAMPLE_RATE).unwrap();
        let input = vec![0.0f32; 480];
        let output = resampler.process_samples(&input);
        assert_eq!(output.len(), 240);
    }

    #[test]
    fn test_resamp_stereo_downmix() {
        let mut resampler = AudioResampler::new(TARGET_SAMPLE_RATE, 2, TARGET_SAMPLE_RATE).unwrap();
        let input = vec![1.0f32, 0.0, 1.0, 0.0];
        let output = resampler.process_samples(&input);
        assert_eq!(output, vec![16383, 16383]);
    }

    #[test]
    fn test_resamp_downmix_four_channel() {
        let mut resampler = AudioResampler::new(TARGET_SAMPLE_RATE, 4, TARGET_SAMPLE_RATE).unwrap();
        let input = vec![1.0f32, 0.0, -1.0, 0.5];
        let output = resampler.process_samples(&input);
        assert_eq!(output, vec![4095]);
    }

    #[test]
    fn test_resamp_identity_bypass() {
        let mut resampler = AudioResampler::new(TARGET_SAMPLE_RATE, 1, TARGET_SAMPLE_RATE).unwrap();
        let input = vec![0.0f32; 480];
        let output = resampler.process_samples(&input);
        assert_eq!(output.len(), 480);
    }

    #[test]
    fn test_resamp_f32_to_i16_bounds() {
        let mut resampler = AudioResampler::new(TARGET_SAMPLE_RATE, 1, TARGET_SAMPLE_RATE).unwrap();
        let input = vec![1.0f32, -1.0, 0.0];
        let output = resampler.process_samples(&input);
        assert_eq!(output, vec![32767, -32768, 0]);
    }

    #[test]
    fn test_resamp_upsample_ratio() {
        let mut resampler = AudioResampler::new(8_000, 1, TARGET_SAMPLE_RATE).unwrap();
        let input = vec![0.0f32; 480];
        let output = resampler.process_samples(&input);
        assert_eq!(output.len(), 1440);
    }

    #[test]
    fn test_resamp_empty_input() {
        let mut resampler = AudioResampler::new(48_000, 1, TARGET_SAMPLE_RATE).unwrap();
        let output = resampler.process_samples(&[]);
        assert!(output.is_empty());
    }

    /// Verify that `process_samples` only processes full CHUNK_SAMPLES blocks
    /// and that the caller can carry over the unconsumed tail.
    #[test]
    fn test_resamp_tail_frames_not_processed() {
        let mut resampler = AudioResampler::new(48_000, 1, TARGET_SAMPLE_RATE).unwrap();

        // 500 mono frames → only 480 should be consumed (1 chunk @ 48→24 kHz = 240 out).
        let input = vec![0.5f32; 500];
        let output = resampler.process_samples(&input);
        assert_eq!(output.len(), 240, "should produce exactly one chunk of output");

        // Simulate caller carrying over the tail 20 frames + new 460 = 480.
        let mut leftover = input[480..].to_vec(); // 20 frames
        leftover.extend_from_slice(&vec![0.5f32; 460]);
        let output2 = resampler.process_samples(&leftover);
        assert_eq!(output2.len(), 240, "carried-over tail should form a full chunk");
    }

    /// Stereo carry-over: verify frame alignment with interleaved channels.
    #[test]
    fn test_resamp_tail_frames_stereo_carry() {
        let mut resampler = AudioResampler::new(48_000, 2, TARGET_SAMPLE_RATE).unwrap();

        // 1000 interleaved stereo samples = 500 frames.
        // Only 480 frames consumed → 20 frames (40 samples) left over.
        let input = vec![0.5f32; 1000];
        let output = resampler.process_samples(&input);
        assert_eq!(output.len(), 240);

        let channels: usize = 2;
        let consumed_frames = (input.len() / channels) / CHUNK_SAMPLES * CHUNK_SAMPLES;
        let leftover_samples = input.len() - consumed_frames * channels;
        assert_eq!(leftover_samples, 40, "20 tail frames * 2 channels");

        // Feed leftover + enough to complete a chunk.
        let mut carry = input[consumed_frames * channels..].to_vec();
        carry.extend_from_slice(&vec![0.5f32; (CHUNK_SAMPLES - 20) * channels]);
        let output2 = resampler.process_samples(&carry);
        assert_eq!(output2.len(), 240);
    }

    /// Sub-chunk inputs that accumulate via external carry should eventually
    /// produce output once a full chunk is assembled.
    #[test]
    fn test_resamp_sub_chunk_accumulation() {
        let mut resampler = AudioResampler::new(48_000, 1, TARGET_SAMPLE_RATE).unwrap();

        let mut carry: Vec<f32> = Vec::new();
        // Feed 100-frame batches; none individually reach CHUNK_SAMPLES.
        for _ in 0..4 {
            carry.extend_from_slice(&vec![0.5f32; 100]);
            let out = resampler.process_samples(&carry);
            assert!(out.is_empty());
            // Drain consumed (0 full chunks consumed, all carried)
            let consumed = (carry.len() / CHUNK_SAMPLES) * CHUNK_SAMPLES;
            carry.drain(..consumed);
        }
        assert_eq!(carry.len(), 400);

        // Feed 80 more → 480 total, exactly one chunk.
        carry.extend_from_slice(&vec![0.5f32; 80]);
        let out = resampler.process_samples(&carry);
        assert_eq!(out.len(), 240);
    }
}
