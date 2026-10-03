//! Bounded native-client device media. No stream exists before explicit admission.

use crate::error::NativeMediaError as MediaError;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use parking_lot::Mutex;
use std::collections::{HashSet, VecDeque};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc::{sync_channel, Receiver, SyncSender, TrySendError},
    Arc,
};
use std::thread::{self, JoinHandle};

const WIRE_RATE: u64 = 24_000;
const FRAME: usize = 480;
const INPUT_CAP: u64 = 480_000;
const OUTPUT_CAP: u64 = 48_000;
const RANGE_CAP: usize = 256;
const RETIRED_CAP: usize = 256;

fn valid_operation(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}
fn valid_media_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 10
        && (id.len() == 1 || !id.starts_with('0'))
        && id.bytes().all(|byte| byte.is_ascii_digit())
        && id
            .parse::<u32>()
            .is_ok_and(|value| (1..=i32::MAX as u32).contains(&value))
}

pub(crate) struct FinalAudio {
    pub frames: Vec<Vec<i16>>,
    pub final_samples: u64,
}

/// Worker-owned conversion. The callback only transfers bounded raw buffers.
struct CaptureConversion {
    input_rate: u64,
    channels: usize,
    input_frames: u64,
    next_wire: u64,
    previous: f32,
    frames: Vec<Vec<i16>>,
    partial: Vec<i16>,
}

impl CaptureConversion {
    fn new(input_rate: u32, channels: usize) -> Result<Self, MediaError> {
        if !(8_000..=384_000).contains(&input_rate) || !(1..=32).contains(&channels) {
            return Err(MediaError::Device);
        }
        Ok(Self {
            input_rate: u64::from(input_rate),
            channels,
            input_frames: 0,
            next_wire: 0,
            previous: 0.0,
            frames: Vec::new(),
            partial: Vec::with_capacity(FRAME),
        })
    }

