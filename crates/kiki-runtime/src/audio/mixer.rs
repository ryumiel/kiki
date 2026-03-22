use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use parking_lot::Mutex;
#[cfg(test)]
use ringbuf::traits::Observer as _;
use ringbuf::traits::{Consumer as _, Producer as _, Split as _};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

use crate::RuntimeError;

/// Ring buffer capacity per lane (3 seconds at 48 kHz).
///
/// Must accommodate bursty TTS delivery: xAI sends audio faster than
/// real-time, so the ring buffer must hold the full response while the
/// CPAL callback drains at playback rate.  Matches the old VecDeque's
/// `MAX_BUFFER_SAMPLES` cap (144,000).
const RING_BUFFER_SAMPLES: usize = 144_000;
const DEFAULT_SOURCE_RATE: u32 = 24_000;
const DEFAULT_PLAYBACK_CHUNK: usize = 480;

#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub enum AudioLane {
    Rio,
    Sfx,
    System,
}

/// Writer-side state for the Rio audio lane.
///
/// Extracted from `AudioMixer` during construction so that `MixerHandle` can
/// own the Rio pipeline independently behind a single `Mutex<RioWriteState>`.
/// The CPAL callback never touches this struct — it only reads from the
/// corresponding SPSC ring buffer consumer.
pub struct RioWriteState {
    pub(crate) producer: HeapProd<f32>,
    pub(crate) resampler: Option<SincFixedIn<f64>>,
    pub(crate) leftover: Vec<f64>,
    pub(crate) playback_chunk: usize,
    pub(crate) drops: Arc<AtomicU64>,
    /// Shared with the CPAL callback.  When set, the callback drains and
    /// discards all buffered Rio samples, then clears the flag.
    pub(crate) flush_flag: Arc<AtomicBool>,
}

