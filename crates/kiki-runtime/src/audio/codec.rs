use ogg::PacketReader;
use opusic_c::{Channels, Decoder as OpusDecoder, SampleRate};
use std::io::{Read, Seek};

use crate::RuntimeError;

const VOICE_SAMPLE_CHANNELS: u16 = 1;

pub fn decode_ogg_opus_pcm16_mono_48khz<R>(reader: R) -> Result<Vec<u8>, RuntimeError>
where
    R: Read + Seek,
{
    let mut packet_reader = PacketReader::new(reader);
    let opus_head_packet = packet_reader
        .read_packet()
        .map_err(|error| {
            RuntimeError::AudioDecode(format!("failed to read OGG OpusHead packet: {error}"))
        })?
        .ok_or_else(|| RuntimeError::AudioDecode("missing OpusHead packet".to_string()))?;

    let opus_head = &opus_head_packet.data;
    if opus_head.len() < 19 {
        return Err(RuntimeError::AudioDecode(
            "invalid OpusHead packet: header too short".to_string(),
        ));
    }

    if &opus_head[0..8] != b"OpusHead" {
        return Err(RuntimeError::AudioDecode(
            "invalid Opus stream: missing OpusHead magic".to_string(),
        ));
    }

    if opus_head[8] != 1 {
        return Err(RuntimeError::AudioDecode(format!(
            "unsupported OpusHead version: expected 1, got {}",
            opus_head[8]
        )));
    }

    if opus_head[9] != VOICE_SAMPLE_CHANNELS as u8 {
        return Err(RuntimeError::AudioDecode(format!(
            "invalid Opus channel count: expected mono (1), got {}",
            opus_head[9]
        )));
    }

    let pre_skip = u16::from_le_bytes([opus_head[10], opus_head[11]]) as usize;

    let opus_tags_packet = packet_reader
        .read_packet()
        .map_err(|error| {
            RuntimeError::AudioDecode(format!("failed to read OGG OpusTags packet: {error}"))
        })?
        .ok_or_else(|| RuntimeError::AudioDecode("missing OpusTags packet".to_string()))?;
    if opus_tags_packet.data.len() < 8 || &opus_tags_packet.data[0..8] != b"OpusTags" {
        return Err(RuntimeError::AudioDecode(
            "invalid Opus stream: missing OpusTags packet".to_string(),
        ));
    }

    let mut decoder = OpusDecoder::new(Channels::Mono, SampleRate::Hz48000).map_err(|error| {
        RuntimeError::AudioDecode(format!("failed to create Opus decoder: {error:?}"))
    })?;

    let mut decoded_samples = Vec::<i16>::new();
    let mut remaining_pre_skip = pre_skip;

    while let Some(packet) = packet_reader.read_packet().map_err(|error| {
        RuntimeError::AudioDecode(format!("failed to read OGG Opus packet: {error}"))
    })? {
        if packet.data.is_empty() {
            continue;
        }

        let mut packet_samples = [0u16; 5760];
        let decoded_count = decoder
            .decode_to_slice(&packet.data, &mut packet_samples, false)
            .map_err(|error| {
                RuntimeError::AudioDecode(format!("failed to decode Opus packet: {error:?}"))
            })?;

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