    fn emit(&mut self, value: f32) -> Result<(), MediaError> {
        if !value.is_finite() || self.next_wire >= INPUT_CAP {
            return Err(if value.is_finite() {
                MediaError::Overflow
            } else {
                MediaError::Loss
            });
        }
        self.partial
            .push((value.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16);
        self.next_wire = self.next_wire.checked_add(1).ok_or(MediaError::Overflow)?;
        if self.partial.len() == FRAME {
            self.frames.push(std::mem::replace(
                &mut self.partial,
                Vec::with_capacity(FRAME),
            ));
        }
        Ok(())
    }

    fn push_interleaved(&mut self, input: &[f32]) -> Result<(), MediaError> {
        if !input.len().is_multiple_of(self.channels) {
            return Err(MediaError::Loss);
        }
        for channel_frame in input.chunks_exact(self.channels) {
            let mut sum = 0.0f64;
            for &sample in channel_frame {
                if !sample.is_finite() {
                    return Err(MediaError::Loss);
                }
                sum += f64::from(sample);
            }
            let current = (sum / self.channels as f64) as f32;
            let index = self.input_frames;
            let current_position = index.checked_mul(WIRE_RATE).ok_or(MediaError::Overflow)?;
            while self
                .next_wire
                .checked_mul(self.input_rate)
                .ok_or(MediaError::Overflow)?
                <= current_position
            {
                let target = self.next_wire * self.input_rate;
                let value = if index == 0 {
                    current
                } else {
                    let prior = (index - 1) * WIRE_RATE;
                    let fraction = (target - prior) as f32 / WIRE_RATE as f32;
                    self.previous + (current - self.previous) * fraction
                };
                self.emit(value)?;
            }
            self.previous = current;
            self.input_frames = index.checked_add(1).ok_or(MediaError::Overflow)?;
        }
        Ok(())
    }

    fn finish(mut self) -> Result<FinalAudio, MediaError> {
        let target = self
            .input_frames
            .checked_mul(WIRE_RATE)
            .ok_or(MediaError::Overflow)?
            .checked_add(self.input_rate - 1)
            .ok_or(MediaError::Overflow)?
            / self.input_rate;
        if target > INPUT_CAP {
            return Err(MediaError::Overflow);
        }
        while self.next_wire < target {
            self.emit(self.previous)?;
        }
        if !self.partial.is_empty() {
            self.frames.push(self.partial);
        }
        Ok(FinalAudio {
            frames: self.frames,
            final_samples: self.next_wire,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Accounting {
    uid: String,
    sample_rate: u32,
    buffer_frames: u32,
    device_latency: u32,
    safety_offset: u32,
    stream_latency: u32,
    stream_ids: Vec<u32>,
}

impl Accounting {
    fn delay_frames(&self) -> Result<u64, MediaError> {
        if self.uid.is_empty() || self.sample_rate == 0 || self.buffer_frames == 0 {
            return Err(MediaError::Timing);
        }
        [
            self.buffer_frames,
            self.device_latency,
            self.safety_offset,
            self.stream_latency,
        ]
        .into_iter()
        .try_fold(0u64, |sum, part| {
            sum.checked_add(u64::from(part)).ok_or(MediaError::Timing)
        })
    }
    #[cfg(test)]
    fn fixture(delay: u32) -> Self {
        Self {
            uid: "fixture".into(),
            sample_rate: 48_000,
            buffer_frames: delay,
            device_latency: 0,
            safety_offset: 0,
            stream_latency: 0,
            stream_ids: vec![1],
        }
    }
}

#[derive(Debug)]
struct SubmittedRange {
    end_wire: u64,
    deadline_ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Progress {
    pub cursor: u64,
    pub complete: bool,
}

/// The CPAL callback and caller share this bounded queue. Its deadlines are
/// device/host-clock evidence, never callback dequeue counts alone.
struct PlaybackQueue {
    operation: String,
    output: String,
    rate: u32,
    received: u64,
    submitted: u64,
    rendered: u64,
    device_generated: u64,
    device_consumed: u64,
    pending: VecDeque<f32>,
    ranges: VecDeque<SubmittedRange>,
    final_count: Option<u64>,
    accounting: Option<Accounting>,
    last_clock: Option<u64>,
    last_device_sample: Option<f64>,
    last_callback_ns: Option<u64>,
    wait_started_ns: Option<u64>,
    last_progress_ns: Option<u64>,
    retired: HashSet<String>,
    revoked: bool,
    fault: Option<MediaError>,
}

impl PlaybackQueue {
    fn new(operation: &str, output: &str, rate: u32) -> Result<Self, MediaError> {
        if operation.is_empty() || output.is_empty() || !(24_000..=384_000).contains(&rate) {
            return Err(MediaError::Identity);
        }
        Ok(Self {
            operation: operation.into(),
            output: output.into(),
            rate,
            received: 0,
            submitted: 0,
            rendered: 0,
            device_generated: 0,
            device_consumed: 0,
            pending: VecDeque::new(),
            ranges: VecDeque::with_capacity(RANGE_CAP),
            final_count: None,
            accounting: None,
            last_clock: None,
            last_device_sample: None,
            last_callback_ns: None,
            wait_started_ns: None,
            last_progress_ns: None,
            retired: HashSet::new(),
            revoked: false,
            fault: None,
        })
    }
    fn check(&self, operation: &str, output: &str) -> Result<(), MediaError> {
        if self.retired.contains(output) {
            return Err(MediaError::Retired);
        }
        if self.revoked {
            return Err(self.fault.unwrap_or(MediaError::Retired));
        }
        if operation != self.operation || output != self.output {
            return Err(MediaError::Identity);
        }
        Ok(())
    }
    fn fail<T>(&mut self, error: MediaError) -> Result<T, MediaError> {
        self.revoked = true;
        self.fault = Some(error);
        self.pending.clear();
        self.ranges.clear();
        Err(error)
    }
    fn queue(
        &mut self,
        operation: &str,
        output: &str,
        start: u64,
        pcm: &[i16],
    ) -> Result<(), MediaError> {
        self.check(operation, output)?;
        if pcm.is_empty()
            || pcm.len() > FRAME
            || self.final_count.is_some()
            || start != self.received
        {
            return self.fail(MediaError::Sequence);
        }
        if self.received == self.rendered {
            self.wait_started_ns = None;
            self.last_progress_ns = None;
        }
        let end = self
            .received
            .checked_add(pcm.len() as u64)
            .ok_or(MediaError::Overflow)?;
        if end.checked_sub(self.rendered).ok_or(MediaError::Overflow)? > OUTPUT_CAP {
            return self.fail(MediaError::Overflow);
        }
        for (offset, &sample) in pcm.iter().enumerate() {
            let wire_end = start + offset as u64 + 1;
            let device_end = wire_end
                .checked_mul(u64::from(self.rate))
                .ok_or(MediaError::Overflow)?
                / WIRE_RATE;
            let frames = device_end
                .checked_sub(self.device_generated)
                .ok_or(MediaError::Timing)?;
            for _ in 0..frames {
                self.pending.push_back(sample as f32 / 32_768.0);
            }
            self.device_generated = device_end;
        }
        self.received = end;
        Ok(())
    }
    fn done(&mut self, operation: &str, output: &str, count: u64) -> Result<(), MediaError> {
        self.check(operation, output)?;
        if self.final_count.is_some() || count != self.received {
            return self.fail(MediaError::Sequence);
        }
        self.final_count = Some(count);
        Ok(())
    }
    fn render_callback(
        &mut self,
        out: &mut [f32],
        channels: usize,
        callback_ns: u64,
        accounting: &Accounting,
    ) -> Result<(), MediaError> {
        out.fill(0.0);
        if self.revoked {
            return Err(self.fault.unwrap_or(MediaError::Retired));
        }
        if channels == 0
            || !out.len().is_multiple_of(channels)
            || accounting.sample_rate != self.rate
        {
            return self.fail(MediaError::Timing);
        }
        if self.last_callback_ns.is_some_and(|last| callback_ns < last) {
            return self.fail(MediaError::Timing);
        }
        self.last_callback_ns = Some(callback_ns);
        match &self.accounting {
            Some(old) if old != accounting => return self.fail(MediaError::Timing),
            None => self.accounting = Some(accounting.clone()),
            _ => {}
        }
        let mut consumed = 0u64;
        for frame in out.chunks_exact_mut(channels) {
            let Some(sample) = self.pending.pop_front() else {
                break;
            };
            frame.fill(sample);
            consumed += 1;
        }
        if consumed == 0 {
            return Ok(());
        }
        self.device_consumed = self
            .device_consumed
            .checked_add(consumed)
            .ok_or(MediaError::Overflow)?;
        let completed = self
            .device_consumed
            .checked_mul(WIRE_RATE)
            .ok_or(MediaError::Overflow)?
            / u64::from(self.rate);
        let end_wire = if self.pending.is_empty() {
            self.received
        } else {
            completed.min(self.received)
        };
        if end_wire > self.submitted {
            if self.ranges.len() == RANGE_CAP {
                return self.fail(MediaError::Overflow);
            }
            let delay = accounting
                .delay_frames()?
                .checked_add((out.len() / channels) as u64)
                .ok_or(MediaError::Timing)?;
            let ns = delay
                .checked_mul(1_000_000_000)
                .ok_or(MediaError::Timing)?
                .checked_add(u64::from(self.rate) - 1)
                .ok_or(MediaError::Timing)?
                / u64::from(self.rate);
            let deadline_ns = callback_ns.checked_add(ns).ok_or(MediaError::Timing)?;
            self.ranges.push_back(SubmittedRange {
                end_wire,
                deadline_ns,
            });
            self.submitted = end_wire;
        }
        Ok(())
    }
    #[cfg(test)]
    fn poll(&mut self, now_ns: u64, accounting: &Accounting) -> Result<Progress, MediaError> {
        self.poll_checked(now_ns, now_ns as f64, accounting)
    }
    fn poll_checked(
        &mut self,
        now_ns: u64,
        device_sample: f64,
        accounting: &Accounting,
    ) -> Result<Progress, MediaError> {
        if self.revoked {
            return Err(self.fault.unwrap_or(MediaError::Retired));
        }
        if self
            .accounting
            .as_ref()
            .is_some_and(|old| old != accounting)
            || accounting.sample_rate != self.rate
            || accounting.delay_frames().is_err()
            || self.last_clock.is_some_and(|last| now_ns < last)
            || !device_sample.is_finite()
            || device_sample < 0.0
            || self
                .last_device_sample
                .is_some_and(|last| device_sample < last)
        {
            return self.fail(MediaError::Timing);
        }
        self.accounting = Some(accounting.clone());
        self.last_clock = Some(now_ns);
        self.last_device_sample = Some(device_sample);
        let before = self.rendered;
        while self
            .ranges
            .front()
            .is_some_and(|range| range.deadline_ns <= now_ns)
        {
            let range = self.ranges.pop_front().ok_or(MediaError::Timing)?;
            if range.end_wire < self.rendered {
                return self.fail(MediaError::Timing);
            }
            self.rendered = range.end_wire;
        }
        if self.rendered > before {
            self.last_progress_ns = Some(now_ns);
        }
        if self.received > self.rendered {
            let base = self
                .last_progress_ns
                .unwrap_or(*self.wait_started_ns.get_or_insert(now_ns));
            if now_ns.saturating_sub(base) >= 2_000_000_000 {
                return self.fail(MediaError::NoProgress);
            }
        }
        Ok(Progress {
            cursor: self.rendered,
            complete: self.final_count == Some(self.received)
                && self.pending.is_empty()
                && self.ranges.is_empty()
                && self.rendered == self.received,
        })
    }
    fn retire(&mut self, operation: &str, output: &str) -> Result<u64, MediaError> {
        self.check(operation, output)?;
        if self.retired.len() >= RETIRED_CAP {
            return self.fail(MediaError::Overflow);
        }
        self.retired.insert(output.into());
        self.pending.clear();
        self.ranges.clear();
        self.revoked = true;
        self.fault = None;
        Ok(self.rendered)
    }
}

const RAW_CALLBACK_CAP: usize = 8192;
const RAW_QUEUE_CHUNKS: usize = 16;

#[derive(Clone)]
struct CaptureCallback {
    sender: SyncSender<Vec<f32>>,
    failed: Arc<AtomicBool>,
}

impl CaptureCallback {
    fn on_samples(&self, samples: &[f32]) {
        if self.failed.load(Ordering::Acquire) {
            return;
        }
        if samples.len() > RAW_CALLBACK_CAP || samples.is_empty() {
            self.failed.store(true, Ordering::Release);
            return;
        }
        match self.sender.try_send(samples.to_vec()) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                self.failed.store(true, Ordering::Release);
            }
        }
    }
}

fn capture_worker(
    receiver: Receiver<Vec<f32>>,
    failed: Arc<AtomicBool>,
    rate: u32,
    channels: usize,
) -> Result<FinalAudio, MediaError> {
    let mut conversion = CaptureConversion::new(rate, channels)?;
    for raw in receiver {
        if let Err(error) = conversion.push_interleaved(&raw) {
            failed.store(true, Ordering::Release);
            return Err(error);
        }
    }
    if failed.load(Ordering::Acquire) {
        return Err(MediaError::Loss);
    }
    conversion.finish()
}

/// One admitted utterance. Release closes CPAL before draining the worker.
pub(crate) struct CaptureSession {
    operation: String,
    utterance: String,
    stream: Option<cpal::Stream>,
    sender: Option<SyncSender<Vec<f32>>>,
    worker: Option<JoinHandle<Result<FinalAudio, MediaError>>>,
    failed: Arc<AtomicBool>,
}

impl CaptureSession {
    fn spawn(
        operation: &str,
        utterance: &str,
        rate: u32,
        channels: usize,
    ) -> Result<(Self, CaptureCallback), MediaError> {
        if operation.is_empty() || utterance.is_empty() {
            return Err(MediaError::Identity);
        }
        CaptureConversion::new(rate, channels)?;
        let (sender, receiver) = sync_channel(RAW_QUEUE_CHUNKS);
        let failed = Arc::new(AtomicBool::new(false));
        let worker_failed = Arc::clone(&failed);
        let worker = thread::Builder::new()
            .name("kiki-client-capture".into())
            .spawn(move || capture_worker(receiver, worker_failed, rate, channels))
            .map_err(|_| MediaError::Stream)?;
        let callback = CaptureCallback {
            sender: sender.clone(),
            failed: Arc::clone(&failed),
        };
        Ok((
            Self {
                operation: operation.into(),
                utterance: utterance.into(),
                stream: None,
                sender: Some(sender),
                worker: Some(worker),
                failed,
            },
            callback,
        ))
    }
    #[cfg(test)]
    fn test_admitted(
        operation: &str,
        utterance: &str,
        rate: u32,
        channels: usize,
    ) -> Result<Self, MediaError> {
        Self::spawn(operation, utterance, rate, channels).map(|(session, _)| session)
    }
    #[cfg(test)]
    fn callback(&self) -> CaptureCallback {
        CaptureCallback {
            sender: self.sender.as_ref().unwrap().clone(),
            failed: Arc::clone(&self.failed),
        }
    }
    #[cfg(target_os = "macos")]
    fn start(operation: &str, utterance: &str, device_id: &str) -> Result<Self, MediaError> {
        let device = find_device(device_id, true)?;
        let supported = device
            .default_input_config()
            .map_err(|_| MediaError::Device)?;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        let (mut session, callback) = Self::spawn(
            operation,
            utterance,
            config.sample_rate,
            config.channels as usize,
        )?;
        let fault = Arc::clone(&session.failed);
        let stream = match format {
            cpal::SampleFormat::F32 => device.build_input_stream(
                &config,
                move |data: &[f32], _| callback.on_samples(data),
                move |_| {
                    fault.store(true, Ordering::Release);
                },
                None,
            ),
            _ => return Err(MediaError::Device),
        }
        .map_err(|_| MediaError::Stream)?;
        stream.play().map_err(|_| MediaError::Stream)?;
        session.stream = Some(stream);
        Ok(session)
    }
    #[cfg(not(target_os = "macos"))]
    fn start(_: &str, _: &str, _: &str) -> Result<Self, MediaError> {
        Err(MediaError::Unsupported)
    }
    fn release(&mut self, operation: &str, utterance: &str) -> Result<FinalAudio, MediaError> {
        let identity_ok = operation == self.operation && utterance == self.utterance;
        let pause_failed = self
            .stream
            .as_ref()
            .is_some_and(|stream| stream.pause().is_err());
        self.stream.take();
        self.sender.take();
        let joined = self
            .worker
            .take()
            .ok_or(MediaError::Stream)?
            .join()
            .map_err(|_| MediaError::Stream)?;
        if !identity_ok {
            return Err(MediaError::Identity);
        }
        if pause_failed {
            return Err(MediaError::Stream);
        }
        if self.failed.load(Ordering::Acquire) {
            return Err(MediaError::Loss);
        }
        joined
    }
    fn abort(&mut self) {
        self.failed.store(true, Ordering::Release);
        if let Some(stream) = self.stream.as_ref() {
            let _ = stream.pause();
        }
        self.stream.take();
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for CaptureSession {
    fn drop(&mut self) {
        self.abort();
    }
}

#[cfg(target_os = "macos")]
fn find_device(id: &str, input: bool) -> Result<cpal::Device, MediaError> {
    let parsed: cpal::DeviceId = id.parse().map_err(|_| MediaError::Device)?;
    let host = cpal::default_host();
    let device = host.device_by_id(&parsed).ok_or(MediaError::Device)?;
    let supported = if input {
        device.supports_input()
    } else {
        device.supports_output()
    };
    if !supported || device.id().map_err(|_| MediaError::Device)?.to_string() != id {
        return Err(MediaError::Device);
    }
    Ok(device)
}

/// Enumeration reads capabilities and stable IDs; it never builds a stream.
pub(crate) fn available_devices(input: bool) -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        let host = cpal::default_host();
        let devices = if input {
            host.input_devices().map(|v| v.collect::<Vec<_>>())
        } else {
            host.output_devices().map(|v| v.collect::<Vec<_>>())
        };
        devices
            .unwrap_or_default()
            .into_iter()
            .filter_map(|device| {
                let config = if input {
                    device.default_input_config()
                } else {
                    device.default_output_config()
                }
                .ok()?;
                if config.sample_format() != cpal::SampleFormat::F32
                    || (!input && !(24_000..=384_000).contains(&config.sample_rate()))
                {
                    return None;
                }
                if input {
                    CaptureConversion::new(config.sample_rate(), config.channels() as usize)
                        .ok()?;
                } else {
                    timing::properties(&device.id().ok()?.1, config.sample_rate()).ok()?;
                }
                device.id().ok().map(|id| id.to_string())
            })
            .collect()
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = input;
        Vec::new()
    }
}

#[derive(Clone)]
struct PlaybackCallback {
    queue: Arc<Mutex<PlaybackQueue>>,
    generation: Arc<AtomicU64>,
    token: u64,
    accounting: Accounting,
    faulted: Arc<AtomicBool>,
}
impl PlaybackCallback {
    fn render(&self, buffer: &mut [f32], channels: usize, callback_ns: u64) {
        buffer.fill(0.0);
        if self.generation.load(Ordering::Acquire) != self.token {
            return;
        }
        if self
            .queue
            .lock()
            .render_callback(buffer, channels, callback_ns, &self.accounting)
            .is_err()
        {
            buffer.fill(0.0);
            self.faulted.store(true, Ordering::Release);
        }
    }
}

pub(crate) struct PlaybackSession {
    queue: Arc<Mutex<PlaybackQueue>>,
    stream: Arc<Mutex<Option<cpal::Stream>>>,
    generation: Arc<AtomicU64>,
    accounting: Accounting,
    monitor_stop: Arc<AtomicBool>,
    monitor: Option<JoinHandle<()>>,
    latest: Arc<Mutex<Result<Progress, MediaError>>>,
    faulted: Arc<AtomicBool>,
}

impl PlaybackSession {
    #[cfg(test)]
    fn test_started(operation: &str, output: &str, rate: u32) -> Result<Self, MediaError> {
        Ok(Self {
            queue: Arc::new(Mutex::new(PlaybackQueue::new(operation, output, rate)?)),
            stream: Arc::new(Mutex::new(None)),
            generation: Arc::new(AtomicU64::new(1)),
            accounting: Accounting::fixture(1),
            monitor_stop: Arc::new(AtomicBool::new(false)),
            monitor: None,
            latest: Arc::new(Mutex::new(Ok(Progress {
                cursor: 0,
                complete: false,
            }))),
            faulted: Arc::new(AtomicBool::new(false)),
        })
    }
    fn callback(&self) -> PlaybackCallback {
        PlaybackCallback {
            queue: Arc::clone(&self.queue),
            generation: Arc::clone(&self.generation),
            token: self.generation.load(Ordering::Acquire),
            accounting: self.accounting.clone(),
            faulted: Arc::clone(&self.faulted),
        }
    }
    #[cfg(test)]
    fn callback_for_test(&self) -> PlaybackCallback {
        self.callback()
    }
    #[cfg(target_os = "macos")]
    fn start(operation: &str, output: &str, device_id: &str) -> Result<Self, MediaError> {
        let device = find_device(device_id, false)?;
        let uid = device.id().map_err(|_| MediaError::Device)?.1;
        let supported = device
            .default_output_config()
            .map_err(|_| MediaError::Device)?;
        if supported.sample_format() != cpal::SampleFormat::F32 {
            return Err(MediaError::Device);
        }
        let config: cpal::StreamConfig = supported.into();
        let accounting = timing::properties(&uid, config.sample_rate)?;
        let mut queue = PlaybackQueue::new(operation, output, config.sample_rate)?;
        queue.accounting = Some(accounting.clone());
        let mut session = Self {
            queue: Arc::new(Mutex::new(queue)),
            stream: Arc::new(Mutex::new(None)),
            generation: Arc::new(AtomicU64::new(1)),
            accounting,
            monitor_stop: Arc::new(AtomicBool::new(false)),
            monitor: None,
            latest: Arc::new(Mutex::new(Ok(Progress {
                cursor: 0,
                complete: false,
            }))),
            faulted: Arc::new(AtomicBool::new(false)),
        };
        let callback = session.callback();
        let channels = config.channels as usize;
        let error_queue = Arc::clone(&session.queue);
        let timestamp_faulted = Arc::clone(&session.faulted);
        let stream_faulted = Arc::clone(&session.faulted);
        let stream = device
            .build_output_stream(
                &config,
                move |data: &mut [f32], info| {
                    let timestamp = info.timestamp();
                    let callback_ns = timestamp
                        .callback
                        .duration_since(&cpal::StreamInstant::new(0, 0))
                        .and_then(|d| u64::try_from(d.as_nanos()).ok());
                    if let Some(now) = callback_ns {
                        callback.render(data, channels, now);
                    } else {
                        data.fill(0.0);
                        let _ = error_queue.lock().fail::<()>(MediaError::Timing);
                        timestamp_faulted.store(true, Ordering::Release);
                    }
                },
                {
                    let queue = Arc::clone(&session.queue);
                    move |_| {
                        let _ = queue.lock().fail::<()>(MediaError::Stream);
                        stream_faulted.store(true, Ordering::Release);
                    }
                },
                None,
            )
            .map_err(|_| MediaError::Stream)?;
        stream.play().map_err(|_| MediaError::Stream)?;
        *session.stream.lock() = Some(stream);
        let (live_accounting, now, sample) = timing::query(&uid, config.sample_rate)?;
        if live_accounting != session.accounting {
            return Err(MediaError::Timing);
        }
        session.monitor_step(now, sample, live_accounting)?;
        let queue = Arc::clone(&session.queue);
        let latest = Arc::clone(&session.latest);
        let stream = Arc::clone(&session.stream);
        let stop = Arc::clone(&session.monitor_stop);
        let generation = Arc::clone(&session.generation);
        let faulted = Arc::clone(&session.faulted);
        let rate = config.sample_rate;
        session.monitor = Some(
            thread::Builder::new()
                .name("kiki-client-playback-clock".into())
                .spawn(move || {
                    while !stop.load(Ordering::Acquire) {
                        thread::park_timeout(std::time::Duration::from_millis(50));
                        if stop.load(Ordering::Acquire) {
                            break;
                        }
                        let result =
                            timing::query(&uid, rate).and_then(|(accounting, now, sample)| {
                                Self::step(&queue, &latest, &faulted, now, sample, accounting)
                            });
                        if let Err(error) = result {
                            faulted.store(true, Ordering::Release);
                            generation.fetch_add(1, Ordering::AcqRel);
                            let mut live = stream.lock();
                            if let Some(current) = live.as_ref() {
                                let _ = current.pause();
                            }
                            live.take();
                            let _ = queue.lock().fail::<()>(error);
                            *latest.lock() = Err(error);
                            break;
                        }
                    }
                })
                .map_err(|_| MediaError::Stream)?,
        );
        Ok(session)
    }
    #[cfg(not(target_os = "macos"))]
    fn start(_: &str, _: &str, _: &str) -> Result<Self, MediaError> {
        Err(MediaError::Unsupported)
    }
    fn queue(
        &mut self,
        operation: &str,
        output: &str,
        start: u64,
        pcm: &[i16],
    ) -> Result<(), MediaError> {
        let result = self.queue.lock().queue(operation, output, start, pcm);
        if let Err(error) = result {
            if error != MediaError::Retired {
                self.stop_fault(error);
            }
        }
        result
    }
    fn done(&mut self, operation: &str, output: &str, count: u64) -> Result<(), MediaError> {
        let result = self.queue.lock().done(operation, output, count);
        if let Err(error) = result {
            if error != MediaError::Retired {
                self.stop_fault(error);
            }
        }
        result
    }
    fn step(
        queue: &Arc<Mutex<PlaybackQueue>>,
        latest: &Arc<Mutex<Result<Progress, MediaError>>>,
        faulted: &Arc<AtomicBool>,
        now: u64,
        sample: f64,
        accounting: Accounting,
    ) -> Result<(), MediaError> {
        let result = queue.lock().poll_checked(now, sample, &accounting);
        if result.is_err() {
            faulted.store(true, Ordering::Release);
        }
        *latest.lock() = result;
        result.map(|_| ())
    }
    fn monitor_step(
        &self,
        now: u64,
        sample: f64,
        accounting: Accounting,
    ) -> Result<(), MediaError> {
        Self::step(
            &self.queue,
            &self.latest,
            &self.faulted,
            now,
            sample,
            accounting,
        )
    }
    fn poll(&mut self) -> Result<Progress, MediaError> {
        if self.faulted.load(Ordering::Acquire) {
            return Err(self.queue.lock().fault.unwrap_or(MediaError::Timing));
        }
        *self.latest.lock()
    }
    fn interrupt(&mut self, operation: &str, output: &str) -> Result<u64, MediaError> {
        let pause_failed = self.stop_stream();
        let result = self.queue.lock().retire(operation, output);
        if pause_failed {
            Err(MediaError::Stream)
        } else {
            result
        }
    }
    fn stop_fault(&mut self, error: MediaError) {
        self.faulted.store(true, Ordering::Release);
        self.stop_stream();
        let _ = self.queue.lock().fail::<()>(error);
        *self.latest.lock() = Err(error);
    }
    fn stop_stream(&mut self) -> bool {
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.monitor_stop.store(true, Ordering::Release);
        let pause_failed = {
            let mut live = self.stream.lock();
            let failed = live.as_ref().is_some_and(|stream| stream.pause().is_err());
            live.take();
            failed
        };
        if let Some(monitor) = self.monitor.take() {
            let _ = monitor.join();
        }
        pause_failed
    }
}

impl Drop for PlaybackSession {
    fn drop(&mut self) {
        self.stop_stream();
        let mut queue = self.queue.lock();
        queue.pending.clear();
        queue.ranges.clear();
        queue.revoked = true;
    }
}

/// Device owner for one explicitly established voice operation. This contains
/// actual CPAL sessions and cannot create input while only Ready.
pub(crate) struct DeviceMedia {
    input_id: String,
    output_id: String,
    operation: String,
    ended: bool,
    ready: bool,
    input: Option<CaptureSession>,
    output: Option<PlaybackSession>,
    retired: HashSet<String>,
    retired_inputs: HashSet<String>,
}

impl DeviceMedia {
    #[cfg(target_os = "macos")]
    pub(crate) fn ready(input_id: &str, output_id: &str) -> Result<Self, MediaError> {
        if !available_devices(true).iter().any(|id| id == input_id)
            || !available_devices(false).iter().any(|id| id == output_id)
        {
            return Err(MediaError::Device);
        }
        let input = find_device(input_id, true)?;
        let input_config = input
            .default_input_config()
            .map_err(|_| MediaError::Device)?;
        CaptureConversion::new(input_config.sample_rate(), input_config.channels() as usize)?;
        let output = find_device(output_id, false)?;
        let output_config = output
            .default_output_config()
            .map_err(|_| MediaError::Device)?;
        timing::properties(
            &output.id().map_err(|_| MediaError::Device)?.1,
            output_config.sample_rate(),
        )?;
        Ok(Self {
            input_id: input_id.into(),
            output_id: output_id.into(),
            operation: String::new(),
            ended: true,
            ready: true,
            input: None,
            output: None,
            retired: HashSet::new(),
            retired_inputs: HashSet::new(),
        })
    }
    #[cfg(not(target_os = "macos"))]
    pub(crate) fn ready(_: &str, _: &str) -> Result<Self, MediaError> {
        Err(MediaError::Unsupported)
    }
    #[cfg(test)]
    fn test_ready() -> Self {
        Self {
            input_id: "fixture input".into(),
            output_id: "fixture output".into(),
            operation: "0123456789abcdef0123456789abcdef".into(),
            ended: false,
            ready: true,
            input: None,
            output: None,
            retired: HashSet::new(),
            retired_inputs: HashSet::new(),
        }
    }
    pub(crate) fn is_capturing(&self) -> bool {
        self.input.is_some()
    }
    pub(crate) fn is_ready(&self) -> bool {
        self.ready
            && self
                .input
                .as_ref()
                .is_none_or(|capture| !capture.failed.load(Ordering::Acquire))
            && self
                .output
                .as_ref()
                .is_none_or(|playback| !playback.faulted.load(Ordering::Acquire))
    }
    pub(crate) fn new_operation(&mut self, operation: &str) -> Result<(), MediaError> {
        if !self.is_ready() {
            return Err(MediaError::Device);
        }
        if !valid_operation(operation)
            || operation == self.operation
            || !self.ended
            || self.input.is_some()
            || self.output.is_some()
        {
            return Err(MediaError::Identity);
        }
        self.operation = operation.into();
        self.ended = false;
        self.retired.clear();
        self.retired_inputs.clear();
        Ok(())
    }
    pub(crate) fn admit(&mut self, operation: &str, utterance: &str) -> Result<(), MediaError> {
        if !self.is_ready() {
            return Err(MediaError::Device);
        }
        if self.ended
            || operation != self.operation
            || !valid_operation(operation)
            || !valid_media_id(utterance)
            || self.input.is_some()
            || self.retired_inputs.contains(utterance)
            || self.retired_inputs.len() >= RETIRED_CAP
        {
            return Err(MediaError::Identity);
        }
        match CaptureSession::start(operation, utterance, &self.input_id) {
            Ok(capture) => {
                self.input = Some(capture);
                Ok(())
            }
            Err(error) => {
                self.ready = false;
                Err(error)
            }
        }
    }
    #[cfg(test)]
    fn admit_test(
        &mut self,
        operation: &str,
        utterance: &str,
        rate: u32,
        channels: usize,
    ) -> Result<(), MediaError> {
        if !self.is_ready() {
            return Err(MediaError::Device);
        }
        if self.ended
            || operation != self.operation
            || self.input.is_some()
            || self.retired_inputs.contains(utterance)
            || self.retired_inputs.len() >= RETIRED_CAP
        {
            return Err(MediaError::Identity);
        }
        self.input = Some(CaptureSession::test_admitted(
            operation, utterance, rate, channels,
        )?);
        Ok(())
    }
    pub(crate) fn release(
        &mut self,
        operation: &str,
        utterance: &str,
    ) -> Result<FinalAudio, MediaError> {
        let mut capture = self.input.take().ok_or(MediaError::Identity)?;
        self.retired_inputs.insert(capture.utterance.clone());
        let result = capture.release(operation, utterance);
        if result.is_err() {
            self.ready = false;
        }
        result
    }
    pub(crate) fn begin_output(&mut self, operation: &str, output: &str) -> Result<(), MediaError> {
        self.validate_new_output(operation, output)?;
        match PlaybackSession::start(operation, output, &self.output_id) {
            Ok(playback) => {
                self.output = Some(playback);
                Ok(())
            }
            Err(error) => {
                self.ready = false;
                Err(error)
            }
        }
    }
    #[cfg(test)]
    fn begin_output_test(
        &mut self,
        operation: &str,
        output: &str,
        rate: u32,
    ) -> Result<(), MediaError> {
        self.validate_new_output(operation, output)?;
        self.output = Some(PlaybackSession::test_started(operation, output, rate)?);
        Ok(())
    }
    fn validate_new_output(&self, operation: &str, output: &str) -> Result<(), MediaError> {
        if self.retired.contains(output) {
            return Err(MediaError::Retired);
        }
        if !self.is_ready() {
            return Err(MediaError::Device);
        }
        if self.retired.len() >= RETIRED_CAP {
            return Err(MediaError::Overflow);
        }
        if self.ended
            || !valid_operation(operation)
            || !valid_media_id(output)
            || operation != self.operation
            || self.output.is_some()
        {
            return Err(MediaError::Identity);
        }
        Ok(())
    }
    pub(crate) fn queue_output(
        &mut self,
        operation: &str,
        output: &str,
        start: u64,
        pcm: &[i16],
    ) -> Result<(), MediaError> {
        if self.retired.contains(output) {
            return Err(MediaError::Retired);
        }
        let result = self
            .output
            .as_mut()
            .ok_or(MediaError::Identity)?
            .queue(operation, output, start, pcm);
        if result.is_err_and(|error| error != MediaError::Retired) {
            self.ready = false;
            self.retire_faulted_output();
        }
        result
    }
    pub(crate) fn done_output(
        &mut self,
        operation: &str,
        output: &str,
        count: u64,
    ) -> Result<(), MediaError> {
        if self.retired.contains(output) {
            return Err(MediaError::Retired);
        }
        let result = self
            .output
            .as_mut()
            .ok_or(MediaError::Identity)?
            .done(operation, output, count);
        if result.is_err_and(|error| error != MediaError::Retired) {
            self.ready = false;
            self.retire_faulted_output();
        }
        result
    }
    pub(crate) fn progress(&mut self) -> Result<Progress, MediaError> {
        let result = self.output.as_mut().ok_or(MediaError::Identity)?.poll();
        if result.is_err() {
            self.ready = false;
            self.retire_faulted_output();
        }
        result
    }
    pub(crate) fn interrupt(&mut self, operation: &str, output: &str) -> Result<u64, MediaError> {
        if self.retired.contains(output) {
            return Err(MediaError::Retired);
        }
        if self.retired.len() >= RETIRED_CAP {
            return Err(MediaError::Overflow);
        }
        let mut session = self.output.take().ok_or(MediaError::Identity)?;
        let actual = session.queue.lock().output.clone();
        let result = session.interrupt(operation, output);
        self.retired.insert(actual);
        if result == Err(MediaError::Stream) {
            self.ready = false;
        }
        result
    }
    fn retire_faulted_output(&mut self) {
        if let Some(session) = self.output.take() {
            self.retired.insert(session.queue.lock().output.clone());
            drop(session);
        }
    }
    pub(crate) fn end(&mut self) {
        self.ready = self.is_ready();
        if let Some(capture) = self.input.take() {
            self.retired_inputs.insert(capture.utterance.clone());
        }
        self.retire_faulted_output();
        self.ended = true;
    }
}

impl Drop for DeviceMedia {
    fn drop(&mut self) {
        self.end();
    }
}

#[cfg(target_os = "macos")]
mod timing;

#[cfg(test)]
mod tests {
    use super::*;
    const OP: &str = "0123456789abcdef0123456789abcdef";
    const NEXT_OP: &str = "fedcba9876543210fedcba9876543210";

    #[test]
    fn capture_finalizes_two_frames_and_a_tail() {
        let mut capture = CaptureConversion::new(24_000, 1).unwrap();
        capture.push_interleaved(&vec![0.25; 967]).unwrap();
        let final_audio = capture.finish().unwrap();
        assert_eq!(final_audio.final_samples, 967);
        assert_eq!(
            final_audio.frames.iter().map(Vec::len).collect::<Vec<_>>(),
            [480, 480, 7]
        );
    }

    #[test]
    fn submitted_playback_waits_for_measured_deadline() {
        let mut playback = PlaybackQueue::new("op", "out", 48_000).unwrap();
        playback.queue("op", "out", 0, &vec![100; 480]).unwrap();
        playback.done("op", "out", 480).unwrap();
        let mut buffer = vec![0.0; 960];
        let accounting = Accounting::fixture(1);
        playback
            .render_callback(&mut buffer, 1, 1_000_000_000, &accounting)
            .unwrap();
        assert_eq!(playback.poll(1_010_000_000, &accounting).unwrap().cursor, 0);
        assert_eq!(
            playback.poll(1_100_000_000, &accounting).unwrap().cursor,
            480
        );
        assert!(playback.poll(1_100_000_000, &accounting).unwrap().complete);
    }

    #[test]
    fn conversion_mixes_channels_and_preserves_non_wire_rate_tail() {
        let mut capture = CaptureConversion::new(48_000, 2).unwrap();
        for _ in 0..2 {
            capture.push_interleaved(&[0.5, -0.5].repeat(967)).unwrap();
        }
        let final_audio = capture.finish().unwrap();
        assert_eq!(final_audio.final_samples, 967);
        assert_eq!(
            final_audio.frames.iter().map(Vec::len).collect::<Vec<_>>(),
            [480, 480, 7]
        );
        assert!(final_audio
            .frames
            .iter()
            .flatten()
            .all(|sample| *sample == 0));
    }

    #[test]
    fn conversion_rejects_partial_raw_frames_and_input_cap() {
        let mut capture = CaptureConversion::new(24_000, 2).unwrap();
        assert_eq!(capture.push_interleaved(&[0.0]), Err(MediaError::Loss));
        let mut capture = CaptureConversion::new(24_000, 1).unwrap();
        capture.push_interleaved(&vec![0.0; 480_000]).unwrap();
        assert_eq!(capture.push_interleaved(&[0.0]), Err(MediaError::Overflow));
    }

    #[test]
    fn playback_rejects_gap_final_mismatch_and_retired_identity() {
        let mut playback = PlaybackQueue::new("op", "out", 48_000).unwrap();
        playback.queue("op", "out", 0, &[42; 7]).unwrap();
        assert_eq!(playback.done("op", "out", 8), Err(MediaError::Sequence));
        let mut playback = PlaybackQueue::new("op", "out", 48_000).unwrap();
        assert_eq!(
            playback.queue("op", "out", 1, &[42]),
            Err(MediaError::Sequence)
        );
        let mut playback = PlaybackQueue::new("op", "out", 48_000).unwrap();
        assert_eq!(playback.retire("op", "out"), Ok(0));
        assert_eq!(
            playback.queue("op", "out", 0, &[1]),
            Err(MediaError::Retired)
        );
        assert_eq!(playback.done("op", "out", 0), Err(MediaError::Retired));
    }

    #[test]
    fn playback_faults_on_changed_or_regressing_timing() {
        let mut playback = PlaybackQueue::new("op", "out", 48_000).unwrap();
        let accounting = Accounting::fixture(1);
        playback.poll(10, &accounting).unwrap();
        assert_eq!(playback.poll(9, &accounting), Err(MediaError::Timing));
        let mut playback = PlaybackQueue::new("op", "out", 48_000).unwrap();
        playback.poll(10, &accounting).unwrap();
        assert_eq!(
            playback.poll(11, &Accounting::fixture(2)),
            Err(MediaError::Timing)
        );
        let mut playback = PlaybackQueue::new("op", "out", 48_000).unwrap();
        playback.poll_checked(10, 100.0, &accounting).unwrap();
        assert_eq!(
            playback.poll_checked(11, 99.0, &accounting),
            Err(MediaError::Timing)
        );
        let mut playback = PlaybackQueue::new("op", "out", 48_000).unwrap();
        playback.poll_checked(10, 100.0, &accounting).unwrap();
        let mut changed_stream = accounting.clone();
        changed_stream.stream_ids = vec![2];
        assert_eq!(
            playback.poll_checked(11, 101.0, &changed_stream),
            Err(MediaError::Timing)
        );
        let mut playback = PlaybackQueue::new("op", "out", 48_000).unwrap();
        playback.queue("op", "out", 0, &[1; 2]).unwrap();
        playback
            .render_callback(&mut [0.0; 2], 1, 10, &accounting)
            .unwrap();
        assert_eq!(
            playback.render_callback(&mut [0.0; 2], 1, 9, &accounting),
            Err(MediaError::Timing)
        );
    }

    #[test]
    fn admitted_callback_worker_drains_and_loss_aborts_release() {
        let mut capture = CaptureSession::test_admitted("op", "utterance", 24_000, 1).unwrap();
        capture.callback().on_samples(&vec![0.1; 967]);
        let final_audio = capture.release("op", "utterance").unwrap();
        assert_eq!(final_audio.final_samples, 967);
        let mut capture = CaptureSession::test_admitted("op", "utterance", 24_000, 1).unwrap();
        capture.callback().on_samples(&vec![0.1; 9000]);
        assert_eq!(
            capture.release("op", "utterance").err(),
            Some(MediaError::Loss)
        );
    }

    #[test]
    fn old_playback_callback_cannot_resume_after_interrupt() {
        let mut session = PlaybackSession::test_started("op", "out", 48_000).unwrap();
        session.queue("op", "out", 0, &[11; 480]).unwrap();
        let callback = session.callback_for_test();
        assert_eq!(session.interrupt("op", "out").unwrap(), 0);
        let mut buffer = vec![1.0; 960];
        callback.render(&mut buffer, 1, 1_000_000_000);
        assert!(buffer.iter().all(|v| *v == 0.0));
        assert_eq!(
            session.queue("op", "out", 0, &[11]),
            Err(MediaError::Retired)
        );
    }

    #[test]
    fn non_integral_device_rate_drains_exact_wire_tail() {
        let mut playback = PlaybackQueue::new("op", "out", 44_100).unwrap();
        playback.queue("op", "out", 0, &[1; 480]).unwrap();
        playback.queue("op", "out", 480, &[1; 480]).unwrap();
        playback.queue("op", "out", 960, &[1; 7]).unwrap();
        playback.done("op", "out", 967).unwrap();
        let mut accounting = Accounting::fixture(1);
        accounting.sample_rate = 44_100;
        let mut output = vec![0.0; 2000];
        playback
            .render_callback(&mut output, 1, 1_000_000_000, &accounting)
            .unwrap();
        assert_eq!(
            playback.poll(1_200_000_000, &accounting).unwrap(),
            Progress {
                cursor: 967,
                complete: true
            }
        );
    }

    #[test]
    fn repeated_reports_do_not_hide_blocked_progress() {
        let mut playback = PlaybackQueue::new("op", "out", 48_000).unwrap();
        playback.queue("op", "out", 0, &[1; 480]).unwrap();
        let accounting = Accounting::fixture(1);
        for tick in 0..20 {
            let now = tick * 100_000_000;
            playback.poll(now, &accounting).unwrap();
        }
        assert_eq!(
            playback.poll(2_000_000_000, &accounting),
            Err(MediaError::NoProgress)
        );
    }

    #[test]
    fn missing_accounting_faults_before_advancing_and_queue_is_bounded() {
        let mut playback = PlaybackQueue::new("op", "out", 48_000).unwrap();
        for start in (0..48_000).step_by(480) {
            playback.queue("op", "out", start, &[1; 480]).unwrap();
        }
        assert_eq!(
            playback.queue("op", "out", 48_000, &[1]),
            Err(MediaError::Overflow)
        );
        let mut playback = PlaybackQueue::new("op", "out", 48_000).unwrap();
        playback.queue("op", "out", 0, &[1; 480]).unwrap();
        let mut unknown = Accounting::fixture(1);
        unknown.buffer_frames = 0;
        assert_eq!(playback.poll(10, &unknown), Err(MediaError::Timing));
        assert_eq!(playback.rendered, 0);
    }

    #[test]
    fn ready_has_no_capture_and_repeated_admission_is_denied() {
        let mut media = DeviceMedia::test_ready();
        assert!(!media.is_capturing());
        media.admit_test(OP, "1", 24_000, 1).unwrap();
        assert!(media.is_capturing());
        assert_eq!(
            media.admit_test(OP, "2", 24_000, 1),
            Err(MediaError::Identity)
        );
        media
            .input
            .as_ref()
            .unwrap()
            .callback()
            .on_samples(&[0.2; 7]);
        assert_eq!(media.release(OP, "1").unwrap().final_samples, 7);
        assert!(!media.is_capturing());
        assert_eq!(
            media.admit_test(OP, "1", 24_000, 1),
            Err(MediaError::Identity)
        );
    }

    #[test]
    fn retired_output_cannot_reopen_until_explicit_new_operation() {
        let mut media = DeviceMedia::test_ready();
        media.output = Some(PlaybackSession::test_started(OP, "1", 48_000).unwrap());
        assert_eq!(media.interrupt(OP, "1"), Ok(0));
        assert_eq!(
            media.begin_output_test(OP, "1", 48_000),
            Err(MediaError::Retired)
        );
        assert_eq!(media.new_operation(NEXT_OP), Err(MediaError::Identity));
        media.end();
        media.new_operation(NEXT_OP).unwrap();
        media.begin_output_test(NEXT_OP, "1", 48_000).unwrap();
    }

    #[test]
    fn complete_967_waits_for_both_submitted_ranges() {
        let mut playback = PlaybackQueue::new("op", "out", 48_000).unwrap();
        for (start, length) in [(0, 480), (480, 480), (960, 7)] {
            playback
                .queue("op", "out", start, &vec![1; length])
                .unwrap();
        }
        playback.done("op", "out", 967).unwrap();
        let accounting = Accounting::fixture(1);
        playback
            .render_callback(&mut vec![0.0; 960], 1, 1_000_000_000, &accounting)
            .unwrap();
        assert_eq!(
            playback.poll(1_030_000_000, &accounting).unwrap(),
            Progress {
                cursor: 480,
                complete: false
            }
        );
        playback
            .render_callback(&mut vec![0.0; 974], 1, 1_040_000_000, &accounting)
            .unwrap();
        assert_eq!(
            playback.poll(1_050_000_000, &accounting).unwrap(),
            Progress {
                cursor: 480,
                complete: false
            }
        );
        assert_eq!(
            playback.poll(1_100_000_000, &accounting).unwrap(),
            Progress {
                cursor: 967,
                complete: true
            }
        );
    }

    #[test]
    fn range_metadata_overflow_revokes_the_output() {
        let mut playback = PlaybackQueue::new("op", "out", 48_000).unwrap();
        playback.queue("op", "out", 0, &[1; 480]).unwrap();
        let accounting = Accounting::fixture(1);
        for tick in 0..RANGE_CAP {
            playback
                .render_callback(&mut [0.0; 2], 1, tick as u64, &accounting)
                .unwrap();
        }
        assert_eq!(
            playback.render_callback(&mut [0.0; 2], 1, RANGE_CAP as u64, &accounting),
            Err(MediaError::Overflow)
        );
        assert_eq!(
            playback.poll(1_000_000, &accounting),
            Err(MediaError::Overflow)
        );
    }

    #[test]
    fn bad_position_retires_actual_output_and_rejects_late_data() {
        let mut media = DeviceMedia::test_ready();
        media.begin_output_test(OP, "1", 48_000).unwrap();
        assert_eq!(
            media.queue_output(OP, "1", 1, &[1]),
            Err(MediaError::Sequence)
        );
        assert_eq!(
            media.queue_output(OP, "1", 0, &[1]),
            Err(MediaError::Retired)
        );
        assert_eq!(
            media.begin_output_test(OP, "1", 48_000),
            Err(MediaError::Retired)
        );
    }

    #[test]
    fn device_owner_rejects_malformed_wire_identities_before_activation() {
        let mut media = DeviceMedia::test_ready();
        media.end();
        assert_eq!(media.new_operation("short"), Err(MediaError::Identity));
        media.new_operation(NEXT_OP).unwrap();
        assert_eq!(
            media.begin_output_test(NEXT_OP, "0", 48_000),
            Err(MediaError::Identity)
        );
        assert_eq!(
            media.begin_output_test(NEXT_OP, "01", 48_000),
            Err(MediaError::Identity)
        );
        assert!(media.output.is_none());
    }

    #[test]
    fn measured_monitor_step_updates_the_same_progress_read_by_client() {
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        session.queue(OP, "1", 0, &[1; 480]).unwrap();
        session.done(OP, "1", 480).unwrap();
        session
            .callback_for_test()
            .render(&mut [0.0; 960], 1, 1_000_000_000);
        session
            .monitor_step(1_010_000_000, 100.0, Accounting::fixture(1))
            .unwrap();
        assert_eq!(session.poll().unwrap().cursor, 0);
        session
            .monitor_step(1_100_000_000, 200.0, Accounting::fixture(1))
            .unwrap();
        assert_eq!(
            session.poll().unwrap(),
            Progress {
                cursor: 480,
                complete: true
            }
        );
    }

    #[test]
    fn missing_accounting_revokes_device_readiness_until_recreated() {
        let mut media = DeviceMedia::test_ready();
        media.begin_output_test(OP, "1", 48_000).unwrap();
        let mut unknown = Accounting::fixture(1);
        unknown.buffer_frames = 0;
        assert_eq!(
            media
                .output
                .as_ref()
                .unwrap()
                .monitor_step(10, 100.0, unknown),
            Err(MediaError::Timing)
        );
        assert!(!media.is_ready());
        assert_eq!(
            media.admit_test(OP, "2", 24_000, 1),
            Err(MediaError::Device)
        );
        assert_eq!(media.progress(), Err(MediaError::Timing));
        assert!(!media.ready);
        assert_eq!(
            media.begin_output_test(OP, "2", 48_000),
            Err(MediaError::Device)
        );
        media.end();
        assert_eq!(media.new_operation(NEXT_OP), Err(MediaError::Device));
    }

    #[test]
    fn callback_fault_is_visible_before_monitor_poll() {
        let mut media = DeviceMedia::test_ready();
        media.begin_output_test(OP, "1", 48_000).unwrap();
        let callback = media.output.as_ref().unwrap().callback_for_test();
        callback.render(&mut [0.0; 2], 0, 10);
        assert!(!media.is_ready());
        assert_eq!(media.progress(), Err(MediaError::Timing));
        assert_eq!(
            media.begin_output_test(OP, "2", 48_000),
            Err(MediaError::Device)
        );
    }
}
