use naval_aviation_core::runtime::AudioPlaybackSink;
use parking_lot::Mutex;
use std::sync::Arc;

use super::{AudioLane, AudioMixer};

pub struct MixerHandle {
    pub(crate) mixer: Arc<Mutex<AudioMixer>>,
}

impl MixerHandle {
    pub fn new(mixer: Arc<Mutex<AudioMixer>>) -> Self {
        Self { mixer }
    }
}

impl AudioPlaybackSink for MixerHandle {
    fn write_samples(&self, pcm16_bytes: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
        let mixer = self.mixer.lock();
        mixer.write_samples(AudioLane::Agent, pcm16_bytes)
    }

    fn finish(&self) {
        let mixer = self.mixer.lock();
        mixer.finish(AudioLane::Agent);
    }

    fn flush(&self) {
        let mixer = self.mixer.lock();
        mixer.flush(AudioLane::Agent);
    }
}
