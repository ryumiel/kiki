use super::playback_diagnostics::PlaybackDiagnostics;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use parking_lot::Mutex;
use ringbuf::traits::Observer as _;
use ringbuf::traits::{Consumer as _, Producer as _, Split as _};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crate::{AudioError, RuntimeError};

/// SPSC ring buffer capacity per lane (1 second at 48 kHz).
///
/// The Rio lane uses a dedicated drain thread that paces the transfer from
/// an unbounded `VecDeque` into this ring buffer, so the capacity only needs
/// to cover the gap between drain cycles and CPAL callback pops.
/// SFX/System lanes push directly and need a larger buffer to hold
/// multi-second voice clips without truncation (3 s at 48 kHz).
const RING_BUFFER_SAMPLES: usize = 48_000;
const PASSTHROUGH_RING_BUFFER_SAMPLES: usize = 144_000;
const DEFAULT_SOURCE_RATE: u32 = 24_000;
const DEFAULT_PLAYBACK_CHUNK: usize = 480;

#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub enum AudioLane {
    Rio,
    Sfx,
    System,
}

// ── Rio write target ────────────────────────────────────────────────

/// How resampled f32 samples reach the SPSC ring buffer.
enum RioWriteTarget {
    /// Direct push to SPSC producer (test mode — synchronous, no drain thread).
    Direct(HeapProd<f32>),
    /// Push to shared `VecDeque`; a dedicated drain thread feeds the SPSC
    /// ring buffer with backpressure (parks when full, zero sample drops).
    Pending {
        pending: Arc<Mutex<VecDeque<f32>>>,
        drain_thread: Arc<thread::Thread>,
    },
}

/// Writer-side state for the Rio audio lane.
///
/// Extracted from `AudioMixer` during construction so that `MixerHandle` can
/// own the Rio pipeline independently behind a single `Mutex<RioWriteState>`.
/// The CPAL callback never touches this struct — it only reads from the
/// corresponding SPSC ring buffer consumer.
pub struct RioWriteState {
    diagnostics: Arc<PlaybackDiagnostics>,
    target: RioWriteTarget,
    pub(crate) resampler: Option<SincFixedIn<f64>>,
    pub(crate) leftover: Vec<f64>,
    pub(crate) playback_chunk: usize,
    pub(crate) drops: Arc<AtomicU64>,
    /// Shared with the CPAL callback.  When set, the callback clears the
    /// SPSC ring buffer and the drain thread discards stale local data.
    pub(crate) flush_flag: Arc<AtomicBool>,
    /// Device sample rate — used to compute pending-warn threshold and log duration.
    device_sample_rate: u32,
    /// Rate-limits the pending-buffer-large warning to fire only once per
    /// stall episode.  Reset to `false` in [`flush`] so a new episode logs.
    pending_warned: AtomicBool,
}

impl RioWriteState {
    pub(super) fn record_lock_wait(&self, duration_us: u64) {
        self.diagnostics.lock_wait(duration_us);
    }

    /// Decode PCM-16 bytes, resample (if needed), and push toward the SPSC
    /// ring buffer.  In production the samples land in an unbounded VecDeque
    /// and the drain thread feeds them to the ring buffer with backpressure.
    pub fn write_samples(&mut self, pcm16: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
        if pcm16.len() < 2 {
            return Ok(());
        }

        let write_started = Instant::now();
        self.diagnostics.begin_write(pcm16.len());
        let samples_i16: Vec<i16> = pcm16
            .as_chunks::<2>()
            .0
            .iter()
            .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();

        if let Some(resampler) = self.resampler.as_mut() {
            let samples_f64: Vec<f64> = samples_i16.iter().map(|&s| s as f64 / 32768.0).collect();
            self.leftover.extend_from_slice(&samples_f64);

            let chunk_size = self.playback_chunk;
            let mut resampled_f32: Vec<f32> = Vec::new();
            while self.leftover.len() >= chunk_size {
                let chunk: Vec<f64> = self.leftover.drain(..chunk_size).collect();
                let resampled = resampler
                    .process(&[chunk], None)
                    .map_err(|e| -> Box<dyn std::error::Error> { Box::new(e) })?;
                if let Some(channel) = resampled.first() {
                    resampled_f32.extend(channel.iter().map(|&s| s as f32));
                }
            }
            if !resampled_f32.is_empty() {
                self.push_f32(&resampled_f32);
            }
        } else {
            let f32_samples: Vec<f32> = samples_i16.iter().map(|&s| s as f32 / 32768.0).collect();
            self.push_f32(&f32_samples);
        }

        self.diagnostics
            .wrote(write_started.elapsed().as_micros() as u64);
        Ok(())
    }

