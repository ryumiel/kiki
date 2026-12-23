//! Bounded native-client device media. No stream exists before explicit admission.

use crate::error::NativeMediaError as MediaError;
#[cfg(test)]
use crate::media_policy::FRAME;
#[cfg(windows)]
use crate::media_policy::PLAYBACK_STALL_TIMEOUT_NS;
use crate::media_policy::{
    CaptureFrames, CapturePolicy, OperationPolicy, PlaybackPolicy, OUTPUT_CAP, WIRE_RATE,
};
pub(crate) use crate::media_policy::{FinalAudio, Progress};
use cpal::traits::StreamTrait;
#[cfg(any(windows, target_os = "macos"))]
use cpal::traits::{DeviceTrait, HostTrait};
use parking_lot::Mutex;
use ringbuf::{
    traits::{Consumer, Observer, Producer, Split},
    HeapCons, HeapProd, HeapRb,
};
use std::cell::UnsafeCell;
use std::collections::VecDeque;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering},
    Arc,
};
use std::thread::{self, JoinHandle};
#[cfg(windows)]
use std::time::{Duration, Instant};

#[cfg(all(test, windows))]
pub(crate) mod file_audio;

// Held by test bodies until their media owners and callback workers are dropped.
#[cfg(test)]
pub(crate) static TEST_MEDIA_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
struct CaptureEmptyHook {
    observed: std::sync::mpsc::SyncSender<()>,
    resume: std::sync::mpsc::Receiver<()>,
}

#[cfg(test)]
static TEST_CAPTURE_EMPTY_HOOK: Mutex<Option<CaptureEmptyHook>> = Mutex::new(None);

const CAPTURE_FRAME_CAP: usize = 64;
const DEVICE_SAMPLE_CAP: usize = 768_000;
const RANGE_CAP: usize = 256;

/// Worker-owned conversion. The callback only transfers bounded raw buffers.
struct CaptureConversion {
    input_rate: u64,
    channels: usize,
    input_frames: u64,
    previous: f32,
    wire: CaptureFrames,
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
            previous: 0.0,
            wire: CaptureFrames::new(),
        })
    }

    fn emit(&mut self, value: f32) -> Result<(), MediaError> {
        if !value.is_finite() {
            return Err(MediaError::Loss);
        }
        self.wire
            .push((value.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16)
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
                .wire
                .next_wire
                .checked_mul(self.input_rate)
                .ok_or(MediaError::Overflow)?
                <= current_position
            {
                let target = self.wire.next_wire * self.input_rate;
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
        while self.wire.next_wire < target {
            self.emit(self.previous)?;
        }
        Ok(self.wire.finish())
    }
}

#[cfg(any(target_os = "macos", test))]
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

#[cfg(any(target_os = "macos", test))]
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

/// The CPAL callback and caller share this bounded queue. Its deadlines are
/// device/host-clock evidence, never callback dequeue counts alone.
struct PlaybackQueue {
    policy: PlaybackPolicy,
    rate: u32,
    submitted: u64,
    device_generated: u64,
    device_consumed: u64,
    pending: VecDeque<f32>,
    ranges: VecDeque<SubmittedRange>,
    #[cfg(any(target_os = "macos", test))]
    accounting: Option<Accounting>,
    #[cfg(any(target_os = "macos", test))]
    last_clock: Option<u64>,
    #[cfg(any(target_os = "macos", test))]
    last_device_sample: Option<f64>,
    last_callback_ns: Option<u64>,
}

impl PlaybackQueue {
    fn new(operation: &str, output: &str, rate: u32) -> Result<Self, MediaError> {
        if operation.is_empty() || output.is_empty() || !(24_000..=384_000).contains(&rate) {
            return Err(MediaError::Identity);
        }
        Ok(Self {
            policy: PlaybackPolicy::new(operation, output)?,
            rate,
            submitted: 0,
            device_generated: 0,
            device_consumed: 0,
            pending: VecDeque::new(),
            ranges: VecDeque::with_capacity(RANGE_CAP),
            #[cfg(any(target_os = "macos", test))]
            accounting: None,
            #[cfg(any(target_os = "macos", test))]
            last_clock: None,
            #[cfg(any(target_os = "macos", test))]
            last_device_sample: None,
            last_callback_ns: None,
        })
    }
    fn fail<T>(&mut self, error: MediaError) -> Result<T, MediaError> {
        let _ = self.policy.fail::<()>(error);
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
        let end = match self
            .policy
            .validate_queue(operation, output, start, pcm.len())
        {
            Ok(end) => end,
            Err(error) => return self.fail(error),
        };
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
        self.policy.commit_queue(end);
        Ok(())
    }
    fn done(&mut self, operation: &str, output: &str, count: u64) -> Result<(), MediaError> {
        match self.policy.done(operation, output, count) {
            Ok(()) => Ok(()),
            Err(error) => self.fail(error),
        }
    }
    #[cfg(test)]
    fn render_for_test(
        &mut self,
        out: &mut [f32],
        channels: usize,
        callback_ns: u64,
        accounting: &Accounting,
    ) -> Result<(), MediaError> {
        out.fill(0.0);
        if channels == 0 || !out.len().is_multiple_of(channels) {
            return self.fail(MediaError::Timing);
        }
        let mut consumed = 0usize;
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
        self.record_delivery(
            Delivery {
                frames: u32::try_from(consumed).map_err(|_| MediaError::Overflow)?,
                buffer_frames: u32::try_from(out.len() / channels)
                    .map_err(|_| MediaError::Overflow)?,
                callback_ns,
            },
            accounting,
        )
    }
    #[cfg(any(target_os = "macos", test))]
    fn record_delivery(
        &mut self,
        delivery: Delivery,
        accounting: &Accounting,
    ) -> Result<(), MediaError> {
        if self.policy.revoked {
            return Err(self.policy.fault.unwrap_or(MediaError::Retired));
        }
        if self
            .last_callback_ns
            .is_some_and(|last| delivery.callback_ns < last)
            || accounting.sample_rate != self.rate
            || self
                .accounting
                .as_ref()
                .is_some_and(|old| old != accounting)
        {
            return self.fail(MediaError::Timing);
        }
        self.accounting = Some(accounting.clone());
        let delay = accounting
            .delay_frames()?
            .checked_add(u64::from(delivery.buffer_frames))
            .ok_or(MediaError::Timing)?;
        self.record_delivery_deadline(delivery, delay)
    }

    #[cfg(windows)]
    fn record_estimated_delivery(&mut self, delivery: Delivery) -> Result<(), MediaError> {
        // Match the cockpit's EstimatedPlayback deadline for the last
        // delivered frame. The timestamp is CPAL's estimated playback start.
        self.record_delivery_deadline(delivery, u64::from(delivery.frames))
    }

    fn record_delivery_deadline(
        &mut self,
        delivery: Delivery,
        delay: u64,
    ) -> Result<(), MediaError> {
        if self.policy.revoked {
            return Err(self.policy.fault.unwrap_or(MediaError::Retired));
        }
        if self
            .last_callback_ns
            .is_some_and(|last| delivery.callback_ns < last)
        {
            return self.fail(MediaError::Timing);
        }
        self.last_callback_ns = Some(delivery.callback_ns);
        self.device_consumed = self
            .device_consumed
            .checked_add(u64::from(delivery.frames))
            .ok_or(MediaError::Overflow)?;
        if self.device_consumed > self.device_generated {
            return self.fail(MediaError::Timing);
        }
        let completed = self
            .device_consumed
            .checked_mul(WIRE_RATE)
            .ok_or(MediaError::Overflow)?
            / u64::from(self.rate);
        let end_wire = if self.device_consumed == self.device_generated {
            self.policy.received
        } else {
            completed.min(self.policy.received)
        };
        if end_wire > self.submitted {
            if self.ranges.len() == RANGE_CAP {
                return self.fail(MediaError::Overflow);
            }
            let ns = delay
                .checked_mul(1_000_000_000)
                .ok_or(MediaError::Timing)?
                .checked_add(u64::from(self.rate) - 1)
                .ok_or(MediaError::Timing)?
                / u64::from(self.rate);
            let deadline_ns = delivery
                .callback_ns
                .checked_add(ns)
                .ok_or(MediaError::Timing)?;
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
    #[cfg(test)]
    fn poll_checked(
        &mut self,
        now_ns: u64,
        device_sample: f64,
        accounting: &Accounting,
    ) -> Result<Progress, MediaError> {
        self.poll_observed(
            now_ns,
            device_sample,
            accounting,
            self.last_callback_ns.is_some(),
        )
    }
    #[cfg(any(target_os = "macos", test))]
    fn poll_observed(
        &mut self,
        now_ns: u64,
        device_sample: f64,
        accounting: &Accounting,
        delivery_observed: bool,
    ) -> Result<Progress, MediaError> {
        if self.policy.revoked {
            return Err(self.policy.fault.unwrap_or(MediaError::Retired));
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
        if self.last_device_sample.is_some() || delivery_observed {
            self.last_device_sample = Some(device_sample);
        }
        self.poll_delivered(
            now_ns,
            PlaybackClock::Observed(self.last_device_sample.is_some()),
        )
    }

    fn poll_delivered(
        &mut self,
        now_ns: u64,
        clock: PlaybackClock,
    ) -> Result<Progress, MediaError> {
        if self.policy.revoked {
            return Err(self.policy.fault.unwrap_or(MediaError::Retired));
        }
        let (clock_valid, include_deadline) = match clock {
            #[cfg(any(target_os = "macos", test))]
            PlaybackClock::Observed(valid) => (valid, true),
            #[cfg(windows)]
            PlaybackClock::Estimated => (true, false),
        };
        let mut cursor = self.policy.rendered;
        while clock_valid
            && self.ranges.front().is_some_and(|range| {
                range.deadline_ns < now_ns || (include_deadline && range.deadline_ns == now_ns)
            })
        {
            let range = self.ranges.pop_front().ok_or(MediaError::Timing)?;
            if range.end_wire < cursor {
                return self.fail(MediaError::Timing);
            }
            cursor = range.end_wire;
        }
        let operation = self.policy.operation.clone();
        let output = self.policy.output.clone();
        let progress = match clock {
            #[cfg(any(target_os = "macos", test))]
            PlaybackClock::Observed(_) => self.policy.observe(&operation, &output, now_ns, cursor),
            #[cfg(windows)]
            PlaybackClock::Estimated => self
                .policy
                .observe_estimated(&operation, &output, now_ns, cursor),
        };
        match progress {
            Ok(mut progress) => {
                progress.complete &= self.pending.is_empty() && self.ranges.is_empty();
                Ok(progress)
            }
            Err(error) => self.fail(error),
        }
    }
    fn retire(&mut self, operation: &str, output: &str) -> Result<u64, MediaError> {
        let cursor = self.policy.retire(operation, output)?;
        self.pending.clear();
        self.ranges.clear();
        Ok(cursor)
    }
}

enum PlaybackClock {
    #[cfg(any(target_os = "macos", test))]
    Observed(bool),
    #[cfg(windows)]
    Estimated,
}

const RAW_CALLBACK_CAP: usize = 8192;
const RAW_QUEUE_CHUNKS: usize = 16;

struct RawPacket {
    len: usize,
    samples: [f32; RAW_CALLBACK_CAP],
}

struct CaptureProducer {
    busy: AtomicBool,
    ring: UnsafeCell<HeapProd<RawPacket>>,
}
// The atomic guard gives the ring exactly one producer even if a host reenters
// its callback. Reentry fails the utterance instead of racing the ring.
unsafe impl Sync for CaptureProducer {}

#[derive(Clone)]
struct CaptureCallback {
    producer: Arc<CaptureProducer>,
    admitted: Arc<AtomicBool>,
    launch_active: Option<Arc<AtomicBool>>,
    failed: Arc<AtomicBool>,
}

impl CaptureCallback {
    fn on_samples(&self, samples: &[f32]) {
        if !self.admitted.load(Ordering::Acquire)
            || self
                .launch_active
                .as_ref()
                .is_some_and(|active| !active.load(Ordering::Acquire))
            || self.failed.load(Ordering::Acquire)
        {
            return;
        }
        if samples.len() > RAW_CALLBACK_CAP || samples.is_empty() {
            self.failed.store(true, Ordering::Release);
            return;
        }
        if self.producer.busy.swap(true, Ordering::AcqRel) {
            self.failed.store(true, Ordering::Release);
            return;
        }
        let mut packet = RawPacket {
            len: samples.len(),
            samples: [0.0; RAW_CALLBACK_CAP],
        };
        packet.samples[..samples.len()].copy_from_slice(samples);
        if self
            .launch_active
            .as_ref()
            .is_some_and(|active| !active.load(Ordering::Acquire))
        {
            self.producer.busy.store(false, Ordering::Release);
            return;
        }
        // SAFETY: busy excludes every other producer, and only the worker owns
        // the consumer. RawPacket is fixed-size and has no callback-owned heap.
        let pushed = unsafe { &mut *self.producer.ring.get() }
            .try_push(packet)
            .is_ok();
        self.producer.busy.store(false, Ordering::Release);
        if !pushed {
            self.failed.store(true, Ordering::Release);
        }
    }
}

fn capture_worker(
    mut receiver: HeapCons<RawPacket>,
    failed: Arc<AtomicBool>,
    closing: Arc<AtomicBool>,
    revision: u64,
    rate: u32,
    channels: usize,
    output: Arc<Mutex<VecDeque<Vec<i16>>>>,
) -> Result<FinalAudio, MediaError> {
    let mut conversion = CaptureConversion::new(rate, channels)?;
    loop {
        if timing::input_revision() != revision || revision == u64::MAX {
            failed.store(true, Ordering::Release);
            return Err(MediaError::Device);
        }
        // A close observed before the empty pop guarantees the producer has
        // finished publishing; an empty pop before close must be retried.
        let closing_observed = closing.load(Ordering::Acquire);
        let Some(raw) = receiver.try_pop() else {
            #[cfg(test)]
            let resumed = {
                let hook = TEST_CAPTURE_EMPTY_HOOK.lock().take();
                hook.is_some_and(|hook| {
                    let _ = hook.observed.send(());
                    hook.resume
                        .recv_timeout(std::time::Duration::from_secs(5))
                        .is_ok()
                })
            };
            if closing_observed {
                break;
            }
            // The test has finished publishing or closing while the worker was held.
            #[cfg(test)]
            if resumed {
                continue;
            }
            thread::park_timeout(std::time::Duration::from_millis(10));
            continue;
        };
        if let Err(error) = conversion.push_interleaved(&raw.samples[..raw.len]) {
            failed.store(true, Ordering::Release);
            return Err(error);
        }
        // Keep conversion history in this worker; publish only completed wire frames.
        let mut frames = output.lock();
        if frames.len() + conversion.wire.frames.len() > CAPTURE_FRAME_CAP {
            failed.store(true, Ordering::Release);
            return Err(MediaError::Overflow);
        }
        frames.extend(conversion.wire.frames.drain(..));
    }
    if failed.load(Ordering::Acquire) {
        return Err(MediaError::Loss);
    }
    if timing::input_revision() != revision {
        return Err(MediaError::Device);
    }
    conversion.finish()
}

/// One admitted utterance. Release closes CPAL before draining the worker.
pub(crate) struct CaptureSession {
    policy: CapturePolicy,
    stream: Option<cpal::Stream>,
    admitted: Arc<AtomicBool>,
    closing: Arc<AtomicBool>,
    #[cfg(test)]
    test_callback: CaptureCallback,
    worker: Option<JoinHandle<Result<FinalAudio, MediaError>>>,
    frames: Arc<Mutex<VecDeque<Vec<i16>>>>,
    failed: Arc<AtomicBool>,
    revision: u64,
    cleanup_fault: bool,
    #[cfg(target_os = "macos")]
    input_watch: Option<timing::InputWatch>,
}

impl CaptureSession {
    fn spawn(
        operation: &str,
        utterance: &str,
        rate: u32,
        channels: usize,
        defer_samples: bool,
        launch_active: Option<Arc<AtomicBool>>,
    ) -> Result<(Self, CaptureCallback), MediaError> {
        let policy = CapturePolicy::new(operation, utterance)?;
        CaptureConversion::new(rate, channels)?;
        let (producer, receiver) = HeapRb::<RawPacket>::new(RAW_QUEUE_CHUNKS).split();
        let failed = Arc::new(AtomicBool::new(false));
        let closing = Arc::new(AtomicBool::new(false));
        let worker_failed = Arc::clone(&failed);
        let worker_closing = Arc::clone(&closing);
        let revision = timing::input_revision();
        let frames = Arc::new(Mutex::new(VecDeque::new()));
        let worker_frames = Arc::clone(&frames);
        let worker = thread::Builder::new()
            .name("kiki-client-capture".into())
            .spawn(move || {
                let result = capture_worker(
                    receiver,
                    worker_failed,
                    worker_closing,
                    revision,
                    rate,
                    channels,
                    worker_frames,
                );
                match &result {
                    Ok(_) => log::info!("native media phase=capture_worker_result category=none outcome=complete"),
                    Err(error) => log::info!("native media phase=capture_worker_result category={error:?} outcome=failed"),
                }
                result
            })
            .map_err(|_| MediaError::Stream)?;
        let admitted = Arc::new(AtomicBool::new(!defer_samples));
        let callback = CaptureCallback {
            producer: Arc::new(CaptureProducer {
                busy: AtomicBool::new(false),
                ring: UnsafeCell::new(producer),
            }),
            admitted: Arc::clone(&admitted),
            launch_active,
            failed: Arc::clone(&failed),
        };
        Ok((
            Self {
                policy,
                stream: None,
                admitted,
                closing,
                #[cfg(test)]
                test_callback: callback.clone(),
                worker: Some(worker),
                frames,
                failed,
                revision,
                cleanup_fault: false,
                #[cfg(target_os = "macos")]
                input_watch: None,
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
        Self::spawn(operation, utterance, rate, channels, false, None).map(|(session, _)| session)
    }
    #[cfg(test)]
    fn callback(&self) -> CaptureCallback {
        self.test_callback.clone()
    }
    #[cfg(any(windows, target_os = "macos"))]
    fn start(
        operation: &str,
        utterance: &str,
        device_id: &str,
        defer_samples: bool,
        launch_active: Option<Arc<AtomicBool>>,
        cleanup_failed: &mut bool,
    ) -> Result<Self, MediaError> {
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
            defer_samples,
            launch_active,
        )?;
        let fault = Arc::clone(&session.failed);
        let started = (|| -> Result<(), MediaError> {
            #[cfg(target_os = "macos")]
            {
                session.input_watch = Some(timing::InputWatch::start(
                    &device.id().map_err(|_| MediaError::Device)?.1,
                    config.sample_rate,
                    config.channels as usize,
                    cleanup_failed,
                )?);
            }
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
            session
                .stream
                .insert(stream)
                .play()
                .map_err(|_| MediaError::Stream)
        })();
        if let Err(error) = started {
            session.abort();
            *cleanup_failed |= session.cleanup_fault;
            return Err(error);
        }
        Ok(session)
    }
    fn release(&mut self, operation: &str, utterance: &str) -> Result<FinalAudio, MediaError> {
        let identity = self.policy.check(operation, utterance);
        let pause_failed = self
            .stream
            .as_ref()
            .is_some_and(|stream| stream.pause().is_err());
        self.cleanup_fault |= pause_failed;
        log::info!(
            "native media phase=capture_release_pause category=stream outcome={}",
            if pause_failed {
                "failed"
            } else if self.stream.is_some() {
                "complete"
            } else {
                "skipped"
            }
        );
        self.stream.take();
        self.closing.store(true, Ordering::Release);
        let joined = self
            .worker
            .take()
            .ok_or_else(|| {
                self.cleanup_fault = true;
                log::info!(
                    "native media phase=capture_release_join category=stream outcome=unavailable"
                );
                MediaError::Stream
            })?
            .join()
            .map_err(|_| {
                self.cleanup_fault = true;
                log::info!(
                    "native media phase=capture_release_join category=stream outcome=failed"
                );
                MediaError::Stream
            })?;
        log::info!("native media phase=capture_release_join category=none outcome=complete");
        if let Err(error) = &joined {
            log::info!("native media phase=capture_release_worker_result category={error:?} outcome=failed");
        }
        let changed = timing::input_revision() != self.revision || self.revision == u64::MAX;
        #[cfg(target_os = "macos")]
        let watch_result = if let Some(mut watch) = self.input_watch.take() {
            let checked = watch.check();
            if let Err(error) = checked {
                log::info!("native media phase=capture_release_watch_check category={error:?} outcome=failed");
            }
            let removed = watch.finish();
            self.cleanup_fault |= removed.is_err();
            log::info!(
                "native media phase=capture_release_listener_remove category=device outcome={}",
                if removed.is_err() {
                    "failed"
                } else {
                    "complete"
                }
            );
            checked.and(removed)
        } else {
            Ok(())
        };
        #[cfg(not(target_os = "macos"))]
        let watch_result: Result<(), MediaError> = Ok(());
        identity?;
        if pause_failed {
            return Err(MediaError::Stream);
        }
        if changed || timing::input_revision() != self.revision || watch_result.is_err() {
            return Err(MediaError::Device);
        }
        if self.failed.load(Ordering::Acquire) {
            return Err(MediaError::Loss);
        }
        let mut audio = joined?;
        // Closing publishes at most CAPTURE_FRAME_CAP completed frames plus
        // the converter's final frame/tail; no producer blocks on the consumer.
        let mut frames: Vec<_> = self.frames.lock().drain(..).collect();
        frames.append(&mut audio.frames);
        audio.frames = frames;
        self.policy
            .account(&audio.frames, Some(audio.final_samples))?;
        Ok(audio)
    }
    fn drain(&mut self, operation: &str, utterance: &str) -> Result<Vec<Vec<i16>>, MediaError> {
        self.policy.check(operation, utterance)?;
        if self.failed.load(Ordering::Acquire) {
            return Err(MediaError::Loss);
        }
        if timing::input_revision() != self.revision || self.revision == u64::MAX {
            return Err(MediaError::Device);
        }
        let frames = self.frames.lock().drain(..).collect::<Vec<_>>();
        self.policy.account(&frames, None)?;
        Ok(frames)
    }
    fn abort(&mut self) -> bool {
        let lost = self.failed.load(Ordering::Acquire) || timing::input_revision() != self.revision;
        if lost {
            log::info!("native media phase=capture_abort_observation category=loss_or_device outcome=observed");
        }
        self.failed.store(true, Ordering::Release);
        let pause_failed = self
            .stream
            .as_ref()
            .is_some_and(|stream| stream.pause().is_err());
        log::info!(
            "native media phase=capture_abort_pause category=stream outcome={}",
            if pause_failed {
                "failed"
            } else if self.stream.is_some() {
                "complete"
            } else {
                "skipped"
            }
        );
        self.stream.take();
        self.closing.store(true, Ordering::Release);
        let had_worker = self.worker.is_some();
        let join_failed = self
            .worker
            .take()
            .is_some_and(|worker| worker.join().is_err());
        log::info!(
            "native media phase=capture_abort_join category=stream outcome={}",
            if join_failed {
                "failed"
            } else if had_worker {
                "complete"
            } else {
                "skipped"
            }
        );
        #[cfg(target_os = "macos")]
        let (route_changed, removal_failed) =
            self.input_watch.take().map_or((false, false), |mut watch| {
                let changed = watch.check().is_err();
                let removed = watch.finish();
                log::info!(
                    "native media phase=capture_abort_listener_remove category=device outcome={}",
                    if removed.is_err() {
                        "failed"
                    } else {
                        "complete"
                    }
                );
                (changed, removed.is_err())
            });
        #[cfg(not(target_os = "macos"))]
        let (route_changed, removal_failed) = (false, false);
        self.cleanup_fault |= pause_failed || join_failed || removal_failed;
        lost || route_changed || self.cleanup_fault || timing::input_revision() != self.revision
    }
}

impl Drop for CaptureSession {
    fn drop(&mut self) {
        let _ = self.abort();
    }
}

#[cfg(any(windows, target_os = "macos"))]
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
/// Display-only metadata for admitted inventory IDs; command values remain IDs.
pub(crate) fn device_names(
    inputs: &[String],
    outputs: &[String],
) -> std::collections::BTreeMap<String, String> {
    #[cfg(any(windows, target_os = "macos"))]
    {
        inputs
            .iter()
            .map(|id| (id, true))
            .chain(outputs.iter().map(|id| (id, false)))
            .filter_map(|(id, input)| {
                let device = find_device(id, input).ok()?;
                let description = device.description().ok()?;
                let name = description.name().trim();
                if name.is_empty() {
                    return None;
                }
                Some((id.clone(), name.chars().take(256).collect()))
            })
            .collect()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (inputs, outputs);
        std::collections::BTreeMap::new()
    }
}

pub(crate) fn available_devices(input: bool) -> Vec<String> {
    #[cfg(any(windows, target_os = "macos"))]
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
                    #[cfg(target_os = "macos")]
                    timing::check_input(
                        &device.id().ok()?.1,
                        config.sample_rate(),
                        config.channels() as usize,
                    )
                    .ok()?;
                } else {
                    #[cfg(target_os = "macos")]
                    timing::properties(&device.id().ok()?.1, config.sample_rate()).ok()?;
                }
                device.id().ok().map(|id| id.to_string())
            })
            .collect()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = input;
        Vec::new()
    }
}

#[derive(Clone, Copy)]
struct Delivery {
    frames: u32,
    #[cfg(any(target_os = "macos", test))]
    buffer_frames: u32,
    callback_ns: u64,
}

#[cfg(any(target_os = "macos", test))]
struct ClockReading {
    now: u64,
    sample: f64,
    accounting: Accounting,
}

struct OutputRings {
    busy: AtomicBool,
    admitted: AtomicBool,
    final_published: AtomicBool,
    // Callback-only increments; formatting/logging stays on control threads.
    starvation_frames: AtomicU64,
    starvation_events: AtomicU64,
    reported_starvation_events: AtomicU64,
    samples: UnsafeCell<HeapCons<f32>>,
    deliveries: UnsafeCell<HeapProd<Delivery>>,
    #[cfg(all(test, any(windows, target_os = "macos")))]
    first_non_silent_handoff: std::sync::OnceLock<std::time::Instant>,
}
impl OutputRings {
    fn report_starvation(&self, rate: u32) {
        let events = self.starvation_events.load(Ordering::Acquire);
        let reported = self.reported_starvation_events.load(Ordering::Acquire);
        if events > reported
            && self
                .reported_starvation_events
                .compare_exchange(reported, events, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            log::info!(
                "native media phase=playback_starvation category=pre_final device_rate={} events={} frames={}",
                rate, events, self.starvation_frames.load(Ordering::Acquire)
            );
        }
    }
}
// CPAL normally serializes stream callbacks. A reentrant call fails closed
// before accessing either SPSC end, so the UnsafeCells remain single-owner.
unsafe impl Sync for OutputRings {}

fn callback_error(code: &AtomicU8) -> MediaError {
    match code.load(Ordering::Acquire) {
        2 => MediaError::Overflow,
        3 => MediaError::Stream,
        4 => MediaError::Device,
        _ => MediaError::Timing,
    }
}

fn mark_callback_error(faulted: &AtomicBool, code: &AtomicU8, error: MediaError) {
    let value = match error {
        MediaError::Overflow => 2,
        MediaError::Stream => 3,
        MediaError::Device => 4,
        _ => 1,
    };
    let _ = code.compare_exchange(0, value, Ordering::AcqRel, Ordering::Acquire);
    faulted.store(true, Ordering::Release);
}

#[derive(Clone)]
struct PlaybackCallback {
    rings: Arc<OutputRings>,
    generation: Arc<AtomicU64>,
    token: u64,
    faulted: Arc<AtomicBool>,
    fault_code: Arc<AtomicU8>,
    metadata_slots: Arc<AtomicUsize>,
    route_revision: u64,
    rate: u32,
}
impl PlaybackCallback {
    #[cfg(windows)]
    fn render_windows(
        &self,
        data: &mut [f32],
        channels: usize,
        stamp: cpal::OutputStreamTimestamp,
        clock: &AtomicU64,
        next_buffer_ns: &mut u64,
    ) {
        let zero = cpal::StreamInstant::new(0, 0);
        let observed = stamp
            .callback
            .duration_since(&zero)
            .and_then(|d| u64::try_from(d.as_nanos()).ok());
        let playback = stamp
            .playback
            .duration_since(&zero)
            .and_then(|d| u64::try_from(d.as_nanos()).ok());
        match (observed, playback) {
            (Some(observed), Some(playback))
                if playback >= observed && observed > clock.load(Ordering::Acquire) =>
            {
                // WASAPI can report an earlier playback estimate when the
                // writable buffer shrinks. Serialize full buffers, including
                // silence, but let render report only valid audio frames.
                let start = playback.max(*next_buffer_ns);
                let end = data
                    .len()
                    .checked_div(channels)
                    .and_then(|frames| u32::try_from(frames).ok())
                    .and_then(|frames| {
                        let ns = (u64::from(frames) * 1_000_000_000).div_ceil(u64::from(self.rate));
                        start.checked_add(ns)
                    });
                let Some(end) = end else {
                    data.fill(0.0);
                    mark_callback_error(&self.faulted, &self.fault_code, MediaError::Timing);
                    return;
                };
                *next_buffer_ns = end;
                self.render(data, channels, start);
                clock.store(observed, Ordering::Release);
            }
            _ => {
                data.fill(0.0);
                mark_callback_error(&self.faulted, &self.fault_code, MediaError::Timing);
            }
        }
    }

    fn render(&self, buffer: &mut [f32], channels: usize, callback_ns: u64) {
        buffer.fill(0.0);
        if self.generation.load(Ordering::Acquire) != self.token
            || self.faulted.load(Ordering::Acquire)
            || timing::output_revision() != self.route_revision
        {
            if timing::output_revision() != self.route_revision {
                mark_callback_error(&self.faulted, &self.fault_code, MediaError::Device);
            }
            return;
        }
        if channels == 0
            || !buffer.len().is_multiple_of(channels)
            || self.rings.busy.swap(true, Ordering::AcqRel)
        {
            mark_callback_error(&self.faulted, &self.fault_code, MediaError::Timing);
            return;
        }
        // SAFETY: busy permits one callback at a time; the control side owns
        // the sample producer and delivery consumer. Neither ring operation
        // allocates, blocks, or drops heap-backed elements.
        let samples = unsafe { &mut *self.rings.samples.get() };
        let deliveries = unsafe { &mut *self.rings.deliveries.get() };
        if !self.rings.admitted.load(Ordering::Acquire) {
            let demand = buffer.len() / channels;
            let reserve = usize::try_from(self.rate)
                .ok()
                .and_then(|rate| rate.checked_mul(20))
                .and_then(|frames| frames.checked_add(999))
                .map(|frames| frames / 1000)
                .and_then(|frames| frames.checked_add(demand));
            let capacity = OUTPUT_CAP
                .checked_mul(u64::from(self.rate))
                .map(|frames| frames / WIRE_RATE)
                .and_then(|frames| usize::try_from(frames).ok());
            let Some(reserve) = reserve.filter(|&frames| {
                frames <= DEVICE_SAMPLE_CAP && capacity.is_some_and(|cap| frames <= cap)
            }) else {
                mark_callback_error(&self.faulted, &self.fault_code, MediaError::Overflow);
                self.rings.busy.store(false, Ordering::Release);
                return;
            };
            // Acquire final before inspecting the ring: final publication follows
            // every PCM push, including short tails. Held silence is no Delivery.
            let final_published = self.rings.final_published.load(Ordering::Acquire);
            if !final_published && samples.occupied_len() < reserve {
                self.rings.busy.store(false, Ordering::Release);
                return;
            }
            self.rings.admitted.store(true, Ordering::Release);
        }
        if deliveries.is_full()
            || self
                .metadata_slots
                .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                    (used < RANGE_CAP).then_some(used + 1)
                })
                .is_err()
        {
            mark_callback_error(&self.faulted, &self.fault_code, MediaError::Overflow);
            self.rings.busy.store(false, Ordering::Release);
            return;
        }
        let mut frames = 0usize;
        for frame in buffer.chunks_exact_mut(channels) {
            let Some(sample) = samples.try_pop() else {
                break;
            };
            frame.fill(sample);
            frames += 1;
        }
        if frames == 0 {
            self.metadata_slots.fetch_sub(1, Ordering::AcqRel);
        }
        if frames > 0
            && (frames > u32::MAX as usize
                || buffer.len() / channels > u32::MAX as usize
                || deliveries
                    .try_push(Delivery {
                        frames: frames as u32,
                        #[cfg(any(target_os = "macos", test))]
                        buffer_frames: (buffer.len() / channels) as u32,
                        callback_ns,
                    })
                    .is_err())
        {
            buffer.fill(0.0);
            mark_callback_error(&self.faulted, &self.fault_code, MediaError::Overflow);
        }
        if self.generation.load(Ordering::Acquire) != self.token
            || self.faulted.load(Ordering::Acquire)
            || timing::output_revision() != self.route_revision
        {
            buffer.fill(0.0);
            if timing::output_revision() != self.route_revision {
                mark_callback_error(&self.faulted, &self.fault_code, MediaError::Device);
            }
        } else {
            #[cfg(all(test, any(windows, target_os = "macos")))]
            if self.rings.first_non_silent_handoff.get().is_none()
                && buffer[..frames * channels]
                    .iter()
                    .any(|sample| *sample != 0.0)
            {
                let _ = self
                    .rings
                    .first_non_silent_handoff
                    .set(std::time::Instant::now());
            }
            // Held startup and final tail silence are not starvation. Count
            // device frames only for a still-current, healthy callback buffer.
            // Formatting/logging stays outside this callback.
            let missing = buffer.len() / channels - frames;
            if missing > 0 && !self.rings.final_published.load(Ordering::Acquire) {
                self.rings
                    .starvation_frames
                    .fetch_add(missing as u64, Ordering::Release);
                self.rings.starvation_events.fetch_add(1, Ordering::Release);
            }
        }
        self.rings.busy.store(false, Ordering::Release);
    }
}

