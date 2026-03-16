use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use parking_lot::Mutex;
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use crate::RuntimeError;

const BUFFER_SAMPLES: usize = 48_000;
/// Hard ceiling on per-lane buffer length (3 s at 48 kHz).  Prevents
/// unbounded memory growth when audio is written faster than consumed
/// (e.g. output device offline during a long TTS response).
const MAX_BUFFER_SAMPLES: usize = 144_000;
const DEFAULT_SOURCE_RATE: u32 = 24_000;
const DEFAULT_PLAYBACK_CHUNK: usize = 480;

#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub enum AudioLane {
    Agent,
    Sfx,
    System,
}

pub struct AudioMixer {
    lanes: [Lane; 3],
    _stream: Option<cpal::Stream>,
    device_sample_rate: u32,
}

struct Lane {
    buffer: Arc<Mutex<VecDeque<f32>>>,
    volume: Arc<AtomicU32>,
    resampler: Mutex<Option<SincFixedIn<f64>>>,
    leftover: Mutex<Vec<f64>>,
    source_rate: Option<u32>,
    playback_chunk: Option<usize>,
}

#[allow(dead_code)]
impl AudioMixer {
    pub fn new(device_name: Option<&str>) -> Result<Self, RuntimeError> {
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
        let lanes = Self::build_lanes(device_sample_rate)?;

        let lane_buffers: [Arc<Mutex<VecDeque<f32>>>; 3] =
            std::array::from_fn(|idx| lanes[idx].buffer.clone());
        let lane_volumes: [Arc<AtomicU32>; 3] =
            std::array::from_fn(|idx| lanes[idx].volume.clone());

        let output_stream = device
            .build_output_stream(
                &config,
                move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    for frame in data.chunks_mut(channels) {
                        let mut mixed = 0.0f32;
                        for lane_idx in 0..3 {
                            let sample = lane_buffers[lane_idx].lock().pop_front().unwrap_or(0.0);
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

        Ok(Self {
            lanes,
            _stream: Some(output_stream),
            device_sample_rate,
        })
    }

    pub fn new_test(device_rate: u32) -> Self {
        Self {
            lanes: Self::build_lanes(device_rate)
                .expect("failed to initialize test lanes for AudioMixer"),
            _stream: None,
            device_sample_rate: device_rate,
        }
    }

    pub fn write_samples(&self, lane: AudioLane, pcm16: &[u8]) -> Result<(), RuntimeError> {
        if pcm16.len() < 2 {
            return Ok(());
        }

        let lane_ref = self.lane(lane);
        let samples_i16: Vec<i16> = pcm16
            .chunks_exact(2)
            .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();

        if lane_ref.source_rate.is_some() {
            if let Some(resampler) = lane_ref.resampler.lock().as_mut() {
                let samples_f64: Vec<f64> =
                    samples_i16.iter().map(|&s| s as f64 / 32768.0).collect();
                let mut leftover = lane_ref.leftover.lock();
                leftover.extend_from_slice(&samples_f64);

                let mut resampled_f32: Vec<f32> = Vec::new();
                let chunk_size = lane_ref.playback_chunk.unwrap_or(DEFAULT_PLAYBACK_CHUNK);

                while leftover.len() >= chunk_size {
                    let chunk: Vec<f64> = leftover.drain(..chunk_size).collect();
                    let resampled = resampler
                        .process(&[chunk], None)
                        .map_err(|error| RuntimeError::AudioConfig(error.to_string()))?;
                    if let Some(channel) = resampled.first() {
                        resampled_f32.extend(channel.iter().map(|&s| s as f32));
                    }
                }

                drop(leftover);

                if !resampled_f32.is_empty() {
                    lane_ref.buffer.lock().extend(resampled_f32);
                }
            } else {
                lane_ref
                    .buffer
                    .lock()
                    .extend(samples_i16.iter().map(|&s| s as f32 / 32768.0));
            }
        } else {
            lane_ref
                .buffer
                .lock()
                .extend(samples_i16.iter().map(|&s| s as f32 / 32768.0));
        }

        lane_ref.cap_buffer();
        Ok(())
    }

    pub fn write_f32_samples(&self, lane: AudioLane, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }

        let lane_ref = self.lane(lane);
        lane_ref.buffer.lock().extend(samples.iter().copied());
        lane_ref.cap_buffer();
    }

    pub fn play_oneshot(&self, lane: AudioLane, samples: &[f32]) {
        self.write_f32_samples(lane, samples);
    }

    pub fn finish(&self, lane: AudioLane) {
        let lane_ref = self.lane(lane);
        if let Some(resampler) = lane_ref.resampler.lock().as_mut() {
            let mut leftover = lane_ref.leftover.lock();
            if !leftover.is_empty() {
                let chunk_size = lane_ref.playback_chunk.unwrap_or(DEFAULT_PLAYBACK_CHUNK);
                leftover.resize(chunk_size, 0.0);
                let chunk: Vec<f64> = leftover.drain(..).collect();
                drop(leftover);

                if let Ok(resampled) = resampler.process(&[chunk], None) {
                    if let Some(channel) = resampled.first() {
                        lane_ref
                            .buffer
                            .lock()
                            .extend(channel.iter().map(|&s| s as f32));
                    }
                }
            } else {
                drop(leftover);
            }
            resampler.reset();
        } else {
            lane_ref.leftover.lock().clear();
        }
    }

    pub fn flush(&self, lane: AudioLane) {
        let lane_ref = self.lane(lane);
        lane_ref.buffer.lock().clear();
        lane_ref.leftover.lock().clear();
        if let Some(resampler) = lane_ref.resampler.lock().as_mut() {
            resampler.reset();
        }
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

    #[cfg(test)]
    fn mix_for_test(&self, frames: usize) -> Vec<f32> {
        let mut out = Vec::with_capacity(frames);

        for _ in 0..frames {
            let mut mixed = 0.0f32;
            for lane_idx in 0..3 {
                let lane = &self.lanes[lane_idx];
                let sample = lane.buffer.lock().pop_front().unwrap_or(0.0);
                let volume = f32::from_bits(lane.volume.load(Ordering::Relaxed));
                mixed += sample * volume;
            }
            out.push(mixed.clamp(-1.0, 1.0));
        }

        out
    }

    #[cfg(test)]
    fn lane_buffer_len(&self, lane: AudioLane) -> usize {
        self.lane(lane).buffer.lock().len()
    }

    #[cfg(test)]
    fn lane_leftover_len(&self, lane: AudioLane) -> usize {
        self.lane(lane).leftover.lock().len()
    }

    #[cfg(test)]
    fn lane_has_resampler(&self, lane: AudioLane) -> bool {
        self.lane(lane).resampler.lock().is_some()
    }

    fn lane(&self, lane: AudioLane) -> &Lane {
        match lane {
            AudioLane::Agent => &self.lanes[0],
            AudioLane::Sfx => &self.lanes[1],
            AudioLane::System => &self.lanes[2],
        }
    }

    fn build_lanes(device_rate: u32) -> Result<[Lane; 3], RuntimeError> {
        Ok([
            Lane::new_agent(device_rate)?,
            Lane::new_passthrough(),
            Lane::new_passthrough(),
        ])
    }
}

impl Lane {
    fn new_agent(device_rate: u32) -> Result<Self, RuntimeError> {
        let params = SincInterpolationParameters {
            sinc_len: 256,
            f_cutoff: 0.95,
            interpolation: SincInterpolationType::Linear,
            oversampling_factor: 256,
            window: WindowFunction::BlackmanHarris2,
        };

        let resampler = if device_rate != DEFAULT_SOURCE_RATE {
            Some(
                SincFixedIn::<f64>::new(
                    device_rate as f64 / DEFAULT_SOURCE_RATE as f64,
                    2.0,
                    params,
                    DEFAULT_PLAYBACK_CHUNK,
                    1,
                )
                .map_err(|error| RuntimeError::AudioConfig(error.to_string()))?,
            )
        } else {
            None
        };

        Ok(Self {
            buffer: Arc::new(Mutex::new(VecDeque::with_capacity(BUFFER_SAMPLES))),
            volume: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            resampler: Mutex::new(resampler),
            leftover: Mutex::new(Vec::new()),
            source_rate: Some(DEFAULT_SOURCE_RATE),
            playback_chunk: Some(DEFAULT_PLAYBACK_CHUNK),
        })
    }

    fn new_passthrough() -> Self {
        Self {
            buffer: Arc::new(Mutex::new(VecDeque::with_capacity(BUFFER_SAMPLES))),
            volume: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            resampler: Mutex::new(None),
            leftover: Mutex::new(Vec::new()),
            source_rate: None,
            playback_chunk: None,
        }
    }

    /// Cap the buffer at `MAX_BUFFER_SAMPLES`, discarding the oldest samples.
    fn cap_buffer(&self) {
        let mut buf = self.buffer.lock();
        let len = buf.len();
        if len > MAX_BUFFER_SAMPLES {
            buf.drain(..len - MAX_BUFFER_SAMPLES);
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
        let mixer = AudioMixer::new_test(48_000);
        assert_eq!(mixer.device_sample_rate(), 48_000);
        assert!(mixer.lane_has_resampler(AudioLane::Agent));
    }

    #[test]
    fn mixer_write_pcm16_to_agent_resamples_into_buffer() {
        let mixer = AudioMixer::new_test(48_000);
        let pcm = pcm16_bytes(&vec![16_000; 480]);
        mixer
            .write_samples(AudioLane::Agent, &pcm)
            .expect("agent write should succeed");
        assert!(mixer.lane_buffer_len(AudioLane::Agent) > 0);
    }

    #[test]
    fn mixer_write_f32_to_sfx_goes_directly_to_buffer() {
        let mixer = AudioMixer::new_test(48_000);
        mixer.write_f32_samples(AudioLane::Sfx, &[0.25, -0.5, 0.75]);
        assert_eq!(mixer.lane_buffer_len(AudioLane::Sfx), 3);
    }

    #[test]
    fn mixer_write_to_agent_and_sfx_populates_both_lanes() {
        let mixer = AudioMixer::new_test(48_000);
        let pcm = pcm16_bytes(&vec![8_000; 480]);
        mixer
            .write_samples(AudioLane::Agent, &pcm)
            .expect("agent write should succeed");
        mixer.write_f32_samples(AudioLane::Sfx, &[0.1, 0.2, 0.3]);
        assert!(mixer.lane_buffer_len(AudioLane::Agent) > 0);
        assert_eq!(mixer.lane_buffer_len(AudioLane::Sfx), 3);
    }

    #[test]
    fn mixer_flush_agent_clears_only_agent_lane() {
        let mixer = AudioMixer::new_test(48_000);
        mixer.write_f32_samples(AudioLane::Agent, &[0.2, 0.3]);
        mixer.write_f32_samples(AudioLane::Sfx, &[0.8, 0.9]);
        mixer.flush(AudioLane::Agent);
        assert_eq!(mixer.lane_buffer_len(AudioLane::Agent), 0);
        assert_eq!(mixer.lane_buffer_len(AudioLane::Sfx), 2);
    }

    #[test]
    fn mixer_finish_agent_drains_resampler_leftover() {
        let mixer = AudioMixer::new_test(48_000);
        let pcm = pcm16_bytes(&vec![10_000; 120]);
        mixer
            .write_samples(AudioLane::Agent, &pcm)
            .expect("agent write should succeed");
        assert!(mixer.lane_leftover_len(AudioLane::Agent) > 0);
        mixer.finish(AudioLane::Agent);
        assert_eq!(mixer.lane_leftover_len(AudioLane::Agent), 0);
        assert!(mixer.lane_buffer_len(AudioLane::Agent) > 0);
    }

    #[test]
    fn mixer_finish_sfx_is_noop() {
        let mixer = AudioMixer::new_test(48_000);
        mixer.write_f32_samples(AudioLane::Sfx, &[0.6, 0.7]);
        mixer.finish(AudioLane::Sfx);
        assert_eq!(mixer.lane_buffer_len(AudioLane::Sfx), 2);
    }

    #[test]
    fn mixer_volume_scaling_halves_output() {
        let mixer = AudioMixer::new_test(48_000);
        mixer.set_volume(AudioLane::Sfx, 0.5);
        mixer.write_f32_samples(AudioLane::Sfx, &[1.0]);
        let out = mixer.mix_for_test(1);
        assert!((out[0] - 0.5).abs() < 0.01);
    }

    #[test]
    fn mixer_zero_volume_outputs_silence() {
        let mixer = AudioMixer::new_test(48_000);
        mixer.set_volume(AudioLane::Sfx, 0.0);
        mixer.write_f32_samples(AudioLane::Sfx, &[0.8, -0.8]);
        let out = mixer.mix_for_test(2);
        assert_eq!(out, vec![0.0, 0.0]);
    }

    #[test]
    fn mixer_play_oneshot_pushes_samples_immediately() {
        let mixer = AudioMixer::new_test(48_000);
        mixer.play_oneshot(AudioLane::Sfx, &[0.2, -0.2, 0.3]);
        assert_eq!(mixer.lane_buffer_len(AudioLane::Sfx), 3);
    }
}
