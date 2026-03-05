//! Null audio mixer — used when the `audio-hardware` feature is disabled.
//! All write/play methods are no-ops; volume setters are accepted but ignored.

use std::error::Error;

#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub enum AudioLane {
    Agent,
    Sfx,
    System,
}

pub struct NullAudioMixer {
    device_sample_rate: u32,
}

#[allow(dead_code)]
impl NullAudioMixer {
    pub fn new(_device_name: Option<&str>) -> Result<Self, Box<dyn Error>> {
        log::info!("[audio] Audio hardware disabled — using NullAudioMixer");
        Ok(Self {
            device_sample_rate: 48_000,
        })
    }

    pub fn new_test(device_rate: u32) -> Self {
        Self {
            device_sample_rate: device_rate,
        }
    }

    pub fn write_samples(&self, _lane: AudioLane, _pcm16: &[u8]) -> Result<(), Box<dyn Error>> {
        Ok(())
    }

    pub fn write_f32_samples(&self, _lane: AudioLane, _samples: &[f32]) {}

    pub fn play_oneshot(&self, _lane: AudioLane, _samples: &[f32]) {}

    pub fn finish(&self, _lane: AudioLane) {}

    pub fn flush(&self, _lane: AudioLane) {}

    pub fn set_volume(&self, _lane: AudioLane, _volume: f32) {}

    pub fn device_sample_rate(&self) -> u32 {
        self.device_sample_rate
    }
}