pub(crate) struct PlaybackSession {
    queue: Arc<Mutex<PlaybackQueue>>,
    stream: Arc<Mutex<Option<cpal::Stream>>>,
    generation: Arc<AtomicU64>,
    #[cfg(target_os = "macos")]
    accounting: Accounting,
    monitor_stop: Arc<AtomicBool>,
    monitor: Option<JoinHandle<()>>,
    latest: Arc<Mutex<Result<Progress, MediaError>>>,
    faulted: Arc<AtomicBool>,
    fault_code: Arc<AtomicU8>,
    samples: HeapProd<f32>,
    deliveries: Arc<Mutex<HeapCons<Delivery>>>,
    callback_rings: Arc<OutputRings>,
    metadata_slots: Arc<AtomicUsize>,
    route: Arc<timing::OutputWatch>,
    cleanup_fault: bool,
    #[cfg(target_os = "macos")]
    monitor_pause_failed: Arc<AtomicBool>,
    #[cfg(windows)]
    playback_clock: Option<Arc<AtomicU64>>,
    #[cfg(windows)]
    playback_watchdog: Option<(Instant, u64)>,
}

fn output_rings() -> (
    HeapProd<f32>,
    Arc<OutputRings>,
    Arc<Mutex<HeapCons<Delivery>>>,
) {
    let (samples, sample_consumer) = HeapRb::<f32>::new(DEVICE_SAMPLE_CAP).split();
    let (delivery_producer, deliveries) = HeapRb::<Delivery>::new(RANGE_CAP).split();
    (
        samples,
        Arc::new(OutputRings {
            busy: AtomicBool::new(false),
            admitted: AtomicBool::new(false),
            final_published: AtomicBool::new(false),
            starvation_frames: AtomicU64::new(0),
            starvation_events: AtomicU64::new(0),
            reported_starvation_events: AtomicU64::new(0),
            samples: UnsafeCell::new(sample_consumer),
            deliveries: UnsafeCell::new(delivery_producer),
            #[cfg(all(test, any(windows, target_os = "macos")))]
            first_non_silent_handoff: std::sync::OnceLock::new(),
        }),
        Arc::new(Mutex::new(deliveries)),
    )
}

