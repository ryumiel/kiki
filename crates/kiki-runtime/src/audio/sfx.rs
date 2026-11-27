use super::codec::decode_ogg_opus_pcm16_mono_48khz;
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use std::collections::HashMap;
use std::fs::File;
use std::path::Path;

use crate::AudioError;

/// Sound effect identifiers
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SfxId {
    PttPushed,
    PttReleased,
    Error,
    Confirmed,
    EarconConfirmed,
    EarconBlocked,
    EarconWarning,
}

/// Pre-loaded sound effects bank
/// Stores pre-resampled f32 mono buffers at device sample rate
pub struct SfxBank {
    buffers: HashMap<SfxId, Vec<f32>>,
    #[allow(dead_code)]
    device_sample_rate: u32,
}

impl SfxBank {
    /// Load all SFX files from directory and pre-resample to device rate
    pub fn load(sfx_dir: &Path, device_sample_rate: u32) -> Result<Self, AudioError> {
        let mut buffers = HashMap::new();

        // Load ptt_pushed.opus
        let ptt_path = sfx_dir.join("ptt_pushed.opus");
        let ptt_file = File::open(&ptt_path).map_err(|source| AudioError::SfxIo {
            path: ptt_path.clone(),
            source,
        })?;
        let ptt_pcm16 =
            decode_ogg_opus_pcm16_mono_48khz(ptt_file).map_err(|error| AudioError::SfxLoad {
                path: ptt_path.clone(),
                message: error.to_string(),
            })?;
        let ptt_f32 = resample_to_device_rate(&ptt_pcm16, 48_000, device_sample_rate);
        buffers.insert(SfxId::PttPushed, ptt_f32);

        // Load ptt_released.opus
        let ptt_rel_path = sfx_dir.join("ptt_released.opus");
        let ptt_rel_file = File::open(&ptt_rel_path).map_err(|source| AudioError::SfxIo {
            path: ptt_rel_path.clone(),
            source,
        })?;
        let ptt_rel_pcm16 = decode_ogg_opus_pcm16_mono_48khz(ptt_rel_file).map_err(|error| {
            AudioError::SfxLoad {
                path: ptt_rel_path.clone(),
                message: error.to_string(),
            }
        })?;
        let ptt_rel_f32 = resample_to_device_rate(&ptt_rel_pcm16, 48_000, device_sample_rate);
        buffers.insert(SfxId::PttReleased, ptt_rel_f32);

        // Load error.opus
        let error_path = sfx_dir.join("error.opus");
        let error_file = File::open(&error_path).map_err(|source| AudioError::SfxIo {
            path: error_path.clone(),
            source,
        })?;
        let error_pcm16 =
            decode_ogg_opus_pcm16_mono_48khz(error_file).map_err(|error| AudioError::SfxLoad {
                path: error_path.clone(),
                message: error.to_string(),
            })?;
        let error_f32 = resample_to_device_rate(&error_pcm16, 48_000, device_sample_rate);
        buffers.insert(SfxId::Error, error_f32);

        // Load confirmed.opus
        let confirmed_path = sfx_dir.join("confirmed.opus");
        let confirmed_file = File::open(&confirmed_path).map_err(|source| AudioError::SfxIo {
            path: confirmed_path.clone(),
            source,
        })?;
        let confirmed_pcm16 =
            decode_ogg_opus_pcm16_mono_48khz(confirmed_file).map_err(|error| {
                AudioError::SfxLoad {
                    path: confirmed_path.clone(),
                    message: error.to_string(),
                }
            })?;
        let confirmed_f32 = resample_to_device_rate(&confirmed_pcm16, 48_000, device_sample_rate);
        buffers.insert(SfxId::Confirmed, confirmed_f32);

        // Load earcon_confirmed.opus
        let ec_confirmed_path = sfx_dir.join("earcon_confirmed.opus");
        let ec_confirmed_file =
            File::open(&ec_confirmed_path).map_err(|source| AudioError::SfxIo {
                path: ec_confirmed_path.clone(),
                source,
            })?;
        let ec_confirmed_pcm16 =
            decode_ogg_opus_pcm16_mono_48khz(ec_confirmed_file).map_err(|error| {
                AudioError::SfxLoad {
                    path: ec_confirmed_path.clone(),
                    message: error.to_string(),
                }
            })?;
        let ec_confirmed_f32 =
            resample_to_device_rate(&ec_confirmed_pcm16, 48_000, device_sample_rate);
        buffers.insert(SfxId::EarconConfirmed, ec_confirmed_f32);

        // Load earcon_blocked.opus
        let ec_blocked_path = sfx_dir.join("earcon_blocked.opus");
        let ec_blocked_file = File::open(&ec_blocked_path).map_err(|source| AudioError::SfxIo {
            path: ec_blocked_path.clone(),
            source,
        })?;
        let ec_blocked_pcm16 =
            decode_ogg_opus_pcm16_mono_48khz(ec_blocked_file).map_err(|error| {
                AudioError::SfxLoad {
                    path: ec_blocked_path.clone(),
                    message: error.to_string(),
                }
            })?;
        let ec_blocked_f32 = resample_to_device_rate(&ec_blocked_pcm16, 48_000, device_sample_rate);
        buffers.insert(SfxId::EarconBlocked, ec_blocked_f32);

        // Load earcon_warning.opus
        let ec_warning_path = sfx_dir.join("earcon_warning.opus");
        let ec_warning_file = File::open(&ec_warning_path).map_err(|source| AudioError::SfxIo {
            path: ec_warning_path.clone(),
            source,
        })?;
        let ec_warning_pcm16 =
            decode_ogg_opus_pcm16_mono_48khz(ec_warning_file).map_err(|error| {
                AudioError::SfxLoad {
                    path: ec_warning_path.clone(),
                    message: error.to_string(),
                }
            })?;
        let ec_warning_f32 = resample_to_device_rate(&ec_warning_pcm16, 48_000, device_sample_rate);
        buffers.insert(SfxId::EarconWarning, ec_warning_f32);

        Ok(SfxBank {
            buffers,
            device_sample_rate,
        })
    }

