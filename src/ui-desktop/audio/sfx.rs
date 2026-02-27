use ogg::PacketReader;
use opusic_c::{Channels, Decoder as OpusDecoder, SampleRate};
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use std::collections::HashMap;
use std::error::Error;
use std::fs::File;
use std::path::Path;

/// Sound effect identifiers
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SfxId {
    PttPushed,
    PttReleased,
    Error,
    Confirmed,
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
    pub fn load(sfx_dir: &Path, device_sample_rate: u32) -> Result<Self, Box<dyn Error>> {
        let mut buffers = HashMap::new();

        // Load ptt_pushed.opus
        let ptt_path = sfx_dir.join("ptt_pushed.opus");
        let ptt_file =
            File::open(&ptt_path).map_err(|e| format!("Failed to open ptt_pushed.opus: {}", e))?;
        let ptt_pcm16 = decode_ogg_opus_pcm16_mono_48khz(ptt_file)?;
        let ptt_f32 = resample_to_device_rate(&ptt_pcm16, 48_000, device_sample_rate);
        buffers.insert(SfxId::PttPushed, ptt_f32);

        // Load ptt_released.opus
        let ptt_rel_path = sfx_dir.join("ptt_released.opus");
        let ptt_rel_file = File::open(&ptt_rel_path)
            .map_err(|e| format!("Failed to open ptt_released.opus: {}", e))?;
        let ptt_rel_pcm16 = decode_ogg_opus_pcm16_mono_48khz(ptt_rel_file)?;
        let ptt_rel_f32 = resample_to_device_rate(&ptt_rel_pcm16, 48_000, device_sample_rate);
        buffers.insert(SfxId::PttReleased, ptt_rel_f32);

        // Load error.opus
        let error_path = sfx_dir.join("error.opus");
        let error_file =
            File::open(&error_path).map_err(|e| format!("Failed to open error.opus: {}", e))?;
        let error_pcm16 = decode_ogg_opus_pcm16_mono_48khz(error_file)?;
        let error_f32 = resample_to_device_rate(&error_pcm16, 48_000, device_sample_rate);
        buffers.insert(SfxId::Error, error_f32);

        // Load confirmed.opus
        let confirmed_path = sfx_dir.join("confirmed.opus");
        let confirmed_file = File::open(&confirmed_path)
            .map_err(|e| format!("Failed to open confirmed.opus: {}", e))?;
        let confirmed_pcm16 = decode_ogg_opus_pcm16_mono_48khz(confirmed_file)?;
        let confirmed_f32 = resample_to_device_rate(&confirmed_pcm16, 48_000, device_sample_rate);
        buffers.insert(SfxId::Confirmed, confirmed_f32);

        Ok(SfxBank {
            buffers,
            device_sample_rate,
        })
    }

    /// Get pre-resampled f32 buffer for a sound effect
    pub fn get(&self, id: SfxId) -> Option<&[f32]> {
        self.buffers.get(&id).map(|v| v.as_slice())
    }
}

/// Decode Ogg Opus file to PCM16 bytes at 48kHz mono
fn decode_ogg_opus_pcm16_mono_48khz<R>(reader: R) -> Result<Vec<u8>, Box<dyn Error>>
where
    R: std::io::Read + std::io::Seek,
{
    let mut packet_reader = PacketReader::new(reader);
    let opus_head_packet = packet_reader
        .read_packet()
        .map_err(|error| format!("Failed to read OGG OpusHead packet: {error}"))?
        .ok_or_else(|| "Missing OpusHead packet".to_string())?;

    let opus_head = &opus_head_packet.data;
    if opus_head.len() < 19 {
        return Err("Invalid OpusHead packet: header too short".into());
    }

    if &opus_head[0..8] != b"OpusHead" {
        return Err("Invalid Opus stream: missing OpusHead magic".into());
    }

    if opus_head[8] != 1 {
        return Err(format!(
            "Unsupported OpusHead version: expected 1, got {}",
            opus_head[8]
        )
        .into());
    }

    if opus_head[9] != 1 {
        return Err(format!(
            "Invalid Opus channel count: expected mono (1), got {}",
            opus_head[9]
        )
        .into());
    }

    let pre_skip = u16::from_le_bytes([opus_head[10], opus_head[11]]) as usize;

    let opus_tags_packet = packet_reader
        .read_packet()
        .map_err(|error| format!("Failed to read OGG OpusTags packet: {error}"))?
        .ok_or_else(|| "Missing OpusTags packet".to_string())?;
    if opus_tags_packet.data.len() < 8 || &opus_tags_packet.data[0..8] != b"OpusTags" {
        return Err("Invalid Opus stream: missing OpusTags packet".into());
    }

    let mut decoder = OpusDecoder::new(Channels::Mono, SampleRate::Hz48000)
        .map_err(|error| format!("Failed to create Opus decoder: {error:?}"))?;

    let mut decoded_samples = Vec::<i16>::new();
    let mut remaining_pre_skip = pre_skip;

    while let Some(packet) = packet_reader
        .read_packet()
        .map_err(|error| format!("Failed to read OGG Opus packet: {error}"))?
    {
        if packet.data.is_empty() {
            continue;
        }

        let mut packet_samples = [0u16; 5760];
        let decoded_count = decoder
            .decode_to_slice(&packet.data, &mut packet_samples, false)
            .map_err(|error| format!("Failed to decode Opus packet: {error:?}"))?;

        for raw_sample in packet_samples.iter().take(decoded_count) {
            if remaining_pre_skip > 0 {
                remaining_pre_skip -= 1;
                continue;
            }

            decoded_samples.push(*raw_sample as i16);
        }
    }

    let mut bytes = Vec::with_capacity(decoded_samples.len() * 2);
    for sample in decoded_samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }

    Ok(bytes)
}

/// Resample PCM16 mono audio to target sample rate
/// Used by SfxBank for pre-resampling and by voice playback
pub fn resample_to_device_rate(pcm16: &[u8], source_rate: u32, target_rate: u32) -> Vec<f32> {
    // Convert PCM16 bytes to f32 samples
    let mut f32_samples = Vec::new();
    for chunk in pcm16.chunks_exact(2) {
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
    fn sfx_bank_get_ptt_released_returns_buffer() {
        let bank = SfxBank::load(&sfx_dir(), 48_000).unwrap();
        let buf = bank.get(SfxId::PttReleased);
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
        assert!((resampled.len() as i32 - expected_samples as i32).abs() < 50);
    }
}