impl PlaybackSession {
    #[cfg(windows)]
    fn start(
        operation: &str,
        output: &str,
        device_id: &str,
        cleanup_failed: &mut bool,
    ) -> Result<Self, MediaError> {
        let device = find_device(device_id, false)?;
        let supported = device
            .default_output_config()
            .map_err(|_| MediaError::Device)?;
        if supported.sample_format() != cpal::SampleFormat::F32 {
            return Err(MediaError::Device);
        }
        let config: cpal::StreamConfig = supported.into();
        let channels = config.channels as usize;
        let (samples, callback_rings, deliveries) = output_rings();
        let clock = Arc::new(AtomicU64::new(0));
        let mut session = Self {
            queue: Arc::new(Mutex::new(PlaybackQueue::new(
                operation,
                output,
                config.sample_rate,
            )?)),
            stream: Arc::new(Mutex::new(None)),
            generation: Arc::new(AtomicU64::new(1)),
            monitor_stop: Arc::new(AtomicBool::new(false)),
            monitor: None,
            latest: Arc::new(Mutex::new(Ok(Progress {
                cursor: 0,
                complete: false,
            }))),
            faulted: Arc::new(AtomicBool::new(false)),
            fault_code: Arc::new(AtomicU8::new(0)),
            samples,
            deliveries,
            callback_rings,
            metadata_slots: Arc::new(AtomicUsize::new(0)),
            route: Arc::new(timing::OutputWatch::selected(device_id, config.sample_rate)),
            cleanup_fault: false,
            playback_clock: Some(clock.clone()),
            playback_watchdog: None,
        };
        let callback = session.callback();
        let stream_faulted = Arc::clone(&session.faulted);
        let stream_code = Arc::clone(&session.fault_code);
        let mut next_buffer_ns = 0;
        let stream = device
            .build_output_stream(
                &config,
                move |data, info| {
                    callback.render_windows(
                        data,
                        channels,
                        info.timestamp(),
                        &clock,
                        &mut next_buffer_ns,
                    )
                },
                move |_| mark_callback_error(&stream_faulted, &stream_code, MediaError::Stream),
                None,
            )
            .map_err(|_| MediaError::Stream)?;
        let started = session
            .route
            .check()
            .and_then(|()| stream.play().map_err(|_| MediaError::Stream));
        *session.stream.lock() = Some(stream);
        if let Err(error) = started {
            return Err(session.rollback_start(error, cleanup_failed));
        }
        Ok(session)
    }

    #[cfg(test)]
    fn test_started(operation: &str, output: &str, rate: u32) -> Result<Self, MediaError> {
        let (samples, callback_rings, deliveries) = output_rings();
        Ok(Self {
            queue: Arc::new(Mutex::new(PlaybackQueue::new(operation, output, rate)?)),
            stream: Arc::new(Mutex::new(None)),
            generation: Arc::new(AtomicU64::new(1)),
            #[cfg(target_os = "macos")]
            accounting: Accounting::fixture(1),
            monitor_stop: Arc::new(AtomicBool::new(false)),
            monitor: None,
            latest: Arc::new(Mutex::new(Ok(Progress {
                cursor: 0,
                complete: false,
            }))),
            faulted: Arc::new(AtomicBool::new(false)),
            fault_code: Arc::new(AtomicU8::new(0)),
            samples,
            deliveries,
            callback_rings,
            metadata_slots: Arc::new(AtomicUsize::new(0)),
            route: Arc::new(timing::OutputWatch::fixture()),
            cleanup_fault: false,
            #[cfg(target_os = "macos")]
            monitor_pause_failed: Arc::new(AtomicBool::new(false)),
            #[cfg(windows)]
            playback_clock: None,
            #[cfg(windows)]
            playback_watchdog: None,
        })
    }
    fn callback(&self) -> PlaybackCallback {
        PlaybackCallback {
            rings: Arc::clone(&self.callback_rings),
            generation: Arc::clone(&self.generation),
            token: self.generation.load(Ordering::Acquire),
            faulted: Arc::clone(&self.faulted),
            fault_code: Arc::clone(&self.fault_code),
            metadata_slots: Arc::clone(&self.metadata_slots),
            route_revision: self.route.revision(),
            rate: self.queue.lock().rate,
        }
    }
    #[cfg(test)]
    fn callback_for_test(&self) -> PlaybackCallback {
        self.callback()
    }
    #[cfg(target_os = "macos")]
    fn start(
        operation: &str,
        output: &str,
        device_id: &str,
        cleanup_failed: &mut bool,
    ) -> Result<Self, MediaError> {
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
        let route = Arc::new(timing::OutputWatch::start(
            &uid,
            config.sample_rate,
            cleanup_failed,
        )?);
        let (samples, callback_rings, deliveries) = output_rings();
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
            fault_code: Arc::new(AtomicU8::new(0)),
            samples,
            deliveries,
            callback_rings,
            metadata_slots: Arc::new(AtomicUsize::new(0)),
            route,
            cleanup_fault: false,
            monitor_pause_failed: Arc::new(AtomicBool::new(false)),
        };
        let started = (|| -> Result<(), MediaError> {
            session.route.check()?;
            let callback = session.callback();
            let channels = config.channels as usize;
            let timestamp_faulted = Arc::clone(&session.faulted);
            let timestamp_code = Arc::clone(&session.fault_code);
            let stream_faulted = Arc::clone(&session.faulted);
            let stream_code = Arc::clone(&session.fault_code);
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
                            mark_callback_error(
                                &timestamp_faulted,
                                &timestamp_code,
                                MediaError::Timing,
                            );
                        }
                    },
                    {
                        move |_| {
                            mark_callback_error(&stream_faulted, &stream_code, MediaError::Stream);
                        }
                    },
                    None,
                )
                .map_err(|_| MediaError::Stream)?;
            *session.stream.lock() = Some(stream);
            session.route.check()?;
            session
                .stream
                .lock()
                .as_ref()
                .ok_or(MediaError::Stream)?
                .play()
                .map_err(|_| MediaError::Stream)?;
            session.route.check()?;
            Self::step(
                &session.queue,
                &session.deliveries,
                &session.metadata_slots,
                &session.latest,
                (&session.faulted, &session.fault_code),
                &session.route,
                || {
                    let (accounting, now, sample) = timing::query(&uid, config.sample_rate)?;
                    session.route.check()?;
                    if accounting != session.accounting {
                        return Err(MediaError::Timing);
                    }
                    Ok(ClockReading {
                        now,
                        sample,
                        accounting,
                    })
                },
            )?;
            let queue = Arc::clone(&session.queue);
            let latest = Arc::clone(&session.latest);
            let stream = Arc::clone(&session.stream);
            let stop = Arc::clone(&session.monitor_stop);
            let generation = Arc::clone(&session.generation);
            let faulted = Arc::clone(&session.faulted);
            let fault_code = Arc::clone(&session.fault_code);
            let deliveries = Arc::clone(&session.deliveries);
            let metadata_slots = Arc::clone(&session.metadata_slots);
            let rate = config.sample_rate;
            let callback_rings = Arc::clone(&session.callback_rings);
            let route = Arc::clone(&session.route);
            let monitor_pause_failed = Arc::clone(&session.monitor_pause_failed);
            session.monitor = Some(
                thread::Builder::new()
                    .name("kiki-client-playback-clock".into())
                    .spawn(move || {
                        while !stop.load(Ordering::Acquire) {
                            thread::park_timeout(std::time::Duration::from_millis(50));
                            if stop.load(Ordering::Acquire) {
                                break;
                            }
                            let result = Self::step(
                                &queue,
                                &deliveries,
                                &metadata_slots,
                                &latest,
                                (&faulted, &fault_code),
                                &route,
                                || {
                                    let (accounting, now, sample) = timing::query(&uid, rate)?;
                                    route.check()?;
                                    Ok(ClockReading { now, sample, accounting })
                                },
                            );
                            callback_rings.report_starvation(rate);
                            if let Err(error) = result {
                                log::info!("native media phase=playback_monitor_result category={error:?} outcome=failed");
                                faulted.store(true, Ordering::Release);
                                generation.fetch_add(1, Ordering::AcqRel);
                                let mut live = stream.lock();
                                if let Some(current) = live.as_ref() {
                                    let paused = current.pause();
                                    if paused.is_err() {
                                        monitor_pause_failed.store(true, Ordering::Release);
                                    }
                                    log::info!("native media phase=playback_monitor_pause category=stream outcome={}", if paused.is_err() { "failed" } else { "complete" });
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
            session.route.check()?;
            Ok(())
        })();
        if let Err(error) = started {
            log::info!(
                "native media phase=playback_start_result category={error:?} outcome=failed"
            );
            return Err(session.rollback_start(error, cleanup_failed));
        }
        Ok(session)
    }
    #[cfg(any(windows, target_os = "macos"))]
    fn rollback_start(&mut self, error: MediaError, cleanup_failed: &mut bool) -> MediaError {
        let cleanup_error = self.stop_stream();
        *cleanup_failed |= self.cleanup_fault;
        cleanup_error.unwrap_or(error)
    }
    #[cfg(test)]
    fn queue(
        &mut self,
        operation: &str,
        output: &str,
        start: u64,
        pcm: &[i16],
    ) -> Result<(), MediaError> {
        self.queue_guarded(operation, output, start, pcm, None)
    }

    fn queue_guarded(
        &mut self,
        operation: &str,
        output: &str,
        start: u64,
        pcm: &[i16],
        retirement: Option<&kiki_runtime::supervisor::process::RioLaunchRetirement>,
    ) -> Result<(), MediaError> {
        self.ensure_callback_healthy()?;
        let result = (|| {
            let mut queue = self.queue.lock();
            let mut commit = || {
                queue.queue(operation, output, start, pcm)?;
                while let Some(sample) = queue.pending.pop_front() {
                    if self.samples.try_push(sample).is_err() {
                        return queue.fail(MediaError::Overflow);
                    }
                }
                Ok(())
            };
            if let Some(retirement) = retirement {
                retirement
                    .while_active(|| Ok(commit()))
                    .map_err(|_| MediaError::Retired)?
            } else {
                commit()
            }
        })();
        if let Err(error) = result {
            if error != MediaError::Retired {
                return Err(self.stop_fault(error));
            }
        }
        if let Err(error) = self.route.check() {
            return Err(self.stop_fault(error));
        }
        result
    }
    fn done(&mut self, operation: &str, output: &str, count: u64) -> Result<(), MediaError> {
        self.ensure_callback_healthy()?;
        let result = self.queue.lock().done(operation, output, count);
        if result.is_ok() {
            // Control-side calls are serialized through &mut self. queue() has
            // published all PCM to the SPSC ring before final becomes visible.
            self.callback_rings
                .final_published
                .store(true, Ordering::Release);
        }
        if let Err(error) = result {
            if error != MediaError::Retired {
                return Err(self.stop_fault(error));
            }
        }
        if let Err(error) = self.route.check() {
            return Err(self.stop_fault(error));
        }
        result
    }
    fn ensure_callback_healthy(&mut self) -> Result<(), MediaError> {
        if let Err(error) = self.route.check() {
            return Err(self.stop_fault(error));
        }
        if self.faulted.load(Ordering::Acquire) {
            let error = self
                .queue
                .lock()
                .policy
                .fault
                .unwrap_or_else(|| callback_error(&self.fault_code));
            Err(self.stop_fault(error))
        } else {
            Ok(())
        }
    }
    #[cfg(any(target_os = "macos", test))]
    fn step(
        queue: &Arc<Mutex<PlaybackQueue>>,
        deliveries: &Arc<Mutex<HeapCons<Delivery>>>,
        metadata_slots: &Arc<AtomicUsize>,
        latest: &Arc<Mutex<Result<Progress, MediaError>>>,
        fault: (&Arc<AtomicBool>, &Arc<AtomicU8>),
        route: &timing::OutputWatch,
        query: impl FnOnce() -> Result<ClockReading, MediaError>,
    ) -> Result<(), MediaError> {
        let (faulted, fault_code) = fault;
        route.check()?;
        // Observe delivery before requesting the clock. A callback published during
        // the query can supply deadlines, but cannot qualify that earlier reading.
        let delivery_observed = {
            let queue = queue.lock();
            queue.last_callback_ns.is_some() || !deliveries.lock().is_empty()
        };
        let reading = query()?;
        route.check()?;
        if faulted.load(Ordering::Acquire) {
            return Err(callback_error(fault_code));
        }
        let mut queue = queue.lock();
        let mut deliveries = deliveries.lock();
        let confirmed_rendered = queue.policy.rendered;
        let result = (|| {
            while let Some(delivery) = deliveries.try_pop() {
                let before = queue.ranges.len();
                queue.record_delivery(delivery, &reading.accounting)?;
                if queue.ranges.len() == before {
                    metadata_slots.fetch_sub(1, Ordering::AcqRel);
                }
            }
            let before = queue.ranges.len();
            let progress = queue.poll_observed(
                reading.now,
                reading.sample,
                &reading.accounting,
                delivery_observed,
            )?;
            metadata_slots.fetch_sub(before - queue.ranges.len(), Ordering::AcqRel);
            Ok(progress)
        })();
        if route.check().is_err() {
            queue.policy.rendered = confirmed_rendered;
            let _ = queue.fail::<()>(MediaError::Device);
            faulted.store(true, Ordering::Release);
            *latest.lock() = Err(MediaError::Device);
            return Err(MediaError::Device);
        }
        drop(deliveries);
        drop(queue);
        if result.is_err() {
            faulted.store(true, Ordering::Release);
        }
        *latest.lock() = result;
        result.map(|_| ())
    }
    #[cfg(test)]
    fn monitor_step(
        &self,
        now: u64,
        sample: f64,
        accounting: Accounting,
    ) -> Result<(), MediaError> {
        Self::step(
            &self.queue,
            &self.deliveries,
            &self.metadata_slots,
            &self.latest,
            (&self.faulted, &self.fault_code),
            &self.route,
            || {
                Ok(ClockReading {
                    now,
                    sample,
                    accounting,
                })
            },
        )
    }
    fn poll(&mut self) -> Result<Progress, MediaError> {
        self.callback_rings
            .report_starvation(self.queue.lock().rate);
        self.ensure_callback_healthy()?;
        #[cfg(windows)]
        if let Some(clock) = &self.playback_clock {
            let now = clock.load(Ordering::Acquire);
            let result = self.poll_windows_output(now, Instant::now());
            return match result {
                Ok(progress) => Ok(progress),
                Err(error) => Err(self.stop_fault(error)),
            };
        }
        if self.faulted.load(Ordering::Acquire) {
            return Err(self
                .queue
                .lock()
                .policy
                .fault
                .unwrap_or_else(|| callback_error(&self.fault_code)));
        }
        let result = *self.latest.lock();
        if let Err(error) = self.route.check() {
            return Err(self.stop_fault(error));
        }
        result
    }

    #[cfg(windows)]
    fn poll_windows_output(
        &mut self,
        callback_now: u64,
        now: Instant,
    ) -> Result<Progress, MediaError> {
        let progress = self.poll_estimated(callback_now)?;
        // Only CPAL delivery evidence advances the cursor. The independent
        // watchdog can expire while that evidence clock is stalled.
        let received = self.queue.lock().policy.received;
        match self.playback_watchdog {
            _ if received == progress.cursor => self.playback_watchdog = None,
            Some((last_progress, cursor)) if cursor == progress.cursor => {
                if now.saturating_duration_since(last_progress)
                    >= Duration::from_nanos(PLAYBACK_STALL_TIMEOUT_NS)
                {
                    return Err(MediaError::NoProgress);
                }
            }
            _ => self.playback_watchdog = Some((now, progress.cursor)),
        }
        Ok(progress)
    }

    #[cfg(windows)]
    fn poll_estimated(&self, now: u64) -> Result<Progress, MediaError> {
        if self.monitor_stop.load(Ordering::Acquire) {
            return Err(MediaError::Retired);
        }
        self.route.check()?;
        if now == 0 {
            return Ok(Progress {
                cursor: 0,
                complete: false,
            });
        }
        let mut queue = self.queue.lock();
        if let Some(error) = queue.policy.fault {
            return Err(error);
        }
        let mut deliveries = self.deliveries.lock();
        while let Some(delivery) = deliveries.try_pop() {
            let before = queue.ranges.len();
            queue.record_estimated_delivery(delivery)?;
            if before == queue.ranges.len() {
                self.metadata_slots.fetch_sub(1, Ordering::AcqRel);
            }
        }
        let before = queue.ranges.len();
        let previous_cursor = queue.policy.rendered;
        let progress = queue.poll_delivered(now, PlaybackClock::Estimated)?;
        self.metadata_slots
            .fetch_sub(before - queue.ranges.len(), Ordering::AcqRel);
        if self.route.check().is_err() {
            queue.policy.rendered = previous_cursor;
            return queue.fail(MediaError::Device);
        }
        if self.faulted.load(Ordering::Acquire) {
            queue.policy.rendered = previous_cursor;
            return queue.fail(callback_error(&self.fault_code));
        }
        Ok(progress)
    }
    fn interrupt(&mut self, operation: &str, output: &str) -> Result<u64, MediaError> {
        let route_fault = self.route.check().is_err();
        if route_fault {
            log::info!(
                "native media phase=playback_interrupt_route category=device outcome=failed"
            );
        }
        let cleanup_error = self.stop_stream();
        let result = self.queue.lock().retire(operation, output);
        if route_fault {
            Err(MediaError::Device)
        } else if let Some(error) = cleanup_error {
            Err(error)
        } else {
            result
        }
    }
    fn stop_fault(&mut self, error: MediaError) -> MediaError {
        log::info!("native media phase=playback_control_result category={error:?} outcome=failed");
        self.faulted.store(true, Ordering::Release);
        let cleanup_error = self.stop_stream();
        let effective = cleanup_error.unwrap_or(error);
        let _ = self.queue.lock().fail::<()>(effective);
        *self.latest.lock() = Err(effective);
        effective
    }
    fn stop_stream(&mut self) -> Option<MediaError> {
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.monitor_stop.store(true, Ordering::Release);
        let pause_failed = {
            let mut live = self.stream.lock();
            let failed = live.as_ref().is_some_and(|stream| stream.pause().is_err());
            log::info!(
                "native media phase=playback_teardown_pause category=stream outcome={}",
                if failed {
                    "failed"
                } else if live.is_some() {
                    "complete"
                } else {
                    "skipped"
                }
            );
            live.take();
            failed
        };
        let had_monitor = self.monitor.is_some();
        let join_failed = self
            .monitor
            .take()
            .is_some_and(|monitor| monitor.join().is_err());
        log::info!(
            "native media phase=playback_teardown_join category=stream outcome={}",
            if join_failed {
                "failed"
            } else if had_monitor {
                "complete"
            } else {
                "skipped"
            }
        );
        let route_failed = self.route.check().is_err();
        if route_failed {
            log::info!("native media phase=playback_teardown_route category=device outcome=failed");
        }
        let remove_failed = self.route.finish().is_err();
        log::info!(
            "native media phase=playback_teardown_listener_remove category=device outcome={}",
            if remove_failed { "failed" } else { "complete" }
        );
        self.callback_rings
            .report_starvation(self.queue.lock().rate);
        self.cleanup_fault |= pause_failed || join_failed || remove_failed;
        #[cfg(target_os = "macos")]
        {
            self.cleanup_fault |= self.monitor_pause_failed.load(Ordering::Acquire);
        }
        if remove_failed || route_failed {
            Some(MediaError::Device)
        } else if pause_failed || join_failed {
            Some(MediaError::Stream)
        } else {
            None
        }
    }
}

impl Drop for PlaybackSession {
    fn drop(&mut self) {
        self.stop_stream();
        let mut queue = self.queue.lock();
        queue.pending.clear();
        queue.ranges.clear();
        queue.policy.revoked = true;
    }
}

#[cfg(any(windows, target_os = "macos"))]
use kiki_runtime::audio::{SfxBank, SfxId};
#[cfg(any(windows, target_os = "macos"))]
#[path = "../../kiki-runtime/src/feedback_policy.rs"]
pub(crate) mod feedback_policy;

/// Separate from Rio output accounting. A cue never advances a playback receipt.
#[cfg(any(windows, target_os = "macos"))]
enum EffectsStream {
    Native(cpal::Stream),
    #[cfg(test)]
    Test {
        stops: Arc<std::sync::atomic::AtomicUsize>,
        succeeds: bool,
        _late_fault: Option<TestEffectsDrop>,
    },
}

#[cfg(all(test, any(windows, target_os = "macos")))]
struct TestEffectsDrop(Arc<AtomicUsize>);

#[cfg(all(test, any(windows, target_os = "macos")))]
impl Drop for TestEffectsDrop {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::AcqRel);
    }
}

