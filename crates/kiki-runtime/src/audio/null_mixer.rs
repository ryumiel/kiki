//! Null audio mixer — used when the `audio-hardware` feature is disabled.
//! All write/play methods are no-ops; volume setters are accepted but ignored.

use crate::RuntimeError;

#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub enum AudioLane {
    Rio,
    Sfx,
    System,
}

pub struct NullAudioMixer {
    device_sample_rate: u32,
}

#[allow(dead_code)]
impl NullAudioMixer {
    pub fn new(_device_name: Option<&str>) -> Result<Self, RuntimeError> {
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

    pub fn write_samples(&self, _lane: AudioLane, _pcm16: &[u8]) -> Result<(), RuntimeError> {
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

    pub fn has_mixer_error(&self) -> bool {
        false
    }

    pub fn mixer_last_error(&self) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_mixer_new_succeeds() {
        let mixer = NullAudioMixer::new(None).unwrap();
        assert_eq!(mixer.device_sample_rate(), 48_000);
    }

    #[test]
    fn null_mixer_new_with_device_name() {
        let mixer = NullAudioMixer::new(Some("fake")).unwrap();
        assert_eq!(mixer.device_sample_rate(), 48_000);
    }

    #[test]
    fn null_mixer_write_samples_noop() {
        let mixer = NullAudioMixer::new(None).unwrap();
        assert!(mixer.write_samples(AudioLane::Rio, &[0u8; 32]).is_ok());
        assert!(mixer.write_samples(AudioLane::Sfx, &[]).is_ok());
        assert!(mixer.write_samples(AudioLane::System, &[1, 2, 3]).is_ok());
    }

    #[test]
    fn null_mixer_write_f32_noop() {
        let mixer = NullAudioMixer::new(None).unwrap();
        mixer.write_f32_samples(AudioLane::Rio, &[0.0, 0.5, -0.5]);
    }

    #[test]
    fn null_mixer_play_oneshot_noop() {
        let mixer = NullAudioMixer::new(None).unwrap();
        mixer.play_oneshot(AudioLane::Sfx, &[0.1, 0.2]);
    }

    #[test]
    fn null_mixer_finish_flush_noop() {
        let mixer = NullAudioMixer::new(None).unwrap();
        mixer.finish(AudioLane::Rio);
        mixer.flush(AudioLane::Sfx);
    }

    #[test]
    fn null_mixer_set_volume_noop() {
        let mixer = NullAudioMixer::new(None).unwrap();
        mixer.set_volume(AudioLane::Rio, 0.5);
        mixer.set_volume(AudioLane::Sfx, 0.0);
        mixer.set_volume(AudioLane::System, 1.0);
    }

    #[test]
    fn null_mixer_test_constructor() {
        let mixer = NullAudioMixer::new_test(44_100);
        assert_eq!(mixer.device_sample_rate(), 44_100);
    }

    #[test]
    fn null_mixer_health_defaults() {
        let mixer = NullAudioMixer::new(None).unwrap();
        assert!(!mixer.has_mixer_error());
        assert!(mixer.mixer_last_error().is_none());
    }

    #[test]
    fn null_audio_mixer_is_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<NullAudioMixer>();
    }
}
