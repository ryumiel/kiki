use super::owner::{Owner, OwnerTable};
use super::playback_diagnostics::PlaybackDiagnostics;
use super::{release_native_stream, NativeStream};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use parking_lot::Mutex;
use ringbuf::traits::Observer as _;
use ringbuf::traits::{Consumer as _, Producer as _, Split as _};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use super::AudioAdmission;
use crate::{error::PlaybackError, AudioError, RuntimeError};

/// SPSC ring buffer capacity per lane (1 second at 48 kHz).
///
/// The Rio lane uses a dedicated drain thread that paces the transfer from
/// an unbounded `VecDeque` into this ring buffer, so the capacity only needs
/// to cover the gap between drain cycles and CPAL callback pops.
/// SFX/System lanes push directly and need a larger buffer to hold
/// multi-second voice clips without truncation (3 s at 48 kHz).
const RING_BUFFER_SAMPLES: usize = 48_000;
const PASSTHROUGH_RING_BUFFER_SAMPLES: usize = 144_000;
const DEFAULT_SOURCE_RATE: u32 = 24_000;
const DEFAULT_PLAYBACK_CHUNK: usize = 480;
const RIO_SINC_LENGTH: usize = 256;
const FAULT_CAPACITY: usize = 8;
type TimedOutput = Box<dyn FnMut(&mut [f32], Option<cpal::OutputStreamTimestamp>) + Send>;

#[cfg(all(any(windows, target_os = "macos"), test))]
pub(crate) struct TimedTestOutput {
    pub(crate) samples: TimedOutput,
    pub(crate) fault: Box<dyn FnMut(cpal::StreamError) + Send>,
}

// The native error callback owns the producer. Accepted errors are moved into
// preallocated storage; only overflow destroys an error on that thread.
struct FaultWriter<T> {
    producer: HeapProd<T>,
    latched: Arc<AtomicBool>,
    overflow: Arc<AtomicU64>,
}
struct FaultReader<T> {
    consumer: Mutex<HeapCons<T>>,
    capacity: usize,
    latched: Arc<AtomicBool>,
    overflow: Arc<AtomicU64>,
    last: Mutex<Option<String>>,
}
fn fault_mailbox<T>(capacity: usize) -> (FaultWriter<T>, FaultReader<T>) {
    let (producer, consumer) = HeapRb::<T>::new(capacity).split();
    let latched = Arc::new(AtomicBool::new(false));
    let overflow = Arc::new(AtomicU64::new(0));
    (
        FaultWriter {
            producer,
            latched: latched.clone(),
            overflow: overflow.clone(),
        },
        FaultReader {
            consumer: Mutex::new(consumer),
            capacity,
            latched,
            overflow,
            last: Mutex::new(None),
        },
    )
}
impl<T> FaultWriter<T> {
    fn publish(&mut self, error: T) {
        self.latched.store(true, Ordering::Release);
        if let Err(error) = self.producer.try_push(error) {
            self.overflow.fetch_add(1, Ordering::Relaxed);
            drop(error);
        }
    }
}
impl<T: std::fmt::Display> FaultReader<T> {
    fn has_error(&self) -> bool {
        self.latched.load(Ordering::Acquire)
    }
    fn last_error(&self) -> Option<String> {
        let mut consumer = self.consumer.lock();
        let mut last = self.last.lock();
        for _ in 0..self.capacity {
            let Some(error) = consumer.try_pop() else {
                break;
            };
            log::error!("[audio] output stream error: {error}");
            *last = Some(error.to_string());
        }
        let overflow = self.overflow.swap(0, Ordering::Relaxed);
        if overflow != 0 {
            log::warn!("[audio] coalesced {overflow} output stream errors");
        }
        last.clone()
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub enum AudioLane {
    Rio,
    Sfx,
    System,
}

#[derive(Clone, Copy, Debug)]
enum RioEntry {
    Sample(Owner, f32),
    End(Owner),
    #[cfg(any(windows, target_os = "macos"))]
    EstimatedEnd(Owner),
    Marker(Owner, u32),
}

impl RioEntry {
    fn owner(self) -> Owner {
        match self {
            Self::Sample(owner, _) | Self::End(owner) | Self::Marker(owner, _) => owner,
            #[cfg(any(windows, target_os = "macos"))]
            Self::EstimatedEnd(owner) => owner,
        }
    }
}

// Checkpoint timing is used by the Windows callback and the portable test mixer.
#[cfg(any(windows, test))]
const MATURITY_CAPACITY: usize = 64;

#[cfg(any(windows, test))]
#[derive(Clone, Copy)]
struct PendingCheckpoint {
    owner: Owner,
    ticks: u32,
    deadline: Option<Instant>,
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy)]
struct CheckpointProfile {
    rate: u32,
    channels: usize,
    min_frames: usize,
    max_frames: usize,
    max_gap: Duration,
}
// Diagnostic builds may supply an exact measured endpoint profile here.
// Shipped builds deliberately have no qualified profiles.
#[cfg(windows)]
fn qualified_profile(
    _endpoint: Option<&str>,
    _rate: u32,
    _channels: usize,
) -> Option<CheckpointProfile> {
    None
}

#[cfg(any(windows, test))]
struct CheckpointMaturity {
    entries: [Option<PendingCheckpoint>; MATURITY_CAPACITY],
    profile: Option<CheckpointProfile>,
    previous: Option<Instant>,
}
#[cfg(any(windows, test))]
impl CheckpointMaturity {
    fn new() -> Self {
        Self {
            entries: [None; MATURITY_CAPACITY],
            profile: None,
            previous: None,
        }
    }
    fn candidate(profile: CheckpointProfile) -> Self {
        Self {
            entries: [None; MATURITY_CAPACITY],
            profile: Some(profile),
            previous: None,
        }
    }
    fn start(
        &mut self,
        now: Instant,
        frames: usize,
        rate: u32,
        channels: usize,
        owners: &OwnerTable,
    ) {
        let Some(profile) = self.profile else {
            return;
        };
        if !owners.route_healthy()
            || rate != profile.rate
            || channels != profile.channels
            || frames < profile.min_frames
            || frames > profile.max_frames
            || self.previous.is_some_and(|last| {
                now.checked_duration_since(last)
                    .is_none_or(|gap| gap > profile.max_gap)
            })
        {
            #[cfg(windows)]
            owners.invalidate_checkpoint_route();
            #[cfg(not(windows))]
            owners.revoke_route();
            self.profile = None;
            self.entries.fill(None);
            return;
        }
        self.previous = Some(now);
        for entry in &mut self.entries {
            if entry
                .is_some_and(|candidate| candidate.deadline.is_some_and(|deadline| now >= deadline))
            {
                let candidate = entry.take().expect("checked entry");
                owners.publish_checkpoint(candidate.owner, candidate.ticks);
            }
        }
    }
    fn marker(&mut self, owner: Owner, ticks: u32) {
        if self.profile.is_none() {
            return;
        }
        if let Some(slot) = self.entries.iter_mut().find(|slot| slot.is_none()) {
            *slot = Some(PendingCheckpoint {
                owner,
                ticks,
                deadline: None,
            });
        }
    }
    fn finish(&mut self, now: Instant, frames: usize, rate: u32, owners: &OwnerTable) {
        if self.profile.is_none() {
            return;
        }
        let duration = (frames as u128)
            .checked_mul(1_000_000_000)
            .and_then(|n| n.checked_add(u128::from(rate).checked_sub(1)?))
            .and_then(|n| n.checked_div(u128::from(rate)))
            .and_then(|n| u64::try_from(n).ok())
            .and_then(|n| Duration::from_nanos(n).checked_mul(2))
            .and_then(|duration| now.checked_add(duration));
        if duration.is_none() {
            #[cfg(windows)]
            owners.invalidate_checkpoint_route();
            #[cfg(not(windows))]
            owners.revoke_route();
            self.profile = None;
        }
        for entry in &mut self.entries {
            if entry.is_some_and(|candidate| candidate.deadline.is_none()) {
                if let Some(deadline) = duration {
                    entry.as_mut().unwrap().deadline = Some(deadline);
                } else {
                    *entry = None;
                }
            }
        }
    }
}

#[cfg(any(windows, target_os = "macos"))]
#[derive(Clone, Copy)]
struct EstimatedOwner {
    owner: Owner,
    last_frame: Option<usize>,
    expires: Option<cpal::StreamInstant>,
    ended: bool,
    invalid: bool,
}

#[cfg(any(windows, target_os = "macos"))]
struct EstimatedPlayback {
    owners: [Option<EstimatedOwner>; super::owner::OWNER_CAPACITY],
    previous: Option<cpal::StreamInstant>,
    timestamp: Option<cpal::OutputStreamTimestamp>,
}

#[cfg(any(windows, target_os = "macos"))]
impl EstimatedPlayback {
    fn new() -> Self {
        Self {
            owners: [None; super::owner::OWNER_CAPACITY],
            previous: None,
            timestamp: None,
        }
    }

    fn begin(&mut self, timestamp: Option<cpal::OutputStreamTimestamp>, table: &OwnerTable) {
        self.timestamp = timestamp.filter(|value| {
            value.playback >= value.callback
                && self
                    .previous
                    .is_none_or(|previous| value.callback > previous)
        });
        if let Some(value) = timestamp {
            self.previous = Some(value.callback);
        }
        if self.timestamp.is_none() {
            table.invalidate_estimated_completions();
        }
        for slot in &mut self.owners {
            let Some(entry) = slot else { continue };
            match self.timestamp {
                Some(now)
                    if entry.ended
                        && !entry.invalid
                        && entry.expires.is_some_and(|end| now.callback > end) =>
                {
                    table.publish_estimated_completion(entry.owner);
                    *slot = None;
                }
                None => entry.invalid = true,
                _ => {}
            }
        }
    }

    fn frame(&mut self, owner: Owner, frame: usize) {
        let slot = &mut self.owners[owner.slot];
        let entry = match slot {
            Some(entry) if entry.owner == owner => entry,
            slot => slot.insert(EstimatedOwner {
                owner,
                last_frame: None,
                expires: None,
                ended: false,
                invalid: self.timestamp.is_none(),
            }),
        };
        entry.last_frame = Some(frame);
    }

    fn end(&mut self, owner: Owner, estimated: bool) {
        let slot = &mut self.owners[owner.slot];
        if let Some(entry) = slot.as_mut().filter(|entry| entry.owner == owner) {
            if estimated {
                entry.ended = true;
            } else {
                *slot = None;
            }
        }
    }

    fn finish(&mut self, rate: u32) {
        for entry in self.owners.iter_mut().flatten() {
            let Some(index) = entry.last_frame.take() else {
                continue;
            };
            if entry.invalid || rate == 0 {
                entry.invalid = true;
                continue;
            }
            let nanos = ((index as u128 + 1) * 1_000_000_000).div_ceil(u128::from(rate));
            let expires = u64::try_from(nanos)
                .ok()
                .and_then(|nanos| self.timestamp?.playback.add(Duration::from_nanos(nanos)));
            if expires.is_none() || expires < entry.expires {
                entry.invalid = true;
            } else {
                entry.expires = expires;
            }
        }
    }
}

// Selection is bounded by a callback-wide budget, including discarded entries.
fn select_rio_sample(
    consumer: &mut HeapCons<RioEntry>,
    owners: &OwnerTable,
    budget: &mut usize,
    #[cfg(any(windows, test))] maturity: &mut CheckpointMaturity,
    mut end: impl FnMut(Owner, bool),
) -> Option<(Owner, f32)> {
    while *budget > 0 {
        let entry = consumer.try_pop()?;
        owners.removed(true);
        *budget -= 1;
        match entry {
            RioEntry::Sample(owner, sample) if owners.selects_sample(owner) => {
                return Some((owner, sample))
            }
            RioEntry::End(owner) => {
                owners.drain(owner);
                end(owner, false);
            }
            #[cfg(any(windows, target_os = "macos"))]
            RioEntry::EstimatedEnd(owner) => {
                let drained = owners.drain(owner);
                end(owner, drained);
            }
            RioEntry::Marker(_owner, _ticks) => {
                #[cfg(any(windows, test))]
                maturity.marker(_owner, _ticks);
            }
            _ => {}
        }
    }
    None
}

fn extract_pending(pending: &Mutex<VecDeque<RioEntry>>) -> VecDeque<RioEntry> {
    std::mem::take(&mut *pending.lock())
}

// A validated entry can race retirement before this push. Its tag makes that
// race harmless because selection checks the owner word again in the callback.
fn push_extracted(producer: &mut HeapProd<RioEntry>, entry: RioEntry) -> Result<(), RioEntry> {
    producer.try_push(entry)
}

// ── Rio write target ────────────────────────────────────────────────

/// How resampled f32 samples reach the SPSC ring buffer.
enum RioWriteTarget {
    /// Direct push to SPSC producer (test mode — synchronous, no drain thread).
    Direct(HeapProd<RioEntry>),
    /// Push to shared `VecDeque`; a dedicated drain thread feeds the SPSC
    /// ring buffer with backpressure (parks when full, zero sample drops).
    Pending {
        pending: Arc<Mutex<VecDeque<RioEntry>>>,
        drain_thread: Arc<thread::Thread>,
    },
}

/// Writer-side state for the Rio audio lane.
///
/// Extracted from `AudioMixer` during construction so that `MixerHandle` can
/// own the Rio pipeline independently behind a single `Mutex<RioWriteState>`.
/// The CPAL callback never touches this struct — it only reads from the
/// corresponding SPSC ring buffer consumer.
pub struct RioWriteState {
    diagnostics: Arc<PlaybackDiagnostics>,
    target: RioWriteTarget,
    owners: Arc<OwnerTable>,
    current: Option<Owner>,
    #[cfg(any(windows, target_os = "macos"))]
    estimated: Option<EstimatedWrite>,
    produced: bool,
    checkpoint_candidate: bool,
    checkpoint_valid: bool,
    real_processed: u64,
    output_frames: u64,
    last_marker_source: u64,
    pub(crate) resampler: Option<SincFixedIn<f64>>,
    pub(crate) leftover: Vec<f64>,
    pub(crate) playback_chunk: usize,
    pub(crate) drops: Arc<AtomicU64>,
    /// Device sample rate — used to compute pending-warn threshold and log duration.
    device_sample_rate: u32,
    /// Rate-limits the pending-buffer-large warning to fire only once per
    /// stall episode.  Reset to `false` in [`flush`] so a new episode logs.
    pending_warned: AtomicBool,
    #[cfg(test)]
    finalization_error: Option<Box<dyn std::error::Error + Send + Sync>>,
}

#[cfg(any(windows, target_os = "macos"))]
#[derive(Default)]
struct EstimatedWrite {
    source_frames: usize,
    phase: ResamplePhase,
}

#[cfg(any(windows, target_os = "macos"))]
#[derive(Clone, Copy)]
struct ResamplePhase {
    index: f64,
    block_start: usize,
}

#[cfg(any(windows, target_os = "macos"))]
impl Default for ResamplePhase {
    fn default() -> Self {
        Self {
            index: -((RIO_SINC_LENGTH / 2) as f64),
            block_start: 0,
        }
    }
}

#[cfg(any(windows, target_os = "macos"))]
impl ResamplePhase {
    fn record_block(&mut self, frames: usize, block: usize, step: f64) {
        // Mirror the fixed-rate SincFixedIn index from the pinned Rubato version.
        // Multiplying the frame count by step changes rounding at the input end.
        for _ in 0..frames {
            self.index += step;
        }
        self.next_block(block);
    }