#[cfg(any(windows, target_os = "macos"))]
impl EffectsStream {
    fn stop(self, faults: &AtomicUsize) -> bool {
        let before = faults.load(Ordering::Acquire);
        let stopped = match &self {
            Self::Native(stream) => stream.pause().is_ok(),
            #[cfg(test)]
            Self::Test { stops, succeeds, .. } => {
                stops.fetch_add(1, Ordering::AcqRel);
                *succeeds
            }
        };
        // WASAPI queues pause; its worker reports Stop errors during drop/join.
        drop(self);
        stopped && faults.load(Ordering::Acquire) == before
    }
}

#[cfg(any(windows, target_os = "macos"))]
struct Effects {
    stream: EffectsStream,
    failed: Arc<AtomicUsize>,
    samples: HeapProd<f32>,
    bank: SfxBank,
}

#[cfg(any(windows, target_os = "macos"))]
impl Effects {
    fn open(output: &str, cleanup_failed: &mut bool) -> Option<Self> {
        let device = find_device(output, false).ok()?;
        let config = device.default_output_config().ok()?;
        if config.sample_format() != cpal::SampleFormat::F32 {
            return None;
        }
        let channels = usize::from(config.channels());
        let rate = config.sample_rate();
        let bank = SfxBank::load(&kiki_runtime::audio::resolve_sfx_dir(), rate).ok()?;
        let (samples, mut queue) = HeapRb::<f32>::new(rate as usize * 2).split();
        let failed = Arc::new(AtomicUsize::new(0));
        let fault = failed.clone();
        let stream = device
            .build_output_stream(
                &config.into(),
                move |data: &mut [f32], _| {
                    for frame in data.chunks_mut(channels) {
                        frame.fill(queue.try_pop().unwrap_or_default());
                    }
                },
                move |_| { fault.fetch_add(1, Ordering::AcqRel); },
                None,
            )
            .ok()?;
        let started = stream.play().is_ok();
        let stream = EffectsStream::Native(stream);
        let stream = Self::finish_start(stream, started, &failed, cleanup_failed)?;
        Some(Self {
            stream,
            failed,
            samples,
            bank,
        })
    }

    fn finish_start(
        stream: EffectsStream,
        started: bool,
        failed: &AtomicUsize,
        cleanup_failed: &mut bool,
    ) -> Option<EffectsStream> {
        if !started {
            *cleanup_failed |= !stream.stop(failed);
            return None;
        }
        Some(stream)
    }

    fn play(&mut self, id: SfxId, gain: f32) {
        if let Some(samples) = self.bank.get(id) {
            if self.samples.vacant_len() >= samples.len() {
                self.samples
                    .push_iter(samples.iter().map(|sample| sample * gain));
            }
        }
    }
}

/// Device owner for one explicitly established voice operation. This contains
/// actual CPAL sessions and cannot create input while only Ready.
pub(crate) struct DeviceMedia {
    #[cfg(any(windows, target_os = "macos"))]
    effects: Option<Effects>,
    #[cfg(all(test, any(windows, target_os = "macos")))]
    pub(crate) recorded_effects: Vec<SfxId>,
    #[cfg(all(test, any(windows, target_os = "macos")))]
    pub(crate) fixture_effects_enabled: Option<bool>,
    policy: OperationPolicy,
    #[cfg(any(windows, target_os = "macos"))]
    input_id: String,
    #[cfg(any(windows, target_os = "macos"))]
    output_id: String,
    input: Option<CaptureSession>,
    output: Option<PlaybackSession>,
    physical_cleanup_failed: bool,
}

