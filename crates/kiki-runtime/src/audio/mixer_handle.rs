use crate::runtime::AudioPlaybackSink;
use parking_lot::Mutex;

use super::mixer::RioWriteState;

/// Owns the Rio audio lane's writer-side state behind a single `Mutex`.
///
/// The sole normal contender is the WebSocket inbound handler (single writer =
/// zero real contention).  Device hot-swap calls [`swap_state`] which is the
/// only other contender (rare, brief hold).  The CPAL callback never touches
/// this mutex.
pub struct MixerHandle {
    state: Mutex<RioWriteState>,
}

impl MixerHandle {
    pub fn new(state: RioWriteState) -> Self {
        Self {
            state: Mutex::new(state),
        }
    }

    /// Replace the Rio write state during a device hot-swap.
    ///
    /// Callers must follow this ordering:
    /// 1. Create new `AudioMixer` (new CPAL stream starts, new consumers drain)
    /// 2. Call `swap_state` (new producer installed, writes flow to new buffer)
    /// 3. Drop old `AudioMixer` (old stream stops, old consumers dropped)
    pub fn swap_state(&self, new_state: RioWriteState) {
        let mut state = self.state.lock();
        *state = new_state;
    }
}

impl AudioPlaybackSink for MixerHandle {
    fn write_samples(&self, pcm16_bytes: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
        let waiting = std::time::Instant::now();
        let mut state = self.state.lock();
        state.record_lock_wait(waiting.elapsed().as_micros() as u64);
        state.write_samples(pcm16_bytes)
    }

    fn finish(&self) {
        let mut state = self.state.lock();
        state.finish();
    }

    fn flush(&self) {
        let mut state = self.state.lock();
        state.flush();
    }
}
