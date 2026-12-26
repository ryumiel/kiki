use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use parking_lot::Mutex;
use ringbuf::traits::{Consumer, Producer, RingBuffer, Split};
use ringbuf::HeapRb;
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use serde::{Deserialize, Serialize};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

use super::AudioAdmission;
use super::{release_native_stream, NativeStream};
use crate::{AudioError, RuntimeError};

pub(crate) mod direct_input;

pub const CHUNK_SAMPLES: usize = 480;
pub const TARGET_SAMPLE_RATE: u32 = 24000;
pub const PREROLL_SAMPLES: usize = 12000;
/// Chunk size for 16 kHz output: 320 samples = 20 ms, matching the 24 kHz
/// chunk timing (480 samples / 24 kHz = 20 ms).
pub const CHUNK_SAMPLES_16K: usize = 320;

pub struct AudioResampler {
    resampler: Option<SincFixedIn<f64>>,
    source_channels: u16,
    source_rate: u32,
    target_rate: u32,
}

#[cfg(all(test, windows))]
type DirectTestCallback = Box<dyn FnMut(&[f32]) + Send>;

#[cfg(all(test, windows))]
type DirectTestErrorCallback = Box<dyn FnMut(cpal::StreamError) + Send>;

impl AudioResampler {
    pub fn new(
        source_rate: u32,
        source_channels: u16,
        target_rate: u32,
    ) -> Result<Self, rubato::ResamplerConstructionError> {
        if source_rate == target_rate {
            return Ok(Self {
                resampler: None,
                source_channels,
                source_rate,
                target_rate,
            });
        }

        let params = SincInterpolationParameters {
            sinc_len: 256,
            f_cutoff: 0.95,
            interpolation: SincInterpolationType::Linear,
            oversampling_factor: 256,
            window: WindowFunction::BlackmanHarris2,
        };

        let resampler = SincFixedIn::<f64>::new(
            target_rate as f64 / source_rate as f64,
            2.0,
            params,
            CHUNK_SAMPLES,
            1,
        )?;

        Ok(Self {
            resampler: Some(resampler),
            source_channels,
            source_rate,
            target_rate,
        })
    }

    pub fn process_samples(&mut self, input: &[f32]) -> Vec<i16> {
        self.process_with_consumption(input).0
    }

    /// Return PCM and the number of complete source frames consumed.
    fn process_with_consumption(&mut self, input: &[f32]) -> (Vec<i16>, usize) {
        if input.is_empty() {
            return (Vec::new(), 0);
        }

        let channels = self.source_channels as usize;
        let frames = input.len() / channels;
        if frames == 0 {
            return (Vec::new(), 0);
        }

        if let Some(resampler) = self.resampler.as_mut() {
            let mut output = Vec::new();
            let mut offset = 0;
            while frames - offset >= CHUNK_SAMPLES {
                let block = &input[offset * channels..(offset + CHUNK_SAMPLES) * channels];
                let mono = mono_samples(block, channels).collect::<Vec<_>>();
                let mut resampled = resampler
                    .process(&[mono], None)
                    .unwrap_or_else(|_| vec![Vec::new()]);
                if let Some(channel) = resampled.first_mut() {
                    let expected_out = ((CHUNK_SAMPLES as f64)
                        * (self.target_rate as f64 / self.source_rate as f64))
                        .round() as usize;
                    if channel.len() < expected_out {
                        channel.resize(expected_out, 0.0);
                    } else if channel.len() > expected_out {
                        channel.truncate(expected_out);
                    }
                    output.extend(channel.iter().copied().map(pcm16));
                }
                offset += CHUNK_SAMPLES;
            }

            (output, offset)
        } else {
            (mono_samples(input, channels).map(pcm16).collect(), frames)
        }
    }
}

fn mono_samples(input: &[f32], channels: usize) -> impl Iterator<Item = f64> + '_ {
    input
        .chunks_exact(channels)
        .map(move |frame| f64::from(frame.iter().copied().sum::<f32>() / channels as f32))
}

fn pcm16(sample: f64) -> i16 {
    if sample <= -1.0 {
        i16::MIN
    } else if sample >= 1.0 {
        i16::MAX
    } else {
        (sample * f64::from(i16::MAX)) as i16
    }
}

/// Converts a single tagged microphone press without substituting samples for
/// the sinc filter's pending output.
#[cfg(any(windows, target_os = "macos"))]
pub(crate) struct TaggedAudioResampler {
    converter: AudioResampler,
    pending: Vec<f32>,
    source_frames: usize,
    emitted: usize,
}

#[cfg(any(windows, target_os = "macos"))]
impl TaggedAudioResampler {
    pub(crate) fn new(rate: u32, channels: u16) -> Option<Self> {
        if rate == 0 || channels == 0 {
            return None;
        }
        Some(Self {
            converter: AudioResampler::new(rate, channels, TARGET_SAMPLE_RATE).ok()?,
            pending: Vec::new(),
            source_frames: 0,
            emitted: 0,
        })
    }

    pub(crate) fn push(&mut self, input: &[f32]) -> Option<Vec<i16>> {
        self.pending.extend_from_slice(input);
        let channels = usize::from(self.converter.source_channels);
        let block_samples = CHUNK_SAMPLES * channels;
        let mut pcm = Vec::new();
        let mut blocks = self.pending.chunks_exact(block_samples);
        for block in blocks.by_ref() {
            let mono = mono_samples(block, channels);
            if let Some(resampler) = &mut self.converter.resampler {
                let output = resampler.process(&[mono.collect::<Vec<_>>()], None).ok()?;
                pcm.extend(output.first()?.iter().copied().map(pcm16));
            } else {
                pcm.extend(mono.map(pcm16));
            }
        }
        let consumed = self.pending.len() - blocks.remainder().len();
        self.pending.drain(..consumed);
        self.source_frames = self.source_frames.checked_add(consumed / channels)?;
        self.emitted = self.emitted.checked_add(pcm.len())?;
        Some(pcm)
    }

    pub(crate) fn finish(mut self) -> Option<Vec<i16>> {
        let channels = usize::from(self.converter.source_channels);
        if !self.pending.len().is_multiple_of(channels) {
            return None;
        }
        let frames = self
            .source_frames
            .checked_add(self.pending.len() / channels)? as u64;
        let rate = u64::from(self.converter.source_rate);
        // Round the duration once using only real source frames.
        let target = frames
            .checked_mul(u64::from(TARGET_SAMPLE_RATE))?
            .checked_add(rate / 2)?
            / rate;
        if target == 0 {
            return None;
        }
        let remaining = usize::try_from(target).ok()?.checked_sub(self.emitted)?;
        let mono = mono_samples(&self.pending, channels);
        let Some(resampler) = &mut self.converter.resampler else {
            return Some(mono.map(pcm16).collect());
        };
        let mut partial = (!self.pending.is_empty()).then(|| [mono.collect::<Vec<_>>()]);
        let mut pcm = Vec::with_capacity(remaining);
        while pcm.len() < remaining {
            // Padding is only input to the filter. Even a whole final block
            // can leave real signal waiting for filter lookahead.
            let output = resampler
                .process_partial(partial.take().as_ref().map(|block| &block[..]), None)
                .ok()?;
            let samples = output.first().filter(|samples| !samples.is_empty())?;
            pcm.extend(
                samples
                    .iter()
                    .take(remaining - pcm.len())
                    .copied()
                    .map(pcm16),
            );
        }
        Some(pcm)
    }
}

/// Output produced by a single drain iteration.
///
/// Separates pure computation from side-effectful channel dispatch,
/// enabling unit testing without mpsc channels or ring buffers.
pub(crate) struct DrainOutput {
    /// Resampled 24 kHz i16 samples. Always produced; the caller pushes
    /// these into the preroll ring buffer unconditionally.
    pub preroll_samples: Vec<i16>,
    /// Complete 24 kHz chunks (each exactly CHUNK_SAMPLES long).
    /// Only populated when `ptt_active` was true.
    pub chunks_24k: Vec<Vec<i16>>,
    /// Complete 16 kHz chunks (each exactly CHUNK_SAMPLES_16K long).
    /// Only populated when `ptt_active` was true.
    pub chunks_16k: Vec<Vec<i16>>,
}

/// Per-iteration drain pipeline state, extracted from the drain thread closure
/// for testability.
///
/// Owns the two resamplers and their carry-over / accumulation buffers.
/// The threading mechanics (SPSC consumer, park/unpark, stop flag) remain
/// in `AudioCapture::start()`.
pub(crate) struct DrainPipeline {
    resampler_24k: AudioResampler,
    resampler_16k: AudioResampler,
    leftover_24k: Vec<f32>,
    leftover_16k: Vec<f32>,
    acc_24k: Vec<i16>,
    acc_16k: Vec<i16>,
    channels: usize,
}

impl DrainPipeline {
    pub(crate) fn new(
        resampler_24k: AudioResampler,
        resampler_16k: AudioResampler,
        channels: usize,
    ) -> Self {
        Self {
            resampler_24k,
            resampler_16k,
            leftover_24k: Vec::new(),
            leftover_16k: Vec::new(),
            acc_24k: Vec::with_capacity(CHUNK_SAMPLES),
            acc_16k: Vec::with_capacity(CHUNK_SAMPLES_16K),
            channels,
        }
    }

    /// Process one batch of raw f32 samples through both resampler paths.
    ///
    /// This is the extracted drain-loop body. One call = one drain iteration.
    /// Returns the outputs that the caller dispatches to ring buffers and
    /// mpsc channels.
    ///
    /// # Note
    /// Resampler state advances on each call; do not replay the same input.
    pub(crate) fn process_raw(&mut self, raw: &[f32], ptt_active: bool) -> DrainOutput {
        let mut output = DrainOutput {
            preroll_samples: Vec::new(),
            chunks_24k: Vec::new(),
            chunks_16k: Vec::new(),
        };

        // --- 24 kHz path ---
        self.leftover_24k.extend_from_slice(raw);
        let (resampled, consumed_frames_24k) = self
            .resampler_24k
            .process_with_consumption(&self.leftover_24k);
        self.leftover_24k
            .drain(..consumed_frames_24k * self.channels);

        // Preroll always receives resampled output (move, not clone).
        output.preroll_samples = resampled;

        if ptt_active {
            for &sample in &output.preroll_samples {
                self.acc_24k.push(sample);
                if self.acc_24k.len() >= CHUNK_SAMPLES {
                    let chunk =
                        std::mem::replace(&mut self.acc_24k, Vec::with_capacity(CHUNK_SAMPLES));
                    output.chunks_24k.push(chunk);
                }
            }
        } else if !self.acc_24k.is_empty() {
            self.acc_24k.clear();
        }

        // --- 16 kHz path ---
        self.leftover_16k.extend_from_slice(raw);
        let (resampled_16k, consumed_frames_16k) = self
            .resampler_16k
            .process_with_consumption(&self.leftover_16k);
        self.leftover_16k
            .drain(..consumed_frames_16k * self.channels);

        if ptt_active {
            for &sample in &resampled_16k {
                self.acc_16k.push(sample);
                if self.acc_16k.len() >= CHUNK_SAMPLES_16K {
                    let chunk =
                        std::mem::replace(&mut self.acc_16k, Vec::with_capacity(CHUNK_SAMPLES_16K));
                    output.chunks_16k.push(chunk);
                }
            }
        } else if !self.acc_16k.is_empty() {
            self.acc_16k.clear();
        }

        output
    }

    /// Read-only snapshot of the 24 kHz accumulator for flush-flag sync.
    pub(crate) fn acc_24k_snapshot(&self) -> &[i16] {
        &self.acc_24k
    }

    /// Read-only snapshot of the 16 kHz accumulator for flush-flag sync.
    pub(crate) fn acc_16k_snapshot(&self) -> &[i16] {
        &self.acc_16k
    }

    fn clear_retired_audio(&mut self) {
        self.leftover_24k.clear();
        self.leftover_16k.clear();
        self.acc_24k.clear();
        self.acc_16k.clear();
        if let Some(resampler) = &mut self.resampler_24k.resampler {
            resampler.reset();
        }
        if let Some(resampler) = &mut self.resampler_16k.resampler {
            resampler.reset();
        }
    }

    /// Test-only: inspect leftover carry-over buffer sizes.
    #[cfg(test)]
    pub(crate) fn leftover_lens(&self) -> (usize, usize) {
        (self.leftover_24k.len(), self.leftover_16k.len())
    }