impl RioWriteState {
    /// Decode PCM-16 bytes, resample (if needed), and push to the SPSC ring
    /// buffer.  Resampling runs on the caller's thread, outside any lock the
    /// CPAL callback touches.
    pub fn write_samples(&mut self, pcm16: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
        if pcm16.len() < 2 {
            return Ok(());
        }

        let drops_before = self.drops.load(Ordering::Relaxed);

        let samples_i16: Vec<i16> = pcm16
            .chunks_exact(2)
            .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();

        if let Some(resampler) = self.resampler.as_mut() {
            let samples_f64: Vec<f64> = samples_i16.iter().map(|&s| s as f64 / 32768.0).collect();
            self.leftover.extend_from_slice(&samples_f64);

            let chunk_size = self.playback_chunk;
            while self.leftover.len() >= chunk_size {
                let chunk: Vec<f64> = self.leftover.drain(..chunk_size).collect();
                let resampled = resampler
                    .process(&[chunk], None)
                    .map_err(|e| -> Box<dyn std::error::Error> { Box::new(e) })?;
                if let Some(channel) = resampled.first() {
                    for &s in channel {
                        if self.producer.try_push(s as f32).is_err() {
                            self.drops.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
            }
        } else {
            for &s in &samples_i16 {
                if self.producer.try_push(s as f32 / 32768.0).is_err() {
                    self.drops.fetch_add(1, Ordering::Relaxed);
                }
            }
        }

        let drops_after = self.drops.load(Ordering::Relaxed);
        if drops_after > drops_before {
            log::warn!(
                "[audio] Rio ring buffer overflow: {} samples dropped (total {})",
                drops_after - drops_before,
                drops_after
            );
        }

        Ok(())
    }

    /// Flush the resampler leftover (padding to chunk size), push any final
    /// resampled audio, and reset the resampler.
    pub fn finish(&mut self) {
        if let Some(resampler) = self.resampler.as_mut() {
            if !self.leftover.is_empty() {
                let chunk_size = self.playback_chunk;
                self.leftover.resize(chunk_size, 0.0);
                let chunk: Vec<f64> = self.leftover.drain(..).collect();
                if let Ok(resampled) = resampler.process(&[chunk], None) {
                    if let Some(channel) = resampled.first() {
                        for &s in channel {
                            if self.producer.try_push(s as f32).is_err() {
                                self.drops.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                }
            }
            resampler.reset();
        } else {
            self.leftover.clear();
        }
    }

    /// Discard writer-side state and signal the CPAL callback to drain the
    /// ring buffer.
    pub fn flush(&mut self) {
        self.leftover.clear();
        if let Some(resampler) = self.resampler.as_mut() {
            resampler.reset();
        }
        self.flush_flag.store(true, Ordering::Release);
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

pub struct AudioMixer {
    lanes: [Lane; 3],
    flush_flags: [Arc<AtomicBool>; 3],
    _stream: Option<cpal::Stream>,
    device_sample_rate: u32,
    /// Test-only: consumers that would normally live inside the CPAL callback.
    #[cfg(test)]
    test_consumers: Option<Vec<Mutex<HeapCons<f32>>>>,
}

struct Lane {
    /// Writer-side SPSC producer.  `None` for the Rio lane whose producer
    /// lives in [`RioWriteState`].
    producer: Option<Mutex<HeapProd<f32>>>,
    volume: Arc<AtomicU32>,
    drops: Arc<AtomicU64>,
}

#[allow(dead_code)]
impl AudioMixer {
    /// Create a new mixer attached to the given output device.
    ///
    /// Returns the mixer (which owns the CPAL stream and ring buffer
    /// consumers) together with the Rio lane's writer-side state for
    /// `MixerHandle` to own.
    pub fn new(device_name: Option<&str>) -> Result<(Self, RioWriteState), RuntimeError> {
        let host = cpal::default_host();
        let device = if let Some(name) = device_name {
            host.output_devices()
                .map_err(|error| RuntimeError::AudioHardware(error.to_string()))?
                .find(|x| x.description().map(|d| d.name() == name).unwrap_or(false))
                .ok_or_else(|| RuntimeError::AudioOutputDeviceNotFound(name.to_string()))?
        } else {
            host.default_output_device()
                .ok_or(RuntimeError::AudioNoDefaultOutputDevice)?
        };

        let supported_config = device
            .default_output_config()
            .map_err(|error| RuntimeError::AudioHardware(error.to_string()))?;
        if supported_config.sample_format() != cpal::SampleFormat::F32 {
            return Err(RuntimeError::AudioUnsupportedOutputSampleFormat(format!(
                "{:?}",
                supported_config.sample_format()
            )));
        }

        let device_sample_rate = supported_config.sample_rate();
        let config: cpal::StreamConfig = supported_config.into();
        let channels = config.channels as usize;

        let (lanes, mut consumers, rio_write_state, flush_flags) =
            Self::build_components(device_sample_rate)?;

        let lane_volumes: [Arc<AtomicU32>; 3] =
            std::array::from_fn(|idx| lanes[idx].volume.clone());
        let cb_flush_flags: [Arc<AtomicBool>; 3] =
            std::array::from_fn(|idx| flush_flags[idx].clone());

        // ── CPAL output callback — ZERO mutex acquisitions ──
        let output_stream = device
            .build_output_stream(
                &config,
                move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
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
                            let sample = consumers[lane_idx].try_pop().unwrap_or(0.0);
                            let volume =
                                f32::from_bits(lane_volumes[lane_idx].load(Ordering::Relaxed));
                            mixed += sample * volume;
                        }

                        let mixed = mixed.clamp(-1.0, 1.0);
                        for ch in frame.iter_mut() {
                            *ch = mixed;
                        }
                    }
                },
                move |err| {
                    log::error!("[audio] output stream error: {err}");
                },
                None,
            )
            .map_err(|error| RuntimeError::AudioHardware(error.to_string()))?;

        output_stream
            .play()
            .map_err(|error| RuntimeError::AudioHardware(error.to_string()))?;

        Ok((
            Self {
                lanes,
                flush_flags,
                _stream: Some(output_stream),
                device_sample_rate,
                #[cfg(test)]
                test_consumers: None,
            },
            rio_write_state,
        ))
    }

    pub fn new_test(device_rate: u32) -> (Self, RioWriteState) {
        let (lanes, _consumers, rio_write_state, flush_flags) = Self::build_components(device_rate)
            .expect("failed to initialize test lanes for AudioMixer");
        (
            Self {
                lanes,
                flush_flags,
                _stream: None,
                device_sample_rate: device_rate,
                #[cfg(test)]
                test_consumers: Some(_consumers.into_iter().map(Mutex::new).collect()),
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

    /// Build all ring buffers, lanes, and the Rio write state.
    ///
    /// Returns `(lanes, consumers, rio_write_state, flush_flags)`.
    #[allow(clippy::type_complexity)]
    fn build_components(
        device_rate: u32,
    ) -> Result<
        (
            [Lane; 3],
            [HeapCons<f32>; 3],
            RioWriteState,
            [Arc<AtomicBool>; 3],
        ),
        RuntimeError,
    > {
        let flush_flags: [Arc<AtomicBool>; 3] =
            std::array::from_fn(|_| Arc::new(AtomicBool::new(false)));
        let rio_drops = Arc::new(AtomicU64::new(0));
        let sfx_drops = Arc::new(AtomicU64::new(0));
        let sys_drops = Arc::new(AtomicU64::new(0));

        // SPSC ring buffers — one per lane
        let rio_rb = HeapRb::<f32>::new(RING_BUFFER_SAMPLES);
        let (rio_producer, rio_consumer) = rio_rb.split();
        let sfx_rb = HeapRb::<f32>::new(RING_BUFFER_SAMPLES);
        let (sfx_producer, sfx_consumer) = sfx_rb.split();
        let sys_rb = HeapRb::<f32>::new(RING_BUFFER_SAMPLES);
        let (sys_producer, sys_consumer) = sys_rb.split();

        // Rio resampler (24 kHz → device rate)
        let (resampler, playback_chunk) = Self::build_rio_resampler(device_rate)?;

        let rio_write_state = RioWriteState {
            producer: rio_producer,
            resampler,
            leftover: Vec::new(),
            playback_chunk,
            drops: Arc::clone(&rio_drops),
            flush_flag: Arc::clone(&flush_flags[0]),
        };

        let lanes = [
            Lane {
                producer: None, // Rio producer lives in RioWriteState
                volume: Arc::new(AtomicU32::new(1.0f32.to_bits())),
                drops: rio_drops,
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

        Ok((lanes, consumers, rio_write_state, flush_flags))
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
        .map_err(|error| RuntimeError::AudioConfig(error.to_string()))?;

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
        // Push directly to Rio producer (bypasses resampler for test simplicity)
        use ringbuf::traits::Producer as _;
        let _ = rio_state.producer.try_push(0.2);
        let _ = rio_state.producer.try_push(0.3);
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
    fn ring_buffer_overflow_drops_newest() {
        let (_mixer, mut rio_state) = AudioMixer::new_test(48_000);
        use ringbuf::traits::{Observer as _, Producer as _};
        let capacity = rio_state.producer.vacant_len() + rio_state.producer.occupied_len();
        // Fill to capacity
        for _ in 0..capacity {
            assert!(rio_state.producer.try_push(0.1).is_ok());
        }
        // Buffer full — further pushes rejected (drop-newest policy)
        assert!(rio_state.producer.try_push(0.5).is_err());
        assert_eq!(rio_state.producer.occupied_len(), capacity);
    }
}
