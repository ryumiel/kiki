use std::collections::HashMap;
use std::error::Error;
use std::path::Path;

/// Sound effect identifiers
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SfxId {
    PttPushed,
    Error,
    Confirmed,
}

/// Pre-loaded sound effects bank
/// Stores pre-resampled f32 mono buffers at device sample rate
pub struct SfxBank {
    buffers: HashMap<SfxId, Vec<f32>>,
    device_sample_rate: u32,
}

impl SfxBank {
    /// Load all SFX files from directory and pre-resample to device rate
    pub fn load(_sfx_dir: &Path, _device_sample_rate: u32) -> Result<Self, Box<dyn Error>> {
        unimplemented!("RED phase - not implemented yet")
    }

    /// Get pre-resampled f32 buffer for a sound effect
    pub fn get(&self, _id: SfxId) -> Option<&[f32]> {
        unimplemented!("RED phase - not implemented yet")
    }
}

/// Resample PCM16 mono audio to target sample rate
/// Used by SfxBank for pre-resampling and by voice playback
pub fn resample_to_device_rate(_pcm16: &[u8], _source_rate: u32, _target_rate: u32) -> Vec<f32> {
    unimplemented!("RED phase - not implemented yet")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sfx_dir() -> PathBuf {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        manifest_dir.join("../../sound_effect_source")
    }

    #[test]
    fn sfx_bank_load_all_three_files() {
        let bank = SfxBank::load(&sfx_dir(), 48_000);
        assert!(bank.is_ok());
    }

    #[test]
    fn sfx_bank_get_ptt_pushed_returns_buffer() {
        let bank = SfxBank::load(&sfx_dir(), 48_000).unwrap();
        let buf = bank.get(SfxId::PttPushed);
        assert!(buf.is_some());
        assert!(buf.unwrap().len() > 0);
    }

    #[test]
    fn sfx_bank_get_error_returns_buffer() {
        let bank = SfxBank::load(&sfx_dir(), 48_000).unwrap();
        let buf = bank.get(SfxId::Error);
        assert!(buf.is_some());
        assert!(buf.unwrap().len() > 0);
    }

    #[test]
    fn sfx_bank_get_confirmed_returns_buffer() {
        let bank = SfxBank::load(&sfx_dir(), 48_000).unwrap();
        let buf = bank.get(SfxId::Confirmed);
        assert!(buf.is_some());
        assert!(buf.unwrap().len() > 0);
    }

    #[test]
    fn sfx_bank_load_nonexistent_dir_returns_error() {
        let result = SfxBank::load(Path::new("/nonexistent/path"), 48_000);
        assert!(result.is_err());
    }

    #[test]
    fn resample_helper_changes_sample_count() {
        let pcm16 = vec![0u8; 960]; // 480 samples at 48kHz (2 bytes per sample)
        let resampled = resample_to_device_rate(&pcm16, 48_000, 44_100);
        let expected_samples = (480.0 * 44_100.0 / 48_000.0) as usize;
        assert!((resampled.len() as i32 - expected_samples as i32).abs() < 10);
    }
}