    /// Flush the resampler leftover (padding to chunk size), push any final
    /// resampled audio, and reset the resampler.
    pub fn finish(&mut self) {
        let final_samples = if let Some(resampler) = self.resampler.as_mut() {
            let mut result = Vec::new();
            if !self.leftover.is_empty() {
                let chunk_size = self.playback_chunk;
                self.leftover.resize(chunk_size, 0.0);
                let chunk = std::mem::take(&mut self.leftover);
                if let Ok(resampled) = resampler.process(&[chunk], None) {
                    if let Some(channel) = resampled.first() {
                        result.extend(channel.iter().map(|&s| s as f32));
                    }
                }
            }
            resampler.reset();
            result
        } else {
            self.leftover.clear();
            Vec::new()
        };
        if !final_samples.is_empty() {
            self.push_f32(&final_samples);
        }
        self.diagnostics.final_received();
        self.diagnostics.report("sender_final");
    }

    /// Discard writer-side state and signal the CPAL callback + drain thread
    /// to discard buffered audio.
    pub fn flush(&mut self) {
        self.diagnostics.flushed();
        self.diagnostics.report("flush");
        self.leftover.clear();
        if let Some(resampler) = self.resampler.as_mut() {
            resampler.reset();
        }
        // Set flush flag FIRST so the drain thread sees it before processing
        // any data it may have already swapped into its local buffer.
        self.flush_flag.store(true, Ordering::Release);
        // Reset warn flag so a new stall episode can log again.
        self.pending_warned.store(false, Ordering::Relaxed);
        // Then clear pending samples waiting for the drain thread
        if let RioWriteTarget::Pending { pending, .. } = &self.target {
            pending.lock().clear();
        }
    }