impl DeviceMedia {
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn feedback(&mut self, fact: feedback_policy::Fact) {
        #[cfg(test)]
        if let Some(enabled) = self.fixture_effects_enabled {
            self.recorded_effects
                .extend(feedback_policy::select(fact, enabled));
            return;
        }
        let settings = kiki_runtime::settings::get_settings().unwrap_or_default();
        let config = settings.vr.earcons;
        let Some(id) = feedback_policy::select(fact, config.enabled) else {
            return;
        };
        if !self.prepare_effects() {
            return;
        }
        if self.effects.is_none() {
            self.effects = Effects::open(&self.output_id, &mut self.physical_cleanup_failed);
        }
        if let Some(output) = &mut self.effects {
            output.play(
                id,
                config.volume.clamp(0., 1.) * settings.audio.sfx_volume.clamp(0., 1.),
            );
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn prepare_effects(&mut self) -> bool {
        // Reopen only after confirmed disposal, without replaying old samples.
        if self
            .effects
            .as_ref()
            .is_some_and(|stream| stream.failed.load(Ordering::Acquire) != 0)
        {
            self.retire_effects();
        }
        !self.physical_cleanup_failed
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn retire_effects(&mut self) {
        if let Some(effects) = self.effects.take() {
            self.physical_cleanup_failed |= !effects.stream.stop(&effects.failed);
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn ready(input_id: &str, output_id: &str) -> Result<Self, MediaError> {
        #[cfg(all(test, windows))]
        if let Some(device) = file_audio::device() {
            return device.prepare(input_id, output_id);
        }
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
        #[cfg(target_os = "macos")]
        {
            timing::check_input(
                &input.id().map_err(|_| MediaError::Device)?.1,
                input_config.sample_rate(),
                input_config.channels() as usize,
            )?;
            let output = find_device(output_id, false)?;
            let output_config = output
                .default_output_config()
                .map_err(|_| MediaError::Device)?;
            timing::properties(
                &output.id().map_err(|_| MediaError::Device)?.1,
                output_config.sample_rate(),
            )?;
        }
        Ok(Self {
            input_id: input_id.into(),
            output_id: output_id.into(),
            policy: OperationPolicy::ready(),
            input: None,
            output: None,
            #[cfg(any(windows, target_os = "macos"))]
            effects: None,
            #[cfg(all(test, any(windows, target_os = "macos")))]
            recorded_effects: Vec::new(),
            #[cfg(all(test, any(windows, target_os = "macos")))]
            fixture_effects_enabled: None,
            physical_cleanup_failed: false,
        })
    }
    #[cfg(test)]
    pub(crate) fn test_ready() -> Self {
        let mut media = Self {
            #[cfg(any(windows, target_os = "macos"))]
            input_id: "fixture input".into(),
            #[cfg(any(windows, target_os = "macos"))]
            output_id: "fixture output".into(),
            policy: OperationPolicy::ready(),
            input: None,
            output: None,
            #[cfg(any(windows, target_os = "macos"))]
            effects: None,
            #[cfg(all(test, any(windows, target_os = "macos")))]
            recorded_effects: Vec::new(),
            #[cfg(any(windows, target_os = "macos"))]
            fixture_effects_enabled: Some(true),
            physical_cleanup_failed: false,
        };
        media
            .policy
            .new_operation("0123456789abcdef0123456789abcdef", false)
            .unwrap();
        media
    }
    #[cfg(all(test, windows))]
    pub(crate) fn test_retire_prepared_device(&mut self) {
        self.policy.ready = false;
    }
    #[cfg(all(test, any(target_os = "macos", windows)))]
    pub(crate) fn test_idle() -> Self {
        let mut media = Self::test_ready();
        media.policy.operation.clear();
        media.policy.ended = true;
        media
    }
    #[cfg(all(test, any(windows, target_os = "macos")))]
    pub(crate) fn test_idle_with_output(output_id: &str) -> Result<Self, MediaError> {
        #[cfg(windows)]
        if file_audio::device().is_some() {
            return Err(MediaError::Device);
        }
        let output = find_device(output_id, false)?;
        let config = output
            .default_output_config()
            .map_err(|_| MediaError::Device)?;
        #[cfg(windows)]
        if config.sample_format() != cpal::SampleFormat::F32 {
            return Err(MediaError::Device);
        }
        #[cfg(target_os = "macos")]
        timing::properties(
            &output.id().map_err(|_| MediaError::Device)?.1,
            config.sample_rate(),
        )?;
        let mut media = Self::test_idle();
        media.output_id = output_id.into();
        Ok(media)
    }
    pub(crate) fn is_capturing(&self) -> bool {
        self.input.is_some()
    }
    pub(crate) fn is_ready(&self) -> bool {
        #[cfg(all(test, windows))]
        if self.input_id == file_audio::INPUT
            && file_audio::device().is_some_and(|device| !device.input_available())
        {
            return false;
        }
        self.policy.ready
            && !self.physical_cleanup_failed
            && self.input.as_ref().is_none_or(|capture| {
                !capture.failed.load(Ordering::Acquire)
                    && timing::input_revision() == capture.revision
            })
            && self.output.as_ref().is_none_or(|playback| {
                !playback.faulted.load(Ordering::Acquire)
                    && !playback.cleanup_fault
                    && playback.route.check().is_ok()
            })
    }
    pub(crate) fn new_operation(&mut self, operation: &str) -> Result<(), MediaError> {
        if !self.is_ready() {
            return Err(MediaError::Device);
        }
        self.policy
            .new_operation(operation, self.input.is_some() || self.output.is_some())
    }
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn admit(
        &mut self,
        operation: &str,
        utterance: &str,
        defer_samples: bool,
        launch_active: Option<Arc<AtomicBool>>,
    ) -> Result<(), MediaError> {
        if !self.is_ready() {
            return Err(MediaError::Device);
        }
        self.policy
            .admit_capture(operation, utterance, self.input.is_some())?;
        #[cfg(all(test, windows))]
        if let Some(device) = file_audio::device() {
            match device.capture(operation, utterance, defer_samples, launch_active.clone()) {
                Ok(capture) => {
                    self.input = Some(capture);
                    return Ok(());
                }
                Err(error) => {
                    self.policy.ready = false;
                    return Err(error);
                }
            }
        }
        match CaptureSession::start(
            operation,
            utterance,
            &self.input_id,
            defer_samples,
            launch_active,
            &mut self.physical_cleanup_failed,
        ) {
            Ok(capture) => {
                log::info!(
                    "native media phase=capture_admission_result category=none outcome=complete"
                );
                self.input = Some(capture);
                Ok(())
            }
            Err(error) => {
                log::info!(
                    "native media phase=capture_admission_result category={error:?} outcome=failed"
                );
                self.policy.ready = false;
                Err(error)
            }
        }
    }
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn activate_capture(&self) {
        if let Some(input) = &self.input {
            input.admitted.store(true, Ordering::Release);
        }
    }

    #[cfg(test)]
    pub(crate) fn admit_test(
        &mut self,
        operation: &str,
        utterance: &str,
        rate: u32,
        channels: usize,
    ) -> Result<(), MediaError> {
        if !self.is_ready() {
            return Err(MediaError::Device);
        }
        self.policy
            .admit_capture(operation, utterance, self.input.is_some())?;
        self.input = Some(CaptureSession::test_admitted(
            operation, utterance, rate, channels,
        )?);
        Ok(())
    }
    #[cfg(all(test, any(windows, target_os = "macos")))]
    pub(crate) fn test_capture_samples(&self, samples: &[f32]) {
        self.input
            .as_ref()
            .expect("test capture admitted")
            .callback()
            .on_samples(samples);
    }
    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn test_fail_input(&self) {
        self.input
            .as_ref()
            .expect("test capture admitted")
            .failed
            .store(true, Ordering::Release);
    }
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn drain_input(
        &mut self,
        operation: &str,
        utterance: &str,
    ) -> Result<Vec<Vec<i16>>, MediaError> {
        self.input
            .as_mut()
            .ok_or(MediaError::Identity)?
            .drain(operation, utterance)
    }
    pub(crate) fn release(
        &mut self,
        operation: &str,
        utterance: &str,
    ) -> Result<FinalAudio, MediaError> {
        let mut capture = self.input.take().ok_or(MediaError::Identity)?;
        let result = capture.release(operation, utterance);
        self.physical_cleanup_failed |= capture.cleanup_fault;
        self.policy.retire_capture(&capture.policy.utterance);
        match &result {
            Ok(_) => log::info!(
                "native media phase=capture_release_result category=none outcome=complete"
            ),
            Err(error) => log::info!(
                "native media phase=capture_release_result category={error:?} outcome=failed"
            ),
        }
        if result.is_err() {
            self.policy.ready = false;
        }
        result
    }
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn begin_output_guarded(
        &mut self,
        operation: &str,
        output: &str,
        retirement: Option<&kiki_runtime::supervisor::process::RioLaunchRetirement>,
    ) -> Result<(), MediaError> {
        self.validate_new_output(operation, output)?;
        #[cfg(all(test, windows))]
        if file_audio::device().is_some() {
            self.output = Some(PlaybackSession::test_started(operation, output, WIRE_RATE as u32)?);
            return Ok(());
        }
        match PlaybackSession::start(
            operation,
            output,
            &self.output_id,
            &mut self.physical_cleanup_failed,
        ) {
            Ok(playback) => {
                let mut prepared = Some(playback);
                if let Some(retirement) = retirement {
                    if retirement
                        .while_active(|| {
                            self.output = prepared.take();
                            Ok(())
                        })
                        .is_err()
                    {
                        if let Some(mut playback) = prepared {
                            playback.rollback_start(
                                MediaError::Retired,
                                &mut self.physical_cleanup_failed,
                            );
                        }
                        return Err(MediaError::Retired);
                    }
                } else {
                    self.output = prepared.take();
                }
                Ok(())
            }
            Err(error) => {
                self.policy.ready = false;
                Err(error)
            }
        }
    }
    #[cfg(test)]
    pub(crate) fn begin_output_test(
        &mut self,
        operation: &str,
        output: &str,
        rate: u32,
    ) -> Result<(), MediaError> {
        self.validate_new_output(operation, output)?;
        self.output = Some(PlaybackSession::test_started(operation, output, rate)?);
        Ok(())
    }
    #[cfg(all(test, any(windows, target_os = "macos")))]
    pub(crate) fn test_drain_output(&mut self, device_frames: usize) {
        let session = self.output.as_mut().expect("test output admitted");
        session
            .callback_for_test()
            .render(&mut vec![0.0; device_frames], 1, 1_000_000_000);
        session
            .monitor_step(1_100_000_000, 2.0, Accounting::fixture(1))
            .unwrap();
    }
    #[cfg(all(test, any(windows, target_os = "macos")))]
    pub(crate) fn test_first_non_silent_handoff(&self) -> Option<std::time::Instant> {
        self.output
            .as_ref()?
            .callback_rings
            .first_non_silent_handoff
            .get()
            .copied()
    }
    #[cfg(all(test, any(windows, target_os = "macos")))]
    pub(crate) fn test_fail_output_cleanup(&mut self) {
        self.output
            .as_ref()
            .expect("test output admitted")
            .route
            .test_fail_remove();
    }
    #[cfg(all(test, windows))]
    pub(crate) fn test_signal_output_stream_fault(&self) {
        let output = self.output.as_ref().expect("test output admitted");
        mark_callback_error(&output.faulted, &output.fault_code, MediaError::Stream);
    }
    #[cfg(all(test, windows))]
    pub(crate) fn test_invalidate_output_timing(&self) {
        let callback = self
            .output
            .as_ref()
            .expect("test output admitted")
            .callback();
        callback.render(&mut [0.0; 2], 0, 1_050_000_000);
    }
    fn validate_new_output(&self, operation: &str, output: &str) -> Result<(), MediaError> {
        self.policy
            .admit_output(operation, output, self.is_ready(), self.output.is_some())
    }
    #[cfg(test)]
    pub(crate) fn queue_output(
        &mut self,
        operation: &str,
        output: &str,
        start: u64,
        pcm: &[i16],
    ) -> Result<(), MediaError> {
        self.queue_output_guarded(operation, output, start, pcm, None)
    }
    pub(crate) fn queue_output_guarded(
        &mut self,
        operation: &str,
        output: &str,
        start: u64,
        pcm: &[i16],
        retirement: Option<&kiki_runtime::supervisor::process::RioLaunchRetirement>,
    ) -> Result<(), MediaError> {
        self.policy.check_output(output)?;
        let result = self
            .output
            .as_mut()
            .ok_or(MediaError::Identity)?
            .queue_guarded(operation, output, start, pcm, retirement);
        if result.is_err_and(|error| error != MediaError::Retired) {
            self.policy.ready = false;
            self.retire_faulted_output();
        }
        result
    }
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn done_output(
        &mut self,
        operation: &str,
        output: &str,
        count: u64,
    ) -> Result<(), MediaError> {
        self.policy.check_output(output)?;
        let result = self
            .output
            .as_mut()
            .ok_or(MediaError::Identity)?
            .done(operation, output, count);
        if result.is_err_and(|error| error != MediaError::Retired) {
            self.policy.ready = false;
            self.retire_faulted_output();
        }
        result
    }
    pub(crate) fn progress(&mut self) -> Result<Progress, MediaError> {
        let output = self.output.as_mut().ok_or(MediaError::Identity)?;
        let result = output.poll();
        #[cfg(all(test, windows))]
        let result = match file_audio::device() {
            Some(device) => result.and_then(|_| device.drain(output)),
            None => result,
        };
        if result.is_err() {
            self.policy.ready = false;
            self.retire_faulted_output();
        }
        result
    }
    /// Release a normally drained output so the next response can use the same
    /// healthy device owner. A completed cursor is established by `progress`.
    pub(crate) fn finish_output(
        &mut self,
        operation: &str,
        output: &str,
    ) -> Result<(), MediaError> {
        let session = self.output.as_ref().ok_or(MediaError::Identity)?;
        let queue = session.queue.lock();
        queue.policy.check_identity(operation, output)?;
        drop(queue);
        self.progress()?.require_complete()?;
        let mut session = self.output.take().ok_or(MediaError::Identity)?;
        let cleanup_succeeded = session.stop_stream().is_none() && !session.cleanup_fault;
        let result = self.policy.complete_output(output, cleanup_succeeded);
        if result.is_err() {
            self.output = Some(session);
        }
        result
    }
    pub(crate) fn interrupt(&mut self, operation: &str, output: &str) -> Result<u64, MediaError> {
        self.policy.check_output(output)?;
        self.policy.check_retirement(output)?;
        {
            let session = self.output.as_ref().ok_or(MediaError::Identity)?;
            let queue = session.queue.lock();
            queue.policy.check_identity(operation, output)?;
        }
        let mut session = self.output.take().ok_or(MediaError::Identity)?;
        let faulted_before_stop = session.faulted.load(Ordering::Acquire);
        let actual = session.queue.lock().policy.output.clone();
        let result = session.interrupt(operation, output);
        self.policy.retire_output(&actual);
        // A Windows timing fault racing admitted capture invalidates the cursor.
        // Preserve that capture only after successful output cleanup.
        let timing_during_capture = cfg!(windows)
            && self.is_capturing()
            && result.is_ok()
            && !session.cleanup_fault
            && session.faulted.load(Ordering::Acquire)
            && callback_error(&session.fault_code) == MediaError::Timing;
        if !timing_during_capture
            && (faulted_before_stop || session.faulted.load(Ordering::Acquire) || result.is_err())
        {
            self.policy.ready = false;
        }
        if session.cleanup_fault {
            self.output = Some(session);
        }
        if timing_during_capture {
            Err(MediaError::Timing)
        } else {
            result
        }
    }
    fn retire_faulted_output(&mut self) {
        if let Some(mut session) = self.output.take() {
            let faulted_before_stop = session.faulted.load(Ordering::Acquire);
            let cleanup_error = session.stop_stream();
            self.policy
                .retire_output(&session.queue.lock().policy.output);
            if faulted_before_stop
                || session.faulted.load(Ordering::Acquire)
                || cleanup_error.is_some()
            {
                self.policy.ready = false;
            }
            if session.cleanup_fault {
                self.output = Some(session);
            }
        }
    }
    pub(crate) fn end(&mut self) {
        #[cfg(any(windows, target_os = "macos"))]
        {
            self.retire_effects();
        }
        self.policy.ready = self.is_ready();
        if let Some(mut capture) = self.input.take() {
            if capture.abort() {
                self.policy.ready = false;
            }
            self.physical_cleanup_failed |= capture.cleanup_fault;
            self.policy.retire_capture(&capture.policy.utterance);
        }
        self.retire_faulted_output();
        self.policy.ended = true;
    }

    pub(crate) fn cleanup_confirmed(&self) -> bool {
        #[cfg(any(windows, target_os = "macos"))]
        if self.effects.is_some() {
            return false;
        }
        self.input.is_none() && self.output.is_none() && !self.physical_cleanup_failed
    }
}

impl Drop for DeviceMedia {
    fn drop(&mut self) {
        self.end();
    }
}

#[cfg(target_os = "macos")]
mod timing;
#[cfg(not(target_os = "macos"))]
mod timing {
    use super::MediaError;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
    static INPUT_REVISION: AtomicU64 = AtomicU64::new(0);
    static OUTPUT_REVISION: AtomicU64 = AtomicU64::new(0);
    static TEST_DEFAULT_OUTPUT: AtomicU32 = AtomicU32::new(1);
    pub(super) fn output_revision() -> u64 {
        OUTPUT_REVISION.load(Ordering::Acquire)
    }
    pub(super) struct OutputWatch {
        revision: u64,
        default_id: u32,
        remove_failed: AtomicBool,
        trip_check: AtomicUsize,
        #[cfg(windows)]
        selected: Option<(String, u32)>,
    }
    impl OutputWatch {
        #[cfg(windows)]
        pub(super) fn selected(id: &str, rate: u32) -> Self {
            Self {
                revision: output_revision(),
                default_id: 0,
                remove_failed: AtomicBool::new(false),
                trip_check: AtomicUsize::new(0),
                selected: Some((id.into(), rate)),
            }
        }
        #[cfg(test)]
        pub(super) fn fixture() -> Self {
            Self {
                revision: output_revision(),
                default_id: TEST_DEFAULT_OUTPUT.load(Ordering::Acquire),
                remove_failed: AtomicBool::new(false),
                trip_check: AtomicUsize::new(0),
                #[cfg(windows)]
                selected: None,
            }
        }
        pub(super) fn revision(&self) -> u64 {
            self.revision
        }
        pub(super) fn check(&self) -> Result<(), MediaError> {
            #[cfg(windows)]
            if let Some((id, rate)) = &self.selected {
                use cpal::traits::DeviceTrait;
                let config = super::find_device(id, false)?
                    .default_output_config()
                    .map_err(|_| MediaError::Device)?;
                return (config.sample_rate() == *rate
                    && config.sample_format() == cpal::SampleFormat::F32)
                    .then_some(())
                    .ok_or(MediaError::Device);
            }
            if self
                .trip_check
                .try_update(Ordering::AcqRel, Ordering::Acquire, |left| {
                    left.checked_sub(1)
                })
                .is_ok_and(|left| left == 1)
            {
                OUTPUT_REVISION.fetch_add(1, Ordering::AcqRel);
            }
            (self.revision != u64::MAX
                && self.revision == output_revision()
                && self.default_id == TEST_DEFAULT_OUTPUT.load(Ordering::Acquire))
            .then_some(())
            .ok_or(MediaError::Device)
        }
        pub(super) fn finish(&self) -> Result<(), MediaError> {
            if self.remove_failed.load(Ordering::Acquire) {
                Err(MediaError::Device)
            } else {
                Ok(())
            }
        }
        #[cfg(test)]
        pub(super) fn test_fail_remove(&self) {
            self.remove_failed.store(true, Ordering::Release);
        }
        #[cfg(test)]
        pub(super) fn test_change_on_check(&self, ordinal: usize) {
            self.trip_check.store(ordinal, Ordering::Release);
        }
    }
    pub(super) fn input_revision() -> u64 {
        INPUT_REVISION.load(Ordering::Acquire)
    }
    #[cfg(test)]
    pub(super) fn test_input_change() {
        INPUT_REVISION.fetch_add(1, Ordering::AcqRel);
    }
    #[cfg(test)]
    pub(super) fn test_output_change() {
        OUTPUT_REVISION.fetch_add(1, Ordering::AcqRel);
    }
    #[cfg(test)]
    pub(super) fn test_default_output(id: u32) {
        TEST_DEFAULT_OUTPUT.store(id, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const OP: &str = "0123456789abcdef0123456789abcdef";

    #[cfg(windows)]
    fn delivered_windows_output() -> PlaybackSession {
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        deliver_windows_output(&mut session);
        session
    }

    #[cfg(windows)]
    fn deliver_windows_output(session: &mut PlaybackSession) {
        session.queue(OP, "1", 0, &[500; 480]).unwrap();
        session.done(OP, "1", 480).unwrap();
        session.callback().render(&mut [0.0; 960], 1, 1_020_000_000);
    }

    #[cfg(windows)]
    #[test]
    fn windows_handoff_clock_skips_silence_and_keeps_first_non_silent_callback() {
        let _guard = TEST_MEDIA_LOCK.lock();
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        session.queue(OP, "1", 0, &[0; 480]).unwrap();
        session.queue(OP, "1", 480, &[500; 480]).unwrap();
        session.queue(OP, "1", 960, &[500; 480]).unwrap();
        session.done(OP, "1", 1440).unwrap();
        let mut render = windows_output_driver(&session);
        let clock = &session.callback_rings.first_non_silent_handoff;
        render(480, 1_000_000_000);
        assert!(clock.get().is_none());
        render(960, 1_010_000_000);
        let first = *clock.get().expect("first non-silent callback");
        render(960, 1_030_000_000);
        assert_eq!(clock.get(), Some(&first));
    }

    #[cfg(windows)]
    #[test]
    fn windows_estimated_playback_waits_for_the_last_delivered_frame() {
        let _guard = TEST_MEDIA_LOCK.lock();
        let session = delivered_windows_output();
        for now in [0, 1_019_999_999, 1_039_999_999, 1_040_000_000] {
            assert_eq!(
                session.poll_estimated(now),
                Ok(Progress {
                    cursor: 0,
                    complete: false
                })
            );
        }
        assert_eq!(
            session.poll_estimated(1_040_000_001),
            Ok(Progress {
                cursor: 480,
                complete: true
            })
        );
    }

    #[cfg(windows)]
    fn windows_output_driver(session: &PlaybackSession) -> impl FnMut(usize, u64) {
        let callback = session.callback();
        let clock = AtomicU64::new(0);
        let mut next_buffer_ns = 0;
        move |frames, observed_ns| {
            let observed = cpal::StreamInstant::new(0, 0)
                .add(Duration::from_nanos(observed_ns))
                .unwrap();
            let duration = Duration::from_nanos(frames as u64 * 1_000_000_000 / 48_000);
            callback.render_windows(
                &mut vec![0.0; frames * 2],
                2,
                cpal::OutputStreamTimestamp {
                    callback: observed,
                    playback: observed.add(duration).unwrap(),
                },
                &clock,
                &mut next_buffer_ns,
            );
        }
    }

    #[cfg(windows)]
    fn windows_shrinking_buffers() -> PlaybackSession {
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        for i in 0..4 {
            session.queue(OP, "1", i * 480, &[500; 480]).unwrap();
        }
        session.done(OP, "1", 1920).unwrap();
        let mut render = windows_output_driver(&session);
        // Captured WASAPI pair. The callback clock advanced 9.0142 ms while
        // the writable buffer duration fell from 20 ms to 10 ms.
        render(960, 1_000_000_000);
        render(480, 1_009_014_200);
        session
    }

    #[cfg(windows)]
    #[test]
    fn windows_smaller_buffer_can_move_the_playback_estimate_back() {
        let _guard = TEST_MEDIA_LOCK.lock();
        let session = windows_shrinking_buffers();
        for now in [1_009_014_200, 1_029_014_201, 1_040_000_000] {
            assert_eq!(
                session.poll_estimated(now),
                Ok(Progress {
                    cursor: 0,
                    complete: false
                })
            );
        }
        assert_eq!(session.poll_estimated(1_040_000_001).unwrap().cursor, 480);
        assert_eq!(session.poll_estimated(1_050_000_001).unwrap().cursor, 720);
        session
            .callback()
            .render(&mut [0.0; 4800], 2, 1_060_000_000);
        assert_eq!(session.poll_estimated(1_110_000_000).unwrap().cursor, 720);
        assert_eq!(
            session.poll_estimated(1_110_000_001),
            Ok(Progress {
                cursor: 1920,
                complete: true
            })
        );
    }

    #[cfg(windows)]
    fn windows_partial_buffers(silent: bool) -> PlaybackSession {
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        // Drain the startup reserve with zero or one wire sample left.
        session.queue(OP, "1", 0, &[500; 480]).unwrap();
        session.queue(OP, "1", 480, &[500; 480]).unwrap();
        if !silent {
            session.queue(OP, "1", 960, &[500]).unwrap();
        }
        let mut render = windows_output_driver(&session);
        render(960, 920_000_000);
        render(480, 960_000_000);
        render(480, 989_496_600);

        // The 960-frame buffer may be entirely silent before the final sample.
        render(960, 1_000_000_000);
        let start = if silent { 960 } else { 961 };
        session.queue(OP, "1", start, &[500]).unwrap();
        session.done(OP, "1", start + 1).unwrap();
        render(480, 1_009_593_300);
        render(480, 1_020_133_700);
        session
    }

    #[cfg(windows)]
    #[test]
    fn windows_partial_buffers_keep_padding_out_of_the_played_prefix() {
        let _guard = TEST_MEDIA_LOCK.lock();
        let session = windows_partial_buffers(false);
        assert_eq!(
            session.poll_estimated(1_020_133_700),
            Ok(Progress {
                cursor: 961,
                complete: false
            })
        );
        // The second buffer starts after the first buffer's padding. Its
        // own trailing silence does not count toward its last valid frame.
        assert_eq!(session.poll_estimated(1_040_041_667).unwrap().cursor, 961);
        assert_eq!(
            session.poll_estimated(1_040_041_668),
            Ok(Progress {
                cursor: 962,
                complete: true
            })
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_earlier_estimate_cannot_skip_pending_audio_on_interrupt() {
        let _guard = TEST_MEDIA_LOCK.lock();
        let mut session = windows_shrinking_buffers();
        assert_eq!(session.poll_estimated(1_030_000_000).unwrap().cursor, 0);
        assert_eq!(session.interrupt(OP, "1"), Ok(0));
        let mut silent = windows_partial_buffers(true);
        let pending = silent.poll_estimated(1_020_133_700).unwrap();
        assert!(!pending.complete);
        assert_eq!(pending.cursor, 960);
        assert_eq!(silent.interrupt(OP, "1"), Ok(960));
        let mut partial = windows_partial_buffers(false);
        assert_eq!(partial.poll_estimated(1_020_133_700).unwrap().cursor, 961);
        assert_eq!(partial.interrupt(OP, "1"), Ok(961));
    }

    #[cfg(windows)]
    #[test]
    fn windows_rejects_stale_callback_clock_even_with_later_playback_estimates() {
        let _guard = TEST_MEDIA_LOCK.lock();
        for nanos in [19_000_000, 20_000_000] {
            let session = delivered_windows_output();
            let clock = AtomicU64::new(1_020_000_000);
            let mut buffer = [1.0; 960];
            session.callback().render_windows(
                &mut buffer,
                2,
                cpal::OutputStreamTimestamp {
                    callback: cpal::StreamInstant::new(1, nanos),
                    playback: cpal::StreamInstant::new(1, 50_000_000),
                },
                &clock,
                &mut 0,
            );
            assert!(buffer.iter().all(|&x| x == 0.0));
            assert_eq!(clock.load(Ordering::Acquire), 1_020_000_000);
            assert_eq!(
                session.poll_estimated(1_060_000_000),
                Err(MediaError::Timing)
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_playback_without_a_callback_expires() {
        let _guard = TEST_MEDIA_LOCK.lock();
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        let start = Instant::now();
        assert_eq!(session.poll_windows_output(0, start).unwrap().cursor, 0);
        let start = start + Duration::from_secs(5);
        session.queue(OP, "1", 0, &[500; 480]).unwrap();
        assert_eq!(session.poll_windows_output(0, start).unwrap().cursor, 0);
        assert_eq!(
            session
                .poll_windows_output(0, start + Duration::from_millis(1999))
                .unwrap()
                .cursor,
            0
        );
        assert_eq!(
            session.poll_windows_output(0, start + Duration::from_secs(2)),
            Err(MediaError::NoProgress)
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_playback_with_a_frozen_callback_clock_expires() {
        let _guard = TEST_MEDIA_LOCK.lock();
        let mut session = delivered_windows_output();
        let start = Instant::now();
        let callback_now = 1_019_999_999;
        assert_eq!(
            session
                .poll_windows_output(callback_now, start)
                .unwrap()
                .cursor,
            0
        );
        assert_eq!(
            session.poll_windows_output(callback_now, start + Duration::from_secs(2)),
            Err(MediaError::NoProgress)
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_playback_stall_timeout_uses_only_monotonic_elapsed_time() {
        let _guard = TEST_MEDIA_LOCK.lock();
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        session.queue(OP, "1", 0, &[500; 480]).unwrap();
        let start = Instant::now();
        assert_eq!(
            session
                .poll_windows_output(1_000_000_000, start)
                .unwrap()
                .cursor,
            0
        );
        assert_eq!(
            session
                .poll_windows_output(5_000_000_000, start + Duration::from_secs(1))
                .unwrap()
                .cursor,
            0
        );
        assert_eq!(
            session.poll_windows_output(5_000_000_000, start + Duration::from_secs(2)),
            Err(MediaError::NoProgress)
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_playback_watchdog_does_not_qualify_completion() {
        let _guard = TEST_MEDIA_LOCK.lock();
        let mut session = delivered_windows_output();
        let start = Instant::now();
        assert_eq!(
            session.poll_windows_output(1_040_000_000, start),
            Ok(Progress {
                cursor: 0,
                complete: false
            })
        );
        assert_eq!(
            session.poll_windows_output(1_040_000_001, start + Duration::from_secs(1)),
            Ok(Progress {
                cursor: 480,
                complete: true
            })
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_estimated_playback_ignores_retired_and_replaced_routes() {
        let _guard = TEST_MEDIA_LOCK.lock();
        let mut retired = delivered_windows_output();
        let stale = retired.callback();
        assert!(retired.stop_stream().is_none());
        let mut audio = [1.0; 960];
        stale.render(&mut audio, 1, 1_050_000_000);
        assert!(audio.iter().all(|&sample| sample == 0.0));
        assert_eq!(
            retired.poll_estimated(1_060_000_000),
            Err(MediaError::Retired)
        );
        assert_eq!(retired.queue.lock().policy.rendered, 0);

        let replaced = delivered_windows_output();
        replaced.route.test_change_on_check(2);
        assert_eq!(
            replaced.poll_estimated(1_060_000_000),
            Err(MediaError::Device)
        );
        assert_eq!(replaced.queue.lock().policy.rendered, 0);
    }

    #[cfg(windows)]
    #[test]
    fn windows_interrupt_rejects_a_cursor_invalidated_after_capture_admission() {
        let _guard = TEST_MEDIA_LOCK.lock();
        let mut media = DeviceMedia::test_ready();
        media.begin_output_test(OP, "1", 48_000).unwrap();
        let playback = media.output.as_mut().unwrap();
        deliver_windows_output(playback);
        assert_eq!(playback.poll_estimated(1_040_000_001).unwrap().cursor, 480);
        media.admit_test(OP, "1", 24_000, 1).unwrap();
        media.test_invalidate_output_timing();
        assert_eq!(media.interrupt(OP, "1"), Err(MediaError::Timing));
        assert!(media.output.is_none());
        assert!(media.is_ready() && media.is_capturing());
    }
    const NEXT_OP: &str = "fedcba9876543210fedcba9876543210";

    #[test]
    fn phase_records_separate_operation_results_from_cleanup_outcomes() {
        // This recorder exists only for this proof; production uses the initialized logger.
        struct Records(Mutex<Option<Vec<String>>>);
        impl log::Log for Records {
            fn enabled(&self, _: &log::Metadata<'_>) -> bool {
                true
            }
            fn log(&self, record: &log::Record<'_>) {
                if record.module_path() == Some(module_path!().trim_end_matches("::tests")) {
                    if let Some(records) = self.0.lock().as_mut() {
                        records.push(record.args().to_string());
                    }
                }
            }
            fn flush(&self) {}
        }
        static RECORDS: Records = Records(Mutex::new(None));
        let _media_guard = TEST_MEDIA_LOCK.lock();
        log::set_logger(&RECORDS).unwrap();
        log::set_max_level(log::LevelFilter::Info);
        *RECORDS.0.lock() = Some(Vec::new());

        let mut capture = CaptureSession::test_admitted(OP, "1", 24_000, 1).unwrap();
        capture.callback().on_samples(&[f32::NAN]);
        assert_eq!(capture.release(OP, "1").err(), Some(MediaError::Loss));
        drop(capture);

        let mut playback = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        playback.route.test_fail_remove();
        // Original precedence returns Device, even though the operation observed Timing.
        assert_eq!(playback.stop_fault(MediaError::Timing), MediaError::Device);
        assert!(playback.cleanup_fault);
        assert_eq!(playback.queue.lock().policy.fault, Some(MediaError::Device));
        drop(playback);

        let mut healthy = PlaybackSession::test_started(OP, "2", 48_000).unwrap();
        timing::test_output_change();
        // Bad route health remains distinct from successful listener removal.
        assert_eq!(healthy.stop_stream(), Some(MediaError::Device));
        assert!(!healthy.cleanup_fault);
        drop(healthy);
        let records = RECORDS.0.lock().take().unwrap();
        assert!(records.iter().any(|record| record
            == "native media phase=capture_worker_result category=Loss outcome=failed"));
        assert!(records.iter().any(|record| record
            == "native media phase=capture_release_join category=none outcome=complete"));
        let operation = records
            .iter()
            .position(|record| {
                record
                    == "native media phase=playback_control_result category=Timing outcome=failed"
            })
            .unwrap();
        let cleanup = records
            .iter()
            .position(|record| {
                record ==
            "native media phase=playback_teardown_listener_remove category=device outcome=failed"
            })
            .unwrap();
        assert!(operation < cleanup);
        assert!(records.iter().any(|record| {
            record ==
            "native media phase=playback_teardown_listener_remove category=device outcome=complete"
        }));
        assert!(records
            .iter()
            .all(|record| !record.contains(OP) && !record.contains("fixture")));
    }

    #[test]
    fn changed_output_route_rejects_original_device_progress_and_readiness() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut media = DeviceMedia::test_ready();
        media.begin_output_test(OP, "1", 48_000).unwrap();
        let session = media.output.as_mut().unwrap();
        session.queue(OP, "1", 0, &[1; 480]).unwrap();
        session.done(OP, "1", 480).unwrap();
        session
            .callback_for_test()
            .render(&mut [0.0; 960], 1, 1_000_000_000);
        session
            .monitor_step(1_100_000_000, 2.0, Accounting::fixture(1))
            .unwrap();
        assert_eq!(session.poll().unwrap().cursor, 480);
        timing::test_output_change();
        assert!(!media.is_ready());
        assert_eq!(media.progress(), Err(MediaError::Device));
        assert_eq!(
            media.begin_output_test(OP, "2", 48_000),
            Err(MediaError::Device)
        );
    }

    #[test]
    fn changed_default_identity_is_rejected_before_notification_arrives() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut media = DeviceMedia::test_ready();
        media.begin_output_test(OP, "1", 48_000).unwrap();
        timing::test_default_output(2);
        let result = media.progress();
        timing::test_default_output(1);
        assert_eq!(result, Err(MediaError::Device));
        assert!(!media.is_ready());
    }

    #[test]
    fn listener_removal_failure_is_visible_on_interrupt_and_revokes_successor() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut media = DeviceMedia::test_ready();
        media.begin_output_test(OP, "1", 48_000).unwrap();
        media.output.as_ref().unwrap().route.test_fail_remove();
        assert_eq!(media.interrupt(OP, "1"), Err(MediaError::Device));
        assert!(media.output.is_some(), "failed cleanup retains its owner");
        assert!(!media.is_ready());
        assert_eq!(
            media.begin_output_test(OP, "2", 48_000),
            Err(MediaError::Device)
        );
    }

    #[test]
    fn route_change_during_accounting_rolls_back_provisional_cursor() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        session.queue(OP, "1", 0, &[1; 480]).unwrap();
        session.done(OP, "1", 480).unwrap();
        session
            .callback_for_test()
            .render(&mut [0.0; 960], 1, 1_000_000_000);
        session.route.test_change_on_check(3);
        assert_eq!(
            session.monitor_step(1_100_000_000, 2.0, Accounting::fixture(1)),
            Err(MediaError::Device)
        );
        assert_eq!(session.queue.lock().policy.rendered, 0);
        assert_eq!(session.poll(), Err(MediaError::Device));
    }

    #[test]
    fn route_away_and_back_cannot_restore_readiness() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut media = DeviceMedia::test_ready();
        media.begin_output_test(OP, "1", 48_000).unwrap();
        timing::test_default_output(2);
        timing::test_output_change();
        timing::test_default_output(1);
        timing::test_output_change();
        assert!(!media.is_ready());
        assert_eq!(media.progress(), Err(MediaError::Device));
    }

    #[test]
    fn callback_silences_on_route_notification_without_native_query() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        session.queue(OP, "1", 0, &[1; 480]).unwrap();
        let callback = session.callback_for_test();
        timing::test_output_change();
        let mut buffer = [1.0; 960];
        callback.render(&mut buffer, 1, 1_000_000_000);
        assert!(buffer.iter().all(|sample| *sample == 0.0));
        assert_eq!(session.poll(), Err(MediaError::Device));
    }

    #[test]
    fn unknown_default_route_revokes_readiness() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut media = DeviceMedia::test_ready();
        media.begin_output_test(OP, "1", 48_000).unwrap();
        timing::test_default_output(0);
        let result = media.progress();
        timing::test_default_output(1);
        assert_eq!(result, Err(MediaError::Device));
        assert!(!media.is_ready());
    }

    #[test]
    fn failed_end_cleanup_revokes_readiness_and_retains_owner() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut media = DeviceMedia::test_ready();
        media.begin_output_test(OP, "1", 48_000).unwrap();
        media.output.as_ref().unwrap().route.test_fail_remove();
        media.end();
        assert!(!media.is_ready());
        assert!(media.output.is_some());
    }

    #[test]
    fn capture_finalizes_two_frames_and_a_tail() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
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
    fn startup_sample_history_waits_for_observed_delivery() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        session
            .monitor_step(
                1_276_090_009_437_416,
                61_252_320_452.0,
                Accounting::fixture(1),
            )
            .unwrap();
        assert_eq!(session.queue.lock().last_device_sample, None);
        session.queue(OP, "1", 0, &[1; 480]).unwrap();
        session.done(OP, "1", 480).unwrap();
        session
            .callback_for_test()
            .render(&mut [0.0; 960], 1, 1_276_090_050_000_000);
        session
            .monitor_step(
                1_276_090_061_054_541,
                3_556_180_023.0,
                Accounting::fixture(1),
            )
            .unwrap();
        assert_eq!(
            session.queue.lock().last_device_sample,
            Some(3_556_180_023.0)
        );
        assert_eq!(
            session.poll().unwrap(),
            Progress {
                cursor: 0,
                complete: false
            }
        );
        assert_eq!(
            session.monitor_step(
                1_276_090_061_054_542,
                3_556_180_022.0,
                Accounting::fixture(1)
            ),
            Err(MediaError::Timing)
        );
    }

    #[test]
    fn delivery_during_clock_query_cannot_anchor_that_reading() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        session.queue(OP, "1", 0, &[1; 480]).unwrap();
        session.done(OP, "1", 480).unwrap();
        let callback = session.callback_for_test();
        PlaybackSession::step(
            &session.queue,
            &session.deliveries,
            &session.metadata_slots,
            &session.latest,
            (&session.faulted, &session.fault_code),
            &session.route,
            || {
                let reading = ClockReading {
                    now: 1_100_000_000,
                    sample: 100.0,
                    accounting: Accounting::fixture(1),
                };
                callback.render(&mut [0.0; 960], 1, 1_000_000_000);
                Ok(reading)
            },
        )
        .unwrap();
        assert_eq!(session.queue.lock().last_device_sample, None);
        assert_eq!(session.queue.lock().ranges.len(), 1);
        assert_eq!(session.metadata_slots.load(Ordering::Acquire), 1);
        assert_eq!(
            session.poll().unwrap(),
            Progress {
                cursor: 0,
                complete: false
            }
        );
        session
            .monitor_step(1_100_000_001, 99.0, Accounting::fixture(1))
            .unwrap();
        assert_eq!(
            session.poll().unwrap(),
            Progress {
                cursor: 480,
                complete: true
            }
        );
        assert_eq!(session.metadata_slots.load(Ordering::Acquire), 0);
    }

    #[test]
    fn unanchored_nonempty_output_still_times_out_without_delivery() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        session.queue(OP, "1", 0, &[1; 480]).unwrap();
        session.done(OP, "1", 480).unwrap();
        for tick in 0..20 {
            session
                .monitor_step(
                    tick * 100_000_000,
                    100.0 - tick as f64,
                    Accounting::fixture(1),
                )
                .unwrap();
            assert_eq!(
                session.poll().unwrap(),
                Progress {
                    cursor: 0,
                    complete: false
                }
            );
            assert_eq!(session.queue.lock().last_device_sample, None);
        }
        assert_eq!(
            session.monitor_step(2_000_000_000, 0.0, Accounting::fixture(1)),
            Err(MediaError::NoProgress)
        );
        assert_eq!(session.poll(), Err(MediaError::NoProgress));
    }

    #[test]
    fn startup_clock_validation_preserves_host_accounting_and_sample_guards() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        for invalid in [f64::NAN, f64::INFINITY, -1.0] {
            let session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
            assert_eq!(
                session.monitor_step(10, invalid, Accounting::fixture(1)),
                Err(MediaError::Timing)
            );
            assert_eq!(session.queue.lock().last_device_sample, None);
        }
        let session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        session
            .monitor_step(10, 100.0, Accounting::fixture(1))
            .unwrap();
        assert_eq!(
            session.monitor_step(9, 100.0, Accounting::fixture(1)),
            Err(MediaError::Timing)
        );
        let session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        session
            .monitor_step(10, 100.0, Accounting::fixture(1))
            .unwrap();
        let mut changed = Accounting::fixture(1);
        changed.stream_ids = vec![2];
        assert_eq!(
            session.monitor_step(11, 100.0, changed),
            Err(MediaError::Timing)
        );
    }

    #[test]
    fn first_eligible_reading_rejects_regressing_callback_metadata() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        session
            .monitor_step(10, 100.0, Accounting::fixture(1))
            .unwrap();
        session.queue(OP, "1", 0, &[1; 2]).unwrap();
        session.done(OP, "1", 2).unwrap();
        let callback = session.callback_for_test();
        callback.render(&mut [0.0; 2], 1, 10);
        callback.render(&mut [0.0; 2], 1, 9);
        assert_eq!(
            session.monitor_step(11, 99.0, Accounting::fixture(1)),
            Err(MediaError::Timing)
        );
        assert_eq!(session.queue.lock().last_device_sample, None);
        assert_eq!(session.queue.lock().policy.rendered, 0);
    }

    #[test]
    fn empty_output_can_complete_without_a_sample_anchor() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        session.done(OP, "1", 0).unwrap();
        session
            .monitor_step(10, 100.0, Accounting::fixture(1))
            .unwrap();
        assert_eq!(
            session.poll().unwrap(),
            Progress {
                cursor: 0,
                complete: true
            }
        );
        assert_eq!(session.queue.lock().last_device_sample, None);
    }

    #[test]
    fn submitted_playback_waits_for_measured_deadline() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut playback = PlaybackQueue::new(OP, "1", 48_000).unwrap();
        playback.queue(OP, "1", 0, &vec![100; 480]).unwrap();
        playback.done(OP, "1", 480).unwrap();
        let mut buffer = vec![0.0; 960];
        let accounting = Accounting::fixture(1);
        playback
            .render_for_test(&mut buffer, 1, 1_000_000_000, &accounting)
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
        let _media_guard = TEST_MEDIA_LOCK.lock();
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
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut capture = CaptureConversion::new(24_000, 2).unwrap();
        assert_eq!(capture.push_interleaved(&[0.0]), Err(MediaError::Loss));
        let mut capture = CaptureConversion::new(24_000, 1).unwrap();
        capture.push_interleaved(&vec![0.0; 480_000]).unwrap();
        assert_eq!(capture.push_interleaved(&[0.0]), Err(MediaError::Overflow));
    }

    #[test]
    fn playback_rejects_gap_final_mismatch_and_retired_identity() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut playback = PlaybackQueue::new(OP, "1", 48_000).unwrap();
        playback.queue(OP, "1", 0, &[42; 7]).unwrap();
        assert_eq!(playback.done(OP, "1", 8), Err(MediaError::Sequence));
        let mut playback = PlaybackQueue::new(OP, "1", 48_000).unwrap();
        assert_eq!(playback.queue(OP, "1", 1, &[42]), Err(MediaError::Sequence));
        let mut playback = PlaybackQueue::new(OP, "1", 48_000).unwrap();
        assert_eq!(playback.retire(OP, "1"), Ok(0));
        assert_eq!(playback.queue(OP, "1", 0, &[1]), Err(MediaError::Retired));
        assert_eq!(playback.done(OP, "1", 0), Err(MediaError::Retired));
    }

    #[test]
    fn playback_faults_on_changed_or_regressing_timing() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut playback = PlaybackQueue::new(OP, "1", 48_000).unwrap();
        let accounting = Accounting::fixture(1);
        playback.poll(10, &accounting).unwrap();
        assert_eq!(playback.poll(9, &accounting), Err(MediaError::Timing));
        let mut playback = PlaybackQueue::new(OP, "1", 48_000).unwrap();
        playback.poll(10, &accounting).unwrap();
        assert_eq!(
            playback.poll(11, &Accounting::fixture(2)),
            Err(MediaError::Timing)
        );
        let mut playback = PlaybackQueue::new(OP, "1", 48_000).unwrap();
        playback.queue(OP, "1", 0, &[1]).unwrap();
        playback
            .render_for_test(&mut [0.0; 2], 1, 10, &accounting)
            .unwrap();
        playback.poll_checked(10, 100.0, &accounting).unwrap();
        assert_eq!(
            playback.poll_checked(11, 99.0, &accounting),
            Err(MediaError::Timing)
        );
        let mut playback = PlaybackQueue::new(OP, "1", 48_000).unwrap();
        playback.poll_checked(10, 100.0, &accounting).unwrap();
        let mut changed_stream = accounting.clone();
        changed_stream.stream_ids = vec![2];
        assert_eq!(
            playback.poll_checked(11, 101.0, &changed_stream),
            Err(MediaError::Timing)
        );
        let mut playback = PlaybackQueue::new(OP, "1", 48_000).unwrap();
        playback.queue(OP, "1", 0, &[1; 2]).unwrap();
        playback
            .render_for_test(&mut [0.0; 2], 1, 10, &accounting)
            .unwrap();
        assert_eq!(
            playback.render_for_test(&mut [0.0; 2], 1, 9, &accounting),
            Err(MediaError::Timing)
        );
    }

    #[test]
    fn retired_launch_blocks_capture_callback_samples() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let active = Arc::new(AtomicBool::new(true));
        let (mut capture, callback) =
            CaptureSession::spawn(OP, "1", 24_000, 1, false, Some(active.clone())).unwrap();
        callback.on_samples(&[0.1; 400]);
        active.store(false, Ordering::Release);
        callback.on_samples(&[0.2; 400]);
        assert_eq!(capture.release(OP, "1").unwrap().final_samples, 400);
    }

    #[test]
    fn prepared_capture_ignores_samples_until_admitted() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let (mut capture, callback) =
            CaptureSession::spawn(OP, "1", 24_000, 1, true, None).unwrap();
        callback.on_samples(&[0.1; 100]);
        callback.on_samples(&[0.1; RAW_CALLBACK_CAP + 1]);
        capture.admitted.store(true, Ordering::Release);
        callback.on_samples(&[0.1; 400]);
        assert_eq!(capture.release(OP, "1").unwrap().final_samples, 400);
    }

    #[test]
    fn admitted_callback_worker_drains_and_loss_aborts_release() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut capture = CaptureSession::test_admitted(OP, "1", 24_000, 1).unwrap();
        capture.callback().on_samples(&vec![0.1; 967]);
        let final_audio = capture.release(OP, "1").unwrap();
        assert_eq!(final_audio.final_samples, 967);
        let mut capture = CaptureSession::test_admitted(OP, "1", 24_000, 1).unwrap();
        capture.callback().on_samples(&vec![0.1; 9000]);
        assert_eq!(capture.release(OP, "1").err(), Some(MediaError::Loss));
    }