    fn next_block(&mut self, block: usize) {
        self.index -= block as f64;
        self.block_start += block;
    }

    fn source_end(&self, source_frames: usize) -> f64 {
        source_frames as f64 - self.block_start as f64
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn resampler_step(rate: u32) -> f64 {
    1.0 / (f64::from(rate) / f64::from(DEFAULT_SOURCE_RATE))
}

#[cfg(any(windows, target_os = "macos"))]
fn flush_estimated_tail(
    resampler: &mut SincFixedIn<f64>,
    write: &EstimatedWrite,
    rate: u32,
    leftover: &[f64],
) -> Result<Vec<f32>, PlaybackError> {
    fn invalid_tail() -> PlaybackError {
        PlaybackError::Finalization {
            source: Box::new(std::io::Error::other(
                "could not track resampler playback extent",
            )),
        }
    }
    if write.source_frames == 0 {
        return Ok(Vec::new());
    }
    let mut phase = write.phase;
    let step = resampler_step(rate);
    let block = resampler.input_frames_next();
    let mut tail = Vec::new();
    let mut input = (!leftover.is_empty()).then_some([leftover]);
    let chunks = 1 + usize::from(input.is_some());
    for _ in 0..chunks {
        let source_end = phase.source_end(write.source_frames);
        if phase.index + step >= source_end {
            break;
        }
        let output = resampler
            .process_partial(input.take().as_ref().map(|channels| &channels[..]), None)
            .map_err(|source| PlaybackError::Finalization {
                source: Box::new(source),
            })?;
        let samples = output.first().ok_or_else(invalid_tail)?;
        // The first linear interpolation window starts at floor(index).
        // When both windows start beyond the source, this frame is padding.
        for &sample in samples {
            phase.index += step;
            if phase.index < source_end {
                tail.push(sample as f32);
            } else if sample != 0.0 {
                return Err(invalid_tail());
            }
        }
        phase.next_block(block);
    }
    if phase.index + step >= phase.source_end(write.source_frames) {
        Ok(tail)
    } else {
        Err(invalid_tail())
    }
}

impl RioWriteState {
    #[cfg(test)]
    fn enable_checkpoint_candidate(&mut self) {
        self.checkpoint_candidate = true;
    }

    pub(super) fn owner_table(&self) -> Arc<OwnerTable> {
        self.owners.clone()
    }

    pub(super) fn begin(&mut self, owner: Owner) -> Result<(), PlaybackError> {
        if self.current.is_some() {
            return Err(PlaybackError::AlreadyOpen);
        }
        self.owners.assign(owner);
        self.current = Some(owner);
        #[cfg(any(windows, target_os = "macos"))]
        {
            self.estimated = None;
        }
        self.produced = false;
        self.checkpoint_valid = true;
        self.real_processed = 0;
        self.output_frames = 0;
        self.last_marker_source = 0;
        Ok(())
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(super) fn begin_estimated(&mut self, owner: Owner) -> Result<(), PlaybackError> {
        self.begin(owner)?;
        self.estimated = Some(EstimatedWrite::default());
        Ok(())
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(super) fn estimated_source_samples(&self) -> Option<u64> {
        self.estimated
            .as_ref()
            .map(|write| write.source_frames as u64)
    }

    pub(super) fn is_current(&self, owner: Owner) -> bool {
        self.current == Some(owner)
    }

    pub(super) fn has_produced(&self) -> bool {
        self.produced
    }

    #[cfg(test)]
    pub(super) fn inject_finalization_error(
        &mut self,
        source: Box<dyn std::error::Error + Send + Sync>,
    ) {
        self.finalization_error = Some(source);
    }

    pub(super) fn abort_owner(&mut self, owner: Owner, reason: super::owner::AbortReason) {
        self.owners.abort(owner, reason);
        if self.current == Some(owner) {
            self.diagnostics.flushed();
            self.diagnostics.report("abort");
            self.current = None;
            self.leftover.clear();
            if let Some(resampler) = self.resampler.as_mut() {
                resampler.reset();
            }
        }
    }

    pub(super) fn record_lock_wait(&self, duration_us: u64) {
        self.diagnostics.lock_wait(duration_us);
    }

    /// Decode PCM-16 bytes, resample (if needed), and push toward the SPSC
    /// ring buffer.  In production the samples land in an unbounded VecDeque
    /// and the drain thread feeds them to the ring buffer with backpressure.
    pub fn write_samples(&mut self, pcm16: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
        if self.current.is_none() {
            return Err("no owned audio writer".into());
        }
        #[cfg(any(windows, target_os = "macos"))]
        if self.estimated.is_some() && !pcm16.len().is_multiple_of(2) {
            return Err("incomplete PCM sample".into());
        }
        if pcm16.len() < 2 {
            return Ok(());
        }

        let write_started = Instant::now();
        self.diagnostics.begin_write(pcm16.len());
        let samples_i16: Vec<i16> = pcm16
            .as_chunks::<2>()
            .0
            .iter()
            .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();

        let mut processed = 0usize;
        if let Some(resampler) = self.resampler.as_mut() {
            let samples_f64: Vec<f64> = samples_i16.iter().map(|&s| s as f64 / 32768.0).collect();
            self.leftover.extend_from_slice(&samples_f64);

            let chunk_size = self.playback_chunk;
            let mut resampled_f32: Vec<f32> = Vec::new();
            while self.leftover.len() >= chunk_size {
                let chunk: Vec<f64> = self.leftover.drain(..chunk_size).collect();
                let resampled = resampler
                    .process(&[chunk], None)
                    .map_err(|e| -> Box<dyn std::error::Error> { Box::new(e) })?;
                processed += chunk_size;
                if let Some(channel) = resampled.first() {
                    #[cfg(any(windows, target_os = "macos"))]
                    if let Some(write) = &mut self.estimated {
                        write.phase.record_block(
                            channel.len(),
                            chunk_size,
                            resampler_step(self.device_sample_rate),
                        );
                    }
                    resampled_f32.extend(channel.iter().map(|&s| s as f32));
                }
            }
            if !resampled_f32.is_empty() {
                self.push_f32(&resampled_f32);
            }
            self.account_checkpoint(processed, resampled_f32.len());
        } else {
            let f32_samples: Vec<f32> = samples_i16.iter().map(|&s| s as f32 / 32768.0).collect();
            self.push_f32(&f32_samples);
            self.account_checkpoint(f32_samples.len(), f32_samples.len());
        }
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(write) = &mut self.estimated {
            write.source_frames = write
                .source_frames
                .checked_add(samples_i16.len())
                .ok_or("too many source samples")?;
        }

        self.diagnostics
            .wrote(write_started.elapsed().as_micros() as u64);
        Ok(())
    }

    /// Flush the resampler leftover (padding to chunk size), push any final
    /// resampled audio, and reset the resampler.
    pub(super) fn finish(&mut self) -> Result<(), PlaybackError> {
        #[cfg(test)]
        if let Some(source) = self.finalization_error.take() {
            return Err(PlaybackError::Finalization { source });
        }
        let final_real = self.leftover.len();
        let final_samples = if let Some(resampler) = self.resampler.as_mut() {
            let mut result = Vec::new();
            #[cfg(any(windows, target_os = "macos"))]
            if let Some(write) = self.estimated.as_ref() {
                result = flush_estimated_tail(
                    resampler,
                    write,
                    self.device_sample_rate,
                    &self.leftover,
                )?;
                self.leftover.clear();
            }
            if !self.leftover.is_empty() {
                let chunk_size = self.playback_chunk;
                self.leftover.resize(chunk_size, 0.0);
                let chunk = std::mem::take(&mut self.leftover);
                let resampled = resampler.process(&[chunk], None).map_err(|source| {
                    PlaybackError::Finalization {
                        source: Box::new(source),
                    }
                })?;
                if let Some(channel) = resampled.first() {
                    result.extend(channel.iter().map(|&s| s as f32));
                }
            }
            resampler.reset();
            result
        } else {
            self.leftover.clear();
            Vec::new()
        };
        if !final_samples.is_empty() {
            self.push_f32(&final_samples);
            self.account_checkpoint(final_real, final_samples.len());
        }
        if let Some(owner) = self.current.take() {
            let end = RioEntry::End(owner);
            #[cfg(any(windows, target_os = "macos"))]
            let end = if self.estimated.is_some() {
                RioEntry::EstimatedEnd(owner)
            } else {
                end
            };
            if !self.owners.seal(owner) || !self.push_entry(end) {
                return Err(PlaybackError::EndQueue);
            }
        }
        self.diagnostics.final_received();
        self.diagnostics.report("sender_final");
        Ok(())
    }

    /// Discard writer-side state and signal the CPAL callback + drain thread
    /// to discard buffered audio.
    #[cfg(test)]
    pub fn flush(&mut self) {
        self.diagnostics.flushed();
        self.diagnostics.report("flush");
        self.leftover.clear();
        if let Some(resampler) = self.resampler.as_mut() {
            resampler.reset();
        }
        if let Some(owner) = self.current.take() {
            self.owners
                .abort(owner, super::owner::AbortReason::Interrupted);
        }
        self.pending_warned.store(false, Ordering::Relaxed);
    }

    /// Push resampled f32 samples toward the SPSC ring buffer.
    fn push_f32(&mut self, samples: &[f32]) {
        self.produced |= !samples.is_empty();
        self.diagnostics.produced(samples.len());
        let owner = self.current.expect("owned audio writer");
        match &mut self.target {
            RioWriteTarget::Direct(producer) => {
                for &s in samples {
                    self.owners.queued(1);
                    if producer.try_push(RioEntry::Sample(owner, s)).is_err() {
                        self.owners.removed(false);
                        self.drops.fetch_add(1, Ordering::Relaxed);
                        self.checkpoint_valid = false;
                        self.owners.invalidate_checkpoint(owner);
                    }
                }
            }
            RioWriteTarget::Pending {
                pending,
                drain_thread,
            } => {
                let mut p = pending.lock();
                self.owners.queued(samples.len() as u64);
                p.extend(
                    samples
                        .iter()
                        .copied()
                        .map(|sample| RioEntry::Sample(owner, sample)),
                );
                self.diagnostics
                    .pending_samples
                    .store(p.len() as u64, Ordering::Relaxed);
                // Warn once when pending first exceeds 3 seconds at device rate.
                // Uses fetch_or to log only on the 0→1 transition, avoiding log spam.
                let warn_threshold = self.device_sample_rate as usize * 3;
                if p.len() > warn_threshold
                    && !self.pending_warned.fetch_or(true, Ordering::Relaxed)
                {
                    log::warn!(
                        "[audio] Rio pending buffer large: {} samples ({:.1}s) — output device may be stalled",
                        p.len(),
                        p.len() as f64 / self.device_sample_rate as f64
                    );
                }
                drop(p);
                drain_thread.unpark();
            }
        }
    }

    fn account_checkpoint(&mut self, real: usize, frames: usize) {
        if !self.checkpoint_candidate || !self.checkpoint_valid {
            return;
        }
        let Some(real_total) = self.real_processed.checked_add(real as u64) else {
            self.invalidate_checkpoint();
            return;
        };
        let Some(output_total) = self.output_frames.checked_add(frames as u64) else {
            self.invalidate_checkpoint();
            return;
        };
        self.real_processed = real_total;
        self.output_frames = output_total;
        let delay = self
            .resampler
            .as_ref()
            // Rubato truncates its fractional delay; one extra frame is conservative.
            .map_or(0, |r| r.output_delay() as u64 + 1);
        let Some(converted) = output_total
            .saturating_sub(delay)
            .checked_mul(u64::from(DEFAULT_SOURCE_RATE))
            .and_then(|v| v.checked_div(u64::from(self.device_sample_rate)))
        else {
            self.invalidate_checkpoint();
            return;
        };
        let source = converted.min(real_total) / 240 * 240;
        if source.saturating_sub(self.last_marker_source) < 480 {
            return;
        }
        let Ok(ticks) = u32::try_from(source / 240) else {
            self.invalidate_checkpoint();
            return;
        };
        if ticks > 0xffffff {
            self.invalidate_checkpoint();
            return;
        }
        let owner = self.current.expect("owned audio writer");
        if self.push_entry(RioEntry::Marker(owner, ticks)) {
            self.last_marker_source = source;
        }
    }

    fn invalidate_checkpoint(&mut self) {
        self.checkpoint_valid = false;
        if let Some(owner) = self.current {
            self.owners.invalidate_checkpoint(owner);
        }
    }

    fn push_entry(&mut self, entry: RioEntry) -> bool {
        self.produced = true;
        match &mut self.target {
            RioWriteTarget::Direct(producer) => {
                self.owners.queued(1);
                if producer.try_push(entry).is_err() {
                    self.owners.removed(false);
                    false
                } else {
                    true
                }
            }
            RioWriteTarget::Pending {
                pending,
                drain_thread,
            } => {
                let mut pending = pending.lock();
                self.owners.queued(1);
                pending.push_back(entry);
                drop(pending);
                drain_thread.unpark();
                true
            }
        }
    }

    #[cfg(test)]
    pub fn leftover_len(&self) -> usize {
        self.leftover.len()
    }

    #[cfg(test)]
    pub fn has_resampler(&self) -> bool {
        self.resampler.is_some()
    }
}

// ── AudioMixer ──────────────────────────────────────────────────────

// One pending cue for the active radio attempt. Keep it out of the shared
// SFX FIFO so cancellation cannot discard a simultaneous action or PTT sound.
struct WaitTone {
    samples: Box<[f32]>,
    // High word is gain, low word is the next one-based sample. Zero is idle.
    cursor: AtomicU64,
}

impl WaitTone {
    fn new(rate: u32) -> Self {
        let count = (rate as usize * 80 / 1000).max(1);
        let samples = (0..count)
            .map(|i| {
                let phase = std::f32::consts::PI * i as f32 / count as f32;
                0.18 * phase.sin().powi(2) * (phase * 88.0).sin()
            })
            .collect();
        Self {
            samples,
            cursor: AtomicU64::new(0),
        }
    }

    fn next(&self) -> f32 {
        let state = self.cursor.load(Ordering::Relaxed);
        if state == 0 {
            return 0.0;
        }
        let position = state as u32 as usize;
        let next = if position == self.samples.len() {
            0
        } else {
            state + 1
        };
        if self
            .cursor
            .compare_exchange(state, next, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
        {
            return 0.0;
        }
        self.samples[position - 1] * f32::from_bits((state >> 32) as u32)
    }
}

pub struct AudioMixer {
    wait_tone: Arc<WaitTone>,
    #[cfg(any(windows, target_os = "macos"))]
    route: Arc<OwnerTable>,
    #[cfg(windows)]
    sample_feed: Arc<super::sample::SampleFeed>,
    #[cfg(all(windows, test))]
    test_sample: Option<Mutex<super::sample::SampleCallback>>,
    lanes: [Lane; 3],
    flush_flags: [Arc<AtomicBool>; 3],
    stream: Option<Box<dyn NativeStream>>,
    #[cfg(windows)]
    claim: Option<super::AudioClaim>,
    device_sample_rate: u32,
    /// Stop flag for the Rio drain thread.
    rio_drain_stop: Arc<AtomicBool>,
    /// Join handle for the Rio drain thread (None in test mode).
    rio_drain_thread: Option<thread::JoinHandle<()>>,
    stop_failed: bool,
    confirm_native_stop: bool,
    faults: FaultReader<cpal::StreamError>,
    /// Test-only: consumers that would normally live inside the CPAL callback.
    #[cfg(test)]
    test_consumers: Option<Vec<Mutex<HeapCons<f32>>>>,
    #[cfg(test)]
    test_rio_consumer: Option<Mutex<HeapCons<RioEntry>>>,
    #[cfg(test)]
    test_owners: Arc<OwnerTable>,
    #[cfg(test)]
    test_maturity: Mutex<CheckpointMaturity>,
}

pub(crate) struct MixerStop {
    stream: Option<Box<dyn NativeStream>>,
    #[cfg(windows)]
    claim: Option<super::AudioClaim>,
    drain: Option<thread::JoinHandle<()>>,
    confirm_native_stop: bool,
}

impl MixerStop {
    pub(crate) fn finish(self) -> bool {
        let stream_released = release_native_stream(self.stream, self.confirm_native_stop);
        let drain_joined = self.drain.is_none_or(|handle| handle.join().is_ok());
        let confirmed = stream_released && drain_joined;
        #[cfg(windows)]
        if let Some(claim) = self.claim {
            claim.finish(confirmed);
        }
        confirmed
    }
}

impl Drop for AudioMixer {
    fn drop(&mut self) {
        if !self.stop_confirmed() {
            log::error!("[audio] playback cleanup failed");
        }
    }
}

struct Lane {
    /// Writer-side SPSC producer.  `None` for the Rio lane whose producer
    /// lives in the drain thread (production) or in [`RioWriteState`] (test).
    producer: Option<Mutex<HeapProd<f32>>>,
    volume: Arc<AtomicU32>,
    drops: Arc<AtomicU64>,
}

/// Intermediate parts from [`AudioMixer::build_components`], before the
/// Rio write target is decided (drain thread vs direct).
struct MixerComponents {
    #[cfg(windows)]
    sample_feed: Arc<super::sample::SampleFeed>,
    #[cfg(windows)]
    sample_callback: super::sample::SampleCallback,
    diagnostics: Arc<PlaybackDiagnostics>,
    lanes: [Lane; 3],
    consumers: [HeapCons<f32>; 2],
    rio_consumer: HeapCons<RioEntry>,
    rio_producer: HeapProd<RioEntry>,
    owners: Arc<OwnerTable>,
    resampler: Option<SincFixedIn<f64>>,
    playback_chunk: usize,
    flush_flags: [Arc<AtomicBool>; 3],
    rio_drops: Arc<AtomicU64>,
}

#[allow(dead_code)]
impl AudioMixer {
    /// Create a new mixer attached to the given output device.
    ///
    /// Returns the mixer (which owns the CPAL stream, ring buffer consumers,
    /// and the Rio drain thread) together with the Rio lane's writer-side
    /// state for `MixerHandle` to own.
    pub fn new(device_name: Option<&str>) -> Result<(Self, RioWriteState), RuntimeError> {
        let mut cleanup_failed = false;
        Self::new_with_admission(device_name, None, &mut cleanup_failed)
    }

    pub(crate) fn take_stop(&mut self) -> MixerStop {
        #[cfg(any(windows, target_os = "macos"))]
        self.route.revoke_route();
        #[cfg(windows)]
        self.sample_feed.retire();
        self.rio_drain_stop.store(true, Ordering::Release);
        let drain = self.rio_drain_thread.take();
        if let Some(handle) = &drain {
            handle.thread().unpark();
        }
        MixerStop {
            stream: self.stream.take(),
            #[cfg(windows)]
            claim: self.claim.take(),
            drain,
            confirm_native_stop: self.confirm_native_stop,
        }
    }

    pub(crate) fn stop_confirmed(&mut self) -> bool {
        let complete = self.take_stop().finish();
        self.stop_failed |= !complete;
        !self.stop_failed
    }

    pub(crate) fn new_with_admission(
        device_name: Option<&str>,
        admission: Option<&AudioAdmission>,
        cleanup_failed: &mut bool,
    ) -> Result<(Self, RioWriteState), RuntimeError> {
        Self::new_with_incumbent(
            device_name,
            admission,
            cleanup_failed,
            #[cfg(windows)]
            None,
        )
    }

    #[cfg(windows)]
    pub(crate) fn claim_id(&self) -> Option<uuid::Uuid> {
        self.claim.as_ref().map(super::AudioClaim::id)
    }

    #[cfg(windows)]
    pub(super) fn sample_feed(&self) -> Arc<super::sample::SampleFeed> {
        self.sample_feed.clone()
    }

    #[cfg(windows)]
    pub(super) fn publish_sample_output(&self) {
        if let Some(claim) = &self.claim {
            claim.publish_output(&self.sample_feed);
        }
    }

    pub(crate) fn new_with_incumbent(
        device_name: Option<&str>,
        admission: Option<&AudioAdmission>,
        cleanup_failed: &mut bool,
        #[cfg(windows)] incumbent: Option<uuid::Uuid>,
    ) -> Result<(Self, RioWriteState), RuntimeError> {
        let check_admission = || {
            if admission.is_some_and(|admission| !admission.allows_startup_acquisition()) {
                return Err(AudioError::Hardware("playback admission closed".into()));
            }
            Ok(())
        };
        check_admission()?;
        #[cfg(windows)]
        if let Some(owner) = admission.and_then(AudioAdmission::integration_audio) {
            let selection = device_name.map(|name| {
                kiki_desktop_contracts::settings::AudioDeviceSelection::LegacyName(name.to_owned())
            });
            return Self::new_on_integration_output(
                owner,
                selection.as_ref(),
                admission,
                cleanup_failed,
                incumbent,
            );
        }
        let host = cpal::default_host();
        let device = if let Some(name) = device_name {
            host.output_devices()
                .map_err(|error| AudioError::Hardware(error.to_string()))?
                .find(|x| x.description().map(|d| d.name() == name).unwrap_or(false))
                .ok_or_else(|| AudioError::OutputDeviceNotFound(name.to_string()))?
        } else {
            host.default_output_device()
                .ok_or(AudioError::NoDefaultOutputDevice)?
        };

        Self::new_on_device(&device, admission, cleanup_failed)
    }

    #[cfg(windows)]
    pub(crate) fn new_with_configured_output(
        selection: Option<&kiki_desktop_contracts::settings::AudioDeviceSelection>,
        admission: Option<&AudioAdmission>,
        cleanup_failed: &mut bool,
    ) -> Result<(Self, RioWriteState), RuntimeError> {
        let owner = admission
            .and_then(AudioAdmission::integration_audio)
            .ok_or_else(|| {
                AudioError::Hardware("Integration output authority unavailable".into())
            })?;
        Self::new_on_integration_output(owner, selection, admission, cleanup_failed, None)
    }

    #[cfg(windows)]
    fn new_on_integration_output(
        owner: &super::IntegrationAudio,
        selection: Option<&kiki_desktop_contracts::settings::AudioDeviceSelection>,
        admission: Option<&AudioAdmission>,
        cleanup_failed: &mut bool,
        incumbent: Option<uuid::Uuid>,
    ) -> Result<(Self, RioWriteState), RuntimeError> {
        if admission.is_some_and(|admission| !admission.allows_startup_acquisition()) {
            return Err(AudioError::Hardware("playback admission closed".into()).into());
        }
        let selected =
            owner.reserve_selected_flight(super::AudioDirection::Output, selection, incumbent)?;
        let mut candidate_cleanup_failed = false;
        let result =
            Self::new_on_device(&selected.device, admission, &mut candidate_cleanup_failed);
        *cleanup_failed |= candidate_cleanup_failed;
        match result {
            Ok((mut mixer, writer)) => {
                mixer.claim = Some(selected.claim);
                Ok((mixer, writer))
            }
            Err(error) => {
                selected.claim.finish(!candidate_cleanup_failed);
                Err(error)
            }
        }
    }

    pub(super) fn new_on_device(
        device: &cpal::Device,
        admission: Option<&AudioAdmission>,
        cleanup_failed: &mut bool,
    ) -> Result<(Self, RioWriteState), RuntimeError> {
        let supported_config = device
            .default_output_config()
            .map_err(|error| AudioError::Hardware(error.to_string()))?;
        if supported_config.sample_format() != cpal::SampleFormat::F32 {
            return Err(AudioError::UnsupportedOutputSampleFormat(format!(
                "{:?}",
                supported_config.sample_format()
            ))
            .into());
        }

        let device_sample_rate = supported_config.sample_rate();
        let config: cpal::StreamConfig = supported_config.into();
        let channels = config.channels as usize;

        log::info!(
            "[playback-diagnostics] output_device={:?} rate={} channels={} buffer={:?}",
            device.description().map(|d| d.name().to_owned()).ok(),
            device_sample_rate,
            config.channels,
            config.buffer_size
        );
        #[cfg(windows)]
        let profile = qualified_profile(
            super::discovery::output_endpoint_id(device).as_deref(),
            device_sample_rate,
            channels,
        );
        Self::acquire_mixer_profiled(
            device_sample_rate,
            channels,
            #[cfg(windows)]
            profile,
            admission,
            cleanup_failed,
            |mut samples, error| {
                device
                    .build_output_stream(
                        &config,
                        move |data, info| samples(data, Some(info.timestamp())),
                        error,
                        None,
                    )
                    .map_err(|error| AudioError::Hardware(error.to_string()))
            },
            |stream| {
                stream
                    .play()
                    .map_err(|error| AudioError::Hardware(error.to_string()))
            },
        )
    }

    fn acquire_mixer<S: NativeStream>(
        device_sample_rate: u32,
        channels: usize,
        admission: Option<&AudioAdmission>,
        cleanup_failed: &mut bool,
        build: impl FnOnce(
            Box<dyn FnMut(&mut [f32]) + Send>,
            Box<dyn FnMut(cpal::StreamError) + Send>,
        ) -> Result<S, AudioError>,
        play: impl FnOnce(&S) -> Result<(), AudioError>,
    ) -> Result<(Self, RioWriteState), RuntimeError> {
        Self::acquire_mixer_profiled(
            device_sample_rate,
            channels,
            #[cfg(windows)]
            None,
            admission,
            cleanup_failed,
            |mut samples, error| build(Box::new(move |data| samples(data, None)), error),
            play,
        )
    }

    fn acquire_mixer_profiled<S: NativeStream>(
        device_sample_rate: u32,
        channels: usize,
        #[cfg(windows)] profile: Option<CheckpointProfile>,
        admission: Option<&AudioAdmission>,
        cleanup_failed: &mut bool,
        build: impl FnOnce(
            TimedOutput,
            Box<dyn FnMut(cpal::StreamError) + Send>,
        ) -> Result<S, AudioError>,
        play: impl FnOnce(&S) -> Result<(), AudioError>,
    ) -> Result<(Self, RioWriteState), RuntimeError> {
        let check_admission = || {
            if admission.is_some_and(|admission| !admission.allows_startup_acquisition()) {
                return Err(AudioError::Hardware("playback admission closed".into()));
            }
            Ok(())
        };
        let parts = Self::build_components(device_sample_rate)?;

        // ── Spawn Rio drain thread ──
        let rio_drain_stop = Arc::new(AtomicBool::new(false));
        let pending: Arc<Mutex<VecDeque<RioEntry>>> =
            Arc::new(Mutex::new(VecDeque::with_capacity(RING_BUFFER_SAMPLES)));

        let (drain_thread_tx, drain_thread_rx) = std::sync::mpsc::sync_channel::<thread::Thread>(0);

        let drain_pending = Arc::clone(&pending);
        let drain_stop = Arc::clone(&rio_drain_stop);
        let drain_owners = Arc::clone(&parts.owners);
        let drain_producer = parts.rio_producer;
        let drain_diagnostics = parts.diagnostics.clone();

        check_admission()?;
        let drain_handle = thread::Builder::new()
            .name("rio-audio-drain".to_string())
            .spawn(move || {
                let _ = drain_thread_tx.send(thread::current());
                rio_drain_loop(
                    drain_pending,
                    drain_producer,
                    drain_stop,
                    drain_owners,
                    drain_diagnostics,
                );
            })
            .map_err(|e| AudioError::Hardware(format!("failed to spawn rio-audio-drain: {e}")))?;

        let (mut fault_writer, faults) = fault_mailbox(FAULT_CAPACITY);
        let mut mixer = Self {
            wait_tone: Arc::new(WaitTone::new(device_sample_rate)),
            #[cfg(any(windows, target_os = "macos"))]
            route: parts.owners.clone(),
            #[cfg(windows)]
            sample_feed: parts.sample_feed.clone(),
            #[cfg(all(windows, test))]
            test_sample: None,
            lanes: parts.lanes,
            flush_flags: parts.flush_flags,
            stream: None,
            #[cfg(windows)]
            claim: None,
            device_sample_rate,
            rio_drain_stop,
            rio_drain_thread: Some(drain_handle),
            stop_failed: false,
            confirm_native_stop: admission.is_some(),
            faults,
            #[cfg(test)]
            test_consumers: None,
            #[cfg(test)]
            test_rio_consumer: None,
            #[cfg(test)]
            test_owners: parts.owners.clone(),
            #[cfg(test)]
            test_maturity: Mutex::new(CheckpointMaturity::new()),
        };
        let acquired = (|| -> Result<RioWriteState, AudioError> {
            let drain_thread_handle = drain_thread_rx.recv().map_err(|e| {
                AudioError::Hardware(format!("drain thread handle recv failed: {e}"))
            })?;

            let rio_write_state = RioWriteState {
                diagnostics: parts.diagnostics.clone(),
                owners: parts.owners.clone(),
                current: None,
                #[cfg(any(windows, target_os = "macos"))]
                estimated: None,
                produced: false,
                #[cfg(windows)]
                checkpoint_candidate: profile.is_some(),
                #[cfg(not(windows))]
                checkpoint_candidate: false,
                checkpoint_valid: false,
                real_processed: 0,
                output_frames: 0,
                last_marker_source: 0,
                target: RioWriteTarget::Pending {
                    pending,
                    drain_thread: Arc::new(drain_thread_handle),
                },
                resampler: parts.resampler,
                leftover: Vec::new(),
                playback_chunk: parts.playback_chunk,
                drops: Arc::clone(&parts.rio_drops),
                device_sample_rate,
                pending_warned: AtomicBool::new(false),
                #[cfg(test)]
                finalization_error: None,
            };

            // ── CPAL output callback — ZERO mutex acquisitions ──
            let wait_tone = mixer.wait_tone.clone();
            let mut consumers = parts.consumers;
            #[cfg(windows)]
            let mut sample_callback = parts.sample_callback;
            #[cfg(windows)]
            let sample_faults = parts.sample_feed.clone();
            let mut rio_consumer = parts.rio_consumer;
            let cb_owners = parts.owners.clone();
            #[cfg(any(windows, target_os = "macos"))]
            let fault_route = parts.owners.clone();
            let lane_volumes: [Arc<AtomicU32>; 3] =
                std::array::from_fn(|idx| mixer.lanes[idx].volume.clone());
            let cb_flush_flags: [Arc<AtomicBool>; 3] =
                std::array::from_fn(|idx| mixer.flush_flags[idx].clone());

            let callback_diagnostics = parts.diagnostics.clone();
            let mut previous_callback: Option<Instant> = None;
            #[cfg(windows)]
            let mut maturity =
                profile.map_or_else(CheckpointMaturity::new, CheckpointMaturity::candidate);
            #[cfg(any(windows, target_os = "macos"))]
            let mut estimated = EstimatedPlayback::new();
            #[cfg(all(not(windows), test))]
            let mut maturity = CheckpointMaturity::new();
            check_admission()?;
            // Backends that start during construction must produce silence until admitted.
            let active = Arc::new(AtomicBool::new(admission.is_none()));
            let callback_active = active.clone();
            let desktop_gate = admission.and_then(AudioAdmission::desktop_callback_gate);
            let output_stream = build(
                Box::new(move |data: &mut [f32], timestamp| {
                    #[cfg(not(any(windows, target_os = "macos")))]
                    let _ = timestamp;
                    #[cfg(windows)]
                    sample_callback.begin();
                    if !callback_active.load(Ordering::Acquire)
                        || desktop_gate
                            .as_ref()
                            .is_some_and(|gate| !gate.load(Ordering::Acquire))
                    {
                        data.fill(0.0);
                        #[cfg(any(windows, target_os = "macos"))]
                        estimated.begin(None, &cb_owners);
                        #[cfg(windows)]
                        sample_callback.finish();
                        return;
                    }
                    let now = Instant::now();
                    #[cfg(any(windows, target_os = "macos"))]
                    cb_owners.callback();
                    #[cfg(any(windows, target_os = "macos"))]
                    estimated.begin(timestamp, &cb_owners);
                    let gap_us = previous_callback
                        .map_or(0, |last| now.duration_since(last).as_micros() as u64);
                    previous_callback = Some(now);
                    #[cfg(windows)]
                    maturity.start(
                        now,
                        data.len() / channels,
                        device_sample_rate,
                        channels,
                        &cb_owners,
                    );
                    let mut rio_consumed = 0u64;
                    let mut rio_empty = 0u64;
                    let mut rio_budget = 2 * (data.len() / channels) + 64;
                    #[cfg(windows)]
                    let mut sample_budget = 2 * (data.len() / channels) + 64;
                    let frames = data.chunks_mut(channels);
                    #[cfg(any(windows, target_os = "macos"))]
                    let frames = frames.enumerate();
                    for frame in frames {
                        #[cfg(any(windows, target_os = "macos"))]
                        let (frame_index, frame) = frame;
                        let mut mixed = 0.0f32;
                        let rio_sample = match select_rio_sample(
                            &mut rio_consumer,
                            &cb_owners,
                            &mut rio_budget,
                            #[cfg(any(windows, test))]
                            &mut maturity,
                            |_owner, _completed| {
                                #[cfg(any(windows, target_os = "macos"))]
                                estimated.end(_owner, _completed);
                            },
                        ) {
                            Some((_owner, sample)) => {
                                #[cfg(any(windows, target_os = "macos"))]
                                estimated.frame(_owner, frame_index);
                                rio_consumed += 1;
                                sample
                            }
                            None => {
                                rio_empty += 1;
                                0.0
                            }
                        };
                        mixed +=
                            rio_sample * f32::from_bits(lane_volumes[0].load(Ordering::Relaxed));
                        mixed += wait_tone.next()
                            * f32::from_bits(lane_volumes[1].load(Ordering::Relaxed));
                        for lane_idx in 1..3 {
                            let consumer = &mut consumers[lane_idx - 1];
                            if cb_flush_flags[lane_idx].load(Ordering::Acquire) {
                                consumer.clear();
                                cb_flush_flags[lane_idx].store(false, Ordering::Release);
                                continue;
                            }
                            let sample = consumer.try_pop().unwrap_or(0.0);
                            let volume =
                                f32::from_bits(lane_volumes[lane_idx].load(Ordering::Relaxed));
                            mixed += sample * volume;
                        }

                        #[cfg(windows)]
                        if let Some(sample) = sample_callback.sample(&mut sample_budget) {
                            mixed +=
                                sample * f32::from_bits(lane_volumes[2].load(Ordering::Relaxed));
                        }

                        let mixed = mixed.clamp(-1.0, 1.0);
                        for ch in frame.iter_mut() {
                            *ch = mixed;
                        }
                    }
                    #[cfg(any(windows, target_os = "macos"))]
                    estimated.finish(device_sample_rate);
                    #[cfg(windows)]
                    maturity.finish(
                        Instant::now(),
                        data.len() / channels,
                        device_sample_rate,
                        &cb_owners,
                    );
                    callback_diagnostics.callback(
                        rio_consumed,
                        rio_empty,
                        rio_consumer.occupied_len(),
                        gap_us,
                    );
                    #[cfg(windows)]
                    sample_callback.finish();
                }),
                Box::new(move |err| {
                    #[cfg(any(windows, target_os = "macos"))]
                    fault_route.revoke_route();
                    #[cfg(windows)]
                    sample_faults.fail();
                    fault_writer.publish(err);
                }),
            )?;

            let activation = check_admission().and_then(|()| play(&output_stream));
            // Retain the native stream before returning any activation failure.
            mixer.stream = Some(Box::new(output_stream));
            activation?;
            if admission.is_some_and(|admission| !admission.admit_audio_callback(&active, true)) {
                return Err(AudioError::Hardware("playback admission closed".into()));
            }
            #[cfg(windows)]
            mixer.route.monitor_callbacks(
                profile.map_or(Duration::from_secs(10), |p| p.max_gap),
                profile.is_some(),
            );
            #[cfg(target_os = "macos")]
            mixer
                .route
                .monitor_callbacks(Duration::from_secs(10), false);
            Ok(rio_write_state)
        })();

        match acquired {
            Ok(writer) => Ok((mixer, writer)),
            Err(error) => {
                *cleanup_failed |= !mixer.stop_confirmed();
                Err(error.into())
            }
        }
    }

    #[cfg(all(any(windows, target_os = "macos"), test))]
    pub(crate) fn new_with_timed_test_output(rate: u32) -> (Self, RioWriteState, TimedTestOutput) {
        struct TestStream;
        impl NativeStream for TestStream {}
        let mut output = None;
        let (mixer, writer) = Self::acquire_mixer_profiled(
            rate,
            2,
            #[cfg(windows)]
            None,
            None,
            &mut false,
            |samples, fault| {
                output = Some(TimedTestOutput { samples, fault });
                Ok(TestStream)
            },
            |_| Ok(()),
        )
        .unwrap();
        (mixer, writer, output.unwrap())
    }

    #[cfg(test)]
    pub(crate) fn new_with_test_stream<S: NativeStream>(
        admission: Option<&AudioAdmission>,
        build: impl FnOnce() -> S,
    ) -> Result<(Self, RioWriteState), RuntimeError> {
        let mut cleanup_failed = false;
        Self::acquire_mixer(
            48_000,
            1,
            admission,
            &mut cleanup_failed,
            |_, _| Ok(build()),
            |_| Ok(()),
        )
    }

    #[cfg(test)]
    pub(crate) fn set_resources_for_test(
        &mut self,
        stream: impl NativeStream,
        drain: thread::JoinHandle<()>,
    ) {
        self.stream = Some(Box::new(stream));
        self.rio_drain_thread = Some(drain);
    }

    /// Test constructor — no CPAL stream, no drain thread.  Rio lane uses
    /// direct SPSC push for synchronous, deterministic test behaviour.
    pub fn new_test(device_rate: u32) -> (Self, RioWriteState) {
        let parts = Self::build_components(device_rate)
            .expect("failed to initialize test lanes for AudioMixer");

        let rio_write_state = RioWriteState {
            diagnostics: parts.diagnostics.clone(),
            owners: parts.owners.clone(),
            current: None,
            #[cfg(any(windows, target_os = "macos"))]
            estimated: None,
            produced: false,
            checkpoint_candidate: false,
            checkpoint_valid: false,
            real_processed: 0,
            output_frames: 0,
            last_marker_source: 0,
            target: RioWriteTarget::Direct(parts.rio_producer),
            resampler: parts.resampler,
            leftover: Vec::new(),
            playback_chunk: parts.playback_chunk,
            drops: Arc::clone(&parts.rio_drops),
            device_sample_rate: device_rate,
            pending_warned: AtomicBool::new(false),
            #[cfg(test)]
            finalization_error: None,
        };

        (
            Self {
                wait_tone: Arc::new(WaitTone::new(device_rate)),
                #[cfg(any(windows, target_os = "macos"))]
                route: parts.owners.clone(),
                #[cfg(windows)]
                sample_feed: parts.sample_feed.clone(),
                #[cfg(all(windows, test))]
                test_sample: Some(Mutex::new(parts.sample_callback)),
                lanes: parts.lanes,
                flush_flags: parts.flush_flags,
                stream: None,
                #[cfg(windows)]
                claim: None,
                device_sample_rate: device_rate,
                rio_drain_stop: Arc::new(AtomicBool::new(false)),
                rio_drain_thread: None,
                stop_failed: false,
                confirm_native_stop: false,
                faults: fault_mailbox(FAULT_CAPACITY).1,
                #[cfg(test)]
                test_consumers: Some(parts.consumers.into_iter().map(Mutex::new).collect()),
                #[cfg(test)]
                test_rio_consumer: Some(Mutex::new(parts.rio_consumer)),
                #[cfg(test)]
                test_owners: parts.owners.clone(),
                #[cfg(test)]
                test_maturity: Mutex::new(CheckpointMaturity::new()),
            },
            rio_write_state,
        )
    }

    /// Push pre-decoded f32 samples into a lane's ring buffer.
    /// Used for SFX and System lanes (passthrough, no resampling).
    pub fn write_f32_samples(&self, lane: AudioLane, samples: &[f32]) {
        if matches!(lane, AudioLane::Rio) {
            log::warn!("[audio] rejected unowned Rio samples");
            return;
        }
        if samples.is_empty() {
            return;
        }
        let lane_ref = self.lane(lane);
        if let Some(ref producer) = lane_ref.producer {
            let mut prod = producer.lock();
            for &s in samples {
                if prod.try_push(s).is_err() {
                    lane_ref.drops.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }

    pub fn play_oneshot(&self, lane: AudioLane, samples: &[f32]) {
        self.write_f32_samples(lane, samples);
    }

    /// No-op for SFX/System (no resampler state).
    /// Rio finish is handled by [`RioWriteState::finish`].
    pub fn finish(&self, lane: AudioLane) {
        if matches!(lane, AudioLane::Rio) {
            log::warn!("[audio] rejected unowned Rio final");
        }
    }

    /// Signal the CPAL callback to drain the lane's ring buffer.
    pub fn flush(&self, lane: AudioLane) {
        if matches!(lane, AudioLane::Rio) {
            log::warn!("[audio] rejected unowned Rio flush");
            return;
        }
        let idx = Self::lane_index(lane);
        self.flush_flags[idx].store(true, Ordering::Release);
    }

    pub fn set_volume(&self, lane: AudioLane, volume: f32) {
        let clamped = if volume.is_finite() {
            volume.clamp(0.0, 1.0)
        } else {
            1.0
        };

        #[cfg(any(windows, target_os = "macos"))]
        if matches!(lane, AudioLane::Rio) && clamped == 0.0 {
            self.route.set_playback_muted(true);
        }
        self.lane(lane)
            .volume
            .store(clamped.to_bits(), Ordering::Relaxed);
        #[cfg(any(windows, target_os = "macos"))]
        if matches!(lane, AudioLane::Rio) && clamped > 0.0 {
            self.route.set_playback_muted(false);
        }
    }

    #[cfg(any(test, windows, target_os = "macos"))]
    pub(crate) fn set_wait_tone(&self, volume: Option<f32>) {
        let state = volume.map_or(0, |gain| {
            (u64::from(gain.clamp(0., 1.).to_bits()) << 32) | 1
        });
        self.wait_tone.cursor.store(state, Ordering::Relaxed);
    }

    pub fn device_sample_rate(&self) -> u32 {
        self.device_sample_rate
    }

    #[cfg(test)]
    pub(crate) fn inject_output_fault(&mut self, error: cpal::StreamError) {
        let (mut publisher, reader) = fault_mailbox(2);
        self.faults = reader;
        publisher.publish(error);
    }

    /// Whether a native output fault has been observed.
    pub fn has_mixer_error(&self) -> bool {
        self.faults.has_error()
    }

    /// Last mixer error message, if any.
    pub fn mixer_last_error(&self) -> Option<String> {
        self.faults.last_error()
    }

    fn lane(&self, lane: AudioLane) -> &Lane {
        &self.lanes[Self::lane_index(lane)]
    }

    fn lane_index(lane: AudioLane) -> usize {
        match lane {
            AudioLane::Rio => 0,
            AudioLane::Sfx => 1,
            AudioLane::System => 2,
        }
    }

    /// Build ring buffers, lanes, and resampler.  The Rio producer is
    /// returned separately — callers wrap it in either a drain thread
    /// (production) or a direct `RioWriteTarget` (test).
    fn build_components(device_rate: u32) -> Result<MixerComponents, RuntimeError> {
        #[cfg(windows)]
        let (sample_feed, sample_callback) =
            super::sample::SampleFeed::new(device_rate, RING_BUFFER_SAMPLES);
        let flush_flags: [Arc<AtomicBool>; 3] =
            std::array::from_fn(|_| Arc::new(AtomicBool::new(false)));
        let rio_drops = Arc::new(AtomicU64::new(0));
        let sfx_drops = Arc::new(AtomicU64::new(0));
        let sys_drops = Arc::new(AtomicU64::new(0));

        // SPSC ring buffers — one per lane
        let rio_rb = HeapRb::<RioEntry>::new(RING_BUFFER_SAMPLES);
        let (rio_producer, rio_consumer) = rio_rb.split();
        let sfx_rb = HeapRb::<f32>::new(PASSTHROUGH_RING_BUFFER_SAMPLES);
        let (sfx_producer, sfx_consumer) = sfx_rb.split();
        let sys_rb = HeapRb::<f32>::new(PASSTHROUGH_RING_BUFFER_SAMPLES);
        let (sys_producer, sys_consumer) = sys_rb.split();

        // Rio resampler (24 kHz → device rate)
        let (resampler, playback_chunk) = Self::build_rio_resampler(device_rate)?;

        let lanes = [
            Lane {
                producer: None, // Rio producer goes to drain thread or RioWriteTarget::Direct
                volume: Arc::new(AtomicU32::new(1.0f32.to_bits())),
                drops: Arc::clone(&rio_drops),
            },
            Lane {
                producer: Some(Mutex::new(sfx_producer)),
                volume: Arc::new(AtomicU32::new(1.0f32.to_bits())),
                drops: sfx_drops,
            },
            Lane {
                producer: Some(Mutex::new(sys_producer)),
                volume: Arc::new(AtomicU32::new(1.0f32.to_bits())),
                drops: sys_drops,
            },
        ];

        let consumers = [sfx_consumer, sys_consumer];

        Ok(MixerComponents {
            #[cfg(windows)]
            sample_feed,
            #[cfg(windows)]
            sample_callback,
            diagnostics: Arc::new(PlaybackDiagnostics::new(device_rate)),
            lanes,
            consumers,
            rio_consumer,
            owners: Arc::new(OwnerTable::new()),
            rio_producer,
            resampler,
            playback_chunk,
            flush_flags,
            rio_drops,
        })
    }

    fn build_rio_resampler(
        device_rate: u32,
    ) -> Result<(Option<SincFixedIn<f64>>, usize), RuntimeError> {
        if device_rate == DEFAULT_SOURCE_RATE {
            return Ok((None, DEFAULT_PLAYBACK_CHUNK));
        }

        let params = SincInterpolationParameters {
            sinc_len: RIO_SINC_LENGTH,
            f_cutoff: 0.95,
            interpolation: SincInterpolationType::Linear,
            oversampling_factor: 256,
            window: WindowFunction::BlackmanHarris2,
        };

        let resampler = SincFixedIn::<f64>::new(
            device_rate as f64 / DEFAULT_SOURCE_RATE as f64,
            2.0,
            params,
            DEFAULT_PLAYBACK_CHUNK,
            1,
        )
        .map_err(|error| AudioError::Config(error.to_string()))?;

        Ok((Some(resampler), DEFAULT_PLAYBACK_CHUNK))
    }

    // ── Test helpers ──

    #[cfg(test)]
    #[allow(clippy::needless_range_loop)]
    pub(crate) fn mix_for_test(&self, frames: usize) -> Vec<f32> {
        self.mix_for_test_at(frames, Instant::now())
    }

    #[cfg(test)]
    fn mix_for_test_at(&self, frames: usize, now: Instant) -> Vec<f32> {
        let consumers = self
            .test_consumers
            .as_ref()
            .expect("mix_for_test requires new_test()");
        let mut out = Vec::with_capacity(frames);
        #[cfg(windows)]
        let mut sample = self.test_sample.as_ref().unwrap().lock();
        #[cfg(windows)]
        sample.begin();
        #[cfg(windows)]
        let mut sample_budget = 2 * frames + 64;

        let mut budget = 2 * frames + 64;
        let mut maturity = self.test_maturity.lock();
        maturity.start(now, frames, self.device_sample_rate, 1, &self.test_owners);
        let mut rio = self.test_rio_consumer.as_ref().unwrap().lock();
        for _ in 0..frames {
            let mut mixed = 0.0f32;
            if let Some((_, sample)) = select_rio_sample(
                &mut rio,
                &self.test_owners,
                &mut budget,
                &mut maturity,
                |_, _| {},
            ) {
                mixed += sample * f32::from_bits(self.lanes[0].volume.load(Ordering::Relaxed));
            }
            mixed += self.wait_tone.next()
                * f32::from_bits(self.lanes[1].volume.load(Ordering::Relaxed));
            for lane_idx in 1..3 {
                let mut cons = consumers[lane_idx - 1].lock();
                if self.flush_flags[lane_idx].swap(false, Ordering::Acquire) {
                    cons.clear();
                    continue;
                }
                let sample = cons.try_pop().unwrap_or(0.0);
                let volume = f32::from_bits(self.lanes[lane_idx].volume.load(Ordering::Relaxed));
                mixed += sample * volume;
            }
            #[cfg(windows)]
            if let Some(value) = sample.sample(&mut sample_budget) {
                mixed += value * f32::from_bits(self.lanes[2].volume.load(Ordering::Relaxed));
            }
            out.push(mixed.clamp(-1.0, 1.0));
        }

        #[cfg(windows)]
        sample.finish();
        maturity.finish(now, frames, self.device_sample_rate, &self.test_owners);

        out
    }

    #[cfg(test)]
    fn lane_buffer_len(&self, lane: AudioLane) -> usize {
        let consumers = self
            .test_consumers
            .as_ref()
            .expect("lane_buffer_len requires new_test()");
        let idx = Self::lane_index(lane);
        if idx == 0 {
            self.test_rio_consumer
                .as_ref()
                .unwrap()
                .lock()
                .occupied_len()
        } else {
            consumers[idx - 1].lock().occupied_len()
        }
    }

    #[cfg(test)]
    fn enable_test_maturity(&self, profile: CheckpointProfile) {
        *self.test_maturity.lock() = CheckpointMaturity::candidate(profile);
    }

    /// Simulate the CPAL callback's flush-drain behaviour for testing.
    #[cfg(test)]
    #[allow(clippy::needless_range_loop)]
    fn drain_flush_for_test(&self) {
        let consumers = self
            .test_consumers
            .as_ref()
            .expect("drain_flush_for_test requires new_test()");
        let mut rio = self.test_rio_consumer.as_ref().unwrap().lock();
        while let Some(entry) = rio.try_pop() {
            self.test_owners.removed(true);
            assert!(!self.test_owners.selects_sample(entry.owner()));
        }
        for lane_idx in 1..3 {
            if self.flush_flags[lane_idx].swap(false, Ordering::Acquire) {
                consumers[lane_idx - 1].lock().clear();
            }
        }
    }
}

// ── Rio drain thread ────────────────────────────────────────────────

/// Drain loop for the Rio audio lane.  Mirrors the capture-side drain
/// pattern (`capture.rs`): pops from an unbounded intermediary and feeds
/// the SPSC ring buffer with backpressure.  Parks when the ring buffer
/// is full, allowing the CPAL callback to drain at playback rate.
///
/// Zero sample drops in normal operation — backpressure absorbs bursty
/// TTS delivery of any length.
fn rio_drain_loop(
    pending: Arc<Mutex<VecDeque<RioEntry>>>,
    mut producer: HeapProd<RioEntry>,
    stop: Arc<AtomicBool>,
    owners: Arc<OwnerTable>,
    diagnostics: Arc<PlaybackDiagnostics>,
) {
    let mut last_report = Instant::now();
    let mut local: VecDeque<RioEntry> = VecDeque::new();

    loop {
        if last_report.elapsed() >= Duration::from_secs(5) {
            diagnostics.report("periodic");
            last_report = Instant::now();
        }
        if stop.load(Ordering::Acquire) {
            diagnostics.report("drain_stopped");
            break;
        }

        // Swap pending out under the lock in O(1), then extend local
        // outside the lock to avoid holding the mutex during O(n) drain.
        let drained = extract_pending(&pending);
        diagnostics.pending_samples.store(0, Ordering::Relaxed);
        local.extend(drained);
        diagnostics
            .local_samples
            .store(local.len() as u64, Ordering::Relaxed);

        if local.is_empty() {
            thread::park_timeout(Duration::from_millis(5));
            continue;
        }

        // Feed SPSC ring buffer with backpressure
        while let Some(&sample) = local.front() {
            if stop.load(Ordering::Acquire) {
                diagnostics.report("drain_stopped");
                return;
            }
            if !owners.selects_sample(sample.owner()) {
                local.pop_front();
                owners.removed(false);
                continue;
            }
            match push_extracted(&mut producer, sample) {
                Ok(()) => {
                    local.pop_front();
                }
                Err(_) => {
                    // Ring buffer full — wait for CPAL callback to drain
                    diagnostics
                        .local_samples
                        .store(local.len() as u64, Ordering::Relaxed);
                    if last_report.elapsed() >= Duration::from_secs(5) {
                        diagnostics.report("periodic");
                        last_report = Instant::now();
                    }
                    thread::park_timeout(Duration::from_millis(2));
                }
            }
        }
        diagnostics
            .local_samples
            .store(local.len() as u64, Ordering::Relaxed);
    }
}

// ── Tests ───────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::{AudioAdmission, AudioLane, AudioMixer, NativeStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    struct TestStream(Arc<AtomicBool>);

    impl NativeStream for TestStream {}

    impl Drop for TestStream {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    #[test]
    fn mixer_retired_during_construction_stays_silent_and_releases_stream() {
        let (admission, quit) = crate::application::HeadlessAdmission::startup_for_test();
        let (entered, constructing) = std::sync::mpsc::sync_channel(0);
        let (release, resume) = std::sync::mpsc::sync_channel(0);
        std::thread::scope(|scope| {
            let acquire = scope.spawn(move || {
                let released = Arc::new(AtomicBool::new(false));
                let mut cleanup_failed = false;
                let acquired = AudioMixer::acquire_mixer(
                    48_000,
                    2,
                    Some(&AudioAdmission::Headless(admission)),
                    &mut cleanup_failed,
                    |mut samples, _| {
                        entered.send(()).unwrap();
                        resume.recv().unwrap();
                        let mut output = [1.0; 8];
                        samples(&mut output);
                        assert_eq!(output, [0.0; 8]);
                        Ok(TestStream(released.clone()))
                    },
                    |_| panic!("retired mixer attempted play"),
                );
                assert!(acquired.is_err());
                assert!(released.load(Ordering::Acquire));
                assert!(!cleanup_failed);
            });
            constructing.recv().unwrap();
            quit();
            release.send(()).unwrap();
            acquire.join().unwrap();
        });
    }

    #[test]
    fn mixer_retired_during_construction_reports_stream_release_panic() {
        struct FailingStream;
        impl NativeStream for FailingStream {}
        impl Drop for FailingStream {
            fn drop(&mut self) {
                panic!("native playback stop fixture");
            }
        }

        let (admission, quit) = crate::application::HeadlessAdmission::startup_for_test();
        let mut cleanup_failed = false;
        let acquired = AudioMixer::acquire_mixer(
            48_000,
            2,
            Some(&AudioAdmission::Headless(admission)),
            &mut cleanup_failed,
            |_, _| {
                quit();
                Ok(FailingStream)
            },
            |_| panic!("retired mixer attempted play"),
        );
        assert!(acquired.is_err());
        assert!(cleanup_failed);
    }

    #[cfg(windows)]
    #[test]
    fn mixer_stop_keeps_endpoint_busy_until_retirement_and_quarantines_failure() {
        use crate::audio::{lifecycle::AudioClaims, AudioDirection, SelectionError};

        struct NativeStop {
            claims: Arc<AudioClaims>,
            confirmed: bool,
        }

        impl NativeStream for NativeStop {
            fn stop_confirmed(&self) -> bool {
                assert!(matches!(
                    self.claims.reserve("speaker".into()),
                    Err(SelectionError::Busy)
                ));
                self.confirmed
            }
        }

        let claims = Arc::new(AudioClaims::default());
        for confirmed in [true, false] {
            let (mut mixer, _) = AudioMixer::new_test(48_000);
            mixer.claim = Some(
                claims
                    .reserve_flight("speaker".into(), AudioDirection::Output, None)
                    .unwrap(),
            );
            mixer.confirm_native_stop = true;
            mixer.stream = Some(Box::new(NativeStop {
                claims: claims.clone(),
                confirmed,
            }));
            let stop = mixer.take_stop();
            assert!(matches!(
                claims.reserve("speaker".into()),
                Err(SelectionError::Busy)
            ));
            assert_eq!(stop.finish(), confirmed);
            if confirmed {
                claims.reserve("speaker".into()).unwrap().finish(true);
            } else {
                assert!(matches!(
                    claims.reserve("speaker".into()),
                    Err(SelectionError::CleanupUnconfirmed)
                ));
            }
        }
    }
    #[test]
    fn mixer_native_stop_failure_still_releases_stream_and_joins_drain() {
        struct UnconfirmedStream {
            _stream: TestStream,
        }

        impl NativeStream for UnconfirmedStream {
            fn stop_confirmed(&self) -> bool {
                false
            }
        }

        let (admission, _quit) = crate::application::HeadlessAdmission::startup_for_test();
        let released = Arc::new(AtomicBool::new(false));
        let mut cleanup_failed = false;
        let (mut mixer, _writer) = AudioMixer::acquire_mixer(
            48_000,
            2,
            Some(&AudioAdmission::Headless(admission)),
            &mut cleanup_failed,
            |_, _| {
                Ok(UnconfirmedStream {
                    _stream: TestStream(released.clone()),
                })
            },
            |_| Ok(()),
        )
        .unwrap();
        assert!(!mixer.stop_confirmed());
        assert!(released.load(Ordering::Acquire));
        assert!(mixer.rio_drain_thread.is_none());
    }

    #[test]
    fn mixer_admitted_stream_stops_its_drain() {
        let (admission, _quit) = crate::application::HeadlessAdmission::startup_for_test();
        let released = Arc::new(AtomicBool::new(false));
        let mut cleanup_failed = false;
        let (mut mixer, _writer) = AudioMixer::acquire_mixer(
            48_000,
            2,
            Some(&AudioAdmission::Headless(admission)),
            &mut cleanup_failed,
            |_, _| Ok(TestStream(released.clone())),
            |_| Ok(()),
        )
        .unwrap();
        assert!(mixer.rio_drain_thread.is_some());
        assert!(!released.load(Ordering::Acquire));
        assert!(mixer.stop_confirmed());
        assert!(released.load(Ordering::Acquire));
        assert!(mixer.rio_drain_thread.is_none());
        assert!(!cleanup_failed);
    }

    #[test]
    fn mixer_drain_join_failure_stays_visible() {
        let (mut mixer, _) = AudioMixer::new_test(48_000);
        mixer.rio_drain_thread = Some(std::thread::spawn(|| panic!("playback drain fixture")));

        assert!(!mixer.stop_confirmed());
        assert!(!mixer.stop_confirmed());
    }

    #[test]
    fn native_fault_mailbox_defers_accepted_payloads_and_coalesces_overflow() {
        use super::*;
        struct Fault {
            id: u8,
            drops: Arc<Mutex<Vec<(u8, thread::ThreadId)>>>,
        }
        impl std::fmt::Display for Fault {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "fault {}", self.id)
            }
        }
        impl Drop for Fault {
            fn drop(&mut self) {
                self.drops.lock().push((self.id, thread::current().id()));
            }
        }
        let drops = Arc::new(Mutex::new(Vec::new()));
        let (mut writer, reader) = fault_mailbox(2);
        let callback_drops = drops.clone();
        let callback = thread::spawn(move || {
            let id = thread::current().id();
            writer.publish(Fault {
                id: 1,
                drops: callback_drops.clone(),
            });
            writer.publish(Fault {
                id: 2,
                drops: callback_drops.clone(),
            });
            // Prove overflow independently latches even when the queue is full.
            writer.latched.store(false, Ordering::Release);
            writer.publish(Fault {
                id: 3,
                drops: callback_drops,
            });
            id
        });
        let callback_id = callback.join().unwrap();
        assert!(reader.has_error());
        assert_eq!(reader.overflow.load(Ordering::Relaxed), 1);
        assert_eq!(&*drops.lock(), &[(3, callback_id)]);
        assert_eq!(reader.last_error().as_deref(), Some("fault 2"));
        let drops = drops.lock();
        assert_eq!(drops.len(), 3);
        assert_eq!(drops[1], (1, thread::current().id()));
        assert_eq!(drops[2], (2, thread::current().id()));
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn native_stream_error_revokes_idle_route() {
        use std::sync::Mutex;
        type ErrorCallback = Box<dyn FnMut(cpal::StreamError) + Send>;
        let callback: Arc<Mutex<Option<ErrorCallback>>> = Arc::new(Mutex::new(None));
        let captured = callback.clone();
        let released = Arc::new(AtomicBool::new(false));
        let mut cleanup_failed = false;
        let (mut mixer, writer) = AudioMixer::acquire_mixer(
            24_000,
            1,
            None,
            &mut cleanup_failed,
            |_, error| {
                *captured.lock().unwrap() = Some(error);
                Ok(TestStream(released.clone()))
            },
            |_| Ok(()),
        )
        .unwrap();
        let route = writer.owner_table();
        assert!(route.route_healthy());
        callback.lock().unwrap().as_mut().unwrap()(cpal::StreamError::DeviceNotAvailable);
        assert!(!route.route_healthy());
        assert!(mixer.stop_confirmed());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_playback_completion_waits_for_output_timestamp() {
        use crate::runtime::AudioTerminal;
        use cpal::{OutputStreamTimestamp, StreamInstant};
        use std::{
            thread,
            time::{Duration, Instant},
        };

        let (_mixer, writer, mut callbacks) = AudioMixer::new_with_timed_test_output(24_000);
        let table = writer.owner_table();
        let route = table.route_id();
        assert!(!table.route_trusted());
        let handle = Arc::new(crate::audio::MixerHandle::new(writer));
        let sink = handle.estimated_sink();
        let owner = sink.begin().unwrap();
        sink.write_samples(owner, &pcm16_bytes(&[10_000; 480]))
            .unwrap();
        sink.finish(owner).unwrap();

        let mut clock = StreamInstant::new(1, 0);
        let mut render = |callback: StreamInstant, playback: StreamInstant| {
            (callbacks.samples)(
                &mut [0.0; 2048],
                Some(OutputStreamTimestamp { callback, playback }),
            );
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        while sink.terminal(owner) != Some(AudioTerminal::Drained) {
            assert!(Instant::now() < deadline, "fixture did not drain");
            render(clock, clock.add(Duration::from_secs(2)).unwrap());
            clock = clock.add(Duration::from_millis(30)).unwrap();
            thread::yield_now();
        }
        assert_eq!(handle.take_estimated_completion(owner, route), None);
        clock = clock.add(Duration::from_secs(3)).unwrap();
        render(clock, clock);
        assert_eq!(handle.take_estimated_completion(owner, route), Some(480));
        assert_eq!(handle.take_estimated_completion(owner, route), None);
        (callbacks.fault)(cpal::StreamError::DeviceNotAvailable);
        assert!(!table.estimated_route_healthy());
    }

    #[test]
    fn mixer_health_getter_drains_native_faults() {
        let (mut mixer, _writer) = AudioMixer::new_test(24_000);
        mixer.inject_output_fault(cpal::StreamError::DeviceNotAvailable);
        assert!(mixer.has_mixer_error());
        assert_eq!(
            mixer.mixer_last_error(),
            Some(cpal::StreamError::DeviceNotAvailable.to_string())
        );
        assert!(mixer.has_mixer_error());
    }

    #[test]
    fn sink_reports_typed_admission_and_preserves_finalization_source() {
        use crate::{
            error::PlaybackError,
            runtime::{AudioAbortReason, AudioPlaybackSink},
        };
        use std::error::Error;
        let (_mixer, mut writer) = AudioMixer::new_test(48_000);
        writer.inject_finalization_error(Box::new(std::io::Error::other(
            "injected resampler failure",
        )));
        let handle = crate::audio::MixerHandle::new(writer);
        let owner = handle.begin().unwrap();
        assert!(matches!(handle.begin(), Err(PlaybackError::AlreadyOpen)));
        assert!(matches!(
            handle.finish(owner + 1),
            Err(PlaybackError::UnknownOwner { .. })
        ));
        let error = handle.finish(owner).unwrap_err();
        assert!(matches!(error, PlaybackError::Finalization { .. }));
        let source = error
            .source()
            .unwrap()
            .downcast_ref::<std::io::Error>()
            .unwrap();
        assert_eq!(source.to_string(), "injected resampler failure");
        handle.abort(owner, AudioAbortReason::Incomplete);
        assert!(
            matches!(handle.finish(owner), Err(PlaybackError::OwnerNotOpen { owner: id }) if id == owner)
        );
    }

    #[test]
    fn timed_resampled_rio_credit_excludes_other_lane_and_underrun() {
        use super::*;
        let (mixer, mut writer) = AudioMixer::new_test(48_000);
        writer.enable_checkpoint_candidate();
        mixer.enable_test_maturity(CheckpointProfile {
            rate: 48_000,
            channels: 1,
            min_frames: 960,
            max_frames: 960,
            max_gap: Duration::from_millis(100),
        });
        let owner = Owner { slot: 0, epoch: 1 };
        writer.begin(owner).unwrap();
        writer.write_samples(&pcm16_bytes(&vec![0; 2_880])).unwrap();
        mixer.write_f32_samples(AudioLane::Sfx, &vec![0.25; 9_600]);
        let now = Instant::now();
        for step in 0..9 {
            let mixed = mixer.mix_for_test_at(960, now + Duration::from_millis(step * 25));
            assert!(mixed.iter().all(|sample| (*sample - 0.25).abs() < 0.001));
        }
        writer.abort_owner(owner, super::super::owner::AbortReason::Interrupted);
        // The sinc startup output and rounded-up delay leave a 2,400-sample prefix.
        assert_eq!(writer.owners.terminal_checkpoint(owner), Some(10));
        let after_retirement = mixer.mix_for_test_at(960, now + Duration::from_millis(225));
        assert!(after_retirement
            .iter()
            .all(|sample| (*sample - 0.25).abs() < 0.001));
        assert_eq!(writer.owners.terminal_checkpoint(owner), Some(10));
    }

    #[test]
    fn maturity_saturation_drops_new_candidate() {
        use super::*;
        let owners = OwnerTable::new();
        let owner = Owner { slot: 0, epoch: 1 };
        owners.assign(owner);
        let mut queue = CheckpointMaturity::candidate(CheckpointProfile {
            rate: 24_000,
            channels: 1,
            min_frames: 480,
            max_frames: 480,
            max_gap: Duration::from_millis(100),
        });
        let now = Instant::now();
        queue.start(now, 480, 24_000, 1, &owners);
        for ticks in 1..=65 {
            queue.marker(owner, ticks);
        }
        queue.finish(now, 480, 24_000, &owners);
        queue.start(now + Duration::from_millis(41), 480, 24_000, 1, &owners);
        assert!(owners.abort(owner, super::super::owner::AbortReason::Interrupted));
        assert_eq!(owners.terminal_checkpoint(owner), Some(64));
    }

    #[test]
    fn timed_rio_prefix_matures_while_other_lane_continues() {
        use super::*;
        let (mixer, mut writer) = AudioMixer::new_test(24_000);
        writer.enable_checkpoint_candidate();
        mixer.enable_test_maturity(CheckpointProfile {
            rate: 24_000,
            channels: 1,
            min_frames: 480,
            max_frames: 480,
            max_gap: Duration::from_millis(100),
        });
        let owner = Owner { slot: 0, epoch: 1 };
        writer.begin(owner).unwrap();
        writer.write_samples(&pcm16_bytes(&vec![0; 2_880])).unwrap();
        mixer.write_f32_samples(AudioLane::Sfx, &vec![0.25; 4_320]);
        let now = Instant::now();
        for step in 0..9 {
            let mixed = mixer.mix_for_test_at(480, now + Duration::from_millis(step * 25));
            assert!(mixed.iter().all(|sample| (*sample - 0.25).abs() < 0.001));
        }
        writer.abort_owner(owner, super::super::owner::AbortReason::Interrupted);
        assert_eq!(writer.owners.terminal_checkpoint(owner), Some(12));
    }

    #[cfg(windows)]
    #[test]
    fn mute_invalidates_route_even_without_an_owner() {
        let (mixer, writer) = AudioMixer::new_test(24_000);
        let route = writer.owner_table();
        assert!(route.route_healthy());
        mixer.set_volume(AudioLane::Rio, 0.0);
        mixer.set_volume(AudioLane::Rio, 1.0);
        assert!(!route.route_healthy());
    }

    #[test]
    fn candidate_is_unknown_in_same_callback_and_before_deadline() {
        use super::*;
        for later_callback in [false, true] {
            let owners = OwnerTable::new();
            let owner = Owner { slot: 0, epoch: 1 };
            owners.assign(owner);
            let mut queue = CheckpointMaturity::candidate(CheckpointProfile {
                rate: 24_000,
                channels: 1,
                min_frames: 480,
                max_frames: 480,
                max_gap: Duration::from_millis(100),
            });
            let now = Instant::now();
            queue.start(now, 480, 24_000, 1, &owners);
            queue.marker(owner, 12);
            queue.finish(now, 480, 24_000, &owners);
            if later_callback {
                queue.start(now + Duration::from_millis(39), 480, 24_000, 1, &owners);
            }
            assert!(owners.abort(owner, super::super::owner::AbortReason::Interrupted));
            assert_eq!(owners.terminal_checkpoint(owner), None);
        }
    }

    #[test]
    fn callback_configuration_mismatch_revokes_route_and_candidate() {
        use super::*;
        let owners = OwnerTable::new();
        let owner = Owner { slot: 0, epoch: 1 };
        owners.assign(owner);
        let mut queue = CheckpointMaturity::candidate(CheckpointProfile {
            rate: 24_000,
            channels: 1,
            min_frames: 480,
            max_frames: 480,
            max_gap: Duration::from_millis(100),
        });
        let now = Instant::now();
        queue.start(now, 480, 24_000, 1, &owners);
        queue.marker(owner, 12);
        queue.finish(now, 480, 24_000, &owners);
        queue.start(now + Duration::from_millis(41), 479, 24_000, 1, &owners);
        assert!(!owners.route_healthy());
        assert!(owners.abort(owner, super::super::owner::AbortReason::Interrupted));
        assert_eq!(owners.terminal_checkpoint(owner), None);
    }

    #[test]
    fn callback_stall_rejects_pending_candidate() {
        use super::*;
        let owners = OwnerTable::new();
        let owner = Owner { slot: 0, epoch: 1 };
        owners.assign(owner);
        let mut queue = CheckpointMaturity::candidate(CheckpointProfile {
            rate: 24_000,
            channels: 1,
            min_frames: 480,
            max_frames: 480,
            max_gap: Duration::from_millis(100),
        });
        let now = Instant::now();
        queue.start(now, 480, 24_000, 1, &owners);
        queue.marker(owner, 12);
        queue.finish(now, 480, 24_000, &owners);
        queue.start(now + Duration::from_secs(1), 480, 24_000, 1, &owners);
        assert!(owners.abort(owner, super::super::owner::AbortReason::Interrupted));
        assert_eq!(owners.terminal_checkpoint(owner), None);
    }

    #[test]
    fn candidate_matures_only_in_later_callback_after_full_batch() {
        use super::*;
        let owners = OwnerTable::new();
        let owner = Owner { slot: 0, epoch: 1 };
        owners.assign(owner);
        let mut queue = CheckpointMaturity::candidate(CheckpointProfile {
            rate: 24_000,
            channels: 1,
            min_frames: 480,
            max_frames: 480,
            max_gap: Duration::from_millis(100),
        });
        let now = Instant::now();
        queue.start(now, 480, 24_000, 1, &owners);
        queue.marker(owner, 12);
        queue.finish(now, 480, 24_000, &owners);
        queue.start(now + Duration::from_millis(39), 480, 24_000, 1, &owners);
        assert!(owners.seal(owner));
        assert_eq!(owners.terminal_checkpoint(owner), None);
        queue.start(now + Duration::from_millis(41), 480, 24_000, 1, &owners);
        assert!(owners.drain(owner));
        assert_eq!(owners.terminal_checkpoint(owner), Some(12));
    }

    #[test]
    fn invalid_zero_rate_disables_checkpoint() {
        let (_mixer, mut writer) = AudioMixer::new_test(24_000);
        writer.enable_checkpoint_candidate();
        let owner = super::Owner { slot: 0, epoch: 1 };
        writer.begin(owner).unwrap();
        assert!(writer.owners.publish_checkpoint(owner, 2));
        writer.device_sample_rate = 0;
        writer.account_checkpoint(480, 480);
        writer.abort_owner(owner, super::super::owner::AbortReason::Interrupted);
        assert_eq!(writer.owners.terminal_checkpoint(owner), None);
    }

    #[test]
    fn fractional_resampler_delay_is_rounded_up() {
        let (mixer, mut writer) = AudioMixer::new_test(44_100);
        writer.enable_checkpoint_candidate();
        writer.begin(super::Owner { slot: 0, epoch: 1 }).unwrap();
        writer.account_checkpoint(480, 1_117);
        assert_eq!(mixer.lane_buffer_len(AudioLane::Rio), 0);
    }

    #[test]
    fn resampled_carry_and_final_padding_do_not_grant_extra_credit() {
        use ringbuf::traits::Consumer as _;
        let (mixer, mut writer) = AudioMixer::new_test(48_000);
        writer.enable_checkpoint_candidate();
        let owner = super::Owner { slot: 0, epoch: 1 };
        writer.begin(owner).unwrap();
        writer.write_samples(&pcm16_bytes(&vec![0; 2_880])).unwrap();
        writer.write_samples(&pcm16_bytes(&vec![0; 239])).unwrap();
        writer.finish().unwrap();
        let mut consumer = mixer.test_rio_consumer.as_ref().unwrap().lock();
        let markers: Vec<_> = std::iter::from_fn(|| consumer.try_pop())
            .filter_map(|entry| match entry {
                super::RioEntry::Marker(tag, ticks) => Some((tag, ticks)),
                _ => None,
            })
            .collect();
        assert!(!markers.is_empty());
        assert!(markers
            .iter()
            .all(|(tag, ticks)| *tag == owner && u64::from(*ticks) * 240 <= 3_119));
    }

    #[test]
    fn direct_loss_invalidates_previously_published_evidence() {
        let (_mixer, mut writer) = AudioMixer::new_test(24_000);
        writer.enable_checkpoint_candidate();
        let owner = super::Owner { slot: 0, epoch: 1 };
        writer.begin(owner).unwrap();
        assert!(writer.owners.publish_checkpoint(owner, 2));
        writer
            .write_samples(&pcm16_bytes(&vec![0; 48_001]))
            .unwrap();
        writer.abort_owner(owner, super::super::owner::AbortReason::Interrupted);
        assert_eq!(writer.owners.terminal_checkpoint(owner), None);
    }

    #[test]
    fn direct_candidate_places_marker_after_real_source_block() {
        let (mixer, mut writer) = AudioMixer::new_test(24_000);
        writer.enable_checkpoint_candidate();
        writer.begin(super::Owner { slot: 0, epoch: 1 }).unwrap();
        writer.write_samples(&pcm16_bytes(&vec![0; 480])).unwrap();
        assert_eq!(mixer.lane_buffer_len(AudioLane::Rio), 481);
    }

    #[test]
    fn retirement_survives_extracted_batch_race_and_preserves_successor() {
        use super::*;
        let parts = AudioMixer::build_components(48_000).unwrap();
        let pending = Arc::new(Mutex::new(VecDeque::new()));
        let mut producer = parts.rio_producer;
        let mut consumer = parts.rio_consumer;
        let owners = parts.owners.clone();
        let mut state = RioWriteState {
            diagnostics: parts.diagnostics,
            target: RioWriteTarget::Pending {
                pending: pending.clone(),
                drain_thread: Arc::new(thread::current()),
            },
            owners: owners.clone(),
            current: None,
            #[cfg(any(windows, target_os = "macos"))]
            estimated: None,
            produced: false,
            checkpoint_candidate: false,
            checkpoint_valid: false,
            real_processed: 0,
            output_frames: 0,
            last_marker_source: 0,
            resampler: parts.resampler,
            leftover: Vec::new(),
            playback_chunk: parts.playback_chunk,
            drops: parts.rio_drops,
            device_sample_rate: 48_000,
            pending_warned: AtomicBool::new(false),
            finalization_error: None,
        };
        let a = Owner { slot: 0, epoch: 1 };
        let b = Owner { slot: 1, epoch: 2 };
        state.begin(a).unwrap();
        state
            .write_samples(&pcm16_bytes(&vec![-26_000; 960]))
            .unwrap();
        let mut local = extract_pending(&pending);
        push_extracted(&mut producer, local.pop_front().unwrap()).unwrap();
        state
            .write_samples(&pcm16_bytes(&vec![-26_000; 580]))
            .unwrap();
        assert!(!pending.lock().is_empty());
        assert!(!local.is_empty());
        assert!(consumer.occupied_len() > 0);
        assert!(state.leftover_len() > 0);
        let checked_before_abort = local.pop_front().unwrap();
        assert!(owners.selects_sample(checked_before_abort.owner()));
        state.abort_owner(a, super::super::owner::AbortReason::Interrupted);
        state.begin(b).unwrap();
        state
            .write_samples(&pcm16_bytes(&vec![26_000; 960]))
            .unwrap();
        state.finish().unwrap();
        // This is the production push after a successful pre-abort check.
        push_extracted(&mut producer, checked_before_abort).unwrap();
        local.extend(extract_pending(&pending));
        for entry in local {
            if owners.selects_sample(entry.owner()) {
                push_extracted(&mut producer, entry).unwrap();
            } else {
                owners.removed(false);
            }
        }
        let mut budget = 20_000;
        let mut selected = Vec::new();
        let mut maturity = CheckpointMaturity::new();
        while let Some((_, sample)) = select_rio_sample(
            &mut consumer,
            &owners,
            &mut budget,
            &mut maturity,
            |_, _| {},
        ) {
            selected.push(sample);
        }
        assert!(selected.iter().any(|sample| *sample > 0.3));
        assert!(selected.iter().all(|sample| *sample > -0.3));
        assert_eq!(
            owners.state(a),
            Some(super::super::owner::OwnerState::Aborted(
                super::super::owner::AbortReason::Interrupted
            ))
        );
        assert_eq!(
            owners.state(b),
            Some(super::super::owner::OwnerState::Drained)
        );
    }

    #[test]
    fn exact_abort_preserves_sealed_predecessor_and_callback_budget() {
        use super::*;
        let (mixer, mut state) = AudioMixer::new_test(24_000);
        let a = Owner { slot: 0, epoch: 1 };
        let b = Owner { slot: 1, epoch: 2 };
        let c = Owner { slot: 2, epoch: 3 };
        state.begin(a).unwrap();
        state.write_samples(&pcm16_bytes(&[16_000])).unwrap();
        state.finish().unwrap();
        state.begin(b).unwrap();
        state.write_samples(&pcm16_bytes(&[-16_000; 100])).unwrap();
        state.abort_owner(b, super::super::owner::AbortReason::Incomplete);
        state.begin(c).unwrap();
        state.write_samples(&pcm16_bytes(&[24_000])).unwrap();
        state.finish().unwrap();
        assert!((mixer.mix_for_test(1)[0] - 16_000.0 / 32768.0).abs() < 0.001);
        assert_eq!(mixer.mix_for_test(1), vec![0.0]); // 66 inspections cannot reach C
        assert!((mixer.mix_for_test(1)[0] - 24_000.0 / 32768.0).abs() < 0.001);
        mixer.mix_for_test(1); // consume C's End
        assert_eq!(
            state.owners.state(a),
            Some(super::super::owner::OwnerState::Drained)
        );
        assert_eq!(
            state.owners.state(b),
            Some(super::super::owner::OwnerState::Aborted(
                super::super::owner::AbortReason::Incomplete
            ))
        );
        assert_eq!(
            state.owners.state(c),
            Some(super::super::owner::OwnerState::Drained)
        );
    }

    #[test]
    fn device_swap_revokes_old_callbacks_and_retains_terminal() {
        use crate::runtime::{AudioAbortReason, AudioPlaybackSink, AudioTerminal};
        let (old_mixer, old_writer) = AudioMixer::new_test(24_000);
        let handle = crate::audio::MixerHandle::new(old_writer);
        let old = handle.begin().unwrap();
        handle.write_samples(old, &pcm16_bytes(&[-20_000])).unwrap();
        handle.finish(old).unwrap();
        let (new_mixer, new_writer) = AudioMixer::new_test(24_000);
        handle.swap_state(new_writer);
        assert_eq!(
            handle.terminal(old),
            Some(AudioTerminal::Aborted(AudioAbortReason::DeviceReset))
        );
        let new = handle.begin().unwrap();
        handle.write_samples(new, &pcm16_bytes(&[20_000])).unwrap();
        handle.finish(new).unwrap();
        assert_eq!(old_mixer.mix_for_test(2), vec![0.0, 0.0]);
        assert!((new_mixer.mix_for_test(1)[0] - 20_000.0 / 32768.0).abs() < 0.001);
        new_mixer.mix_for_test(1);
        assert_eq!(handle.terminal(new), Some(AudioTerminal::Drained));
        assert_eq!(
            handle.terminal(old),
            Some(AudioTerminal::Aborted(AudioAbortReason::DeviceReset))
        );
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn lost_mixer_samples_disqualify_an_elapsed_estimate() {
        use crate::runtime::AudioTerminal;

        let (mixer, writer) = AudioMixer::new_test(24_000);
        let table = writer.owner_table();
        let handle = Arc::new(crate::audio::MixerHandle::new(writer));
        let sink = handle.estimated_sink();
        let epoch = sink.begin().unwrap();
        let owner = super::Owner { slot: 0, epoch };
        sink.write_samples(epoch, &pcm16_bytes(&vec![73; 48_001]))
            .unwrap();
        mixer.mix_for_test(1_000);
        sink.finish(epoch).unwrap();
        mixer.mix_for_test(48_001);
        assert_eq!(sink.terminal(epoch), Some(AudioTerminal::Drained));
        table.publish_estimated_completion(owner);
        assert!(table.has_estimated_completion(owner));
        assert_eq!(
            handle.take_estimated_completion(epoch, table.route_id()),
            None
        );
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn resampled_silence_keeps_the_source_dependent_tail() {
        let (_mixer, writer) = AudioMixer::new_test(44_100);
        let handle = Arc::new(crate::audio::MixerHandle::new(writer));
        let sink = handle.estimated_sink();
        let owner = sink.begin().unwrap();
        sink.write_samples(owner, &pcm16_bytes(&[0; 512])).unwrap();
        sink.finish(owner).unwrap();
        assert_eq!(sink.pending(), 1_176 + 1);
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn missing_timing_revokes_unclaimed_completion() {
        use super::{EstimatedPlayback, Owner, OwnerTable};
        use cpal::{OutputStreamTimestamp, StreamInstant};
        let table = OwnerTable::new();
        let owner = Owner { slot: 0, epoch: 1 };
        table.assign(owner);
        assert!(table.seal(owner));
        let mut estimated = EstimatedPlayback::new();
        estimated.begin(
            Some(OutputStreamTimestamp {
                callback: StreamInstant::new(1, 0),
                playback: StreamInstant::new(2, 0),
            }),
            &table,
        );
        estimated.frame(owner, 0);
        assert!(table.drain(owner));
        estimated.end(owner, true);
        estimated.finish(24_000);
        estimated.begin(
            Some(OutputStreamTimestamp {
                callback: StreamInstant::new(2, 42_000),
                playback: StreamInstant::new(2, 43_000),
            }),
            &table,
        );
        assert!(table.has_estimated_completion(owner));
        estimated.begin(None, &table);
        assert!(!table.has_estimated_completion(owner));
    }

    #[test]
    fn released_slot_reuse_rejects_stale_ring_samples_and_end() {
        use crate::runtime::{AudioAbortReason, AudioPlaybackSink, AudioTerminal};
        let (mixer, writer) = AudioMixer::new_test(24_000);
        let handle = crate::audio::MixerHandle::new(writer);
        let old = handle.begin().unwrap();
        handle.write_samples(old, &pcm16_bytes(&[-20_000])).unwrap();
        handle.finish(old).unwrap();
        handle.abort(old, AudioAbortReason::Interrupted);
        assert_eq!(
            handle.terminal(old),
            Some(AudioTerminal::Aborted(AudioAbortReason::Interrupted))
        );
        handle.release(old);
        let new = handle.begin().unwrap();
        handle.write_samples(new, &pcm16_bytes(&[20_000])).unwrap();
        handle.finish(new).unwrap();
        assert!((mixer.mix_for_test(1)[0] - 20_000.0 / 32768.0).abs() < 0.001);
        mixer.mix_for_test(1);
        assert_eq!(handle.terminal(new), Some(AudioTerminal::Drained));
    }

    #[test]
    fn owner_capacity_retains_terminals_until_released() {
        use crate::runtime::AudioPlaybackSink;
        let (mixer, writer) = AudioMixer::new_test(24_000);
        let handle = crate::audio::MixerHandle::new(writer);
        let mut owners = Vec::new();
        for _ in 0..super::super::owner::OWNER_CAPACITY {
            let owner = handle.begin().unwrap();
            handle.finish(owner).unwrap();
            owners.push(owner);
        }
        assert!(matches!(
            handle.begin(),
            Err(crate::error::PlaybackError::OwnerCapacity)
        ));
        mixer.mix_for_test(1024);
        // A drained slot remains unavailable until its terminal was submitted.
        assert!(matches!(
            handle.begin(),
            Err(crate::error::PlaybackError::OwnerCapacity)
        ));
        handle.release(owners[0]);
        assert!(handle.begin().is_ok());
    }

    fn pcm16_bytes(samples: &[i16]) -> Vec<u8> {
        let mut out = Vec::with_capacity(samples.len() * 2);
        for sample in samples {
            out.extend_from_slice(&sample.to_le_bytes());
        }
        out
    }

    #[test]
    fn mixer_create_with_three_lanes() {
        let (mixer, rio_state) = AudioMixer::new_test(48_000);
        assert_eq!(mixer.device_sample_rate(), 48_000);
        assert!(rio_state.has_resampler());
    }

    #[test]
    fn mixer_write_pcm16_to_rio_resamples_into_buffer() {
        let (mixer, mut rio_state) = AudioMixer::new_test(48_000);
        rio_state.begin(super::Owner { slot: 0, epoch: 1 }).unwrap();
        let pcm = pcm16_bytes(&vec![16_000; 480]);
        rio_state
            .write_samples(&pcm)
            .expect("rio write should succeed");
        assert!(mixer.lane_buffer_len(AudioLane::Rio) > 0);
    }

    #[test]
    fn mixer_write_f32_to_sfx_goes_directly_to_buffer() {
        let (mixer, _rio_state) = AudioMixer::new_test(48_000);
        mixer.write_f32_samples(AudioLane::Sfx, &[0.25, -0.5, 0.75]);
        assert_eq!(mixer.lane_buffer_len(AudioLane::Sfx), 3);
    }

    #[test]
    fn mixer_write_to_rio_and_sfx_populates_both_lanes() {
        let (mixer, mut rio_state) = AudioMixer::new_test(48_000);
        rio_state.begin(super::Owner { slot: 0, epoch: 1 }).unwrap();
        let pcm = pcm16_bytes(&vec![8_000; 480]);
        rio_state
            .write_samples(&pcm)
            .expect("rio write should succeed");
        mixer.write_f32_samples(AudioLane::Sfx, &[0.1, 0.2, 0.3]);
        assert!(mixer.lane_buffer_len(AudioLane::Rio) > 0);
        assert_eq!(mixer.lane_buffer_len(AudioLane::Sfx), 3);
    }

    #[test]
    fn mixer_flush_rio_clears_only_rio_lane() {
        let (mixer, mut rio_state) = AudioMixer::new_test(48_000);
        rio_state.begin(super::Owner { slot: 0, epoch: 1 }).unwrap();
        // In test mode (Direct target), push_f32 goes straight to SPSC
        rio_state.push_f32(&[0.2, 0.3]);
        mixer.write_f32_samples(AudioLane::Sfx, &[0.8, 0.9]);

        rio_state.flush();
        mixer.drain_flush_for_test();

        assert_eq!(mixer.lane_buffer_len(AudioLane::Rio), 0);
        assert_eq!(mixer.lane_buffer_len(AudioLane::Sfx), 2);
    }

    #[test]
    fn mixer_finish_rio_drains_resampler_leftover() {
        let (mixer, mut rio_state) = AudioMixer::new_test(48_000);
        rio_state.begin(super::Owner { slot: 0, epoch: 1 }).unwrap();
        let pcm = pcm16_bytes(&vec![10_000; 120]);
        rio_state
            .write_samples(&pcm)
            .expect("rio write should succeed");
        assert!(rio_state.leftover_len() > 0);
        rio_state.finish().unwrap();
        assert_eq!(rio_state.leftover_len(), 0);
        assert!(mixer.lane_buffer_len(AudioLane::Rio) > 0);
    }

    #[test]
    fn mixer_finish_sfx_is_noop() {
        let (mixer, _rio_state) = AudioMixer::new_test(48_000);
        mixer.write_f32_samples(AudioLane::Sfx, &[0.6, 0.7]);
        mixer.finish(AudioLane::Sfx);
        assert_eq!(mixer.lane_buffer_len(AudioLane::Sfx), 2);
    }

    #[test]
    fn mixer_volume_scaling_halves_output() {
        let (mixer, _rio_state) = AudioMixer::new_test(48_000);
        mixer.set_volume(AudioLane::Sfx, 0.5);
        mixer.write_f32_samples(AudioLane::Sfx, &[1.0]);
        let out = mixer.mix_for_test(1);
        assert!((out[0] - 0.5).abs() < 0.01);
    }

    #[test]
    fn mixer_zero_volume_outputs_silence() {
        let (mixer, _rio_state) = AudioMixer::new_test(48_000);
        mixer.set_volume(AudioLane::Sfx, 0.0);
        mixer.write_f32_samples(AudioLane::Sfx, &[0.8, -0.8]);
        let out = mixer.mix_for_test(2);
        assert_eq!(out, vec![0.0, 0.0]);
    }

    #[test]
    fn cancelled_wait_tone_leaves_other_sfx_intact() {
        let (mixer, _writer) = AudioMixer::new_test(24_000);
        mixer.play_oneshot(AudioLane::Sfx, &[0.25; 64]);
        mixer.set_wait_tone(Some(1.0));
        mixer.set_wait_tone(None);
        assert_eq!(mixer.mix_for_test(64), vec![0.25; 64]);
        mixer.set_wait_tone(Some(1.0));
        assert!(mixer.mix_for_test(1920).iter().any(|v| v.abs() > 0.1));
        assert_eq!(mixer.mix_for_test(64), vec![0.; 64]);
    }

    #[test]
    fn mixer_play_oneshot_pushes_samples_immediately() {
        let (mixer, _rio_state) = AudioMixer::new_test(48_000);
        mixer.play_oneshot(AudioLane::Sfx, &[0.2, -0.2, 0.3]);
        assert_eq!(mixer.lane_buffer_len(AudioLane::Sfx), 3);
    }

    #[cfg(windows)]
    #[test]
    fn sample_cancellation_preserves_rio_sfx_and_legacy_system_queues() {
        use crate::runtime::AudioPlaybackSink;
        let (mixer, writer) = AudioMixer::new_test(24_000);
        let rio = super::super::MixerHandle::new(writer);
        let flight = rio.begin().unwrap();
        let pcm: Vec<u8> = (0..32).flat_map(|_| 8192i16.to_le_bytes()).collect();
        rio.write_samples(flight, &pcm).unwrap();
        mixer.play_oneshot(AudioLane::Sfx, &[0.1; 32]);
        mixer.play_oneshot(AudioLane::System, &[0.05; 32]);
        let feed = mixer.sample_feed();
        let sample = feed.begin().unwrap();
        feed.write(sample, &[0.2; 8]).unwrap();
        feed.finish(sample).unwrap();
        assert!(mixer
            .mix_for_test(4)
            .iter()
            .all(|value| (*value - 0.6).abs() < 0.0001));
        feed.cancel(sample);
        assert!(mixer
            .mix_for_test(4)
            .iter()
            .all(|value| (*value - 0.4).abs() < 0.0001));
        mixer.mix_for_test(1);
        assert_eq!(feed.outcome(sample), Some(false));
        assert!(feed.live());
        assert!(rio.terminal(flight).is_none());
        rio.write_samples(flight, &pcm).unwrap();
    }

    #[test]
    fn ring_buffer_overflow_drops_newest_in_direct_mode() {
        let (_mixer, mut rio_state) = AudioMixer::new_test(48_000);
        rio_state.begin(super::Owner { slot: 0, epoch: 1 }).unwrap();
        use ringbuf::traits::Observer as _;
        // In Direct mode, push_f32 goes straight to SPSC
        if let super::RioWriteTarget::Direct(ref producer) = rio_state.target {
            let capacity = producer.vacant_len() + producer.occupied_len();
            // Fill to capacity
            let samples: Vec<f32> = vec![0.1; capacity];
            rio_state.push_f32(&samples);
            // Buffer full — further pushes drop
            rio_state.push_f32(&[0.5]);
            assert_eq!(
                rio_state.drops.load(std::sync::atomic::Ordering::Relaxed),
                1
            );
        } else {
            panic!("new_test should use Direct target");
        }
    }
}