    /// Push resampled f32 samples toward the SPSC ring buffer.
    fn push_f32(&mut self, samples: &[f32]) {
        self.diagnostics.produced(samples.len());
        match &mut self.target {
            RioWriteTarget::Direct(producer) => {
                for &s in samples {
                    if producer.try_push(s).is_err() {
                        self.drops.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            RioWriteTarget::Pending {
                pending,
                drain_thread,
            } => {
                let mut p = pending.lock();
                p.extend(samples.iter().copied());
                self.diagnostics
                    .pending_samples
                    .store(p.len() as u64, Ordering::Relaxed);
                // Warn once when pending first exceeds 3 seconds at device rate.
                // Uses fetch_or to log only on the 0→1 transition, avoiding log spam.
                let warn_threshold = self.device_sample_rate as usize * 3;
                if p.len() > warn_threshold
                    && !self.pending_warned.fetch_or(true, Ordering::Relaxed)
                {
                    log::warn!(
                        "[audio] Rio pending buffer large: {} samples ({:.1}s) — output device may be stalled",
                        p.len(),
                        p.len() as f64 / self.device_sample_rate as f64
                    );
                }
                drop(p);
                drain_thread.unpark();
            }
        }
    }

    #[cfg(test)]
    pub fn leftover_len(&self) -> usize {
        self.leftover.len()
    }

    #[cfg(test)]
    pub fn has_resampler(&self) -> bool {
        self.resampler.is_some()
    }
}

// ── AudioMixer ──────────────────────────────────────────────────────

pub struct AudioMixer {
    lanes: [Lane; 3],
    flush_flags: [Arc<AtomicBool>; 3],
    _stream: Option<cpal::Stream>,
    device_sample_rate: u32,
    /// Stop flag for the Rio drain thread.
    rio_drain_stop: Arc<AtomicBool>,
    /// Join handle for the Rio drain thread (None in test mode).
    rio_drain_thread: Option<thread::JoinHandle<()>>,
    /// Set to `true` if the CPAL output callback panics or reports an error.
    mixer_error_flag: Arc<AtomicBool>,
    /// Last mixer error message (panic or CPAL error).
    mixer_last_error: Arc<Mutex<Option<String>>>,
    /// Test-only: consumers that would normally live inside the CPAL callback.
    #[cfg(test)]
    test_consumers: Option<Vec<Mutex<HeapCons<f32>>>>,
}

impl Drop for AudioMixer {
    fn drop(&mut self) {
        self.rio_drain_stop.store(true, Ordering::Release);
        if let Some(handle) = self.rio_drain_thread.take() {
            handle.thread().unpark();
            let _ = handle.join();
        }
    }
}

struct Lane {
    /// Writer-side SPSC producer.  `None` for the Rio lane whose producer
    /// lives in the drain thread (production) or in [`RioWriteState`] (test).
    producer: Option<Mutex<HeapProd<f32>>>,
    volume: Arc<AtomicU32>,
    drops: Arc<AtomicU64>,
}

/// Intermediate parts from [`AudioMixer::build_components`], before the
/// Rio write target is decided (drain thread vs direct).
struct MixerComponents {
    diagnostics: Arc<PlaybackDiagnostics>,
    lanes: [Lane; 3],
    consumers: [HeapCons<f32>; 3],
    rio_producer: HeapProd<f32>,
    resampler: Option<SincFixedIn<f64>>,
    playback_chunk: usize,
    flush_flags: [Arc<AtomicBool>; 3],
    rio_drops: Arc<AtomicU64>,
}

#[allow(dead_code)]
impl AudioMixer {
    /// Create a new mixer attached to the given output device.
    ///
    /// Returns the mixer (which owns the CPAL stream, ring buffer consumers,
    /// and the Rio drain thread) together with the Rio lane's writer-side
    /// state for `MixerHandle` to own.
    pub fn new(device_name: Option<&str>) -> Result<(Self, RioWriteState), RuntimeError> {
        let host = cpal::default_host();
        let device = if let Some(name) = device_name {
            host.output_devices()
                .map_err(|error| AudioError::Hardware(error.to_string()))?
                .find(|x| x.description().map(|d| d.name() == name).unwrap_or(false))
                .ok_or_else(|| AudioError::OutputDeviceNotFound(name.to_string()))?
        } else {
            host.default_output_device()
                .ok_or(AudioError::NoDefaultOutputDevice)?
        };

        let supported_config = device
            .default_output_config()
            .map_err(|error| AudioError::Hardware(error.to_string()))?;
        if supported_config.sample_format() != cpal::SampleFormat::F32 {
            return Err(AudioError::UnsupportedOutputSampleFormat(format!(
                "{:?}",
                supported_config.sample_format()
            ))
            .into());
        }

        let device_sample_rate = supported_config.sample_rate();
        let config: cpal::StreamConfig = supported_config.into();
        let channels = config.channels as usize;

        log::info!(
            "[playback-diagnostics] output_device={:?} rate={} channels={} buffer={:?}",
            device.description().map(|d| d.name().to_owned()).ok(),
            device_sample_rate,
            config.channels,
            config.buffer_size
        );
        let parts = Self::build_components(device_sample_rate)?;

        // ── Spawn Rio drain thread ──
        let rio_drain_stop = Arc::new(AtomicBool::new(false));
        let pending: Arc<Mutex<VecDeque<f32>>> =
            Arc::new(Mutex::new(VecDeque::with_capacity(RING_BUFFER_SAMPLES)));

        let (drain_thread_tx, drain_thread_rx) = std::sync::mpsc::sync_channel::<thread::Thread>(0);

        let drain_pending = Arc::clone(&pending);
        let drain_stop = Arc::clone(&rio_drain_stop);
        let drain_flush = Arc::clone(&parts.flush_flags[0]);
        let drain_producer = parts.rio_producer;
        let drain_diagnostics = parts.diagnostics.clone();

        let drain_handle = thread::Builder::new()
            .name("rio-audio-drain".to_string())
            .spawn(move || {
                let _ = drain_thread_tx.send(thread::current());
                rio_drain_loop(
                    drain_pending,
                    drain_producer,
                    drain_stop,
                    drain_flush,
                    drain_diagnostics,
                );
            })
            .map_err(|e| AudioError::Hardware(format!("failed to spawn rio-audio-drain: {e}")))?;

        let drain_thread_handle = drain_thread_rx.recv().map_err(|e| {
            rio_drain_stop.store(true, Ordering::Release);
            // drain_handle dropped here → thread detaches, stop flag tells it to exit
            AudioError::Hardware(format!("drain thread handle recv failed: {e}"))
        })?;

        let rio_write_state = RioWriteState {
            diagnostics: parts.diagnostics.clone(),
            target: RioWriteTarget::Pending {
                pending,
                drain_thread: Arc::new(drain_thread_handle),
            },
            resampler: parts.resampler,
            leftover: Vec::new(),
            playback_chunk: parts.playback_chunk,
            drops: Arc::clone(&parts.rio_drops),
            flush_flag: Arc::clone(&parts.flush_flags[0]),
            device_sample_rate,
            pending_warned: AtomicBool::new(false),
        };

        // ── CPAL output callback — ZERO mutex acquisitions ──
        let mut consumers = parts.consumers;
        let lane_volumes: [Arc<AtomicU32>; 3] =
            std::array::from_fn(|idx| parts.lanes[idx].volume.clone());
        let cb_flush_flags: [Arc<AtomicBool>; 3] =
            std::array::from_fn(|idx| parts.flush_flags[idx].clone());

        let mixer_error_flag = Arc::new(AtomicBool::new(false));
        let mixer_last_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let cb_mixer_error_flag = Arc::clone(&mixer_error_flag);
        let cb_mixer_last_error = Arc::clone(&mixer_last_error);
        let err_mixer_error_flag = Arc::clone(&mixer_error_flag);
        let err_mixer_last_error = Arc::clone(&mixer_last_error);

        let callback_diagnostics = parts.diagnostics.clone();
        let mut previous_callback: Option<Instant> = None;
        let output_stream = device
            .build_output_stream(
                &config,
                move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    // Defense-in-depth: catch_unwind protects against future modifications.
                    // AssertUnwindSafe is safe: captured state is sole-owner SPSC consumers
                    // and atomics — no shared mutable state observed inconsistently.
                    let now = Instant::now();
                    let gap_us = previous_callback
                        .map_or(0, |last| now.duration_since(last).as_micros() as u64);
                    previous_callback = Some(now);
                    let mut rio_consumed = 0u64;
                    let mut rio_empty = 0u64;
                    let result = catch_unwind(AssertUnwindSafe(|| {
                        for frame in data.chunks_mut(channels) {
                            let mut mixed = 0.0f32;
                            for lane_idx in 0..3 {
                                if cb_flush_flags[lane_idx].load(Ordering::Acquire) {
                                    // O(1) clear: advances the read pointer without
                                    // per-element pop — safe in real-time callback.
                                    consumers[lane_idx].clear();
                                    cb_flush_flags[lane_idx].store(false, Ordering::Release);
                                    continue;
                                }
                                let popped = consumers[lane_idx].try_pop();
                                if lane_idx == 0 {
                                    if popped.is_some() {
                                        rio_consumed += 1;
                                    } else {
                                        rio_empty += 1;
                                    }
                                }
                                let sample = popped.unwrap_or(0.0);
                                let volume =
                                    f32::from_bits(lane_volumes[lane_idx].load(Ordering::Relaxed));
                                mixed += sample * volume;
                            }

                            let mixed = mixed.clamp(-1.0, 1.0);
                            for ch in frame.iter_mut() {
                                *ch = mixed;
                            }
                        }
                    }));
                    callback_diagnostics.callback(
                        rio_consumed,
                        rio_empty,
                        consumers[0].occupied_len(),
                        gap_us,
                    );
                    if let Err(panic_info) = result {
                        // Only record/log the first panic to avoid repeated
                        // allocations and logging on the real-time audio thread.
                        // Write message before flag so observers never see
                        // mixer_error_flag=true with a stale/missing last_error.
                        if !cb_mixer_error_flag.load(Ordering::Acquire) {
                            let msg = if let Some(s) = panic_info.downcast_ref::<&str>() {
                                format!("mixer callback panic: {s}")
                            } else if let Some(s) = panic_info.downcast_ref::<String>() {
                                format!("mixer callback panic: {s}")
                            } else {
                                "mixer callback panic (non-string payload)".to_string()
                            };
                            log::error!("[audio] {msg}");
                            *cb_mixer_last_error.lock() = Some(msg);
                            cb_mixer_error_flag.store(true, Ordering::Release);
                        }
                        // Fill output with silence to avoid undefined audio
                        for sample in data.iter_mut() {
                            *sample = 0.0;
                        }
                    }
                },
                move |err| {
                    log::error!("[audio] output stream error: {err}");
                    *err_mixer_last_error.lock() = Some(err.to_string());
                    err_mixer_error_flag.store(true, Ordering::Release);
                },
                None,
            )
            .map_err(|error| AudioError::Hardware(error.to_string()))?;

        output_stream
            .play()
            .map_err(|error| AudioError::Hardware(error.to_string()))?;

        Ok((
            Self {
                lanes: parts.lanes,
                flush_flags: parts.flush_flags,
                _stream: Some(output_stream),
                device_sample_rate,
                rio_drain_stop,
                rio_drain_thread: Some(drain_handle),
                mixer_error_flag,
                mixer_last_error,
                #[cfg(test)]
                test_consumers: None,
            },
            rio_write_state,
        ))
    }

    /// Test constructor — no CPAL stream, no drain thread.  Rio lane uses
    /// direct SPSC push for synchronous, deterministic test behaviour.
    pub fn new_test(device_rate: u32) -> (Self, RioWriteState) {
        let parts = Self::build_components(device_rate)
            .expect("failed to initialize test lanes for AudioMixer");

        let rio_write_state = RioWriteState {
            diagnostics: parts.diagnostics.clone(),
            target: RioWriteTarget::Direct(parts.rio_producer),
            resampler: parts.resampler,
            leftover: Vec::new(),
            playback_chunk: parts.playback_chunk,
            drops: Arc::clone(&parts.rio_drops),
            flush_flag: Arc::clone(&parts.flush_flags[0]),
            device_sample_rate: device_rate,
            pending_warned: AtomicBool::new(false),
        };

        (
            Self {
                lanes: parts.lanes,
                flush_flags: parts.flush_flags,
                _stream: None,
                device_sample_rate: device_rate,
                rio_drain_stop: Arc::new(AtomicBool::new(false)),
                rio_drain_thread: None,
                mixer_error_flag: Arc::new(AtomicBool::new(false)),
                mixer_last_error: Arc::new(Mutex::new(None)),
                #[cfg(test)]
                test_consumers: Some(parts.consumers.into_iter().map(Mutex::new).collect()),
            },
            rio_write_state,
        )
    }

    /// Push pre-decoded f32 samples into a lane's ring buffer.
    /// Used for SFX and System lanes (passthrough, no resampling).
    pub fn write_f32_samples(&self, lane: AudioLane, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        let lane_ref = self.lane(lane);
        if let Some(ref producer) = lane_ref.producer {
            let mut prod = producer.lock();
            for &s in samples {
                if prod.try_push(s).is_err() {
                    lane_ref.drops.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }

    pub fn play_oneshot(&self, lane: AudioLane, samples: &[f32]) {
        self.write_f32_samples(lane, samples);
    }

    /// No-op for SFX/System (no resampler state).
    /// Rio finish is handled by [`RioWriteState::finish`].
    pub fn finish(&self, _lane: AudioLane) {
        // SFX and System lanes have no resampler — nothing to drain.
    }

    /// Signal the CPAL callback to drain the lane's ring buffer.
    pub fn flush(&self, lane: AudioLane) {
        let idx = Self::lane_index(lane);
        self.flush_flags[idx].store(true, Ordering::Release);
    }

    pub fn set_volume(&self, lane: AudioLane, volume: f32) {
        let clamped = if volume.is_finite() {
            volume.clamp(0.0, 1.0)
        } else {
            1.0
        };

        self.lane(lane)
            .volume
            .store(clamped.to_bits(), Ordering::Relaxed);
    }

    pub fn device_sample_rate(&self) -> u32 {
        self.device_sample_rate
    }

    /// Whether a mixer error (panic or CPAL error) has been recorded.
    pub fn has_mixer_error(&self) -> bool {
        self.mixer_error_flag.load(Ordering::Acquire)
    }

    /// Last mixer error message, if any.
    pub fn mixer_last_error(&self) -> Option<String> {
        self.mixer_last_error.lock().clone()
    }

    fn lane(&self, lane: AudioLane) -> &Lane {
        &self.lanes[Self::lane_index(lane)]
    }

    fn lane_index(lane: AudioLane) -> usize {
        match lane {
            AudioLane::Rio => 0,
            AudioLane::Sfx => 1,
            AudioLane::System => 2,
        }
    }

    /// Build ring buffers, lanes, and resampler.  The Rio producer is
    /// returned separately — callers wrap it in either a drain thread
    /// (production) or a direct `RioWriteTarget` (test).
    fn build_components(device_rate: u32) -> Result<MixerComponents, RuntimeError> {
        let flush_flags: [Arc<AtomicBool>; 3] =
            std::array::from_fn(|_| Arc::new(AtomicBool::new(false)));
        let rio_drops = Arc::new(AtomicU64::new(0));
        let sfx_drops = Arc::new(AtomicU64::new(0));
        let sys_drops = Arc::new(AtomicU64::new(0));

        // SPSC ring buffers — one per lane
        let rio_rb = HeapRb::<f32>::new(RING_BUFFER_SAMPLES);
        let (rio_producer, rio_consumer) = rio_rb.split();
        let sfx_rb = HeapRb::<f32>::new(PASSTHROUGH_RING_BUFFER_SAMPLES);
        let (sfx_producer, sfx_consumer) = sfx_rb.split();
        let sys_rb = HeapRb::<f32>::new(PASSTHROUGH_RING_BUFFER_SAMPLES);
        let (sys_producer, sys_consumer) = sys_rb.split();

        // Rio resampler (24 kHz → device rate)
        let (resampler, playback_chunk) = Self::build_rio_resampler(device_rate)?;

        let lanes = [
            Lane {
                producer: None, // Rio producer goes to drain thread or RioWriteTarget::Direct
                volume: Arc::new(AtomicU32::new(1.0f32.to_bits())),
                drops: Arc::clone(&rio_drops),
            },
            Lane {
                producer: Some(Mutex::new(sfx_producer)),
                volume: Arc::new(AtomicU32::new(1.0f32.to_bits())),
                drops: sfx_drops,
            },
            Lane {
                producer: Some(Mutex::new(sys_producer)),
                volume: Arc::new(AtomicU32::new(1.0f32.to_bits())),
                drops: sys_drops,
            },
        ];

        let consumers = [rio_consumer, sfx_consumer, sys_consumer];

        Ok(MixerComponents {
            diagnostics: Arc::new(PlaybackDiagnostics::new(device_rate)),
            lanes,
            consumers,
            rio_producer,
            resampler,
            playback_chunk,
            flush_flags,
            rio_drops,
        })
    }

    fn build_rio_resampler(
        device_rate: u32,
    ) -> Result<(Option<SincFixedIn<f64>>, usize), RuntimeError> {
        if device_rate == DEFAULT_SOURCE_RATE {
            return Ok((None, DEFAULT_PLAYBACK_CHUNK));
        }

        let params = SincInterpolationParameters {
            sinc_len: 256,
            f_cutoff: 0.95,
            interpolation: SincInterpolationType::Linear,
            oversampling_factor: 256,
            window: WindowFunction::BlackmanHarris2,
        };

        let resampler = SincFixedIn::<f64>::new(
            device_rate as f64 / DEFAULT_SOURCE_RATE as f64,
            2.0,
            params,
            DEFAULT_PLAYBACK_CHUNK,
            1,
        )
        .map_err(|error| AudioError::Config(error.to_string()))?;

        Ok((Some(resampler), DEFAULT_PLAYBACK_CHUNK))
    }

    // ── Test helpers ──

    #[cfg(test)]
    #[allow(clippy::needless_range_loop)]
    fn mix_for_test(&self, frames: usize) -> Vec<f32> {
        let consumers = self
            .test_consumers
            .as_ref()
            .expect("mix_for_test requires new_test()");
        let mut out = Vec::with_capacity(frames);

        for _ in 0..frames {
            let mut mixed = 0.0f32;
            for lane_idx in 0..3 {
                let mut cons = consumers[lane_idx].lock();
                if self.flush_flags[lane_idx].load(Ordering::Acquire) {
                    cons.clear();
                    self.flush_flags[lane_idx].store(false, Ordering::Release);
                    continue;
                }
                let sample = cons.try_pop().unwrap_or(0.0);
                let volume = f32::from_bits(self.lanes[lane_idx].volume.load(Ordering::Relaxed));
                mixed += sample * volume;
            }
            out.push(mixed.clamp(-1.0, 1.0));
        }

        out
    }

    #[cfg(test)]
    fn lane_buffer_len(&self, lane: AudioLane) -> usize {
        let consumers = self
            .test_consumers
            .as_ref()
            .expect("lane_buffer_len requires new_test()");
        consumers[Self::lane_index(lane)].lock().occupied_len()
    }

    /// Simulate the CPAL callback's flush-drain behaviour for testing.
    #[cfg(test)]
    #[allow(clippy::needless_range_loop)]
    fn drain_flush_for_test(&self) {
        let consumers = self
            .test_consumers
            .as_ref()
            .expect("drain_flush_for_test requires new_test()");
        for lane_idx in 0..3 {
            if self.flush_flags[lane_idx].load(Ordering::Acquire) {
                consumers[lane_idx].lock().clear();
                self.flush_flags[lane_idx].store(false, Ordering::Release);
            }
        }
    }
}

// ── Rio drain thread ────────────────────────────────────────────────

/// Drain loop for the Rio audio lane.  Mirrors the capture-side drain
/// pattern (`capture.rs`): pops from an unbounded intermediary and feeds
/// the SPSC ring buffer with backpressure.  Parks when the ring buffer
/// is full, allowing the CPAL callback to drain at playback rate.
///
/// Zero sample drops in normal operation — backpressure absorbs bursty
/// TTS delivery of any length.
fn rio_drain_loop(
    pending: Arc<Mutex<VecDeque<f32>>>,
    mut producer: HeapProd<f32>,
    stop: Arc<AtomicBool>,
    flush: Arc<AtomicBool>,
    diagnostics: Arc<PlaybackDiagnostics>,
) {
    let mut last_report = Instant::now();
    let mut local: VecDeque<f32> = VecDeque::new();

    loop {
        if last_report.elapsed() >= Duration::from_secs(5) {
            diagnostics.report("periodic");
            last_report = Instant::now();
        }
        if stop.load(Ordering::Acquire) {
            diagnostics.report("drain_stopped");
            break;
        }

        // Check flush BEFORE draining pending — avoid pulling post-flush
        // samples into local where they would be discarded when the inner
        // loop observes the flag.  New samples stay in pending until the
        // CPAL callback resets the flag (~10ms).
        if flush.load(Ordering::Acquire) {
            local.clear();
            diagnostics.local_samples.store(0, Ordering::Relaxed);
            thread::park_timeout(Duration::from_millis(5));
            continue;
        }

        // Swap pending out under the lock in O(1), then extend local
        // outside the lock to avoid holding the mutex during O(n) drain.
        let drained = {
            let mut p = pending.lock();
            if p.is_empty() {
                None
            } else {
                let drained = std::mem::take(&mut *p);
                diagnostics.pending_samples.store(0, Ordering::Relaxed);
                Some(drained)
            }
        };
        if let Some(d) = drained {
            local.extend(d);
        }
        diagnostics
            .local_samples
            .store(local.len() as u64, Ordering::Relaxed);

        if local.is_empty() {
            thread::park_timeout(Duration::from_millis(5));
            continue;
        }

        // Feed SPSC ring buffer with backpressure
        while let Some(&sample) = local.front() {
            if stop.load(Ordering::Acquire) {
                diagnostics.report("drain_stopped");
                return;
            }
            // On flush: discard stale local samples (Acquire pairs with
            // the Release store in RioWriteState::flush)
            if flush.load(Ordering::Acquire) {
                local.clear();
                diagnostics.local_samples.store(0, Ordering::Relaxed);
                break;
            }
            match producer.try_push(sample) {
                Ok(()) => {
                    local.pop_front();
                }
                Err(_) => {
                    // Ring buffer full — wait for CPAL callback to drain
                    diagnostics
                        .local_samples
                        .store(local.len() as u64, Ordering::Relaxed);
                    if last_report.elapsed() >= Duration::from_secs(5) {
                        diagnostics.report("periodic");
                        last_report = Instant::now();
                    }
                    thread::park_timeout(Duration::from_millis(2));
                }
            }
        }
        diagnostics
            .local_samples
            .store(local.len() as u64, Ordering::Relaxed);
    }
}

// ── Tests ───────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::{AudioLane, AudioMixer};

    fn pcm16_bytes(samples: &[i16]) -> Vec<u8> {
        let mut out = Vec::with_capacity(samples.len() * 2);
        for sample in samples {
            out.extend_from_slice(&sample.to_le_bytes());
        }
        out
    }

    #[test]
    fn mixer_create_with_three_lanes() {
        let (mixer, rio_state) = AudioMixer::new_test(48_000);
        assert_eq!(mixer.device_sample_rate(), 48_000);
        assert!(rio_state.has_resampler());
    }

    #[test]
    fn mixer_write_pcm16_to_rio_resamples_into_buffer() {
        let (mixer, mut rio_state) = AudioMixer::new_test(48_000);
        let pcm = pcm16_bytes(&vec![16_000; 480]);
        rio_state
            .write_samples(&pcm)
            .expect("rio write should succeed");
        assert!(mixer.lane_buffer_len(AudioLane::Rio) > 0);
    }

    #[test]
    fn mixer_write_f32_to_sfx_goes_directly_to_buffer() {
        let (mixer, _rio_state) = AudioMixer::new_test(48_000);
        mixer.write_f32_samples(AudioLane::Sfx, &[0.25, -0.5, 0.75]);
        assert_eq!(mixer.lane_buffer_len(AudioLane::Sfx), 3);
    }

    #[test]
    fn mixer_write_to_rio_and_sfx_populates_both_lanes() {
        let (mixer, mut rio_state) = AudioMixer::new_test(48_000);
        let pcm = pcm16_bytes(&vec![8_000; 480]);
        rio_state
            .write_samples(&pcm)
            .expect("rio write should succeed");
        mixer.write_f32_samples(AudioLane::Sfx, &[0.1, 0.2, 0.3]);
        assert!(mixer.lane_buffer_len(AudioLane::Rio) > 0);
        assert_eq!(mixer.lane_buffer_len(AudioLane::Sfx), 3);
    }

    #[test]
    fn mixer_flush_rio_clears_only_rio_lane() {
        let (mixer, mut rio_state) = AudioMixer::new_test(48_000);
        // In test mode (Direct target), push_f32 goes straight to SPSC
        rio_state.push_f32(&[0.2, 0.3]);
        mixer.write_f32_samples(AudioLane::Sfx, &[0.8, 0.9]);

        rio_state.flush();
        mixer.drain_flush_for_test();

        assert_eq!(mixer.lane_buffer_len(AudioLane::Rio), 0);
        assert_eq!(mixer.lane_buffer_len(AudioLane::Sfx), 2);
    }

    #[test]
    fn mixer_finish_rio_drains_resampler_leftover() {
        let (mixer, mut rio_state) = AudioMixer::new_test(48_000);
        let pcm = pcm16_bytes(&vec![10_000; 120]);
        rio_state
            .write_samples(&pcm)
            .expect("rio write should succeed");
        assert!(rio_state.leftover_len() > 0);
        rio_state.finish();
        assert_eq!(rio_state.leftover_len(), 0);
        assert!(mixer.lane_buffer_len(AudioLane::Rio) > 0);
    }

    #[test]
    fn mixer_finish_sfx_is_noop() {
        let (mixer, _rio_state) = AudioMixer::new_test(48_000);
        mixer.write_f32_samples(AudioLane::Sfx, &[0.6, 0.7]);
        mixer.finish(AudioLane::Sfx);
        assert_eq!(mixer.lane_buffer_len(AudioLane::Sfx), 2);
    }

    #[test]
    fn mixer_volume_scaling_halves_output() {
        let (mixer, _rio_state) = AudioMixer::new_test(48_000);
        mixer.set_volume(AudioLane::Sfx, 0.5);
        mixer.write_f32_samples(AudioLane::Sfx, &[1.0]);
        let out = mixer.mix_for_test(1);
        assert!((out[0] - 0.5).abs() < 0.01);
    }

    #[test]
    fn mixer_zero_volume_outputs_silence() {
        let (mixer, _rio_state) = AudioMixer::new_test(48_000);
        mixer.set_volume(AudioLane::Sfx, 0.0);
        mixer.write_f32_samples(AudioLane::Sfx, &[0.8, -0.8]);
        let out = mixer.mix_for_test(2);
        assert_eq!(out, vec![0.0, 0.0]);
    }

    #[test]
    fn mixer_play_oneshot_pushes_samples_immediately() {
        let (mixer, _rio_state) = AudioMixer::new_test(48_000);
        mixer.play_oneshot(AudioLane::Sfx, &[0.2, -0.2, 0.3]);
        assert_eq!(mixer.lane_buffer_len(AudioLane::Sfx), 3);
    }

    #[test]
    fn ring_buffer_overflow_drops_newest_in_direct_mode() {
        let (_mixer, mut rio_state) = AudioMixer::new_test(48_000);
        use ringbuf::traits::Observer as _;
        // In Direct mode, push_f32 goes straight to SPSC
        if let super::RioWriteTarget::Direct(ref producer) = rio_state.target {
            let capacity = producer.vacant_len() + producer.occupied_len();
            // Fill to capacity
            let samples: Vec<f32> = vec![0.1; capacity];
            rio_state.push_f32(&samples);
            // Buffer full — further pushes drop
            rio_state.push_f32(&[0.5]);
            assert_eq!(
                rio_state.drops.load(std::sync::atomic::Ordering::Relaxed),
                1
            );
        } else {
            panic!("new_test should use Direct target");
        }
    }
}