    /// Test-only: inspect accumulator buffer sizes.
    #[cfg(test)]
    pub(crate) fn acc_lens(&self) -> (usize, usize) {
        (self.acc_24k.len(), self.acc_16k.len())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleFormatTag {
    F32,
    I16,
    I32,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfigRangeSpec {
    pub min_rate: u32,
    pub max_rate: u32,
    pub channels: u16,
    pub format: SampleFormatTag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfigSelection {
    pub range_index: usize,
    pub sample_rate: u32,
    pub channels: u16,
    pub format: SampleFormatTag,
    pub needs_resampling: bool,
}

fn format_rank(format: SampleFormatTag) -> u8 {
    match format {
        SampleFormatTag::F32 => 3,
        SampleFormatTag::I16 => 2,
        SampleFormatTag::I32 => 1,
        SampleFormatTag::Other => 0,
    }
}

fn channel_rank(channels: u16) -> u8 {
    match channels {
        1 => 2,
        2 => 1,
        _ => 0,
    }
}

/// Pick the best configuration range using a three-tier fallback chain.
///
/// Tier 1: Target sample rate, mono, f32
/// Tier 2: Target sample rate, any channels, prefer f32
/// Tier 3: Highest max sample rate, prefer f32
pub fn pick_best_config(ranges: &[ConfigRangeSpec]) -> Result<ConfigSelection, RuntimeError> {
    if ranges.is_empty() {
        return Err(
            AudioError::Config("no supported input configurations found".to_string()).into(),
        );
    }

    let contains_target = |spec: &ConfigRangeSpec| {
        spec.min_rate <= TARGET_SAMPLE_RATE && TARGET_SAMPLE_RATE <= spec.max_rate
    };

    let tier1 = ranges
        .iter()
        .enumerate()
        .filter(|(_, spec)| {
            contains_target(spec) && spec.channels == 1 && spec.format == SampleFormatTag::F32
        })
        .max_by_key(|(idx, spec)| (spec.max_rate, *idx));

    if let Some((range_index, spec)) = tier1 {
        return Ok(ConfigSelection {
            range_index,
            sample_rate: TARGET_SAMPLE_RATE,
            channels: spec.channels,
            format: spec.format,
            needs_resampling: false,
        });
    }

    let tier2 = ranges
        .iter()
        .enumerate()
        .filter(|(_, spec)| contains_target(spec))
        .max_by_key(|(idx, spec)| {
            (
                format_rank(spec.format),
                channel_rank(spec.channels),
                spec.max_rate,
                *idx,
            )
        });

    if let Some((range_index, spec)) = tier2 {
        return Ok(ConfigSelection {
            range_index,
            sample_rate: TARGET_SAMPLE_RATE,
            channels: spec.channels,
            format: spec.format,
            needs_resampling: false,
        });
    }

    let tier3 = ranges.iter().enumerate().max_by_key(|(idx, spec)| {
        (
            spec.max_rate,
            format_rank(spec.format),
            channel_rank(spec.channels),
            *idx,
        )
    });

    let (range_index, spec) = tier3
        .ok_or_else(|| AudioError::Config("no supported input configurations found".to_string()))?;

    Ok(ConfigSelection {
        range_index,
        sample_rate: spec.max_rate,
        channels: spec.channels,
        format: spec.format,
        needs_resampling: spec.max_rate != TARGET_SAMPLE_RATE,
    })
}

fn sample_format_tag(format: cpal::SampleFormat) -> SampleFormatTag {
    match format {
        cpal::SampleFormat::F32 => SampleFormatTag::F32,
        cpal::SampleFormat::I16 => SampleFormatTag::I16,
        cpal::SampleFormat::I32 => SampleFormatTag::I32,
        _ => SampleFormatTag::Other,
    }
}

/// Convert CPAL device ranges into a negotiated stream config.
pub fn select_device_config(
    device: &cpal::Device,
) -> Result<(cpal::SupportedStreamConfig, bool), RuntimeError> {
    let ranges: Vec<cpal::SupportedStreamConfigRange> = device
        .supported_input_configs()
        .map_err(|error| AudioError::Hardware(error.to_string()))?
        .collect();

    let specs: Vec<ConfigRangeSpec> = ranges
        .iter()
        .map(|range| ConfigRangeSpec {
            min_rate: range.min_sample_rate(),
            max_rate: range.max_sample_rate(),
            channels: range.channels(),
            format: sample_format_tag(range.sample_format()),
        })
        .collect();

    let selection = pick_best_config(&specs)?;
    let range = ranges.get(selection.range_index).ok_or_else(|| {
        AudioError::Config("selected configuration index out of bounds".to_string())
    })?;
    let config = (*range)
        .try_with_sample_rate(selection.sample_rate)
        .ok_or_else(|| {
            AudioError::Config("selected sample rate not supported by device".to_string())
        })?;

    Ok((config, selection.needs_resampling))
}

/// Audio capture status for frontend display
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioCaptureStatus {
    pub is_running: bool,
    pub is_ptt_active: bool,
    pub device_name: Option<String>,
}

// A measured RMS is finite, so these bits cannot represent a reading.
const UNMEASURED_RMS: u32 = u32::MAX;

struct ActiveCaptureStream {
    stream: Box<dyn NativeStream>,
    rms_level: Arc<AtomicU32>,
    direct_stream: Option<direct_input::Producer>,
    #[cfg(any(windows, target_os = "macos"))]
    voice_preflight: bool,
    #[cfg(target_os = "macos")]
    owned: Option<OwnedCapture>,
}

#[cfg(any(windows, target_os = "macos"))]
pub(crate) struct VoiceCapturePreparation {
    capture: Arc<AudioCapture>,
    producer: Option<u64>,
}

#[cfg(any(windows, target_os = "macos"))]
impl VoiceCapturePreparation {
    pub(crate) fn commit(mut self) {
        if let Some(producer) = self.producer.take() {
            self.capture.adopt_voice_capture(producer);
        }
    }
}

#[cfg(any(windows, target_os = "macos"))]
impl Drop for VoiceCapturePreparation {
    fn drop(&mut self) {
        let Some(producer) = self.producer else {
            return;
        };
        let _operation = self.capture.operation.lock();
        let mut stream = self.capture.stream.lock();
        let Some(prepared) = stream.as_mut().filter(|stream| {
            stream.voice_preflight
                && stream
                    .direct_stream
                    .as_ref()
                    .is_some_and(|p| p.id == producer)
        }) else {
            return;
        };
        if self.capture.is_active() {
            prepared.voice_preflight = false;
        } else if !self.capture.stop_stream_locked(stream) {
            log::error!("[audio] voice preflight capture cleanup failed");
        }
    }
}

#[cfg(target_os = "macos")]
#[derive(Clone)]
struct OwnedCapture {
    launch: crate::supervisor::RioLaunchRetirement,
    active: Arc<AtomicBool>,
    startup_error: Arc<Mutex<Option<cpal::StreamError>>>,
}

impl ActiveCaptureStream {
    fn measured_rms(&self) -> Option<f32> {
        let bits = self.rms_level.load(Ordering::Relaxed);
        (bits != UNMEASURED_RMS).then(|| f32::from_bits(bits))
    }
}

pub struct AudioCapture {
    operation: Mutex<()>,
    direct_input: Mutex<Option<DirectInput>>,
    #[cfg(test)]
    tagged_producer: Mutex<Option<Arc<TaggedProducer>>>,
    admission: Option<AudioAdmission>,
    #[cfg(windows)]
    claim: Mutex<Option<super::AudioClaim>>,
    #[cfg(windows)]
    configured_input: Option<kiki_desktop_contracts::settings::AudioDeviceSelection>,
    stream: Mutex<Option<ActiveCaptureStream>>,
    ring_buffer: Arc<Mutex<HeapRb<i16>>>,
    ptt_active: Arc<AtomicBool>,
    chunk_tx: mpsc::Sender<Vec<i16>>,
    chunk_rx: Mutex<Option<mpsc::Receiver<Vec<i16>>>>,
    chunk_accumulator: Arc<Mutex<Vec<i16>>>,
    current_device: Mutex<Option<String>>,
    error_flag: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
    /// Per-sample overflow at the CPAL callback → lock-free SPSC ring boundary.
    ///
    /// Incremented once per sample that `try_push` rejects.  A single buffer
    /// underrun at 48 kHz stereo can therefore show as hundreds of increments.
    /// Diagnostic only -- not surfaced in `SessionMetrics`.
    dropped_spsc_samples: Arc<AtomicU32>,
    /// Chunks lost at the drain thread `try_send` → speech actor mpsc boundary.
    ///
    /// Feeds `SessionMetrics.dropped_capture_chunks` via the PTT event loop.
    dropped_drain_chunks: Arc<AtomicU32>,
    /// Sender for 16 kHz audio chunks (direct device→16kHz path for Vosk).
    chunk_tx_16k: mpsc::Sender<Vec<i16>>,
    /// Receiver for 16 kHz audio chunks (taken by the PTT event loop).
    #[allow(dead_code)]
    chunk_rx_16k: Mutex<Option<mpsc::Receiver<Vec<i16>>>>,
    /// Accumulator for building 16 kHz chunks from resampled output.
    chunk_accumulator_16k: Arc<Mutex<Vec<i16>>>,
    /// Chunks lost at the drain thread 16 kHz `try_send` boundary.
    dropped_drain_chunks_16k: Arc<AtomicU32>,
    /// Set by `on_ptt_release()`, cleared by drain thread after flushing accumulators.
    flush_accumulators: Arc<AtomicBool>,
    drain_stop: Arc<AtomicBool>,
    drain_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    drain_join_failed: AtomicBool,
    stream_release_failed: AtomicBool,
}

#[derive(Clone)]
struct DirectInput {
    epochs: Arc<direct_input::Epochs>,
    sender: mpsc::Sender<direct_input::Packet>,
    capture_cutoff: Arc<CaptureCutoff>,
}

#[derive(Default)]
struct CaptureCutoff {
    generation: AtomicU64,
    pending: Mutex<Option<oneshot::Sender<()>>>,
}

impl CaptureCutoff {
    #[cfg(any(windows, target_os = "macos"))]
    fn request(&self) -> oneshot::Receiver<()> {
        let (done, receiver) = oneshot::channel();
        let mut pending = self.pending.lock();
        *pending = Some(done);
        self.generation.fetch_add(1, Ordering::Release);
        receiver
    }

    fn accept(&self, current: &mut u64, reset: impl FnOnce()) {
        if self.generation.load(Ordering::Acquire) == *current {
            return;
        }
        let mut pending = self.pending.lock();
        *current = self.generation.load(Ordering::Acquire);
        reset();
        if let Some(done) = pending.take() {
            let _ = done.send(());
        }
    }
}

struct RawSample {
    generation: u64,
    value: f32,
}

fn collect_current_raw(
    consumer: &mut impl Consumer<Item = RawSample>,
    generation: u64,
    output: &mut Vec<f32>,
) {
    output.clear();
    while let Some(sample) = consumer.try_pop() {
        if sample.generation == generation {
            output.push(sample.value);
        }
    }
}

#[cfg(test)]
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TaggedBatch {
    Boundary(u64),
    Samples(u64, u64, Vec<f32>),
    Finished(u64, bool, u64),
}

#[cfg(test)]
pub(crate) struct TaggedProducer {
    sender: mpsc::Sender<TaggedBatch>,
    desired: std::sync::atomic::AtomicU64,
    state: Mutex<(u64, u64, bool)>,
    invalid_epochs: [std::sync::atomic::AtomicU64; 64],
}

#[cfg(test)]
pub(crate) struct TaggedDrain {
    epoch: u64,
    next: u64,
    active: bool,
    valid: bool,
    pipeline: DrainPipeline,
    samples: Vec<i16>,
    total_samples: usize,
}

#[cfg(test)]
impl TaggedDrain {
    pub(crate) fn take_ready(&mut self) -> Vec<i16> {
        std::mem::take(&mut self.samples)
    }
    pub(crate) fn new(epoch: u64, rate: u32, channels: u16) -> Self {
        Self {
            epoch,
            next: 0,
            active: false,
            valid: true,
            pipeline: DrainPipeline::new(
                AudioResampler::new(rate, channels, 24_000).unwrap(),
                AudioResampler::new(rate, channels, 16_000).unwrap(),
                channels as usize,
            ),
            samples: Vec::new(),
            total_samples: 0,
        }
    }
    pub(crate) fn push(&mut self, batch: TaggedBatch) -> Option<Vec<i16>> {
        if !self.active {
            let epoch = match &batch {
                TaggedBatch::Boundary(epoch)
                | TaggedBatch::Samples(epoch, _, _)
                | TaggedBatch::Finished(epoch, _, _) => *epoch,
            };
            if epoch != self.epoch {
                return None;
            }
        }
        match batch {
            TaggedBatch::Boundary(epoch) if epoch == self.epoch && !self.active => {
                self.active = true
            }
            TaggedBatch::Samples(epoch, sequence, raw)
                if self.active && epoch == self.epoch && sequence == self.next && self.valid =>
            {
                self.next += 1;
                let output = self.pipeline.process_raw(&raw, true);
                for chunk in output.chunks_24k {
                    self.total_samples = self.total_samples.saturating_add(chunk.len());
                    self.samples.extend(chunk);
                }
                if self.total_samples > 480_000 {
                    self.valid = false;
                    self.samples.clear();
                }
            }
            TaggedBatch::Finished(epoch, valid, total) if self.active && epoch == self.epoch => {
                self.active = false;
                if !valid
                    || !self.valid
                    || self.next != total
                    || !self.pipeline.leftover_24k.is_empty()
                {
                    self.valid = false;
                    return None;
                }
                self.samples
                    .extend_from_slice(self.pipeline.acc_24k_snapshot());
                if self
                    .total_samples
                    .saturating_add(self.pipeline.acc_24k_snapshot().len())
                    > 480_000
                {
                    self.valid = false;
                    return None;
                }
                return Some(std::mem::take(&mut self.samples));
            }
            _ => self.valid = false,
        }
        None
    }
}

#[cfg(test)]
impl TaggedProducer {
    pub(crate) fn invalid(&self, epoch: u64) -> bool {
        epoch != 0 && self.invalid_epochs[epoch as usize % 64].load(Ordering::Acquire) >= epoch
    }
    fn invalidate(&self, epoch: u64) {
        if epoch != 0 {
            self.invalid_epochs[epoch as usize % 64].fetch_max(epoch, Ordering::AcqRel);
        }
    }
    pub(crate) fn new(capacity: usize) -> (Self, mpsc::Receiver<TaggedBatch>) {
        let (sender, receiver) = mpsc::channel(capacity);
        (
            Self {
                sender,
                desired: std::sync::atomic::AtomicU64::new(0),
                state: Mutex::new((0, 0, false)),
                invalid_epochs: std::array::from_fn(|_| std::sync::atomic::AtomicU64::new(0)),
            },
            receiver,
        )
    }
    pub(crate) fn set_epoch(&self, epoch: u64) {
        self.desired.store(epoch, Ordering::Release);
    }
    pub(crate) fn valid(&self, epoch: u64) -> bool {
        let state = self.state.lock();
        state.0 == epoch && !state.2
    }
    pub(crate) fn callback(&self, data: &[f32]) {
        let before = self.desired.load(Ordering::Acquire);
        let mut state = self.state.lock();
        if data.len() > 12_000 {
            *state = (before, 0, true);
            self.invalidate(before);
            return;
        }
        let samples = data.to_vec();
        let after = self.desired.load(Ordering::Acquire);
        if before != after {
            state.2 = true;
            self.invalidate(before);
            return;
        }
        if state.0 != after {
            if state.0 != 0
                && self
                    .sender
                    .try_send(TaggedBatch::Finished(state.0, !state.2, state.1))
                    .is_err()
            {
                state.2 = true;
                self.invalidate(state.0);
            }
            *state = (after, 0, false);
            if self.sender.try_send(TaggedBatch::Boundary(after)).is_err() {
                state.2 = true;
                self.invalidate(after);
            }
            if self.desired.load(Ordering::Acquire) != after {
                state.2 = true;
                self.invalidate(after);
            }
            return;
        }
        if after != 0 && !state.2 {
            if self
                .sender
                .try_send(TaggedBatch::Samples(after, state.1, samples))
                .is_err()
            {
                state.2 = true;
                self.invalidate(after);
            }
            state.1 += 1;
        }
        if self.desired.load(Ordering::Acquire) != after {
            state.2 = true;
            self.invalidate(after);
        }
    }
}

#[cfg(test)]
mod tagged_producer_tests {
    use super::*;

    #[test]
    fn boundary_ack_precedes_new_epoch_samples() {
        let (producer, mut receiver) = TaggedProducer::new(8);
        producer.callback(&[0.1]);
        producer.set_epoch(7);
        producer.callback(&[0.2]);
        producer.callback(&[0.3]);
        assert_eq!(receiver.try_recv().unwrap(), TaggedBatch::Boundary(7));
        assert_eq!(
            receiver.try_recv().unwrap(),
            TaggedBatch::Samples(7, 0, vec![0.3])
        );
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn queue_overflow_invalidates_whole_epoch() {
        let (producer, _receiver) = TaggedProducer::new(1);
        producer.set_epoch(7);
        producer.callback(&[0.2]);
        producer.callback(&[0.3]);
        assert!(!producer.valid(7));
    }

    #[test]
    fn overflow_is_visible_before_release_boundary() {
        let (producer, _receiver) = TaggedProducer::new(1);
        producer.set_epoch(7);
        producer.callback(&[0.0]);
        producer.callback(&[0.5]);
        assert!(producer.invalid(7));
        assert!(!producer.invalid(8));
    }

    #[test]
    fn oversized_callback_invalidates_epoch_without_emitting_samples() {
        let (producer, mut receiver) = TaggedProducer::new(4);
        producer.set_epoch(7);
        producer.callback(&[0.0]);
        producer.callback(&vec![0.0; 12_001]);
        assert!(!producer.valid(7));
        assert_eq!(receiver.try_recv().unwrap(), TaggedBatch::Boundary(7));
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn release_ack_follows_all_epoch_samples() {
        let (producer, mut receiver) = TaggedProducer::new(8);
        producer.set_epoch(7);
        producer.callback(&[0.0]);
        producer.callback(&[0.4]);
        producer.set_epoch(0);
        producer.callback(&[0.5]);
        assert_eq!(receiver.try_recv().unwrap(), TaggedBatch::Boundary(7));
        assert_eq!(
            receiver.try_recv().unwrap(),
            TaggedBatch::Samples(7, 0, vec![0.4])
        );
        assert_eq!(
            receiver.try_recv().unwrap(),
            TaggedBatch::Finished(7, true, 1)
        );
        assert_eq!(receiver.try_recv().unwrap(), TaggedBatch::Boundary(0));
    }

    #[test]
    fn drain_requires_boundary_contiguous_samples_and_valid_finish() {
        let mut drain = TaggedDrain::new(7, 24_000, 1);
        assert!(drain.push(TaggedBatch::Boundary(7)).is_none());
        assert!(drain
            .push(TaggedBatch::Samples(7, 0, vec![0.5; CHUNK_SAMPLES]))
            .is_none());
        let pcm = drain.push(TaggedBatch::Finished(7, true, 1)).unwrap();
        assert_eq!(pcm.len(), CHUNK_SAMPLES);
        assert!(pcm.iter().all(|sample| *sample > 0));
    }

    #[test]
    fn drain_rejects_sequence_gaps_and_unfinished_raw_frames() {
        let mut gap = TaggedDrain::new(7, 24_000, 1);
        gap.push(TaggedBatch::Boundary(7));
        gap.push(TaggedBatch::Samples(7, 1, vec![0.5; CHUNK_SAMPLES]));
        assert!(gap.push(TaggedBatch::Finished(7, true, 1)).is_none());

        let mut tail = TaggedDrain::new(8, 24_000, 2);
        tail.push(TaggedBatch::Boundary(8));
        tail.push(TaggedBatch::Samples(8, 0, vec![0.5; CHUNK_SAMPLES * 2 + 1]));
        assert!(tail.push(TaggedBatch::Finished(8, true, 1)).is_none());
    }

    #[test]
    fn drain_finishes_complete_native_frames_beyond_chunk_boundary() {
        let mut drain = TaggedDrain::new(8, 24_000, 1);
        drain.push(TaggedBatch::Boundary(8));
        drain.push(TaggedBatch::Samples(8, 0, vec![0.5; CHUNK_SAMPLES + 1]));
        let pcm = drain.push(TaggedBatch::Finished(8, true, 1)).unwrap();
        assert_eq!(pcm, vec![pcm16(0.5); CHUNK_SAMPLES + 1]);
    }

    #[test]
    fn drain_rejects_missing_final_batch() {
        let mut drain = TaggedDrain::new(7, 24_000, 1);
        drain.push(TaggedBatch::Boundary(7));
        drain.push(TaggedBatch::Samples(7, 0, vec![0.5; CHUNK_SAMPLES]));
        assert!(drain.push(TaggedBatch::Finished(7, true, 2)).is_none());
    }

    #[test]
    fn direct_drain_exposes_contiguous_frames_before_release() {
        let mut drain = TaggedDrain::new(7, 24_000, 1);
        drain.push(TaggedBatch::Boundary(7));
        drain.push(TaggedBatch::Samples(7, 0, vec![0.5; CHUNK_SAMPLES]));
        assert_eq!(drain.take_ready().len(), CHUNK_SAMPLES);
        assert!(drain
            .push(TaggedBatch::Finished(7, true, 1))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn new_epoch_excludes_queued_old_samples() {
        let (producer, mut receiver) = TaggedProducer::new(8);
        producer.set_epoch(1);
        producer.callback(&[0.0]);
        producer.callback(&vec![0.1; CHUNK_SAMPLES]);
        producer.set_epoch(2);
        producer.callback(&[0.0]);
        producer.callback(&vec![0.8; CHUNK_SAMPLES]);
        producer.set_epoch(0);
        producer.callback(&[0.0]);
        let mut drain = TaggedDrain::new(2, 24_000, 1);
        let mut result = None;
        while let Ok(batch) = receiver.try_recv() {
            match &batch {
                TaggedBatch::Boundary(2)
                | TaggedBatch::Samples(2, _, _)
                | TaggedBatch::Finished(2, _, _) => result = drain.push(batch).or(result),
                _ => {}
            }
        }
        let samples = result.unwrap();
        assert_eq!(samples.len(), CHUNK_SAMPLES);
        assert!(samples.iter().all(|sample| *sample > 20_000));
    }

    #[test]
    fn tagged_drain_converts_stereo_48khz_to_24khz() {
        let mut drain = TaggedDrain::new(7, 48_000, 2);
        drain.push(TaggedBatch::Boundary(7));
        drain.push(TaggedBatch::Samples(7, 0, vec![0.5; 1_920]));
        let samples = drain.push(TaggedBatch::Finished(7, true, 1)).unwrap();
        assert_eq!(samples.len(), 480);
    }
}

#[allow(clippy::new_without_default)]
impl AudioCapture {
    /// Install before the native stream is acquired. The receiver is owned by
    /// the direct input owner; callback and drain never wait on it.
    #[cfg(any(windows, target_os = "macos", test))]
    pub(crate) fn install_direct_input(
        &self,
    ) -> Option<(
        Arc<direct_input::Epochs>,
        mpsc::Receiver<direct_input::Packet>,
    )> {
        let _operation = self.operation.lock();
        if self.stream.lock().is_some() || self.direct_input.lock().is_some() {
            return None;
        }
        let (sender, receiver) = mpsc::channel(128);
        let epochs = Arc::new(direct_input::Epochs::default());
        *self.direct_input.lock() = Some(DirectInput {
            epochs: epochs.clone(),
            sender,
            capture_cutoff: Arc::new(CaptureCutoff::default()),
        });
        Some((epochs, receiver))
    }

    /// Request a selected local capture cutoff after lowering PTT. The drain
    /// resolves it only after older sends finish and the generation switches.
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn request_local_cutoff(&self) -> Option<oneshot::Receiver<()>> {
        let direct = self.direct_input.lock();
        if self.stream.lock().is_none() {
            return None;
        }
        let result = direct.as_ref()?.capture_cutoff.request();
        if let Some(drain) = self.drain_thread.lock().as_ref() {
            drain.thread().unpark();
        }
        Some(result)
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn offer_tagged_local_audio(&self, samples: &[i16]) -> bool {
        samples
            .chunks(CHUNK_SAMPLES_16K)
            .all(|chunk| self.chunk_tx_16k.try_send(chunk.to_vec()).is_ok())
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn local_audio_queue_is_empty(&self) -> bool {
        self.chunk_tx_16k.capacity() == self.chunk_tx_16k.max_capacity()
    }

    #[cfg(all(test, windows))]
    pub(crate) fn inject_tagged_pcm_for_test(&self, epoch: u64, sample: f32) {
        self.direct_input
            .lock()
            .as_ref()
            .expect("selected capture")
            .sender
            .try_send(direct_input::Packet::Samples {
                epoch,
                sequence: 1,
                count: direct_input::PACKET_SAMPLES,
                samples: [sample; direct_input::PACKET_SAMPLES],
            })
            .expect("test late PCM");
    }

    #[cfg(test)]
    pub(crate) fn install_tagged_producer(&self, producer: Arc<TaggedProducer>) -> bool {
        let _operation = self.operation.lock();
        if self.stream.lock().is_some() {
            return false;
        }
        *self.tagged_producer.lock() = Some(producer);
        true
    }

    pub fn new() -> Self {
        let (chunk_tx, chunk_rx) = mpsc::channel(100);
        let (chunk_tx_16k, chunk_rx_16k) = mpsc::channel(100);
        Self {
            operation: Mutex::new(()),
            direct_input: Mutex::new(None),
            #[cfg(test)]
            tagged_producer: Mutex::new(None),
            admission: None,
            #[cfg(windows)]
            claim: Mutex::new(None),
            #[cfg(windows)]
            configured_input: None,
            stream: Mutex::new(None),
            ring_buffer: Arc::new(Mutex::new(HeapRb::new(PREROLL_SAMPLES))),
            ptt_active: Arc::new(AtomicBool::new(false)),
            chunk_tx,
            chunk_rx: Mutex::new(Some(chunk_rx)),
            chunk_accumulator: Arc::new(Mutex::new(Vec::with_capacity(CHUNK_SAMPLES))),
            current_device: Mutex::new(None),
            error_flag: Arc::new(AtomicBool::new(false)),
            last_error: Arc::new(Mutex::new(None)),
            dropped_spsc_samples: Arc::new(AtomicU32::new(0)),
            dropped_drain_chunks: Arc::new(AtomicU32::new(0)),
            chunk_tx_16k,
            chunk_rx_16k: Mutex::new(Some(chunk_rx_16k)),
            chunk_accumulator_16k: Arc::new(Mutex::new(Vec::with_capacity(CHUNK_SAMPLES_16K))),
            dropped_drain_chunks_16k: Arc::new(AtomicU32::new(0)),
            flush_accumulators: Arc::new(AtomicBool::new(false)),
            drain_stop: Arc::new(AtomicBool::new(false)),
            drain_thread: Mutex::new(None),
            drain_join_failed: AtomicBool::new(false),
            stream_release_failed: AtomicBool::new(false),
        }
    }

    pub(crate) fn with_admission(admission: AudioAdmission) -> Self {
        let mut capture = Self::new();
        capture.admission = Some(admission);
        capture
    }

    #[cfg(windows)]
    pub(crate) fn with_configured_input(
        mut self,
        selection: Option<kiki_desktop_contracts::settings::AudioDeviceSelection>,
    ) -> Self {
        self.configured_input = selection;
        self
    }

    fn check_admission(&self) -> Result<(), RuntimeError> {
        if self
            .admission
            .as_ref()
            .is_some_and(|admission| !admission.allows_work())
        {
            return Err(AudioError::Hardware("capture admission closed".into()).into());
        }
        Ok(())
    }

    pub fn start(&self, device_name: Option<String>) -> Result<(), RuntimeError> {
        let _operation = self.operation.lock();
        self.start_locked(device_name)
    }

    fn start_locked(&self, device_name: Option<String>) -> Result<(), RuntimeError> {
        #[cfg(windows)]
        if let Some(owner) = self
            .admission
            .as_ref()
            .and_then(AudioAdmission::integration_audio)
        {
            let override_name =
                device_name.map(kiki_desktop_contracts::settings::AudioDeviceSelection::LegacyName);
            let selection = self.configured_input.as_ref().or(override_name.as_ref());
            return self.start_integration_locked(owner, selection);
        }
        self.restart_locked(|| {
            self.start_device(
                device_name,
                #[cfg(target_os = "macos")]
                None,
            )
        })
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn prepare_voice_capture(
        self: &Arc<Self>,
    ) -> Result<(u64, Option<VoiceCapturePreparation>), RuntimeError> {
        self.prepare_voice_capture_with(|| self.start_locked(None))
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn prepare_voice_capture_with(
        self: &Arc<Self>,
        open: impl FnOnce() -> Result<(), RuntimeError>,
    ) -> Result<(u64, Option<VoiceCapturePreparation>), RuntimeError> {
        let _operation = self.operation.lock();
        self.check_admission()?;
        let opened = !self.is_running();
        #[cfg(windows)]
        let opened = opened
            || (!self.is_active()
                && self.stream.lock().as_ref().is_some_and(|stream| {
                    !stream.voice_preflight
                        && stream
                            .direct_stream
                            .as_ref()
                            .is_some_and(|producer| !producer.is_current())
                }));
        if opened {
            // The exact Windows device path replaces only this retired input
            // under the same capture operation lock; a failed open is retryable.
            open()?;
        }
        let producer = {
            let mut stream = self.stream.lock();
            stream.as_mut().and_then(|stream| {
                let producer = stream.direct_stream.as_ref()?.id;
                if stream.voice_preflight {
                    return None;
                }
                if opened {
                    stream.voice_preflight = !self.is_active();
                }
                Some(producer)
            })
        };
        let Some(producer) = producer else {
            if opened {
                self.stop_locked();
            }
            return Err(AudioError::Hardware("local voice capture is unavailable".into()).into());
        };
        let owned = opened.then(|| VoiceCapturePreparation {
            capture: self.clone(),
            producer: Some(producer),
        });
        Ok((producer, owned))
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn adopt_voice_capture(&self, producer: u64) {
        if let Some(stream) = self.stream.lock().as_mut().filter(|stream| {
            stream
                .direct_stream
                .as_ref()
                .is_some_and(|p| p.id == producer)
        }) {
            stream.voice_preflight = false;
        }
    }

    /// Commit the selected producer's TX4 lease before enabling a new callback.
    /// The lease callback must be synchronous and must not reenter capture or
    /// initiate launch retirement.
    #[cfg(target_os = "macos")]
    pub(crate) fn start_for_owned_rio(
        &self,
        launch: &crate::supervisor::RioLaunchRetirement,
        publish: impl FnOnce(u64) -> bool,
    ) -> Result<bool, RuntimeError> {
        self.start_owned_capture_with(launch, publish, || self.start_device(None, Some(launch)))
    }

    #[cfg(target_os = "macos")]
    fn start_owned_capture_with(
        &self,
        launch: &crate::supervisor::RioLaunchRetirement,
        publish: impl FnOnce(u64) -> bool,
        acquire: impl FnOnce() -> Result<(), RuntimeError>,
    ) -> Result<bool, RuntimeError> {
        let _operation = self.operation.lock();
        if let Err(error) = self.with_owned_rio_admission(launch, || ()) {
            self.reap_retired_owned_capture_locked();
            return Err(error);
        }
        let acquired = !self.is_running();
        if acquired {
            if !self.stop_locked() {
                return Err(AudioError::Hardware("capture cleanup failed".into()).into());
            }
            acquire()?;
        }
        let published = self.publish_owned_capture_locked(launch, publish);
        if !matches!(published, Ok(true)) {
            if acquired {
                // The operation lock still owns the exact stream acquired above.
                self.stop_locked();
            } else {
                self.reap_retired_owned_capture_locked();
            }
        }
        published
    }

    #[cfg(target_os = "macos")]
    fn reap_retired_owned_capture_locked(&self) {
        let retired = self
            .stream
            .lock()
            .as_ref()
            .and_then(|stream| stream.owned.as_ref())
            .is_some_and(|owned| owned.launch.while_active(|| Ok(())).is_err());
        if retired {
            self.stop_locked();
        }
    }

    #[cfg(target_os = "macos")]
    fn publish_owned_capture_locked(
        &self,
        launch: &crate::supervisor::RioLaunchRetirement,
        publish: impl FnOnce(u64) -> bool,
    ) -> Result<bool, RuntimeError> {
        let (producer, owned) = {
            let stream = self.stream.lock();
            let Some(stream) = stream.as_ref() else {
                return Ok(false);
            };
            let Some(producer) = stream.direct_stream.as_ref() else {
                return Ok(false);
            };
            (producer.id, stream.owned.clone())
        };
        let startup_error = owned.as_ref().map(|owned| owned.startup_error.lock());
        if let Some(error) = startup_error.as_deref().and_then(Option::as_ref) {
            return Err(AudioError::Hardware(error.to_string()).into());
        }
        if self
            .direct_input
            .lock()
            .as_ref()
            .and_then(|input| input.epochs.current_producer())
            != Some(producer)
        {
            return Ok(false);
        }
        let published = self.with_owned_rio_admission(launch, || {
            let published = publish(producer);
            if published {
                if let Some(owned) = &owned {
                    owned.active.store(true, Ordering::Release);
                }
            }
            published
        })?;
        if published {
            self.adopt_voice_capture(producer);
        }
        Ok(published)
    }

    #[cfg(target_os = "macos")]
    fn with_owned_rio_admission<T>(
        &self,
        launch: &crate::supervisor::RioLaunchRetirement,
        effect: impl FnOnce() -> T,
    ) -> Result<T, RuntimeError> {
        let publish = || launch.while_active(|| Ok(effect()));
        let result = match &self.admission {
            Some(AudioAdmission::Desktop(owner)) => owner.publish(publish),
            None => Some(publish()),
            Some(AudioAdmission::Headless(_)) => None,
        };
        result
            .ok_or_else(|| AudioError::Hardware("capture admission closed".into()))?
            .map_err(|error| AudioError::Hardware(error.to_string()).into())
    }

    #[cfg(windows)]
    fn start_integration_locked(
        &self,
        owner: &super::IntegrationAudio,
        selection: Option<&kiki_desktop_contracts::settings::AudioDeviceSelection>,
    ) -> Result<(), RuntimeError> {
        self.check_admission()?;
        let incumbent = self.claim.lock().as_ref().map(super::AudioClaim::id);
        let selected =
            owner.reserve_selected_flight(super::AudioDirection::Input, selection, incumbent)?;
        if !self.stop_locked() {
            selected.claim.finish(true);
            return Err(AudioError::Hardware("capture cleanup failed".into()).into());
        }

        match self.start_on_device(&selected.device) {
            Ok(()) => {
                *self.claim.lock() = Some(selected.claim);
                Ok(())
            }
            Err(error) => {
                selected.claim.finish(self.cleanup_confirmed());
                Err(error)
            }
        }
    }

    fn restart_locked(
        &self,
        acquire: impl FnOnce() -> Result<(), RuntimeError>,
    ) -> Result<(), RuntimeError> {
        self.check_admission()?;
        if !self.stop_locked() {
            if self.admission.is_some() || self.stream_release_failed.load(Ordering::Acquire) {
                return Err(AudioError::Hardware("capture cleanup failed".into()).into());
            }
            // An unfenced capture can retry after a terminated drain is joined.
            self.drain_join_failed.store(false, Ordering::Release);
        }
        acquire()
    }

    #[cfg(test)]
    fn restart_with(
        &self,
        acquire: impl FnOnce() -> Result<(), RuntimeError>,
    ) -> Result<(), RuntimeError> {
        let _operation = self.operation.lock();
        self.restart_locked(acquire)
    }

    #[cfg(test)]
    pub(crate) fn start_with_test_stream<S: NativeStream>(
        &self,
        build: impl FnOnce() -> S,
    ) -> Result<(), RuntimeError> {
        self.restart_with(|| self.acquire_stream(24_000, 1, |_, _| Ok(build()), |_| Ok(())))
    }

    #[cfg(all(test, windows))]
    pub(crate) fn start_with_direct_test_callback(
        &self,
    ) -> Result<DirectTestCallback, RuntimeError> {
        self.start_with_direct_test_callbacks()
            .map(|(samples, _)| samples)
    }

    #[cfg(all(test, windows))]
    pub(crate) fn start_with_direct_test_callbacks(
        &self,
    ) -> Result<(DirectTestCallback, DirectTestErrorCallback), RuntimeError> {
        self.start_with_direct_test_format(24_000, 1)
    }

    #[cfg(all(test, windows))]
    pub(crate) fn start_with_direct_test_format(
        &self,
        rate: u32,
        channels: u16,
    ) -> Result<(DirectTestCallback, DirectTestErrorCallback), RuntimeError> {
        struct SilentStream;
        impl NativeStream for SilentStream {}
        let mut callback = None;
        let mut failure = None;
        self.restart_with(
            #[cfg(target_os = "macos")]
            None,
            || {
                self.acquire_stream(
                    rate,
                    channels,
                    |samples, error| {
                        callback = Some(samples);
                        failure = Some(error);
                        Ok(SilentStream)
                    },
                    |_| Ok(()),
                )
            },
        )?;
        Ok((
            callback.expect("test stream acquired without a sample callback"),
            failure.expect("test stream acquired without an error callback"),
        ))
    }

    fn start_device(
        &self,
        device_name: Option<String>,
        #[cfg(target_os = "macos")] launch: Option<&crate::supervisor::RioLaunchRetirement>,
    ) -> Result<(), RuntimeError> {
        let host = cpal::default_host();
        let device = if let Some(ref name) = device_name {
            host.input_devices()
                .map_err(|error| AudioError::Hardware(error.to_string()))?
                .find(|x| {
                    x.description()
                        .map(|d| d.name() == name.as_str())
                        .unwrap_or(false)
                })
                .ok_or_else(|| AudioError::InputDeviceNotFound(name.clone()))?
        } else {
            host.default_input_device()
                .ok_or(AudioError::NoDefaultInputDevice)?
        };

        self.start_on_device(
            &device,
            #[cfg(target_os = "macos")]
            launch,
        )
    }

    fn start_on_device(
        &self,
        device: &cpal::Device,
        #[cfg(target_os = "macos")] launch: Option<&crate::supervisor::RioLaunchRetirement>,
    ) -> Result<(), RuntimeError> {
        let actual_device_name = device.description().ok().map(|d| d.name().to_string());

        let (supported_config, _needs_resampling) = select_device_config(device)?;
        let device_rate = supported_config.sample_rate();
        let device_channels = supported_config.channels();

        let config: cpal::StreamConfig = supported_config.into();
        self.acquire_stream_with_activation(
            device_rate,
            device_channels,
            #[cfg(target_os = "macos")]
            launch,
            |mut samples, error| {
                device
                    .build_input_stream(&config, move |data, _| samples(data), error, None)
                    .map_err(|error| AudioError::Hardware(error.to_string()))
            },
            |stream| {
                stream
                    .play()
                    .map_err(|error| AudioError::Hardware(error.to_string()).into())
            },
        )?;
        *self.current_device.lock() = actual_device_name;
        Ok(())
    }

    #[cfg(test)]
    fn acquire_stream<S: NativeStream>(
        &self,
        device_rate: u32,
        device_channels: u16,
        build: impl FnOnce(
            Box<dyn FnMut(&[f32]) + Send>,
            Box<dyn FnMut(cpal::StreamError) + Send>,
        ) -> Result<S, AudioError>,
        play: impl FnOnce(&S) -> Result<(), RuntimeError>,
    ) -> Result<(), RuntimeError> {
        self.acquire_stream_with_activation(
            device_rate,
            device_channels,
            #[cfg(target_os = "macos")]
            None,
            build,
            play,
        )
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn start_owned_test_stream<S: NativeStream>(
        &self,
        launch: &crate::supervisor::RioLaunchRetirement,
        build: impl FnOnce(Box<dyn FnMut(&[f32]) + Send>, Box<dyn FnMut(cpal::StreamError) + Send>) -> S,
        play: impl FnOnce(&S) -> Result<(), RuntimeError>,
    ) -> Result<(), RuntimeError> {
        self.start_owned_test_stream_with_lease(launch, |_| true, build, play)
            .map(|_| ())
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn start_owned_test_stream_with_lease<S: NativeStream>(
        &self,
        launch: &crate::supervisor::RioLaunchRetirement,
        publish: impl FnOnce(u64) -> bool,
        build: impl FnOnce(Box<dyn FnMut(&[f32]) + Send>, Box<dyn FnMut(cpal::StreamError) + Send>) -> S,
        play: impl FnOnce(&S) -> Result<(), RuntimeError>,
    ) -> Result<bool, RuntimeError> {
        self.start_owned_capture_with(launch, publish, || {
            self.acquire_stream_with_activation(
                24_000,
                1,
                Some(launch),
                |samples, error| Ok(build(samples, error)),
                play,
            )
        })
    }

    fn acquire_stream_with_activation<S: NativeStream>(
        &self,
        device_rate: u32,
        device_channels: u16,
        #[cfg(target_os = "macos")] launch: Option<&crate::supervisor::RioLaunchRetirement>,
        build: impl FnOnce(
            Box<dyn FnMut(&[f32]) + Send>,
            Box<dyn FnMut(cpal::StreamError) + Send>,
        ) -> Result<S, AudioError>,
        play: impl FnOnce(&S) -> Result<(), RuntimeError>,
    ) -> Result<(), RuntimeError> {
        let resampler = AudioResampler::new(device_rate, device_channels, TARGET_SAMPLE_RATE)
            .map_err(|error| AudioError::Config(error.to_string()))?;
        let resampler_16k = AudioResampler::new(device_rate, device_channels, 16000)
            .map_err(|error| AudioError::Config(error.to_string()))?;

        let ring_buffer = self.ring_buffer.clone();
        let ptt_active = self.ptt_active.clone();
        let chunk_tx = self.chunk_tx.clone();
        let chunk_accumulator = self.chunk_accumulator.clone();
        let rms_level = Arc::new(AtomicU32::new(UNMEASURED_RMS));
        let callback_rms = rms_level.clone();
        let error_flag = self.error_flag.clone();
        let last_error = self.last_error.clone();
        let cb_error_flag = self.error_flag.clone();
        let cb_last_error = self.last_error.clone();
        let spsc_drop_counter = self.dropped_spsc_samples.clone();
        #[cfg(test)]
        let tagged_producer = self.tagged_producer.lock().clone();

        // Lock-free SPSC ring buffer between the cpal callback and the drain thread.
        // ~125 ms at 48 kHz stereo, ~250 ms mono.
        let raw_rb = HeapRb::<RawSample>::new(12000);
        let (mut raw_producer, raw_consumer) = raw_rb.split();
        let direct_input = self.direct_input.lock().clone();
        let (mut direct_producer, mut direct_consumer) = if direct_input.is_some() {
            let (producer, consumer) = HeapRb::<direct_input::Packet>::new(128).split();
            (Some(producer), Some(consumer))
        } else {
            (None, None)
        };
        let callback_epochs = direct_input.as_ref().map(|input| input.epochs.clone());
        let callback_cutoff = direct_input
            .as_ref()
            .map(|input| input.capture_cutoff.clone());
        let direct_stream = callback_epochs
            .as_ref()
            .map(|epochs| epochs.open_producer());
        let error_producer = callback_epochs
            .clone()
            .zip(direct_stream.as_ref().map(|producer| producer.id));
        let direct_format_ready = direct_input
            .as_ref()
            .zip(direct_stream.as_ref())
            .is_none_or(|(input, producer)| {
                input
                    .sender
                    .try_send(direct_input::Packet::Format {
                        producer: producer.id,
                        rate: device_rate,
                        channels: device_channels,
                    })
                    .is_ok()
            });
        let drain_input = direct_input;
        let initially_active = self.admission.is_none();
        #[cfg(target_os = "macos")]
        let initially_active = initially_active && launch.is_none();
        let active = Arc::new(AtomicBool::new(initially_active));
        #[cfg(target_os = "macos")]
        let owned = launch.cloned().map(|launch| OwnedCapture {
            launch,
            active: active.clone(),
            startup_error: Arc::new(Mutex::new(None)),
        });

        // Drain thread: resamples raw f32 frames from the SPSC buffer, feeds the
        // preroll ring buffer, and accumulates recognition chunks while PTT is active.
        // The stop flag allows clean shutdown from stop().
        //
        // Spawned before build_input_stream so we can capture its Thread handle
        // into the CPAL callback for zero-cost unpark wakeups.
        self.drain_stop.store(false, Ordering::Release);
        // Reset per-session drop counters.
        self.dropped_spsc_samples.store(0, Ordering::Relaxed);
        self.dropped_drain_chunks.store(0, Ordering::Relaxed);
        self.dropped_drain_chunks_16k.store(0, Ordering::Relaxed);

        // sync_channel(0) rendezvous: the drain thread sends its handle exactly
        // once at startup, then this channel is dropped.
        let (drain_thread_tx, drain_thread_rx) =
            std::sync::mpsc::sync_channel::<std::thread::Thread>(0);

        let chunk_tx_16k = self.chunk_tx_16k.clone();
        let chunk_accumulator_16k = self.chunk_accumulator_16k.clone();
        let drain_drop_counter_16k = self.dropped_drain_chunks_16k.clone();

        let drain_handle = {
            let drain_rb = ring_buffer.clone();
            let drain_acc = chunk_accumulator.clone();
            let drain_acc_16k = chunk_accumulator_16k.clone();
            let drain_ptt = ptt_active.clone();
            let drain_tx = chunk_tx.clone();
            let drain_tx_16k = chunk_tx_16k;
            let drain_drop_counter = self.dropped_drain_chunks.clone();
            let stop_flag = self.drain_stop.clone();
            let mut consumer = raw_consumer;
            let drain_flush_flag = self.flush_accumulators.clone();
            let channels = device_channels as usize;
            #[cfg(target_os = "macos")]
            let drain_owned = owned.clone();

            thread::Builder::new()
                .name("audio-drain".to_string())
                .spawn(move || {
                    // Publish our thread handle so the CPAL callback can unpark us.
                    let _ = drain_thread_tx.send(thread::current());

                    let mut pipeline = DrainPipeline::new(resampler, resampler_16k, channels);
                    let mut raw_buf: Vec<f32> = Vec::with_capacity(4096);
                    let mut sample_generation = 0;

                    // Helper closure: flush internal accumulators into Arc<Mutex>
                    // on PTT release edge. Cost: one Acquire load per call (free
                    // on x86). Lock taken only on the release edge (~once per PTT
                    // session).
                    let flush_if_needed = |pipeline: &DrainPipeline| {
                        if drain_flush_flag.load(Ordering::Acquire) {
                            {
                                let mut acc = drain_acc.lock();
                                acc.clear();
                                acc.extend_from_slice(pipeline.acc_24k_snapshot());
                            }
                            {
                                let mut acc = drain_acc_16k.lock();
                                acc.clear();
                                acc.extend_from_slice(pipeline.acc_16k_snapshot());
                            }
                            drain_flush_flag.store(false, Ordering::Release);
                        }
                    };

                    loop {
                        if stop_flag.load(Ordering::Acquire) {
                            break;
                        }

                        #[cfg(target_os = "macos")]
                        if let Some(owned) = &drain_owned {
                            if owned.launch.while_active(|| Ok(())).is_err() {
                                break;
                            }
                        }

                        if let Some(input) = &drain_input {
                            input.capture_cutoff.accept(&mut sample_generation, || {
                                pipeline.clear_retired_audio();
                                drain_rb.lock().clear();
                                drain_acc.lock().clear();
                                drain_acc_16k.lock().clear();
                                drain_flush_flag.store(false, Ordering::Release);
                            });
                        }

                        if let (Some(consumer), Some(input)) = (&mut direct_consumer, &drain_input)
                        {
                            input.epochs.publish_callback_faults();
                            while let Some(packet) = consumer.try_pop() {
                                let epoch = packet.epoch();
                                if input.sender.try_send(packet).is_err() {
                                    if let Some(epoch) = epoch {
                                        input.epochs.publish_retirement(epoch);
                                    }
                                }
                            }
                            input.epochs.publish_callback_faults();
                        }

                        collect_current_raw(&mut consumer, sample_generation, &mut raw_buf);

                        if raw_buf.is_empty() {
                            // Check flush flag even when no new audio is available,
                            // so on_ptt_release() can drain tail samples between CPAL
                            // callbacks (PTT release may land between device buffers).
                            flush_if_needed(&pipeline);
                            // Park with a timeout so we still wake periodically even
                            // if an unpark is missed.  The CPAL callback calls unpark()
                            // after pushing samples, giving sub-millisecond wake latency
                            // under normal conditions.
                            thread::park_timeout(Duration::from_millis(5));
                            continue;
                        }

                        let ptt = drain_ptt.load(Ordering::Acquire);

                        // Check flush BEFORE process_raw — snapshot accumulators
                        // from prior iterations before the current iteration clears
                        // them on ptt=false.
                        flush_if_needed(&pipeline);

                        let result = pipeline.process_raw(&raw_buf, ptt);

                        let mut preroll = drain_rb.lock();
                        let publish = || {
                            for sample in result.preroll_samples {
                                let _ = preroll.push_overwrite(sample);
                            }
                            drop(preroll);
                            for chunk in result.chunks_24k {
                                if drain_tx.try_send(chunk).is_err() {
                                    drain_drop_counter.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                            for chunk in result.chunks_16k {
                                if drain_tx_16k.try_send(chunk).is_err() {
                                    drain_drop_counter_16k.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                        };

                        #[cfg(target_os = "macos")]
                        if let Some(owned) = &drain_owned {
                            // The device can already be active while TX4 is
                            // still waiting to publish its lease.
                            let published = owned.launch.while_active(|| {
                                if !owned.active.load(Ordering::Acquire) {
                                    return Ok(false);
                                }
                                publish();
                                Ok(true)
                            });
                            if !published.unwrap_or(false) {
                                break;
                            }
                            continue;
                        }
                        publish();
                    }
                    #[cfg(target_os = "macos")]
                    if let Some(owned) = &drain_owned {
                        owned.active.store(false, Ordering::Release);
                        drain_rb.lock().clear();
                        drain_acc.lock().clear();
                        drain_acc_16k.lock().clear();
                    }
                })
                .map_err(|error| {
                    AudioError::Hardware(format!("failed to spawn audio drain thread: {error}"))
                })?
        };

        // Block until the drain thread publishes its handle (rendezvous channel).
        let drain_thread_handle = match drain_thread_rx.recv() {
            Ok(handle) => Arc::new(handle),
            Err(error) => {
                self.drain_stop.store(true, Ordering::Release);
                self.join_drain(drain_handle);
                return Err(AudioError::Hardware(format!(
                    "failed to receive audio drain thread handle: {error}"
                ))
                .into());
            }
        };

        *self.drain_thread.lock() = Some(drain_handle);

        if let Err(error) = self.check_admission() {
            self.stop_drain();
            return Err(error);
        }
        // CoreAudio can start callbacks during construction. Admit the device
        // here, then keep those callbacks dormant until activation is approved.
        #[cfg(target_os = "macos")]
        if let Some(launch) = launch {
            if let Err(error) = self.with_owned_rio_admission(launch, || ()) {
                self.stop_drain();
                return Err(error);
            }
        }
        let callback_active = active.clone();
        #[cfg(target_os = "macos")]
        let error_owned = owned.clone();
        #[cfg(target_os = "macos")]
        let panic_owned = owned.clone();
        let desktop_gate = self
            .admission
            .as_ref()
            .and_then(AudioAdmission::desktop_callback_gate);
        let mut direct_packetizer = direct_input::Packetizer::default();
        let stream = build(
            Box::new(move |data: &[f32]| {
                let sample_generation = callback_cutoff
                    .as_ref()
                    .map_or(0, |cutoff| cutoff.generation.load(Ordering::Acquire));
                if !callback_active.load(Ordering::Acquire)
                    || desktop_gate
                        .as_ref()
                        .is_some_and(|gate| !gate.load(Ordering::Acquire))
                {
                    return;
                }
                // Defense-in-depth: the current callback body cannot panic (pure
                // arithmetic, lock-free SPSC push, thread::unpark), but catch_unwind
                // protects against future modifications that might introduce panics.
                // AssertUnwindSafe is safe here: captured state is atomics and a
                // sole-owner SPSC producer — no shared mutable state can be observed
                // in an inconsistent state after partial unwind.
                let result = catch_unwind(AssertUnwindSafe(|| {
                    if let (Some(producer), Some(epochs)) = (&mut direct_producer, &callback_epochs)
                    {
                        if direct_format_ready {
                            direct_packetizer
                                .callback(epochs, data, |packet| producer.try_push(packet).is_ok());
                        } else {
                            epochs.fault(epochs.desired.load(Ordering::Acquire));
                        }
                    }
                    #[cfg(test)]
                    if let Some(producer) = &tagged_producer {
                        producer.callback(data);
                    }
                    // Zero mutex acquisitions on the hot audio thread.
                    if !data.is_empty() {
                        let rms = compute_rms(data);
                        if rms.is_finite() {
                            callback_rms.store(rms.to_bits(), Ordering::Relaxed);
                        }
                    }

                    for &sample in data {
                        if raw_producer
                            .try_push(RawSample {
                                generation: sample_generation,
                                value: sample,
                            })
                            .is_err()
                        {
                            spsc_drop_counter.fetch_add(1, Ordering::Relaxed);
                        }
                    }

                    // Wake the drain thread immediately so it processes the new
                    // samples without waiting for the park_timeout to expire.
                    // Thread::unpark() is lock-free and a no-op if not parked.
                    drain_thread_handle.unpark();
                }));
                if let Err(panic_info) = result {
                    let msg = if let Some(s) = panic_info.downcast_ref::<&str>() {
                        format!("capture callback panic: {s}")
                    } else if let Some(s) = panic_info.downcast_ref::<String>() {
                        format!("capture callback panic: {s}")
                    } else {
                        "capture callback panic (non-string payload)".to_string()
                    };
                    let publish = || {
                        if let Some(epochs) = &callback_epochs {
                            epochs.fault(epochs.latest.load(Ordering::Acquire));
                            drain_thread_handle.unpark();
                        }
                        if !cb_error_flag.load(Ordering::Acquire) {
                            *cb_last_error.lock() = Some(msg.clone());
                            cb_error_flag.store(true, Ordering::Release);
                            return true;
                        }
                        false
                    };
                    #[cfg(target_os = "macos")]
                    let report = if let Some(owned) = &panic_owned {
                        let _callback = owned.startup_error.lock();
                        owned
                            .launch
                            .while_active(|| Ok(owned.active.load(Ordering::Acquire) && publish()))
                            .unwrap_or(false)
                    } else {
                        publish()
                    };
                    #[cfg(not(target_os = "macos"))]
                    let report = publish();
                    if report {
                        log::error!("[audio] {msg}");
                    }
                }
            }),
            Box::new(move |err| {
                let message = err.to_string();
                let publish_error = || {
                    *last_error.lock() = Some(message);
                    error_flag.store(true, Ordering::Release);
                };
                #[cfg(target_os = "macos")]
                if let Some(owned) = &error_owned {
                    // Serialize with commit/stop. A stale callback cannot mark
                    // shared state or retire a replacement's producer.
                    let mut startup_error = owned.startup_error.lock();
                    let accepted = owned.launch.while_active(|| {
                        if !owned.active.load(Ordering::Acquire) {
                            *startup_error = Some(err.clone());
                            return Ok(false);
                        }
                        publish_error();
                        Ok(true)
                    });
                    // The producer gate precedes the launch gate on socket
                    // writes, so retire the exact producer after releasing it.
                    if matches!(accepted, Ok(true)) {
                        log::error!("[audio] input stream error: {err}");
                        if let Some((epochs, id)) = &error_producer {
                            epochs.retire_producer(*id);
                        }
                    }
                    return;
                }
                if let Some((epochs, id)) = &error_producer {
                    epochs.retire_producer(*id);
                }
                log::error!("[audio] input stream error: {err}");
                publish_error();
            }),
        )
        .inspect_err(|_| self.stop_drain())?;
        let stream = self.finish_acquisition(
            stream,
            &active,
            #[cfg(target_os = "macos")]
            owned.as_ref(),
            play,
        )?;
        *self.stream.lock() = Some(ActiveCaptureStream {
            stream: Box::new(stream),
            rms_level,
            direct_stream,
            #[cfg(any(windows, target_os = "macos"))]
            voice_preflight: false,
            #[cfg(target_os = "macos")]
            owned,
        });
        Ok(())
    }

    fn finish_acquisition<S: NativeStream>(
        &self,
        stream: S,
        active: &AtomicBool,
        #[cfg(target_os = "macos")] owned: Option<&OwnedCapture>,
        play: impl FnOnce(&S) -> Result<(), RuntimeError>,
    ) -> Result<S, RuntimeError> {
        let ready = self.check_admission();
        #[cfg(target_os = "macos")]
        let ready = ready.and_then(|()| {
            if let Some(owned) = owned {
                self.with_owned_rio_admission(&owned.launch, || ())?;
                if let Some(error) = owned.startup_error.lock().as_ref() {
                    return Err(AudioError::Hardware(error.to_string()).into());
                }
            }
            Ok(())
        });
        let activated = ready.and_then(|()| play(&stream)).and_then(|()| {
            #[cfg(target_os = "macos")]
            if owned.is_some() {
                // The prepared stream and its producer are installed before
                // the capture transaction publishes the lease and opens PCM.
                return Ok(());
            }
            if self
                .admission
                .as_ref()
                .is_some_and(|admission| !admission.admit_audio_callback(active, false))
            {
                return Err(AudioError::Hardware("capture admission closed".into()).into());
            }
            Ok(())
        });
        if let Err(error) = activated {
            self.release_stream_and_drain(Some(Box::new(stream)));
            return Err(error);
        }
        Ok(stream)
    }

    pub fn stop(&self) {
        if !self.stop_confirmed() {
            log::error!("[audio] capture cleanup failed");
        }
    }

    pub(crate) fn stop_confirmed(&self) -> bool {
        let _operation = self.operation.lock();
        self.stop_locked()
    }

    fn join_drain(&self, handle: thread::JoinHandle<()>) {
        handle.thread().unpark();
        if handle.join().is_err() {
            self.drain_join_failed.store(true, Ordering::Release);
        }
    }

    fn stop_drain(&self) {
        self.drain_stop.store(true, Ordering::Release);
        let handle = self.drain_thread.lock().take();
        if let Some(handle) = handle {
            self.join_drain(handle);
        }
    }

    fn release_stream_and_drain(&self, stream: Option<Box<dyn NativeStream>>) {
        self.drain_stop.store(true, Ordering::Release);
        if !release_native_stream(stream, self.admission.is_some()) {
            self.stream_release_failed.store(true, Ordering::Release);
        }
        self.stop_drain();
    }

    fn stop_locked(&self) -> bool {
        self.stop_stream_locked(self.stream.lock())
    }

    fn stop_stream_locked(
        &self,
        mut slot: parking_lot::MutexGuard<'_, Option<ActiveCaptureStream>>,
    ) -> bool {
        let stream = {
            #[cfg(target_os = "macos")]
            if let Some(owned) = slot.as_ref().and_then(|capture| capture.owned.as_ref()) {
                let _callback = owned.startup_error.lock();
                owned.active.store(false, Ordering::Release);
                // Keep the launch associated with pre-roll until the old
                // buffer is empty and its drain can no longer repopulate it.
                self.ring_buffer.lock().clear();
            }
            slot.take()
        };
        drop(slot);
        self.release_stream_and_drain(stream.map(|capture| {
            drop(capture.direct_stream);
            capture.stream
        }));
        *self.current_device.lock() = None;
        self.ptt_active.store(false, Ordering::Release);
        self.flush_accumulators.store(false, Ordering::Release);
        self.chunk_accumulator.lock().clear();
        self.chunk_accumulator_16k.lock().clear();
        {
            let mut rb = self.ring_buffer.lock();
            rb.clear();
        }
        self.error_flag.store(false, Ordering::Release);
        *self.last_error.lock() = None;
        let confirmed = self.cleanup_confirmed();
        #[cfg(windows)]
        if let Some(claim) = self.claim.lock().take() {
            claim.finish(confirmed);
        }
        confirmed
    }

    fn cleanup_confirmed(&self) -> bool {
        !self.drain_join_failed.load(Ordering::Acquire)
            && !self.stream_release_failed.load(Ordering::Acquire)
    }

    pub fn is_running(&self) -> bool {
        let stream = self.stream.lock();
        #[cfg(target_os = "macos")]
        if let Some(owned) = stream.as_ref().and_then(|capture| capture.owned.as_ref()) {
            return owned.active.load(Ordering::Acquire)
                && owned.launch.while_active(|| Ok(())).is_ok();
        }
        stream.is_some()
    }

    pub fn get_status(&self) -> AudioCaptureStatus {
        AudioCaptureStatus {
            is_running: self.is_running(),
            is_ptt_active: self.ptt_active.load(Ordering::Acquire),
            device_name: self.current_device.lock().clone(),
        }
    }

    #[allow(dead_code)]
    pub fn ptt_active_flag(&self) -> Arc<AtomicBool> {
        self.ptt_active.clone()
    }

    /// Take ownership of the audio chunk receiver. Returns `None` if already taken.
    /// Caller must return it via `return_chunk_receiver` when done.
    pub fn take_chunk_receiver(&self) -> Option<mpsc::Receiver<Vec<i16>>> {
        self.chunk_rx.lock().take()
    }

    /// Return the audio chunk receiver after use.
    pub fn return_chunk_receiver(&self, rx: mpsc::Receiver<Vec<i16>>) {
        *self.chunk_rx.lock() = Some(rx);
    }

    /// Drain any pending audio chunks from the channel without processing.
    pub fn drain_pending_chunks(&self) {
        if let Some(ref mut rx) = *self.chunk_rx.lock() {
            while rx.try_recv().is_ok() {}
        }
    }

    pub fn on_ptt_press(&self) -> Vec<i16> {
        let preroll = {
            #[cfg(target_os = "macos")]
            let stream = self.stream.lock();
            let ring = self.ring_buffer.lock();
            let collect = || ring.iter().copied().collect();
            #[cfg(target_os = "macos")]
            if let Some(owned) = stream.as_ref().and_then(|stream| stream.owned.as_ref()) {
                if !owned.active.load(Ordering::Acquire) {
                    return Vec::new();
                }
                match owned.launch.while_active(|| Ok(collect())) {
                    Ok(preroll) => preroll,
                    Err(_) => return Vec::new(),
                }
            } else {
                collect()
            }
            #[cfg(not(target_os = "macos"))]
            collect()
        };
        self.chunk_accumulator.lock().clear();
        if let Some(admission) = &self.admission {
            if !admission.admit_audio_callback(&self.ptt_active, false) {
                return Vec::new();
            }
        } else {
            self.ptt_active.store(true, Ordering::Release);
        }
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(stream) = self.stream.lock().as_mut() {
            stream.voice_preflight = false;
        }
        preroll
    }

    pub fn on_ptt_release(&self) -> Vec<i16> {
        self.ptt_active.store(false, Ordering::Release);
        // Signal drain thread to flush its internal accumulators into the Arc<Mutex>.
        self.flush_accumulators.store(true, Ordering::Release);
        // Brief yield to let drain thread complete one iteration if in-flight.
        // Not strictly required — the flag survives until the drain thread checks it.
        std::thread::yield_now();
        self.chunk_accumulator_16k.lock().clear();
        self.chunk_accumulator.lock().drain(..).collect()
    }

    #[allow(dead_code)]
    pub fn is_active(&self) -> bool {
        self.ptt_active.load(Ordering::Acquire)
    }

    #[allow(dead_code)]
    pub fn has_error(&self) -> bool {
        self.error_flag.load(Ordering::Acquire)
    }

    #[allow(dead_code)]
    pub fn get_last_error(&self) -> Option<String> {
        self.last_error.lock().clone()
    }

    pub fn get_rms_level(&self) -> f32 {
        self.stream
            .lock()
            .as_ref()
            .and_then(ActiveCaptureStream::measured_rms)
            .unwrap_or_default()
    }

    /// Returns the number of raw f32 samples dropped at the CPAL callback → SPSC
    /// ring boundary due to the lock-free buffer being full.
    ///
    /// This is a per-sample counter -- a single buffer underrun at 48 kHz stereo
    /// can show as hundreds of increments.  Diagnostic only; not surfaced in
    /// `SessionMetrics`.  Reset on each `start()` call.
    #[allow(dead_code)]
    pub fn dropped_spsc_samples(&self) -> u32 {
        self.dropped_spsc_samples.load(Ordering::Relaxed)
    }

    /// Returns the number of 24 kHz chunks lost at the drain thread `try_send`
    /// boundary (drain thread → speech actor mpsc channel backpressure).
    ///
    /// Used by the PTT event loop to populate
    /// `SessionMetrics.dropped_capture_chunks`.  Reset on each `start()` call.
    pub fn dropped_drain_chunks(&self) -> u32 {
        self.dropped_drain_chunks.load(Ordering::Relaxed)
    }

    /// Take ownership of the 16 kHz audio chunk receiver.
    /// Caller must return it via `return_chunk_receiver_16k` when done.
    pub fn take_chunk_receiver_16k(&self) -> Option<mpsc::Receiver<Vec<i16>>> {
        self.chunk_rx_16k.lock().take()
    }

    /// Return the 16 kHz audio chunk receiver after use.
    #[allow(dead_code)]
    pub fn return_chunk_receiver_16k(&self, rx: mpsc::Receiver<Vec<i16>>) {
        *self.chunk_rx_16k.lock() = Some(rx);
    }

    /// Returns the number of 16 kHz chunks lost at the drain thread `try_send`
    /// boundary. Reset on each `start()` call.
    pub fn dropped_drain_chunks_16k(&self) -> u32 {
        self.dropped_drain_chunks_16k.load(Ordering::Relaxed)
    }

    /// Snapshot the current audio capture health state for UI / debug surfaces.
    ///
    /// All atomic loads here use `Relaxed` ordering intentionally: this is a
    /// point-in-time diagnostic snapshot with no ordering dependency on any
    /// prior store.  Stale-by-one-iteration values are acceptable for a health
    /// display; acquiring full sequential consistency would add cost with no
    /// observable benefit.
    pub fn health_snapshot(&self) -> kiki_speech::AudioHealthSnapshot {
        let (capture_active, rms_level) = {
            let stream = self.stream.lock();
            (
                stream.is_some(),
                stream.as_ref().and_then(ActiveCaptureStream::measured_rms),
            )
        };
        kiki_speech::AudioHealthSnapshot {
            capture_active,
            device_name: self.current_device.lock().clone(),
            rms_level,
            // Relaxed ordering: point-in-time diagnostic snapshot, no ordering dependency
            ptt_active: self.ptt_active.load(Ordering::Relaxed),
            // Relaxed ordering: point-in-time diagnostic snapshot, no ordering dependency
            dropped_spsc_samples: self.dropped_spsc_samples.load(Ordering::Relaxed) as u64,
            // Relaxed ordering: point-in-time diagnostic snapshot, no ordering dependency
            dropped_drain_chunks: self.dropped_drain_chunks.load(Ordering::Relaxed) as u64,
            // Relaxed ordering: point-in-time diagnostic snapshot, no ordering dependency
            dropped_drain_chunks_16k: self.dropped_drain_chunks_16k.load(Ordering::Relaxed) as u64,
            // Relaxed ordering: point-in-time diagnostic snapshot, no ordering dependency
            error_flag: self.error_flag.load(Ordering::Relaxed),
            last_error: self.last_error.lock().clone(),
            mixer_error_flag: false, // populated at wiring layer, not here
            mixer_last_error: None,
        }
    }
}

impl super::AudioSource for AudioCapture {
    fn allows_capture(&self) -> bool {
        self.check_admission().is_ok()
    }

    fn start(&self, device: Option<String>) -> Result<(), RuntimeError> {
        AudioCapture::start(self, device)
    }

    fn stop(&self) {
        AudioCapture::stop(self);
    }

    fn is_running(&self) -> bool {
        AudioCapture::is_running(self)
    }

    fn is_active(&self) -> bool {
        AudioCapture::is_active(self)
    }

    fn on_ptt_press(&self) -> Vec<i16> {
        AudioCapture::on_ptt_press(self)
    }

    fn on_ptt_release(&self) -> Vec<i16> {
        AudioCapture::on_ptt_release(self)
    }

    fn drain_pending_chunks(&self) {
        AudioCapture::drain_pending_chunks(self);
    }

    fn take_chunk_receiver(&self) -> Option<mpsc::Receiver<Vec<i16>>> {
        AudioCapture::take_chunk_receiver(self)
    }

    fn return_chunk_receiver(&self, rx: mpsc::Receiver<Vec<i16>>) {
        AudioCapture::return_chunk_receiver(self, rx);
    }

    fn take_chunk_receiver_16k(&self) -> Option<mpsc::Receiver<Vec<i16>>> {
        AudioCapture::take_chunk_receiver_16k(self)
    }

    fn dropped_drain_chunks(&self) -> u32 {
        AudioCapture::dropped_drain_chunks(self)
    }

    fn dropped_drain_chunks_16k(&self) -> u32 {
        AudioCapture::dropped_drain_chunks_16k(self)
    }

    fn get_rms_level(&self) -> f32 {
        AudioCapture::get_rms_level(self)
    }

    fn get_status(&self) -> AudioCaptureStatus {
        AudioCapture::get_status(self)
    }

    fn health_snapshot(&self) -> kiki_speech::AudioHealthSnapshot {
        AudioCapture::health_snapshot(self)
    }
}

fn compute_rms(samples: &[f32]) -> f32 {
    if !samples.is_empty() {
        let sum: f32 = samples.iter().map(|sample| sample * sample).sum();
        (sum / samples.len() as f32).sqrt().clamp(0.0, 1.0)
    } else {
        0.0
    }
}

impl Drop for AudioCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn capture_cutoff_acknowledges_after_reset_and_isolates_samples() {
        let cutoff = CaptureCutoff::default();
        let mut generation = 0;
        let mut done = cutoff.request();
        let mut output = vec![0.5];
        cutoff.accept(&mut generation, || {
            assert_eq!(done.try_recv(), Err(oneshot::error::TryRecvError::Empty));
            output.clear();
        });
        assert!(output.is_empty());
        assert_eq!(done.try_recv(), Ok(()));
        assert_eq!(generation, 1);

        let (mut producer, mut consumer) = HeapRb::new(3).split();
        for (generation, value) in [(0, 0.25), (1, 0.75), (0, 0.5)] {
            assert!(producer.try_push(RawSample { generation, value }).is_ok());
        }
        collect_current_raw(&mut consumer, generation, &mut output);
        assert_eq!(output, [0.75]);
    }

    struct TestStream(Arc<AtomicBool>);

    impl NativeStream for TestStream {}

    impl Drop for TestStream {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[tokio::test]
    async fn voice_preflight_cleans_only_its_unadopted_capture_and_preroll() {
        use ringbuf::traits::Observer;

        let capture = Arc::new(AudioCapture::new());
        let (epochs, _packets) = capture.install_direct_input().unwrap();
        let prepare = |released: Arc<AtomicBool>| {
            capture
                .prepare_voice_capture_with(|| {
                    capture.acquire_stream(24_000, 1, |_, _| Ok(TestStream(released)), |_| Ok(()))
                })
                .unwrap()
        };

        let released = Arc::new(AtomicBool::new(false));
        let (producer, preparation) = prepare(released.clone());
        assert_eq!(epochs.current_producer(), Some(producer));
        assert!(capture.ring_buffer.lock().try_push(7).is_ok());
        drop(preparation.expect("opened voice capture"));
        assert!(!capture.is_running());
        assert!(released.load(Ordering::Acquire));
        assert_eq!(epochs.current_producer(), None);
        assert!(capture.ring_buffer.lock().is_empty());
        assert!(capture.on_ptt_press().is_empty());
        assert!(
            !capture.is_running(),
            "a late press did not reacquire the dropped stream"
        );
        let _ = capture.on_ptt_release();

        let released = Arc::new(AtomicBool::new(false));
        let (producer, preparation) = prepare(released.clone());
        assert!(capture.is_running());
        assert!(
            capture.on_ptt_press().is_empty(),
            "an empty preroll can still own live capture"
        );
        drop(preparation.expect("adopted voice capture"));
        assert_eq!(epochs.current_producer(), Some(producer));
        assert!(capture.is_running());
        assert!(capture.is_active());
        assert!(!released.load(Ordering::Acquire));
        let _ = capture.on_ptt_release();
        let (existing, preparation) = capture
            .prepare_voice_capture_with(|| panic!("already running"))
            .unwrap();
        assert_eq!(existing, producer);
        assert!(preparation.is_none());
        assert!(capture.stop_confirmed());

        let (_, preparation) = prepare(Arc::new(AtomicBool::new(false)));
        let successor = Arc::new(AtomicBool::new(false));
        capture
            .start_with_test_stream(|| TestStream(successor.clone()))
            .unwrap();
        let successor_producer = epochs.current_producer().unwrap();
        drop(preparation.expect("retired voice capture"));
        assert_eq!(epochs.current_producer(), Some(successor_producer));
        assert!(!successor.load(Ordering::Acquire));
        assert!(capture.stop_confirmed());

        let (producer, preparation) = prepare(Arc::new(AtomicBool::new(false)));
        preparation.expect("admitted voice capture").commit();
        assert_eq!(epochs.current_producer(), Some(producer));
        assert!(capture.is_running());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn voice_preflight_reopens_only_an_idle_retired_producer() {
        let capture = Arc::new(AudioCapture::new());
        let (epochs, _packets) = capture.install_direct_input().unwrap();
        let (_, mut report_error) = capture.start_with_direct_test_callbacks().unwrap();
        let retired = epochs.current_producer().unwrap();
        report_error(cpal::StreamError::DeviceNotAvailable);
        assert!(capture.has_error());
        assert_eq!(epochs.current_producer(), None);
        assert!(capture.is_running(), "native stream remains in its slot");

        let _ = capture.on_ptt_press();
        let (active, claim) = capture
            .prepare_voice_capture_with(|| panic!("an active stream cannot be replaced"))
            .unwrap();
        assert_eq!(active, retired);
        assert!(claim.is_none());
        let _ = capture.on_ptt_release();

        assert!(capture
            .prepare_voice_capture_with(|| Err(AudioError::NoDefaultInputDevice.into()))
            .is_err());
        assert_eq!(epochs.current_producer(), None);
        assert!(
            capture.is_running(),
            "a failed device lookup leaves the retryable slot"
        );

        let released = Arc::new(AtomicBool::new(false));
        let (new_producer, claim) = capture
            .prepare_voice_capture_with(|| {
                capture.restart_locked(|| {
                    capture.acquire_stream(
                        24_000,
                        1,
                        |_, _| Ok(TestStream(released.clone())),
                        |_| Ok(()),
                    )
                })
            })
            .unwrap();
        assert_ne!(new_producer, retired);
        assert_eq!(epochs.current_producer(), Some(new_producer));
        claim.expect("owns the recovered producer").commit();
        let (existing, claim) = capture
            .prepare_voice_capture_with(|| panic!("a live producer must not be replaced"))
            .unwrap();
        assert_eq!(existing, new_producer);
        assert!(claim.is_none());
        assert!(!released.load(Ordering::Acquire));
        assert!(capture.stop_confirmed());
    }

    #[tokio::test]
    async fn capture_retired_during_stream_construction_discards_samples_and_joins_drain() {
        let (admission, quit) = crate::application::HeadlessAdmission::ready_for_test();
        let capture = AudioCapture::with_admission(AudioAdmission::Headless(admission));
        let (entered, constructing) = std::sync::mpsc::sync_channel(0);
        let (release, resume) = std::sync::mpsc::sync_channel(0);
        thread::scope(|scope| {
            let acquire = scope.spawn(move || {
                let released = Arc::new(AtomicBool::new(false));
                let result = capture.acquire_stream(
                    24_000,
                    1,
                    |mut samples, _| {
                        entered.send(()).unwrap();
                        resume.recv().unwrap();
                        samples(&[1.0; CHUNK_SAMPLES]);
                        Ok(TestStream(released.clone()))
                    },
                    |_| panic!("retired capture attempted play"),
                );
                assert!(result.is_err());
                assert!(released.load(Ordering::Acquire));
                assert!(!capture.is_running());
                assert_eq!(capture.get_rms_level(), 0.0);
                assert!(capture.drain_thread.lock().is_none());
            });
            constructing.recv().unwrap();
            quit();
            release.send(()).unwrap();
            acquire.join().unwrap();
        });
    }

    #[tokio::test]
    async fn capture_admitted_stream_enables_samples_and_stops_its_drain() {
        let (admission, _quit) = crate::application::HeadlessAdmission::ready_for_test();
        let capture = AudioCapture::with_admission(AudioAdmission::Headless(admission));
        let released = Arc::new(AtomicBool::new(false));
        let mut callback = None;
        capture
            .acquire_stream(
                24_000,
                1,
                |samples, _| {
                    callback = Some(samples);
                    Ok(TestStream(released.clone()))
                },
                |_| Ok(()),
            )
            .unwrap();
        callback.as_mut().unwrap()(&[1.0; CHUNK_SAMPLES]);
        assert_eq!(capture.get_rms_level(), 1.0);
        assert!(capture.is_running());
        assert!(!released.load(Ordering::Acquire));
        assert!(capture.stop_confirmed());
        assert!(released.load(Ordering::Acquire));
        assert!(capture.drain_thread.lock().is_none());
    }

    #[test]
    fn tagged_observer_runs_on_acquired_stream_callback() {
        let capture = AudioCapture::new();
        let (producer, mut receiver) = TaggedProducer::new(8);
        let producer = Arc::new(producer);
        assert!(capture.install_tagged_producer(producer.clone()));
        let mut callback = None;
        capture
            .acquire_stream(
                24_000,
                1,
                |samples, _| {
                    callback = Some(samples);
                    Ok(TestStream(Arc::new(AtomicBool::new(false))))
                },
                |_| Ok(()),
            )
            .unwrap();
        producer.set_epoch(2);
        callback.as_mut().unwrap()(&[0.1]);
        callback.as_mut().unwrap()(&[0.2]);
        assert_eq!(receiver.try_recv().unwrap(), TaggedBatch::Boundary(2));
        assert_eq!(
            receiver.try_recv().unwrap(),
            TaggedBatch::Samples(2, 0, vec![0.2])
        );
        assert!(capture.stop_confirmed());
    }

    #[tokio::test]
    async fn direct_input_uses_acquired_callback_and_drain() {
        use direct_input::Packet;
        let capture = AudioCapture::new();
        let (epochs, mut packets) = capture.install_direct_input().unwrap();
        let mut callback = None;
        capture
            .acquire_stream(
                24_000,
                1,
                |samples, _| {
                    callback = Some(samples);
                    Ok(TestStream(Arc::new(AtomicBool::new(false))))
                },
                |_| Ok(()),
            )
            .unwrap();
        epochs.desired.store(7, Ordering::Release);
        callback.as_mut().unwrap()(&[0.1]);
        callback.as_mut().unwrap()(&[0.2, 0.3]);
        epochs.desired.store(0, Ordering::Release);
        callback.as_mut().unwrap()(&[0.4]);
        let read = async {
            assert!(matches!(
                packets.recv().await,
                Some(Packet::Format {
                    rate: 24_000,
                    channels: 1,
                    ..
                })
            ));
            assert!(matches!(packets.recv().await, Some(Packet::Boundary(7))));
            assert!(
                matches!(packets.recv().await, Some(Packet::Samples { epoch: 7, sequence: 0, count: 1, samples }) if samples[0] == 0.1)
            );
            assert!(
                matches!(packets.recv().await, Some(Packet::Samples { epoch: 7, sequence: 1, count: 2, samples }) if samples[..2] == [0.2, 0.3])
            );
            assert!(matches!(
                packets.recv().await,
                Some(Packet::Finished {
                    epoch: 7,
                    packets: 2
                })
            ));
        };
        tokio::time::timeout(Duration::from_secs(2), read)
            .await
            .unwrap();
        assert!(!epochs.faulted(7));
        assert!(capture.stop_confirmed());
    }

    #[test]
    fn health_rms_is_measured_by_the_current_capture_stream() {
        let capture = AudioCapture::new();
        let start = || {
            let mut callback = None;
            capture
                .acquire_stream(
                    24_000,
                    1,
                    |samples, _| {
                        callback = Some(samples);
                        Ok(TestStream(Arc::new(AtomicBool::new(false))))
                    },
                    |_| Ok(()),
                )
                .unwrap();
            callback.unwrap()
        };
        let health = || serde_json::to_value(capture.health_snapshot()).unwrap();

        let mut first_samples = start();
        assert_eq!(health()["capture_active"], true);
        assert!(health().get("rms_level").is_none());
        assert_eq!(capture.get_rms_level(), 0.0);

        first_samples(&[]);
        assert!(health().get("rms_level").is_none());

        first_samples(&[0.0; CHUNK_SAMPLES]);
        assert_eq!(health()["rms_level"], 0.0);
        assert_eq!(capture.get_rms_level(), 0.0);

        first_samples(&[0.5; CHUNK_SAMPLES]);
        assert_eq!(health()["rms_level"], 0.5);
        assert_eq!(capture.get_rms_level(), 0.5);

        assert!(capture.stop_confirmed());
        assert_eq!(health()["capture_active"], false);
        assert!(health().get("rms_level").is_none());

        let mut restarted_samples = start();
        assert_eq!(health()["capture_active"], true);
        assert!(health().get("rms_level").is_none());
        assert_eq!(capture.get_rms_level(), 0.0);

        restarted_samples(&[0.0; CHUNK_SAMPLES]);
        assert_eq!(health()["rms_level"], 0.0);
    }

    #[tokio::test]
    async fn capture_retirement_during_play_rejects_activation() {
        let (admission, quit) = crate::application::HeadlessAdmission::ready_for_test();
        let capture = AudioCapture::with_admission(AudioAdmission::Headless(admission));
        let active = AtomicBool::new(false);
        let released = Arc::new(AtomicBool::new(false));
        assert!(capture
            .finish_acquisition(
                TestStream(released.clone()),
                &active,
                #[cfg(target_os = "macos")]
                None,
                |_| {
                    quit();
                    Ok(())
                }
            )
            .is_err());
        assert!(!active.load(Ordering::Acquire));
        assert!(released.load(Ordering::Acquire));
    }

    struct FailingStream;

    impl NativeStream for FailingStream {}

    impl Drop for FailingStream {
        fn drop(&mut self) {
            panic!("native capture stop fixture");
        }
    }

    #[tokio::test]
    async fn capture_late_stream_panic_reports_failure_and_joins_drain() {
        let (admission, quit) = crate::application::HeadlessAdmission::ready_for_test();
        let capture = AudioCapture::with_admission(AudioAdmission::Headless(admission));
        let result = capture.acquire_stream(
            24_000,
            1,
            |_, _| {
                quit();
                Ok(FailingStream)
            },
            |_| panic!("retired capture attempted play"),
        );
        assert!(result.is_err());
        assert!(capture.drain_thread.lock().is_none());
        assert!(!capture.stop_confirmed());
    }

    #[tokio::test]
    async fn late_capture_native_stop_failure_still_releases_stream_and_joins_drain() {
        struct UnconfirmedStream {
            _stream: TestStream,
        }

        impl NativeStream for UnconfirmedStream {
            fn stop_confirmed(&self) -> bool {
                false
            }
        }

        let (admission, quit) = crate::application::HeadlessAdmission::ready_for_test();
        let capture = AudioCapture::with_admission(AudioAdmission::Headless(admission));
        let released = Arc::new(AtomicBool::new(false));
        let result = capture.acquire_stream(
            24_000,
            1,
            |_, _| {
                quit();
                Ok(UnconfirmedStream {
                    _stream: TestStream(released.clone()),
                })
            },
            |_| panic!("retired capture attempted play"),
        );
        assert!(result.is_err());
        assert!(released.load(Ordering::Acquire));
        assert!(capture.drain_thread.lock().is_none());
        assert!(!capture.stop_confirmed());
    }

    #[test]
    fn capture_stream_panic_on_stop_still_joins_drain() {
        let capture = AudioCapture::new();
        capture
            .acquire_stream(24_000, 1, |_, _| Ok(FailingStream), |_| Ok(()))
            .unwrap();
        assert!(capture.drain_thread.lock().is_some());
        assert!(!capture.stop_confirmed());
        assert!(capture.drain_thread.lock().is_none());
    }

    #[tokio::test]
    async fn headless_capture_drain_join_failure_stays_visible() {
        let (admission, _quit) = crate::application::HeadlessAdmission::ready_for_test();
        let capture = AudioCapture::with_admission(AudioAdmission::Headless(admission));
        *capture.drain_thread.lock() = Some(thread::spawn(|| panic!("capture drain fixture")));

        assert!(!capture.stop_confirmed());
        assert!(!capture.stop_confirmed());
        assert!(capture
            .restart_with(|| panic!("incomplete cleanup must block start"))
            .is_err());
    }

    #[test]
    fn unfenced_capture_restarts_after_reaping_a_failed_drain() {
        let capture = AudioCapture::new();
        *capture.drain_thread.lock() = Some(thread::spawn(|| panic!("capture drain fixture")));
        assert!(!capture.stop_confirmed());

        let released = Arc::new(AtomicBool::new(false));
        capture
            .restart_with(|| {
                capture.acquire_stream(
                    24_000,
                    1,
                    |_, _| Ok(TestStream(released.clone())),
                    |_| Ok(()),
                )
            })
            .unwrap();
        assert!(capture.is_running());
        assert!(capture.stop_confirmed());
        assert!(released.load(Ordering::Acquire));
    }

    #[test]
    fn test_audio_capture_initial_state() {
        let capture = AudioCapture::new();
        assert!(!capture.is_running());
        assert!(!capture.is_active());
    }

    #[test]
    fn test_audio_capture_status() {
        let capture = AudioCapture::new();
        let status = capture.get_status();
        assert!(!status.is_running);
        assert!(!status.is_ptt_active);
        assert!(status.device_name.is_none());
    }

    #[test]
    fn test_ptt_press_returns_preroll() {
        let capture = AudioCapture::new();
        let preroll = capture.on_ptt_press();
        // Ring buffer should be empty initially
        assert!(preroll.is_empty());
        assert!(capture.is_active());
    }

    #[test]
    fn test_ptt_release_clears_active() {
        let capture = AudioCapture::new();
        capture.on_ptt_press();
        let remaining = capture.on_ptt_release();
        assert!(!capture.is_active());
        assert!(remaining.is_empty());
    }

    #[test]
    fn test_audio_capture_status_after_press() {
        let capture = AudioCapture::new();
        capture.on_ptt_press();
        let status = capture.get_status();
        assert!(status.is_ptt_active);
    }

    #[test]
    fn test_target_sample_rate_is_24khz() {
        assert_eq!(TARGET_SAMPLE_RATE, 24000);
    }

    #[test]
    fn test_chunk_samples_is_480() {
        assert_eq!(CHUNK_SAMPLES, 480);
    }

    #[test]
    fn test_preroll_samples_is_12000() {
        assert_eq!(PREROLL_SAMPLES, 12000);
    }

    #[test]
    fn test_has_error_returns_false_initially() {
        let capture = AudioCapture::new();
        assert!(!capture.has_error());
    }

    #[test]
    fn test_get_last_error_returns_none_initially() {
        let capture = AudioCapture::new();
        assert!(capture.get_last_error().is_none());
    }

    #[test]
    fn test_rms_silence() {
        let samples = vec![0.0f32; 1024];
        let rms = compute_rms(&samples);
        assert_eq!(rms, 0.0);
    }

    #[test]
    fn test_rms_full_scale() {
        let samples = vec![1.0f32; 1024];
        let rms = compute_rms(&samples);
        assert_eq!(rms, 1.0);
    }

    #[test]
    fn test_atomic_roundtrip() {
        let atomic = AtomicU32::new(0);
        let val = 0.707f32;
        atomic.store(val.to_bits(), Ordering::Relaxed);
        let retrieved = f32::from_bits(atomic.load(Ordering::Relaxed));
        assert_eq!(retrieved, val);
    }

    #[test]
    fn test_stop_clears_all_state() {
        let capture = AudioCapture::new();
        capture.on_ptt_press();
        assert!(capture.is_active());

        {
            let mut rb = capture.ring_buffer.lock();
            let _ = rb.push_overwrite(42i16);
        }

        capture.stop();

        assert!(!capture.is_active());
        assert!(!capture.has_error());
        assert!(capture.get_last_error().is_none());
        assert!(capture.chunk_accumulator.lock().is_empty());
        assert_eq!(capture.ring_buffer.lock().iter().count(), 0);
    }

    #[test]
    fn test_double_stop_does_not_panic() {
        let capture = AudioCapture::new();
        capture.stop();
        capture.stop();
    }

    #[test]
    fn test_stop_joins_existing_drain_thread_and_clears_handle() {
        let capture = AudioCapture::new();
        let drain_thread_exited = Arc::new(AtomicBool::new(false));
        let drain_thread_exited_flag = drain_thread_exited.clone();
        let drain_stop = capture.drain_stop.clone();

        let handle = std::thread::spawn(move || {
            while !drain_stop.load(Ordering::Acquire) {
                std::thread::park_timeout(Duration::from_millis(10));
            }
            drain_thread_exited_flag.store(true, Ordering::Release);
        });
        *capture.drain_thread.lock() = Some(handle);

        capture.stop();

        assert!(drain_thread_exited.load(Ordering::Acquire));
        assert!(capture.drain_thread.lock().is_none());
    }

    #[test]
    fn test_drop_calls_stop() {
        let capture = AudioCapture::new();
        capture.on_ptt_press();
        drop(capture);
    }

    #[test]
    fn test_error_flag_can_be_set_and_cleared() {
        let capture = AudioCapture::new();
        capture.error_flag.store(true, Ordering::Release);
        {
            let mut err = capture.last_error.lock();
            *err = Some("test error".to_string());
        }
        assert!(capture.has_error());
        assert_eq!(capture.get_last_error(), Some("test error".to_string()));

        capture.stop();
        assert!(!capture.has_error());
        assert!(capture.get_last_error().is_none());
    }

    #[test]
    fn test_pick_best_config_returns_error_on_empty_ranges() {
        let result = pick_best_config(&[]);
        assert!(result.is_err());
    }

    #[test]
    fn test_pick_best_config_prefers_exact_24khz_mono() {
        let ranges = vec![
            ConfigRangeSpec {
                min_rate: 8000,
                max_rate: 48000,
                channels: 2,
                format: SampleFormatTag::F32,
            },
            ConfigRangeSpec {
                min_rate: 24000,
                max_rate: 24000,
                channels: 1,
                format: SampleFormatTag::F32,
            },
        ];

        let selection = pick_best_config(&ranges).expect("selection");
        assert_eq!(selection.sample_rate, 24000);
        assert_eq!(selection.channels, 1);
        assert_eq!(selection.format, SampleFormatTag::F32);
        assert!(!selection.needs_resampling);
    }

    #[test]
    fn test_pick_best_config_needs_resampling_for_48khz_only() {
        let ranges = vec![ConfigRangeSpec {
            min_rate: 48000,
            max_rate: 48000,
            channels: 2,
            format: SampleFormatTag::F32,
        }];

        let selection = pick_best_config(&ranges).expect("selection");
        assert_eq!(selection.sample_rate, 48000);
        assert_eq!(selection.channels, 2);
        assert!(selection.needs_resampling);
    }

    #[test]
    fn test_pick_best_config_prefers_f32_over_i16() {
        let ranges = vec![
            ConfigRangeSpec {
                min_rate: 24000,
                max_rate: 24000,
                channels: 1,
                format: SampleFormatTag::I16,
            },
            ConfigRangeSpec {
                min_rate: 24000,
                max_rate: 24000,
                channels: 2,
                format: SampleFormatTag::F32,
            },
        ];

        let selection = pick_best_config(&ranges).expect("selection");
        assert_eq!(selection.format, SampleFormatTag::F32);
    }

    #[test]
    fn test_pick_best_config_prefers_mono_over_stereo_at_target() {
        let ranges = vec![
            ConfigRangeSpec {
                min_rate: 24000,
                max_rate: 24000,
                channels: 2,
                format: SampleFormatTag::F32,
            },
            ConfigRangeSpec {
                min_rate: 24000,
                max_rate: 24000,
                channels: 1,
                format: SampleFormatTag::F32,
            },
        ];

        let selection = pick_best_config(&ranges).expect("selection");
        assert_eq!(selection.channels, 1);
    }

    #[test]
    fn test_resamp() {
        let mut resampler = AudioResampler::new(48_000, 1, TARGET_SAMPLE_RATE).unwrap();
        let input = vec![0.0f32; 480];
        let output = resampler.process_samples(&input);
        assert_eq!(output.len(), 240);
    }

    #[test]
    fn test_resamp_stereo_downmix() {
        let mut resampler = AudioResampler::new(TARGET_SAMPLE_RATE, 2, TARGET_SAMPLE_RATE).unwrap();
        let input = vec![1.0f32, 0.0, 1.0, 0.0];
        let output = resampler.process_samples(&input);
        assert_eq!(output, vec![16383, 16383]);
    }

    #[test]
    fn test_resamp_downmix_four_channel() {
        let mut resampler = AudioResampler::new(TARGET_SAMPLE_RATE, 4, TARGET_SAMPLE_RATE).unwrap();
        let input = vec![1.0f32, 0.0, -1.0, 0.5];
        let output = resampler.process_samples(&input);
        assert_eq!(output, vec![4095]);
    }

    #[test]
    fn test_resamp_identity_bypass() {
        let mut resampler = AudioResampler::new(TARGET_SAMPLE_RATE, 1, TARGET_SAMPLE_RATE).unwrap();
        let input = vec![0.0f32; 480];
        let output = resampler.process_samples(&input);
        assert_eq!(output.len(), 480);
    }

    #[test]
    fn test_resamp_f32_to_i16_bounds() {
        let mut resampler = AudioResampler::new(TARGET_SAMPLE_RATE, 1, TARGET_SAMPLE_RATE).unwrap();
        let input = vec![1.0f32, -1.0, 0.0];
        let output = resampler.process_samples(&input);
        assert_eq!(output, vec![32767, -32768, 0]);
    }

    #[test]
    fn test_resamp_upsample_ratio() {
        let mut resampler = AudioResampler::new(8_000, 1, TARGET_SAMPLE_RATE).unwrap();
        let input = vec![0.0f32; 480];
        let output = resampler.process_samples(&input);
        assert_eq!(output.len(), 1440);
    }

    #[test]
    fn test_resamp_empty_input() {
        let mut resampler = AudioResampler::new(48_000, 1, TARGET_SAMPLE_RATE).unwrap();
        let output = resampler.process_samples(&[]);
        assert!(output.is_empty());
    }

    /// Verify that `process_samples` only processes full CHUNK_SAMPLES blocks
    /// and that the caller can carry over the unconsumed tail.
    #[test]
    fn test_resamp_tail_frames_not_processed() {
        let mut resampler = AudioResampler::new(48_000, 1, TARGET_SAMPLE_RATE).unwrap();

        // 500 mono frames → only 480 should be consumed (1 chunk @ 48→24 kHz = 240 out).
        let input = vec![0.5f32; 500];
        let output = resampler.process_samples(&input);
        assert_eq!(
            output.len(),
            240,
            "should produce exactly one chunk of output"
        );

        // Simulate caller carrying over the tail 20 frames + new 460 = 480.
        let mut leftover = input[480..].to_vec(); // 20 frames
        leftover.extend_from_slice(&vec![0.5f32; 460]);
        let output2 = resampler.process_samples(&leftover);
        assert_eq!(
            output2.len(),
            240,
            "carried-over tail should form a full chunk"
        );
    }

    /// Stereo carry-over: verify frame alignment with interleaved channels.
    #[test]
    fn test_resamp_tail_frames_stereo_carry() {
        let mut resampler = AudioResampler::new(48_000, 2, TARGET_SAMPLE_RATE).unwrap();

        // 1000 interleaved stereo samples = 500 frames.
        // Only 480 frames consumed → 20 frames (40 samples) left over.
        let input = vec![0.5f32; 1000];
        let output = resampler.process_samples(&input);
        assert_eq!(output.len(), 240);

        let channels: usize = 2;
        let consumed_frames = (input.len() / channels) / CHUNK_SAMPLES * CHUNK_SAMPLES;
        let leftover_samples = input.len() - consumed_frames * channels;
        assert_eq!(leftover_samples, 40, "20 tail frames * 2 channels");

        // Feed leftover + enough to complete a chunk.
        let mut carry = input[consumed_frames * channels..].to_vec();
        carry.extend_from_slice(&vec![0.5f32; (CHUNK_SAMPLES - 20) * channels]);
        let output2 = resampler.process_samples(&carry);
        assert_eq!(output2.len(), 240);
    }

    /// Sub-chunk inputs that accumulate via external carry should eventually
    /// produce output once a full chunk is assembled.
    #[test]
    fn test_resamp_sub_chunk_accumulation() {
        let mut resampler = AudioResampler::new(48_000, 1, TARGET_SAMPLE_RATE).unwrap();

        let mut carry: Vec<f32> = Vec::new();
        // Feed 100-frame batches; none individually reach CHUNK_SAMPLES.
        for _ in 0..4 {
            carry.extend_from_slice(&vec![0.5f32; 100]);
            let out = resampler.process_samples(&carry);
            assert!(out.is_empty());
            // Drain consumed (0 full chunks consumed, all carried)
            let consumed = (carry.len() / CHUNK_SAMPLES) * CHUNK_SAMPLES;
            carry.drain(..consumed);
        }
        assert_eq!(carry.len(), 400);

        // Feed 80 more → 480 total, exactly one chunk.
        carry.extend_from_slice(&vec![0.5f32; 80]);
        let out = resampler.process_samples(&carry);
        assert_eq!(out.len(), 240);
    }

    // ---- DrainPipeline test helpers ----

    /// Create a DrainPipeline with identity resamplers (24 kHz → 24 kHz, 16 kHz → 16 kHz).
    /// No actual resampling occurs — input passes through with mono downmix + i16 quantization only.
    /// This isolates carry-over, accumulation, and PTT gating from resampler math.
    fn identity_pipeline(channels: usize) -> DrainPipeline {
        let r24 =
            AudioResampler::new(TARGET_SAMPLE_RATE, channels as u16, TARGET_SAMPLE_RATE).unwrap();
        let r16 = AudioResampler::new(16000, channels as u16, 16000).unwrap();
        DrainPipeline::new(r24, r16, channels)
    }

    /// Create a DrainPipeline with realistic 48 kHz stereo → 24 kHz / 16 kHz resamplers.
    fn stereo_48k_pipeline() -> DrainPipeline {
        let r24 = AudioResampler::new(48000, 2, TARGET_SAMPLE_RATE).unwrap();
        let r16 = AudioResampler::new(48000, 2, 16000).unwrap();
        DrainPipeline::new(r24, r16, 2)
    }

    // ---- DrainPipeline unit tests ----

    #[test]
    fn drain_pipeline_carry_over_preserves_tail() {
        let mut pipe = stereo_48k_pipeline();

        // Feed 500 stereo frames (1000 samples). Only 480 frames consumed per path.
        // 20 frames (40 samples) should carry over.
        let raw = vec![0.5f32; 1000];
        let out = pipe.process_raw(&raw, false);

        // Behavioral assertion: preroll produced from the 480 consumed frames
        assert!(
            !out.preroll_samples.is_empty(),
            "preroll should have output from 480 consumed frames"
        );
        // No chunks when PTT off
        assert!(out.chunks_24k.is_empty());
        assert!(out.chunks_16k.is_empty());

        // Internal state: carry-over buffers hold the 20 tail frames
        let (lo24, lo16) = pipe.leftover_lens();
        assert_eq!(lo24, 40, "24k path: 20 tail frames × 2 channels");
        assert_eq!(lo16, 40, "16k path: 20 tail frames × 2 channels");
    }

    #[test]
    fn drain_pipeline_carry_over_accumulates_across_iterations() {
        let mut pipe = stereo_48k_pipeline();

        // Feed 200 frames (400 samples) × 3 = 600 frames total.
        // After iter 1: leftover = 200 frames. After iter 2: leftover = 400.
        // After iter 3: leftover = 600 → consumes 480, leftover = 120.
        for i in 0..2 {
            let raw = vec![0.5f32; 400]; // 200 stereo frames
            let out = pipe.process_raw(&raw, false);
            // Behavioral: no output until we have >= 480 frames
            assert!(
                out.preroll_samples.is_empty(),
                "iteration {i}: not enough frames for a full chunk"
            );
            assert!(out.chunks_24k.is_empty());
            assert!(out.chunks_16k.is_empty());
        }

        // Third iteration: accumulated 600 frames total → consume 480, leave 120
        let raw = vec![0.5f32; 400];
        let out = pipe.process_raw(&raw, false);

        // Behavioral: now we produce output
        assert!(
            !out.preroll_samples.is_empty(),
            "iteration 2: should produce output from accumulated 600 frames"
        );

        // Internal state: verify carry-over math
        let (lo24, lo16) = pipe.leftover_lens();
        assert_eq!(lo24, 120 * 2, "120 tail frames × 2 channels after 600-480");
        assert_eq!(lo16, 120 * 2);
    }

    #[test]
    fn drain_pipeline_dual_rate_produces_both_paths() {
        let mut pipe = stereo_48k_pipeline();

        // Feed exactly 480 stereo frames (960 samples) — one full chunk.
        let raw = vec![0.5f32; 960];
        let out = pipe.process_raw(&raw, true);

        // 24 kHz path: 48k→24k halves the output → 240 samples
        assert_eq!(out.preroll_samples.len(), 240);

        // With PTT active, the 240 resampled samples go into acc_24k.
        // 240 < CHUNK_SAMPLES (480), so no complete chunk yet.
        assert!(
            out.chunks_24k.is_empty(),
            "240 < 480, no complete 24k chunk"
        );

        // 16 kHz path: 48k→16k → 160 samples. 160 < CHUNK_SAMPLES_16K (320).
        assert!(
            out.chunks_16k.is_empty(),
            "160 < 320, no complete 16k chunk"
        );

        // Feed another 480 frames → total resampled: 480 (24k), 320 (16k)
        let out2 = pipe.process_raw(&raw, true);
        assert_eq!(out2.preroll_samples.len(), 240);

        // Now acc_24k has 480 → exactly one chunk
        assert_eq!(out2.chunks_24k.len(), 1);
        assert_eq!(out2.chunks_24k[0].len(), CHUNK_SAMPLES);

        // acc_16k has 320 → exactly one chunk
        assert_eq!(out2.chunks_16k.len(), 1);
        assert_eq!(out2.chunks_16k[0].len(), CHUNK_SAMPLES_16K);
    }

    #[test]
    fn drain_pipeline_ptt_false_produces_no_chunks() {
        let mut pipe = stereo_48k_pipeline();

        // Feed enough data for multiple chunks, PTT off
        let raw = vec![0.5f32; 960 * 4]; // 4 × 480 frames
        let out = pipe.process_raw(&raw, false);

        // Preroll always fills
        assert!(!out.preroll_samples.is_empty());
        // But no chunks emitted
        assert!(out.chunks_24k.is_empty());
        assert!(out.chunks_16k.is_empty());
    }

    #[test]
    fn drain_pipeline_ptt_release_clears_accumulators() {
        let mut pipe = stereo_48k_pipeline();

        // Build up partial accumulators with PTT on
        let raw = vec![0.5f32; 960]; // 480 frames → 240 resampled (partial chunk)
        let out1 = pipe.process_raw(&raw, true);

        // Behavioral: no complete chunks yet but preroll produced
        assert!(!out1.preroll_samples.is_empty());
        assert!(out1.chunks_24k.is_empty(), "240 < 480, no complete chunk");

        // Internal state: accumulators should have partial data
        let (a24, a16) = pipe.acc_lens();
        assert!(a24 > 0, "should have partial 24k accumulator");
        assert!(a16 > 0, "should have partial 16k accumulator");

        // PTT off → accumulators cleared
        let raw2 = vec![0.5f32; 960];
        let out2 = pipe.process_raw(&raw2, false);

        // Behavioral: still produces preroll, no chunks
        assert!(!out2.preroll_samples.is_empty());
        assert!(out2.chunks_24k.is_empty());
        assert!(out2.chunks_16k.is_empty());

        // Internal state: accumulators cleared
        let (a24, a16) = pipe.acc_lens();
        assert_eq!(a24, 0, "24k accumulator cleared on PTT release");
        assert_eq!(a16, 0, "16k accumulator cleared on PTT release");
    }

    #[test]
    fn drain_pipeline_preroll_fills_regardless_of_ptt() {
        let mut pipe = stereo_48k_pipeline();
        let raw = vec![0.5f32; 960]; // 480 stereo frames

        let out_off = pipe.process_raw(&raw, false);
        assert!(
            !out_off.preroll_samples.is_empty(),
            "preroll fills with PTT off"
        );

        // Reset pipeline for clean comparison
        let mut pipe2 = stereo_48k_pipeline();
        let out_on = pipe2.process_raw(&raw, true);
        assert_eq!(
            out_off.preroll_samples.len(),
            out_on.preroll_samples.len(),
            "preroll output identical regardless of PTT"
        );
    }

    #[test]
    fn drain_pipeline_chunks_are_exact_size() {
        let mut pipe = stereo_48k_pipeline();

        // Feed enough for several complete chunks on both paths
        // 480 frames @ 48k stereo → 240 @ 24k, 160 @ 16k per iteration.
        // Need 2 iterations for one 24k chunk (480), 2 for one 16k chunk (320).
        // Feed 10 iterations' worth at once: 4800 frames (9600 samples).
        let raw = vec![0.5f32; 9600];
        let out = pipe.process_raw(&raw, true);

        for (i, chunk) in out.chunks_24k.iter().enumerate() {
            assert_eq!(
                chunk.len(),
                CHUNK_SAMPLES,
                "24k chunk {i} should be exactly {CHUNK_SAMPLES}"
            );
        }
        for (i, chunk) in out.chunks_16k.iter().enumerate() {
            assert_eq!(
                chunk.len(),
                CHUNK_SAMPLES_16K,
                "16k chunk {i} should be exactly {CHUNK_SAMPLES_16K}"
            );
        }
    }

    #[test]
    fn drain_pipeline_empty_input_is_noop() {
        let mut pipe = stereo_48k_pipeline();
        let out = pipe.process_raw(&[], true);
        assert!(out.preroll_samples.is_empty());
        assert!(out.chunks_24k.is_empty());
        assert!(out.chunks_16k.is_empty());
        assert_eq!(pipe.leftover_lens(), (0, 0));
    }

    #[test]
    fn drain_pipeline_identity_mono_passthrough() {
        let mut pipe = identity_pipeline(1);

        // CHUNK_SAMPLES mono samples → identity resampler produces CHUNK_SAMPLES output
        let raw = vec![0.5f32; CHUNK_SAMPLES];
        let out = pipe.process_raw(&raw, true);

        // Identity 24k: 480 in → 480 out
        assert_eq!(out.preroll_samples.len(), CHUNK_SAMPLES);

        // With PTT active, 480 samples fills exactly one 24k chunk
        assert_eq!(out.chunks_24k.len(), 1);
        assert_eq!(out.chunks_24k[0].len(), CHUNK_SAMPLES);

        // Identity 16k: 480 in → 480 out → exceeds CHUNK_SAMPLES_16K (320)
        // Produces 1 complete 16k chunk with 160 remaining in accumulator (C2)
        assert_eq!(out.chunks_16k.len(), 1, "480 > 320, one complete 16k chunk");
        assert_eq!(out.chunks_16k[0].len(), CHUNK_SAMPLES_16K);
        let (_, a16) = pipe.acc_lens();
        assert_eq!(a16, 160, "480 - 320 = 160 leftover in 16k accumulator");
    }

    #[test]
    fn drain_pipeline_native_split_matches_single_batch() {
        let raw: Vec<_> = (0..480).map(|i| i as f32 / 480.0).collect();
        for (rate, pending) in [(24_000, (0, 240)), (16_000, (240, 0))] {
            let pipeline = || {
                DrainPipeline::new(
                    AudioResampler::new(rate, 1, TARGET_SAMPLE_RATE).unwrap(),
                    AudioResampler::new(rate, 1, 16_000).unwrap(),
                    1,
                )
            };
            let mut once = pipeline();
            let expected = once.process_raw(&raw, true);

            let mut split = pipeline();
            let first = split.process_raw(&raw[..240], true);
            assert_eq!(split.leftover_lens(), pending);
            assert!(first.chunks_24k.is_empty() && first.chunks_16k.is_empty());
            let second = split.process_raw(&raw[240..], true);
            assert_eq!(
                [first.preroll_samples, second.preroll_samples].concat(),
                expected.preroll_samples
            );
            assert_eq!(second.chunks_24k, expected.chunks_24k);
            assert_eq!(second.chunks_16k, expected.chunks_16k);
            assert_eq!(split.acc_16k_snapshot(), once.acc_16k_snapshot());
            assert_eq!(split.acc_24k_snapshot(), once.acc_24k_snapshot());
            assert_eq!(split.leftover_lens(), (0, 0));
        }
    }

    #[test]
    fn drain_pipeline_native_keeps_only_incomplete_stereo_frame_across_ptt_press() {
        let mut pipe = identity_pipeline(2);
        let idle = pipe.process_raw(&[-0.5, -0.5, 0.25], false);
        assert_eq!(idle.preroll_samples, [pcm16(-0.5)]);
        assert_eq!(pipe.leftover_lens(), (1, 1));
        assert_eq!(pipe.acc_lens(), (0, 0));

        let active = pipe.process_raw(&[0.75], true);
        assert_eq!(active.preroll_samples, [pcm16(0.5)]);
        assert_eq!(pipe.acc_24k_snapshot(), &[pcm16(0.5)]);
        assert_eq!(pipe.acc_16k_snapshot(), &[pcm16(0.5)]);
        assert_eq!(pipe.leftover_lens(), (0, 0));
    }

    #[test]
    fn drain_pipeline_ptt_press_mid_stream_starts_accumulating() {
        let mut pipe = stereo_48k_pipeline();

        // Iteration 1: PTT off — preroll fills, no chunks
        let raw = vec![0.5f32; 960];
        let out1 = pipe.process_raw(&raw, false);
        assert!(!out1.preroll_samples.is_empty());
        assert!(out1.chunks_24k.is_empty());
        assert!(out1.chunks_16k.is_empty());

        // Iteration 2: PTT on — accumulator starts from scratch (was cleared)
        let out2 = pipe.process_raw(&raw, true);
        assert!(!out2.preroll_samples.is_empty());
        // No complete chunks yet (240 < 480), but accumulator building
        assert!(out2.chunks_24k.is_empty());

        // Internal state: accumulators should have partial data (240 samples for 24k)
        let (a24, _) = pipe.acc_lens();
        assert!(a24 > 0, "accumulator should be building after PTT press");
    }

    #[test]
    fn drain_pipeline_large_input_produces_multiple_chunks() {
        let mut pipe = stereo_48k_pipeline();

        // 4800 frames @ 48k stereo → 2400 samples @ 24k → 5 chunks of 480
        // 4800 frames @ 48k stereo → 1600 samples @ 16k → 5 chunks of 320
        let raw = vec![0.5f32; 4800 * 2];
        let out = pipe.process_raw(&raw, true);

        // 4800 frames → 10 chunks consumed (10 × 480), 0 leftover
        // Each 480-frame input chunk → 240 output samples @ 24k
        // 10 × 240 = 2400 accumulated → 5 complete chunks of 480
        assert_eq!(
            out.chunks_24k.len(),
            5,
            "should produce 5 × 480 = 2400 samples"
        );

        // 10 × 160 = 1600 accumulated @ 16k → 5 complete chunks of 320
        assert_eq!(
            out.chunks_16k.len(),
            5,
            "should produce 5 × 320 = 1600 samples"
        );
    }

    #[test]
    fn drain_pipeline_ptt_rapid_cycle_resets_cleanly() {
        let mut pipe = stereo_48k_pipeline();
        let raw = vec![0.5f32; 960]; // 480 stereo frames

        // Phase 1: PTT on → build partial accumulator (240 < 480)
        let out1 = pipe.process_raw(&raw, true);
        assert!(!out1.preroll_samples.is_empty());
        assert!(out1.chunks_24k.is_empty(), "240 < 480, no complete chunk");
        let (a24_before, _) = pipe.acc_lens();
        assert!(a24_before > 0, "accumulator should have partial data");

        // Phase 2: PTT off → accumulators cleared
        let out2 = pipe.process_raw(&raw, false);
        assert!(!out2.preroll_samples.is_empty());
        assert!(out2.chunks_24k.is_empty());
        let (a24_cleared, a16_cleared) = pipe.acc_lens();
        assert_eq!(a24_cleared, 0, "24k accumulator cleared on PTT release");
        assert_eq!(a16_cleared, 0, "16k accumulator cleared on PTT release");

        // Phase 3: PTT on again → accumulation restarts from zero
        let out3 = pipe.process_raw(&raw, true);
        assert!(!out3.preroll_samples.is_empty());
        assert!(out3.chunks_24k.is_empty(), "fresh accumulation, 240 < 480");

        // Verify accumulator restarted from zero (not restored from carry-over)
        let (a24_restarted, _) = pipe.acc_lens();
        assert_eq!(
            a24_restarted, a24_before,
            "accumulator should have same partial data as first press"
        );
    }

    #[test]
    fn drain_pipeline_single_sample_input() {
        let mut pipe = stereo_48k_pipeline();

        // Minimum non-empty input: 1 f32 sample (half a stereo frame).
        // Not enough for any processing — goes entirely to carry-over.
        let raw = vec![0.5f32; 1];
        let out = pipe.process_raw(&raw, true);

        // No output: 1 sample is far below the 480-frame chunk threshold
        assert!(out.preroll_samples.is_empty());
        assert!(out.chunks_24k.is_empty());
        assert!(out.chunks_16k.is_empty());

        // Carry-over preserves the single sample
        let (lo24, lo16) = pipe.leftover_lens();
        assert_eq!(lo24, 1, "single sample preserved in 24k carry-over");
        assert_eq!(lo16, 1, "single sample preserved in 16k carry-over");
    }
}