    #[test]
    fn raw_packet_queue_reports_loss_when_worker_is_held() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let (observed_tx, observed_rx) = std::sync::mpsc::sync_channel(1);
        let (resume_tx, resume_rx) = std::sync::mpsc::sync_channel(1);
        *TEST_CAPTURE_EMPTY_HOOK.lock() = Some(CaptureEmptyHook {
            observed: observed_tx,
            resume: resume_rx,
        });
        let mut capture = CaptureSession::test_admitted(OP, "1", 24_000, 1).unwrap();
        observed_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let callback = capture.callback();
        for packet in 0..RAW_QUEUE_CHUNKS {
            callback.on_samples(&[0.125; 211]);
            assert!(
                !capture.failed.load(Ordering::Acquire),
                "early packet {packet}"
            );
        }
        assert!(capture.frames.lock().is_empty());
        callback.on_samples(&[0.125; 211]);
        let failed = capture.failed.load(Ordering::Acquire);
        let result = capture.drain(OP, "1");
        resume_tx.send(()).unwrap();
        let release = capture.release(OP, "1");
        assert!(
            failed,
            "seventeenth valid callback must exceed held raw queue"
        );
        assert_eq!(result.err(), Some(MediaError::Loss));
        assert_eq!(release.err(), Some(MediaError::Loss));
    }

    fn arm_capture_empty_hook() -> (
        std::sync::mpsc::Receiver<()>,
        std::sync::mpsc::SyncSender<()>,
    ) {
        let (observed, empty) = std::sync::mpsc::sync_channel(1);
        let (resume, released) = std::sync::mpsc::sync_channel(1);
        *TEST_CAPTURE_EMPTY_HOOK.lock() = Some(CaptureEmptyHook {
            observed,
            resume: released,
        });
        (empty, resume)
    }

    fn wait_for_capture_empty(empty: std::sync::mpsc::Receiver<()>) {
        if let Err(error) = empty.recv_timeout(std::time::Duration::from_secs(2)) {
            TEST_CAPTURE_EMPTY_HOOK.lock().take();
            panic!("capture worker did not acknowledge empty queue: {error}");
        }
    }

    #[test]
    fn streaming_capture_matches_whole_conversion_across_device_rates() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        for (rate, channels) in [
            (8_000, 1),
            (24_000, 1),
            (44_100, 2),
            (48_000, 2),
            (96_000, 3),
            (384_000, 2),
        ] {
            let samples: Vec<f32> = (0..10003 * channels)
                .map(|index| ((index * 73 % 2001) as f32 - 1000.0) / 1000.0)
                .collect();
            let mut reference = CaptureConversion::new(rate, channels).unwrap();
            reference.push_interleaved(&samples).unwrap();
            let reference = reference.finish().unwrap();
            let (empty, mut resume) = arm_capture_empty_hook();
            let mut capture = CaptureSession::test_admitted(OP, "1", rate, channels).unwrap();
            wait_for_capture_empty(empty);
            let mut streamed = Vec::new();
            for chunk in samples.chunks(211 * channels) {
                // Install next empty-pop acknowledgement while worker is held at
                // the prior empty pop. Publishing and resuming cannot race it.
                let (empty, next_resume) = arm_capture_empty_hook();
                capture.callback().on_samples(chunk);
                resume.send(()).unwrap();
                wait_for_capture_empty(empty);
                assert!(!capture.failed.load(Ordering::Acquire), "rate={rate}");
                streamed.extend(capture.drain(OP, "1").unwrap());
                resume = next_resume;
            }
            assert!(!streamed.is_empty(), "no held frames at rate={rate}");
            resume.send(()).unwrap();
            let final_audio = capture.release(OP, "1").unwrap();
            streamed.extend(final_audio.frames);
            assert_eq!(final_audio.final_samples, reference.final_samples);
            assert_eq!(
                streamed, reference.frames,
                "rate={rate}, channels={channels}"
            );
        }
    }

    #[test]
    fn streaming_handoff_overflow_fails_without_committing_and_successor_is_clean() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let (empty, mut resume) = arm_capture_empty_hook();
        let mut capture = CaptureSession::test_admitted(OP, "1", 24_000, 1).unwrap();
        wait_for_capture_empty(empty);
        for count in 1..=CAPTURE_FRAME_CAP {
            let (empty, next_resume) = arm_capture_empty_hook();
            capture.callback().on_samples(&[0.1; FRAME]);
            resume.send(()).unwrap();
            wait_for_capture_empty(empty);
            assert_eq!(capture.frames.lock().len(), count);
            assert!(!capture.failed.load(Ordering::Acquire), "frame {count}");
            resume = next_resume;
        }
        capture.callback().on_samples(&[0.1; FRAME]);
        assert!(
            !capture.failed.load(Ordering::Acquire),
            "raw packet was admitted"
        );
        resume.send(()).unwrap();
        assert_eq!(capture.release(OP, "1").err(), Some(MediaError::Loss));
        assert_eq!(capture.frames.lock().len(), CAPTURE_FRAME_CAP);
        let mut successor = CaptureSession::test_admitted(OP, "2", 24_000, 1).unwrap();
        assert_eq!(successor.drain(OP, "1").err(), Some(MediaError::Identity));
        successor.callback().on_samples(&[0.25; 7]);
        let audio = successor.release(OP, "2").unwrap();
        assert_eq!(audio.final_samples, 7);
        assert_eq!(audio.frames, vec![vec![8192; 7]]);
    }

    #[test]
    fn release_drains_packet_published_after_worker_observes_empty() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let (observed_tx, observed_rx) = std::sync::mpsc::sync_channel(1);
        let (resume_tx, resume_rx) = std::sync::mpsc::sync_channel(1);
        *TEST_CAPTURE_EMPTY_HOOK.lock() = Some(CaptureEmptyHook {
            observed: observed_tx,
            resume: resume_rx,
        });
        let mut capture = CaptureSession::test_admitted(OP, "1", 24_000, 1).unwrap();
        let observed = observed_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .is_ok();
        capture.callback().on_samples(&[0.2; 7]);
        let closing = Arc::clone(&capture.closing);
        let release = thread::spawn(move || capture.release(OP, "1"));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !closing.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
            thread::yield_now();
        }
        let closed = closing.load(Ordering::Acquire);
        let resumed = resume_tx.send(()).is_ok();
        let audio = release.join().unwrap().unwrap();
        assert!(observed, "worker did not reach the empty-pop barrier");
        assert!(
            closed,
            "release did not close capture before worker resumed"
        );
        assert!(resumed, "worker timed out before the barrier was released");
        assert_eq!(audio.final_samples, 7);
    }

    #[test]
    fn native_selected_input_change_aborts_final_release() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut capture = CaptureSession::test_admitted(OP, "1", 24_000, 1).unwrap();
        capture.callback().on_samples(&[0.1; 7]);
        timing::test_input_change();
        assert_eq!(capture.release(OP, "1").err(), Some(MediaError::Device));
    }

    #[test]
    fn native_input_change_survives_end_cleanup() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut media = DeviceMedia::test_ready();
        media.admit_test(OP, "1", 24_000, 1).unwrap();
        timing::test_input_change();
        media.end();
        assert!(!media.is_ready());
        assert!(media.cleanup_confirmed());
        assert_eq!(media.new_operation(NEXT_OP), Err(MediaError::Device));
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn effects_retirement_reports_physical_cleanup() {
        let _guard = TEST_MEDIA_LOCK.lock();
        let stops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (samples, _) = HeapRb::<f32>::new(8).split();
        let mut media = DeviceMedia::test_ready();
        media.effects = Some(Effects {
            stream: EffectsStream::Test {
                stops: stops.clone(),
                succeeds: false,
                _late_fault: None,
            },
            failed: Arc::new(AtomicUsize::new(0)),
            samples,
            bank: SfxBank::load(&kiki_runtime::audio::resolve_sfx_dir(), 48_000).unwrap(),
        });
        assert!(!media.cleanup_confirmed());
        media.admit_test(OP, "1", 24_000, 1).unwrap();
        media.end();
        assert!(!media.cleanup_confirmed());
        assert!(media.input.is_none());
        assert!(!media.is_ready());
        media.end();
        assert_eq!(stops.load(Ordering::Acquire), 1);
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn effects_retirement_replacement_and_startup() {
        let _guard = TEST_MEDIA_LOCK.lock();
        for succeeds in [true, false] {
            let stops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let (mut samples, _) = HeapRb::<f32>::new(8).split();
            samples.try_push(0.5).unwrap();
            let mut media = DeviceMedia::test_ready();
            media.effects = Some(Effects {
                stream: EffectsStream::Test {
                    stops: stops.clone(),
                    succeeds,
                    _late_fault: None,
                },
                failed: Arc::new(AtomicUsize::new(1)),
                samples,
                bank: SfxBank::load(&kiki_runtime::audio::resolve_sfx_dir(), 48_000).unwrap(),
            });
            assert_eq!(media.prepare_effects(), succeeds);
            assert!(media.effects.is_none());
            assert_eq!(media.prepare_effects(), succeeds);
            media.end();
            assert_eq!(media.cleanup_confirmed(), succeeds);
            drop(media);
            assert_eq!(stops.load(Ordering::Acquire), 1);
            let mut cleanup_failed = false;
            assert!(Effects::finish_start(
                EffectsStream::Test {
                    stops: stops.clone(),
                    succeeds,
                    _late_fault: None,
                },
                false,
                &AtomicUsize::new(0),
                &mut cleanup_failed
            )
            .is_none());
            assert_eq!(cleanup_failed, !succeeds);
            assert_eq!(stops.load(Ordering::Acquire), 2);
        }
        let mut media = DeviceMedia::test_ready();
        media.end();
        assert!(media.cleanup_confirmed());
        let stops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (samples, _) = HeapRb::<f32>::new(8).split();
        media.effects = Some(Effects {
            stream: EffectsStream::Test {
                stops: stops.clone(),
                succeeds: true,
                _late_fault: None,
            },
            failed: Arc::new(AtomicUsize::new(0)),
            samples,
            bank: SfxBank::load(&kiki_runtime::audio::resolve_sfx_dir(), 48_000).unwrap(),
        });
        media.end();
        assert!(media.cleanup_confirmed());
        drop(media);
        assert_eq!(stops.load(Ordering::Acquire), 1);
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn effects_late_stop_callback_blocks_owner() {
        let _guard = TEST_MEDIA_LOCK.lock();
        let stops = Arc::new(AtomicUsize::new(0));
        let failed = Arc::new(AtomicUsize::new(0));
        let (samples, _) = HeapRb::<f32>::new(8).split();
        let mut media = DeviceMedia::test_ready();
        media.effects = Some(Effects {
            stream: EffectsStream::Test {
                stops: stops.clone(),
                succeeds: true,
                _late_fault: Some(TestEffectsDrop(failed.clone())),
            },
            failed,
            samples,
            bank: SfxBank::load(&kiki_runtime::audio::resolve_sfx_dir(), 48_000).unwrap(),
        });
        media.end();
        assert!(!media.cleanup_confirmed());
        assert!(!media.prepare_effects());
        media.end();
        assert_eq!(stops.load(Ordering::Acquire), 1);
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn effects_late_stop_fault_survives_prior_fault_and_startup_rollback() {
        let _guard = TEST_MEDIA_LOCK.lock();
        let stops = Arc::new(AtomicUsize::new(0));
        let failed = Arc::new(AtomicUsize::new(1));
        let (samples, _) = HeapRb::<f32>::new(8).split();
        let mut media = DeviceMedia::test_ready();
        media.effects = Some(Effects {
            stream: EffectsStream::Test {
                stops: stops.clone(),
                succeeds: true,
                _late_fault: Some(TestEffectsDrop(failed.clone())),
            },
            failed: failed.clone(),
            samples,
            bank: SfxBank::load(&kiki_runtime::audio::resolve_sfx_dir(), 48_000).unwrap(),
        });
        assert!(!media.prepare_effects());
        assert!(!media.cleanup_confirmed());
        assert_eq!(stops.load(Ordering::Acquire), 1);
        let mut cleanup_failed = false;
        assert!(Effects::finish_start(
            EffectsStream::Test {
                stops: stops.clone(),
                succeeds: true,
                _late_fault: Some(TestEffectsDrop(failed.clone())),
            },
            false,
            &failed,
            &mut cleanup_failed,
        ).is_none());
        assert!(cleanup_failed);
        assert_eq!(stops.load(Ordering::Acquire), 2);
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn playback_start_rollback_reports_native_cleanup_failure() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        for failed in [false, true] {
            let mut playback = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
            if failed {
                playback.route.test_fail_remove();
            }
            let mut cleanup_failed = false;
            playback.rollback_start(MediaError::Stream, &mut cleanup_failed);
            assert_eq!(cleanup_failed, failed);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn playback_monitor_pause_failure_survives_worker_teardown() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut media = DeviceMedia::test_ready();
        media.begin_output_test(OP, "1", 48_000).unwrap();
        let playback = media.output.as_ref().unwrap();
        playback.monitor_pause_failed.store(true, Ordering::Release);
        mark_callback_error(&playback.faulted, &playback.fault_code, MediaError::Stream);
        assert!(media.progress().is_err());
        media.end();
        assert!(!media.cleanup_confirmed());
    }

    #[test]
    fn capture_worker_join_failure_revokes_owner_on_end() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut media = DeviceMedia::test_ready();
        media.admit_test(OP, "1", 24_000, 1).unwrap();
        let capture = media.input.as_mut().unwrap();
        capture.closing.store(true, Ordering::Release);
        capture.worker.take().unwrap().join().unwrap().unwrap();
        capture.worker = Some(thread::spawn(|| panic!("controlled worker failure")));
        media.end();
        assert!(!media.is_ready());
        assert!(!media.cleanup_confirmed());
    }

    #[test]
    fn playback_monitor_join_failure_revokes_owner_on_end() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut media = DeviceMedia::test_ready();
        media.begin_output_test(OP, "1", 48_000).unwrap();
        media.output.as_mut().unwrap().monitor =
            Some(thread::spawn(|| panic!("controlled monitor failure")));
        media.end();
        assert!(!media.is_ready());
        assert!(media.output.is_some(), "failed join retains its owner");
    }

    #[test]
    fn old_playback_callback_cannot_resume_after_interrupt() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        session.queue(OP, "1", 0, &[11; 480]).unwrap();
        let callback = session.callback_for_test();
        assert_eq!(session.interrupt(OP, "1").unwrap(), 0);
        let mut buffer = vec![1.0; 960];
        callback.render(&mut buffer, 1, 1_000_000_000);
        assert!(buffer.iter().all(|v| *v == 0.0));
        assert_eq!(session.queue(OP, "1", 0, &[11]), Err(MediaError::Retired));
    }

    #[test]
    fn wrong_interrupt_identity_keeps_current_output_active() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut media = DeviceMedia::test_ready();
        media.begin_output_test(OP, "1", 48_000).unwrap();
        assert_eq!(media.interrupt(OP, "2"), Err(MediaError::Identity));
        assert!(media.output.is_some());
        assert!(media.is_ready());
    }

    #[test]
    fn non_integral_device_rate_drains_exact_wire_tail() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut playback = PlaybackQueue::new(OP, "1", 44_100).unwrap();
        playback.queue(OP, "1", 0, &[1; 480]).unwrap();
        playback.queue(OP, "1", 480, &[1; 480]).unwrap();
        playback.queue(OP, "1", 960, &[1; 7]).unwrap();
        playback.done(OP, "1", 967).unwrap();
        let mut accounting = Accounting::fixture(1);
        accounting.sample_rate = 44_100;
        let mut output = vec![0.0; 2000];
        playback
            .render_for_test(&mut output, 1, 1_000_000_000, &accounting)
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
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut playback = PlaybackQueue::new(OP, "1", 48_000).unwrap();
        playback.queue(OP, "1", 0, &[1; 480]).unwrap();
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
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut playback = PlaybackQueue::new(OP, "1", 48_000).unwrap();
        for start in (0..48_000).step_by(480) {
            playback.queue(OP, "1", start, &[1; 480]).unwrap();
        }
        assert_eq!(
            playback.queue(OP, "1", 48_000, &[1]),
            Err(MediaError::Overflow)
        );
        let mut playback = PlaybackQueue::new(OP, "1", 48_000).unwrap();
        playback.queue(OP, "1", 0, &[1; 480]).unwrap();
        let mut unknown = Accounting::fixture(1);
        unknown.buffer_frames = 0;
        assert_eq!(playback.poll(10, &unknown), Err(MediaError::Timing));
        assert_eq!(playback.policy.rendered, 0);
    }

    #[test]
    fn ready_has_no_capture_and_repeated_admission_is_denied() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut media = DeviceMedia::test_ready();
        assert!(!media.is_capturing());
        media.admit_test(OP, "1", 24_000, 1).unwrap();
        assert!(media.is_capturing());
        assert_eq!(
            media.admit_test(OP, "2", 24_000, 1),
            Err(MediaError::Identity)
        );
        let callback = media.input.as_ref().unwrap().callback();
        callback.on_samples(&[0.2; 7]);
        assert_eq!(media.release(OP, "1").unwrap().final_samples, 7);
        assert!(!media.is_capturing());
        assert_eq!(
            media.admit_test(OP, "1", 24_000, 1),
            Err(MediaError::Identity)
        );
    }

    #[test]
    fn retired_output_cannot_reopen_until_explicit_new_operation() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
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
    fn measured_completion_releases_healthy_output_for_successor() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut media = DeviceMedia::test_ready();
        media.begin_output_test(OP, "1", 48_000).unwrap();
        let session = media.output.as_mut().unwrap();
        session.queue(OP, "1", 0, &[1; 480]).unwrap();
        session.done(OP, "1", 480).unwrap();
        session
            .callback_for_test()
            .render(&mut [0.0; 960], 1, 1_000_000_000);
        session
            .monitor_step(1_100_000_000, 2.0, Accounting::fixture(1))
            .unwrap();
        assert_eq!(media.progress().unwrap().cursor, 480);
        assert_eq!(media.finish_output(OP, "1"), Ok(()));
        assert!(media.is_ready());
        assert_eq!(
            media.begin_output_test(OP, "1", 48_000),
            Err(MediaError::Retired)
        );
        media.begin_output_test(OP, "2", 48_000).unwrap();
    }

    #[test]
    fn completed_output_cleanup_fault_retains_owner_and_revokes_readiness() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut media = DeviceMedia::test_ready();
        media.begin_output_test(OP, "1", 48_000).unwrap();
        let session = media.output.as_mut().unwrap();
        session.done(OP, "1", 0).unwrap();
        session
            .monitor_step(1_000_000_000, 2.0, Accounting::fixture(1))
            .unwrap();
        session.route.test_fail_remove();
        assert_eq!(media.finish_output(OP, "1"), Err(MediaError::Stream));
        assert!(media.output.is_some());
        assert!(!media.is_ready());
    }

    #[test]
    fn complete_967_waits_for_both_submitted_ranges() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut playback = PlaybackQueue::new(OP, "1", 48_000).unwrap();
        for (start, length) in [(0, 480), (480, 480), (960, 7)] {
            playback.queue(OP, "1", start, &vec![1; length]).unwrap();
        }
        playback.done(OP, "1", 967).unwrap();
        let accounting = Accounting::fixture(1);
        playback
            .render_for_test(&mut vec![0.0; 960], 1, 1_000_000_000, &accounting)
            .unwrap();
        assert_eq!(
            playback.poll(1_030_000_000, &accounting).unwrap(),
            Progress {
                cursor: 480,
                complete: false
            }
        );
        playback
            .render_for_test(&mut vec![0.0; 974], 1, 1_040_000_000, &accounting)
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
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut playback = PlaybackQueue::new(OP, "1", 48_000).unwrap();
        playback.queue(OP, "1", 0, &[1; 480]).unwrap();
        let accounting = Accounting::fixture(1);
        for tick in 0..RANGE_CAP {
            playback
                .render_for_test(&mut [0.0; 2], 1, tick as u64, &accounting)
                .unwrap();
        }
        assert_eq!(
            playback.render_for_test(&mut [0.0; 2], 1, RANGE_CAP as u64, &accounting),
            Err(MediaError::Overflow)
        );
        assert_eq!(
            playback.poll(1_000_000, &accounting),
            Err(MediaError::Overflow)
        );
    }

    #[test]
    fn bad_position_retires_actual_output_and_rejects_late_data() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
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
        let _media_guard = TEST_MEDIA_LOCK.lock();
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
    fn capture_release_rejects_backend_final_count_mismatch() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut media = DeviceMedia::test_ready();
        media.admit_test(OP, "1", 24_000, 1).unwrap();
        let capture = media.input.as_mut().unwrap();
        capture.closing.store(true, Ordering::Release);
        capture.worker.take().unwrap().join().unwrap().unwrap();
        capture.worker = Some(thread::spawn(|| {
            Ok(FinalAudio {
                frames: vec![vec![1; 6]],
                final_samples: 7,
            })
        }));
        assert!(matches!(media.release(OP, "1"), Err(MediaError::Sequence)));
        assert!(!media.is_ready());
    }

    #[test]
    fn capture_admission_rejects_malformed_identity_before_starting_worker() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut media = DeviceMedia::test_ready();
        for identity in ["", "0", "01", "2147483648", "-1"] {
            assert_eq!(
                media.admit_test(OP, identity, 24_000, 1),
                Err(MediaError::Identity)
            );
            assert!(!media.is_capturing());
        }
    }

    #[test]
    fn measured_monitor_step_updates_the_same_progress_read_by_client() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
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

    // Virtual 48 kHz mono device with 512-frame callbacks. Packet arrivals are
    // in device-frame time, independent of callback execution and wall clocks.
    // This measures callback buffer silence, not DAC timing or a live attempt.
    fn synthetic_packet_playback(interval: usize, prefill_packets: usize) -> (usize, usize) {
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        let callback = session.callback_for_test();
        let pcm: Vec<i16> = (0..FRAME * 50).map(|i| (1 + i % 30_000) as i16).collect();
        let mut packets = 0;
        let mut played = Vec::new();
        let mut nonzero = 0;
        for tick in 0..220 {
            let time = prefill_packets * interval + tick * 512;
            while packets < 50 && (packets + 1) * interval <= time {
                let start = packets * FRAME;
                session
                    .queue(OP, "1", start as u64, &pcm[start..start + FRAME])
                    .unwrap();
                packets += 1;
            }
            let mut buffer = [0.0; 512];
            callback.render(
                &mut buffer,
                1,
                1_000_000_000 + time as u64 * 1_000_000_000 / 48_000,
            );
            assert!(!session.faulted.load(Ordering::Acquire));
            nonzero += buffer.iter().filter(|&&sample| sample != 0.0).count();
            played.extend(buffer);
            if nonzero == pcm.len() * 2 {
                break;
            }
        }
        assert_eq!(packets, 50);
        let expected: Vec<f32> = pcm
            .iter()
            .flat_map(|&sample| [sample as f32 / 32_768.0; 2])
            .collect();
        assert_eq!(
            played
                .iter()
                .copied()
                .filter(|&sample| sample != 0.0)
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(session.queue.lock().policy.received, pcm.len() as u64);
        assert_eq!(session.queue.lock().device_generated, expected.len() as u64);
        let first = played.iter().position(|&sample| sample != 0.0).unwrap();
        let last = played.iter().rposition(|&sample| sample != 0.0).unwrap();
        let interior = played[first..=last]
            .iter()
            .filter(|&&sample| sample == 0.0)
            .count();
        (first, interior)
    }

    #[test]
    fn startup_reserve_uses_actual_callback_demand_and_opens_once() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        session.queue(OP, "1", 0, &[11; FRAME]).unwrap();
        session.queue(OP, "1", FRAME as u64, &[11; FRAME]).unwrap();
        let callback = session.callback_for_test();
        // 1920 published samples cannot cover 1024 callback frames +960 reserve.
        let mut large = [1.0; 2048];
        callback.render(&mut large, 2, 1_000_000_000);
        assert_eq!(large, [0.0; 2048]);
        assert!(!session.callback_rings.admitted.load(Ordering::Acquire));
        let mut buffer = [0.0; 512];
        callback.render(&mut buffer, 1, 1_010_000_000);
        assert!(buffer.iter().all(|&sample| sample == 11.0 / 32768.0));
        assert!(session.callback_rings.admitted.load(Ordering::Acquire));
        // Remaining 1408 frames are below the original threshold, but admitted
        // playback proceeds without a second gate or repeated rebuffering.
        callback.render(&mut buffer, 1, 1_020_000_000);
        assert!(buffer.iter().all(|&sample| sample == 11.0 / 32768.0));
        assert_eq!(session.deliveries.lock().occupied_len(), 2);
    }

    #[test]
    fn startup_reserve_over_capacity_fails_closed() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        session.queue(OP, "1", 0, &[1; FRAME]).unwrap();
        let callback = session.callback_for_test();
        let mut buffer = vec![1.0; OUTPUT_CAP as usize * 2];
        callback.render(&mut buffer, 1, 1_000_000_000);
        assert!(buffer.iter().all(|&sample| sample == 0.0));
        assert_eq!(session.poll(), Err(MediaError::Overflow));
        assert!(session.deliveries.lock().is_empty());
    }

    #[test]
    fn startup_reserve_holds_evidence_and_still_times_out() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        session.queue(OP, "1", 0, &[1; FRAME]).unwrap();
        let callback = session.callback_for_test();
        let mut buffer = [1.0; 512];
        callback.render(&mut buffer, 1, 1_000_000_000);
        assert_eq!(buffer, [0.0; 512]);
        assert!(session.deliveries.lock().is_empty());
        assert_eq!(session.metadata_slots.load(Ordering::Acquire), 0);
        session
            .monitor_step(1_000_000_000, 100.0, Accounting::fixture(1))
            .unwrap();
        {
            let queue = session.queue.lock();
            assert_eq!((queue.submitted, queue.policy.rendered), (0, 0));
            assert_eq!(queue.last_device_sample, None);
        }
        assert_eq!(
            session.monitor_step(3_000_000_000, 200.0, Accounting::fixture(1)),
            Err(MediaError::NoProgress)
        );
        callback.render(&mut buffer, 1, 3_000_000_000);
        assert_eq!(buffer, [0.0; 512]);
    }

    #[test]
    fn short_final_releases_reserve_and_cancel_before_open_stays_silent() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        for rate in [44_100, 48_000] {
            let mut session = PlaybackSession::test_started(OP, "1", rate).unwrap();
            session.queue(OP, "1", 0, &[11; 7]).unwrap();
            let callback = session.callback_for_test();
            let mut buffer = [0.0; 512];
            callback.render(&mut buffer, 1, 1_000_000_000);
            assert_eq!(buffer, [0.0; 512]);
            session.done(OP, "1", 7).unwrap();
            callback.render(&mut buffer, 1, 1_010_000_000);
            let frames = 7 * rate as usize / WIRE_RATE as usize;
            assert!(buffer[..frames]
                .iter()
                .all(|&sample| sample == 11.0 / 32768.0));
            assert!(buffer[frames..].iter().all(|&sample| sample == 0.0));
            let mut accounting = Accounting::fixture(1);
            accounting.sample_rate = rate;
            session
                .monitor_step(1_010_000_000, 100.0, accounting.clone())
                .unwrap();
            assert_eq!(session.queue.lock().policy.rendered, 0);
            session
                .monitor_step(2_000_000_000, 200.0, accounting)
                .unwrap();
            assert_eq!(
                session.poll().unwrap(),
                Progress {
                    cursor: 7,
                    complete: true
                }
            );
        }
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        session.queue(OP, "1", 0, &[11; FRAME]).unwrap();
        let callback = session.callback_for_test();
        assert_eq!(session.interrupt(OP, "1"), Ok(0));
        let mut buffer = [1.0; 512];
        callback.render(&mut buffer, 1, 1_000_000_000);
        assert_eq!(buffer, [0.0; 512]);
        assert!(session.deliveries.lock().is_empty());
    }

    #[test]
    fn starvation_counts_only_admitted_pre_final_device_frames() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        let callback = session.callback_for_test();
        callback.render(&mut [0.0; 1024], 2, 1_000_000_000);
        assert_eq!(
            session
                .callback_rings
                .starvation_events
                .load(Ordering::Acquire),
            0
        );
        session.queue(OP, "1", 0, &[11; FRAME]).unwrap();
        session.queue(OP, "1", FRAME as u64, &[11; FRAME]).unwrap();
        callback.render(&mut [0.0; 1024], 2, 1_010_000_000);
        assert_eq!(
            session
                .callback_rings
                .starvation_events
                .load(Ordering::Acquire),
            0
        );
        callback.render(&mut [0.0; 2048], 2, 1_030_000_000);
        callback.render(&mut [0.0; 1024], 2, 1_050_000_000);
        assert_eq!(
            session
                .callback_rings
                .starvation_frames
                .load(Ordering::Acquire),
            128
        );
        assert_eq!(
            session
                .callback_rings
                .starvation_events
                .load(Ordering::Acquire),
            1
        );
        callback.render(&mut [0.0; 1024], 2, 1_070_000_000);
        assert_eq!(
            session
                .callback_rings
                .starvation_frames
                .load(Ordering::Acquire),
            640
        );
        assert_eq!(
            session
                .callback_rings
                .starvation_events
                .load(Ordering::Acquire),
            2
        );
        session.done(OP, "1", (FRAME * 2) as u64).unwrap();
        callback.render(&mut [0.0; 1024], 2, 1_090_000_000);
        assert_eq!(
            session
                .callback_rings
                .starvation_frames
                .load(Ordering::Acquire),
            640
        );
        session.callback_rings.report_starvation(48_000);
        assert_eq!(
            session
                .callback_rings
                .reported_starvation_events
                .load(Ordering::Acquire),
            2
        );
    }

    fn cadence_arrivals(phase: usize, lateness: usize) -> [usize; 110] {
        std::array::from_fn(|tick| ((phase + tick * 512).saturating_sub(lateness) / 960).min(50))
    }

    fn assert_cadence_continuity(phase: usize, lateness: usize) {
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        let callback = session.callback_for_test();
        let mut packets = 0;
        let mut played = Vec::new();
        for (tick, &arrived) in cadence_arrivals(phase, lateness).iter().enumerate() {
            let time = phase + tick * 512;
            while packets < arrived {
                session
                    .queue(OP, "1", (packets * FRAME) as u64, &[1; FRAME])
                    .unwrap();
                packets += 1;
                if packets == 50 {
                    session.done(OP, "1", (50 * FRAME) as u64).unwrap();
                }
            }
            let mut buffer = [0.0; 512];
            callback.render(
                &mut buffer,
                1,
                1_000_000_000 + time as u64 * 1_000_000_000 / 48_000,
            );
            played.extend(buffer);
        }
        let first = played.iter().position(|&sample| sample != 0.0).unwrap();
        let last = played.iter().rposition(|&sample| sample != 0.0).unwrap();
        assert_eq!(
            played[first..=last]
                .iter()
                .filter(|&&sample| sample == 0.0)
                .count(),
            0,
            "phase={phase}, lateness={lateness}"
        );
        assert_eq!(
            played.iter().filter(|&&sample| sample != 0.0).count(),
            FRAME * 50 * 2
        );
    }

    #[test]
    fn synthetic_corrected_cadence_reserve() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let exhaustive = std::env::var_os("KIKI_TEST_EXHAUSTIVE_CADENCE").is_some();
        // At 48 kHz, a fixed 96-sample offset models 2 ms of lateness without drift.
        for lateness in [0, 96] {
            let mut first = 0;
            while first < 512 {
                let arrivals = cadence_arrivals(first, lateness);
                let mut last = first;
                while last + 1 < 512 && cadence_arrivals(last + 1, lateness) == arrivals {
                    last += 1;
                }
                // The callback sees the same queued samples throughout this range.
                // Keep both boundary timestamps; the full sweep also exercises the interior.
                for phase in first..=last {
                    if exhaustive || phase == first || phase == last {
                        assert_cadence_continuity(phase, lateness);
                    }
                }
                first = last + 1;
            }
        }
    }

    #[test]
    fn synthetic_relative_timer_gaps_under_device_consumption() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let nominal = synthetic_packet_playback(960, 0);
        let delayed_two_ms = synthetic_packet_playback(1056, 0);
        let delayed_twenty_ms = synthetic_packet_playback(1920, 0);
        let nominal_prefilled = synthetic_packet_playback(960, 2);
        let delayed_prefilled = synthetic_packet_playback(1056, 2);
        eprintln!("synthetic (leading, interior) zero frames: nominal={nominal:?}, +2ms={delayed_two_ms:?}, +20ms={delayed_twenty_ms:?}, nominal_two_packet_prefill={nominal_prefilled:?}, +2ms_two_packet_prefill={delayed_prefilled:?}");
        assert!(nominal.0 >= 1920);
        assert_eq!(nominal.1, 0); // Production reserve covers nominal callback phase.
        assert!(delayed_two_ms.1 > nominal.1);
        assert!(delayed_twenty_ms.1 > delayed_two_ms.1);
        assert_eq!(nominal_prefilled, (0, 0));
        assert!(delayed_prefilled.1 > 0); // Finite reserve cannot cure rate drift.
    }

    #[test]
    fn synthetic_resampling_is_continuous_across_packet_boundaries() {
        let pcm: Vec<i16> = (0..1008).map(|i| (i + 1) as i16).collect();
        for rate in [44_100, 48_000] {
            let convert = |packet: usize| {
                let mut queue = PlaybackQueue::new(OP, "1", rate).unwrap();
                for start in (0..pcm.len()).step_by(packet) {
                    queue
                        .queue(
                            OP,
                            "1",
                            start as u64,
                            &pcm[start..(start + packet).min(pcm.len())],
                        )
                        .unwrap();
                }
                assert_eq!(queue.policy.received, 1008);
                assert_eq!(queue.device_generated, 1008 * u64::from(rate) / WIRE_RATE);
                queue.pending
            };
            assert_eq!(convert(480), convert(48));
        }
    }

    #[test]
    fn actual_callback_handoff_preserves_967_tail_until_measured_drain() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut session = PlaybackSession::test_started(OP, "1", 44_100).unwrap();
        for (start, length) in [(0, 480), (480, 480), (960, 7)] {
            session.queue(OP, "1", start, &vec![1; length]).unwrap();
        }
        session.done(OP, "1", 967).unwrap();
        let mut output = vec![0.0; 2_000];
        let callback = session.callback_for_test();
        let held_control = session.queue.lock();
        callback.render(&mut output, 1, 1_000_000_000);
        drop(held_control);
        assert!(!session.faulted.load(Ordering::Acquire));
        assert!(output.iter().any(|sample| *sample != 0.0));
        let mut accounting = Accounting::fixture(1);
        accounting.sample_rate = 44_100;
        session
            .monitor_step(1_010_000_000, 1.0, accounting.clone())
            .unwrap();
        assert_eq!(session.poll().unwrap().cursor, 0);
        session
            .monitor_step(1_200_000_000, 2.0, accounting)
            .unwrap();
        assert_eq!(
            session.poll().unwrap(),
            Progress {
                cursor: 967,
                complete: true
            }
        );
    }

    #[test]
    fn actual_callback_handoff_saturation_fails_closed() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        session.queue(OP, "1", 0, &[1; 480]).unwrap();
        session.done(OP, "1", 480).unwrap();
        let callback = session.callback_for_test();
        for tick in 0..RANGE_CAP {
            callback.render(&mut [0.0; 1], 1, tick as u64);
        }
        assert!(!session.faulted.load(Ordering::Acquire));
        let mut output = [1.0];
        callback.render(&mut output, 1, RANGE_CAP as u64);
        assert_eq!(output, [0.0]);
        assert!(session.faulted.load(Ordering::Acquire));
        assert_eq!(session.poll(), Err(MediaError::Overflow));
    }

    #[test]
    fn delivery_limit_includes_monitor_ranges_and_callback_handoff() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut session = PlaybackSession::test_started(OP, "1", 48_000).unwrap();
        session.queue(OP, "1", 0, &[1; 480]).unwrap();
        session.done(OP, "1", 480).unwrap();
        let callback = session.callback_for_test();
        for tick in 0..128 {
            callback.render(&mut [0.0; 2], 1, 1_000_000_000 + tick);
        }
        session
            .monitor_step(1_000_000_000, 1.0, Accounting::fixture(1))
            .unwrap();
        for tick in 128..RANGE_CAP {
            callback.render(&mut [0.0; 2], 1, 1_000_000_000 + tick as u64);
        }
        assert_eq!(session.metadata_slots.load(Ordering::Acquire), RANGE_CAP);
        callback.render(&mut [0.0; 2], 1, 1_000_000_000 + RANGE_CAP as u64);
        assert!(session.faulted.load(Ordering::Acquire));
    }

    #[test]
    fn actual_capture_handoff_saturation_aborts() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let (producer, _consumer) = HeapRb::<RawPacket>::new(1).split();
        let failed = Arc::new(AtomicBool::new(false));
        let callback = CaptureCallback {
            producer: Arc::new(CaptureProducer {
                busy: AtomicBool::new(false),
                ring: UnsafeCell::new(producer),
            }),
            admitted: Arc::new(AtomicBool::new(true)),
            launch_active: None,
            failed: Arc::clone(&failed),
        };
        callback.on_samples(&[0.1; 7]);
        callback.on_samples(&[0.1; 7]);
        assert!(failed.load(Ordering::Acquire));
    }

    #[test]
    fn missing_accounting_revokes_device_readiness_until_recreated() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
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
        assert!(!media.policy.ready);
        assert_eq!(
            media.begin_output_test(OP, "2", 48_000),
            Err(MediaError::Device)
        );
        media.end();
        assert_eq!(media.new_operation(NEXT_OP), Err(MediaError::Device));
    }

    #[test]
    fn callback_fault_is_visible_before_monitor_poll() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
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

    #[test]
    fn callback_fault_denies_more_output_before_monitor_poll() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut media = DeviceMedia::test_ready();
        media.begin_output_test(OP, "1", 48_000).unwrap();
        media
            .output
            .as_ref()
            .unwrap()
            .callback_for_test()
            .render(&mut [0.0; 2], 0, 10);
        assert_eq!(
            media.queue_output(OP, "1", 0, &[1]),
            Err(MediaError::Timing)
        );
        assert_eq!(
            media.queue_output(OP, "1", 0, &[1]),
            Err(MediaError::Retired)
        );
    }

    #[test]
    fn interrupt_after_output_fault_keeps_successor_admission_revoked() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut media = DeviceMedia::test_ready();
        media.begin_output_test(OP, "1", 48_000).unwrap();
        media
            .output
            .as_ref()
            .unwrap()
            .callback_for_test()
            .render(&mut [0.0; 2], 0, 10);
        assert!(!media.is_ready());
        assert_eq!(media.interrupt(OP, "1"), Ok(0));
        assert!(!media.is_ready());
        assert_eq!(
            media.admit_test(OP, "2", 24_000, 1),
            Err(MediaError::Device)
        );
        assert_eq!(
            media.begin_output_test(OP, "2", 48_000),
            Err(MediaError::Device)
        );
    }

    #[test]
    fn interrupt_after_timing_fault_returns_conservative_cursor() {
        let _media_guard = TEST_MEDIA_LOCK.lock();
        let mut media = DeviceMedia::test_ready();
        media.begin_output_test(OP, "1", 48_000).unwrap();
        let mut unknown = Accounting::fixture(1);
        unknown.buffer_frames = 0;
        assert_eq!(
            media
                .output
                .as_ref()
                .unwrap()
                .monitor_step(10, 1.0, unknown),
            Err(MediaError::Timing)
        );
        assert_eq!(media.interrupt(OP, "1"), Ok(0));
        assert!(!media.is_ready());
    }
}