    /// Get pre-resampled f32 buffer for a sound effect
    pub fn get(&self, id: SfxId) -> Option<&[f32]> {
        self.buffers.get(&id).map(|v| v.as_slice())
    }

    /// Create an empty SfxBank with no loaded sound effects.
    /// All `get()` calls will return `None`, which is safe — the event loop
    /// guards every SFX play with `if let Some(...)`.  Test-only.
    #[cfg(test)]
    pub fn empty() -> Self {
        Self {
            buffers: HashMap::new(),
            device_sample_rate: 0,
        }
    }
}

/// Resample PCM16 mono audio to target sample rate
/// Used by SfxBank for pre-resampling and by voice playback
pub fn resample_to_device_rate(pcm16: &[u8], source_rate: u32, target_rate: u32) -> Vec<f32> {
    // Convert PCM16 bytes to f32 samples
    let mut f32_samples = Vec::new();
    for chunk in pcm16.as_chunks::<2>().0 {
        let sample_i16 = i16::from_le_bytes([chunk[0], chunk[1]]);
        let sample_f32 = sample_i16 as f32 / 32768.0;
        f32_samples.push(sample_f32);
    }

    // If rates match, return directly
    if source_rate == target_rate {
        return f32_samples;
    }

    // Resample using SincFixedIn
    let params = SincInterpolationParameters {
        sinc_len: 256,
        f_cutoff: 0.95,
        interpolation: SincInterpolationType::Linear,
        oversampling_factor: 256,
        window: WindowFunction::BlackmanHarris2,
    };

    let ratio = target_rate as f64 / source_rate as f64;
    let chunk_size = (source_rate as usize) / 50; // 20ms at source rate

    let mut resampler = match SincFixedIn::<f64>::new(ratio, 2.0, params, chunk_size, 1) {
        Ok(r) => r,
        Err(_) => return f32_samples, // Fallback: return unmodified
    };

    // Convert f32 to f64 for resampler
    let f64_input: Vec<f64> = f32_samples.iter().map(|&s| s as f64).collect();

    // Resample
    let resampled = match resampler.process(&[f64_input], None) {
        Ok(output) => output,
        Err(_) => {
            // Fallback: return original f32 samples
            return f32_samples;
        }
    };

    // Convert back to f32
    if let Some(output_channel) = resampled.first() {
        output_channel.iter().map(|&s| s as f32).collect()
    } else {
        f32_samples
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sfx_dir() -> PathBuf {
        let manifest_dir = std::env::current_dir().expect("test package directory");
        manifest_dir.join("../../sound_effect_source")
    }

    #[test]
    fn sfx_bank_decodes_every_asset_and_keeps_earcons_within_100ms() {
        let bank = SfxBank::load(&sfx_dir(), 48_000).unwrap_or_else(|error| panic!("{error:#}"));
        for (id, max_frames) in [
            (SfxId::PttPushed, None),
            (SfxId::PttReleased, None),
            (SfxId::Error, None),
            (SfxId::Confirmed, None),
            (SfxId::EarconConfirmed, Some(4800)),
            (SfxId::EarconBlocked, Some(4800)),
            (SfxId::EarconWarning, Some(4800)),
        ] {
            let pcm = bank.get(id).unwrap_or_else(|| panic!("{id:?} is missing"));
            assert!(!pcm.is_empty(), "{id:?} decoded to empty PCM");
            if let Some(max_frames) = max_frames {
                assert!(
                    pcm.len() <= max_frames,
                    "{id:?} has {} frames (limit {max_frames})",
                    pcm.len()
                );
            }
        }
    }

    #[test]
    fn sfx_bank_reports_the_missing_effect_file() {
        let dir = tempfile::tempdir().unwrap();
        let Err(AudioError::SfxIo { path, source }) = SfxBank::load(dir.path(), 48_000) else {
            panic!("expected a missing sound effect file");
        };
        assert_eq!(path, dir.path().join("ptt_pushed.opus"));
        assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn resample_helper_changes_sample_count() {
        // Supply one complete 20 ms input block to exercise the sinc conversion.
        let pcm16 = 10_000i16.to_le_bytes().repeat(960);
        let resampled = resample_to_device_rate(&pcm16, 48_000, 44_100);
        // Nominally 882 frames at 44.1 kHz, minus the initial filter delay.
        assert!(
            (882 - 256..=882).contains(&resampled.len()),
            "{} frames",
            resampled.len()
        );
        assert!(resampled.iter().any(|sample| sample.abs() > 0.001));
    }
}
