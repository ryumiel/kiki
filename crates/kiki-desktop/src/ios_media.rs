//! iOS device owner. Rust owns identities; Swift owns engines and copied PCM.
use crate::error::NativeMediaError as MediaError;
use crate::media_policy::{
    CaptureFrames, CapturePolicy, CompletionRanges, OperationPolicy, PlaybackPolicy, FRAME,
    INPUT_CAP, OUTPUT_CAP, RETIRED_CAP, WIRE_RATE,
};
pub(crate) use crate::media_policy::{FinalAudio, Progress};
use std::ffi::c_void;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);
static RETIRED_OWNER: AtomicU64 = AtomicU64::new(0);
pub(crate) type PreparationAuthority = Box<dyn Fn() -> bool + Send + Sync>;
// Only the selected iOS worker prepares media. The registration is scoped to
// its readiness wait. Swift carries a value token, never a borrowed Rust pointer.
static PREPARING: Mutex<Option<(u64, PreparationAuthority)>> = Mutex::new(None);

struct PreparationRegistration(u64);

impl PreparationRegistration {
    fn new(token: u64, authority: PreparationAuthority) -> Result<Self, MediaError> {
        let mut preparing = PREPARING.lock().map_err(|_| MediaError::Device)?;
        if preparing.is_some() {
            return Err(MediaError::Device);
        }
        *preparing = Some((token, authority));
        Ok(Self(token))
    }
}

impl Drop for PreparationRegistration {
    fn drop(&mut self) {
        if let Ok(mut preparing) = PREPARING.lock() {
            if preparing
                .as_ref()
                .is_some_and(|(token, _)| *token == self.0)
            {
                *preparing = None;
            }
        }
    }
}

// No borrowed pointer or callback context is retained by Swift.
extern "C" {
    fn kiki_media_create(
        token: u64,
        rate: u32,
        frame: u32,
        input_cap: u32,
        output_cap: u32,
        ranges: u32,
        require_authority: bool,
    ) -> *mut c_void;
    fn kiki_media_destroy(owner: *mut c_void);
    fn kiki_media_ready(owner: *mut c_void) -> i32;
    fn kiki_media_capture(owner: *mut c_void, start: i32) -> i32;
    fn kiki_media_read(owner: *mut c_void, pcm: *mut i16, capacity: u32) -> i32;
    fn kiki_media_output(owner: *mut c_void) -> i32;
    fn kiki_media_queue(owner: *mut c_void, pcm: *const i16, count: u32, start: u64) -> i32;
    fn kiki_media_event(
        owner: *mut c_void,
        start: *mut u64,
        end: *mut u64,
        completed_at_ns: *mut u64,
    ) -> i32;
    fn kiki_media_now() -> u64;
    fn kiki_media_stop_output(owner: *mut c_void) -> i32;
    fn kiki_media_end(owner: *mut c_void);
}

#[no_mangle]
pub extern "C" fn kiki_ios_media_retired(token: u64) {
    RETIRED_OWNER.store(token, Ordering::Release);
}

#[no_mangle]
pub extern "C" fn kiki_ios_preparation_is_current(token: u64) -> bool {
    PREPARING.lock().is_ok_and(|preparing| {
        preparing
            .as_ref()
            .is_some_and(|(owner, check)| *owner == token && check())
    })
}

#[cfg(test)]
#[test]
fn preparation_authority_rejects_other_owners_and_expires_with_its_wait() {
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    let stopped = Arc::new(AtomicBool::new(false));
    let guard = PreparationRegistration::new(27, {
        let stopped = Arc::clone(&stopped);
        Box::new(move || !stopped.load(Ordering::Acquire))
    })
    .unwrap();
    assert!(!kiki_ios_preparation_is_current(26));
    assert!(kiki_ios_preparation_is_current(27));
    stopped.store(true, Ordering::Release);
    assert!(!kiki_ios_preparation_is_current(27));
    drop(guard);
    stopped.store(false, Ordering::Release);
    assert!(!kiki_ios_preparation_is_current(27));
}

pub(crate) fn available_devices(input: bool) -> Vec<String> {
    vec![if input { "ios-input" } else { "ios-output" }.into()]
}
pub(crate) fn device_names(
    inputs: &[String],
    outputs: &[String],
) -> std::collections::BTreeMap<String, String> {
    inputs
        .iter()
        .map(|id| (id.clone(), "System microphone route".into()))
        .chain(
            outputs
                .iter()
                .map(|id| (id.clone(), "System playback route".into())),
        )
        .collect()
}
struct Capture {
    policy: CapturePolicy,
    wire: CaptureFrames,
}
struct Output {
    policy: PlaybackPolicy,
    ranges: CompletionRanges,
}
pub(crate) struct DeviceMedia {
    owner: *mut c_void,
    token: u64,
    policy: OperationPolicy,
    capture: Option<Capture>,
    output: Option<Output>,
}
// SAFETY: the worker exclusively owns this retained handle and may move it
// between threads without concurrent Rust access. Swift serializes native state
// and callbacks; synchronous C ABI calls never retain borrowed Rust buffers.
unsafe impl Send for DeviceMedia {}
impl DeviceMedia {
    pub(crate) fn ready(
        input: &str,
        output: &str,
        authority: Option<PreparationAuthority>,
    ) -> Result<Self, MediaError> {
        if input != "ios-input" || output != "ios-output" {
            let _ = writeln!(
                std::io::stdout(),
                "KIKI_MEDIA_PREPARE result=selected_device_rejected"
            );
            return Err(MediaError::Device);
        }
        let token = NEXT_OWNER.fetch_add(1, Ordering::Relaxed);
        let mut registration = authority
            .map(|check| PreparationRegistration::new(token, check))
            .transpose()?;
        let requires_authority = registration.is_some();
        let began = Instant::now();
        let _ = writeln!(
            std::io::stdout(),
            "KIKI_MEDIA_PREPARE token={token} phase=create"
        );
        // SAFETY: validated scalar limits cross a synchronous constructor; Swift
        // returns a retained owner or null and receives no borrowed Rust pointer.
        let owner = unsafe {
            kiki_media_create(
                token,
                WIRE_RATE as u32,
                FRAME as u32,
                INPUT_CAP as u32,
                OUTPUT_CAP as u32,
                RETIRED_CAP as u32,
                requires_authority,
            )
        };
        if owner.is_null() {
            let _ = writeln!(
                std::io::stdout(),
                "KIKI_MEDIA_PREPARE token={token} result=create_failed"
            );
            return Err(MediaError::Device);
        }
        let media = Self {
            owner,
            token,
            policy: OperationPolicy::ready(),
            capture: None,
            output: None,
        };
        // Preparation runs asynchronously on main. This wait is on the socket
        // worker, before hello media_ready, and never waits for permission UI.
        // Real-device session setup exceeded 300 ms with a valid granted route.
        // Keep this finite and below the worker's two-second retirement wait.
        let deadline = Instant::now() + Duration::from_millis(1500);
        while !media.is_ready() && Instant::now() < deadline {
            if requires_authority && !kiki_ios_preparation_is_current(token) {
                drop(registration.take());
                return Err(MediaError::Device);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if !media.is_ready() || (requires_authority && !kiki_ios_preparation_is_current(token)) {
            drop(registration.take());
            let _ = writeln!(
                std::io::stdout(),
                "KIKI_MEDIA_PREPARE token={token} result=readiness_deadline elapsed_ms={}",
                began.elapsed().as_millis()
            );
            return Err(MediaError::Device);
        }
        let _ = writeln!(
            std::io::stdout(),
            "KIKI_MEDIA_PREPARE token={token} result=ready elapsed_ms={}",
            began.elapsed().as_millis()
        );
        Ok(media)
    }
    pub(crate) fn retired(&self) -> bool {
        RETIRED_OWNER.load(Ordering::Acquire) == self.token || !self.is_ready()
    }
    pub(crate) fn is_ready(&self) -> bool {
        // SAFETY: self owns the retained handle until Drop; Swift synchronizes
        // readiness reads with callbacks, and this call retains no Rust pointer.
        self.policy.ready
            && RETIRED_OWNER.load(Ordering::Acquire) != self.token
            && unsafe { kiki_media_ready(self.owner) == 1 }
    }
    pub(crate) fn is_capturing(&self) -> bool {
        self.capture.is_some()
    }
    fn check(&self, operation: &str) -> Result<(), MediaError> {
        if !self.is_ready() {
            return Err(MediaError::Device);
        }
        if self.policy.ended || self.policy.operation != operation {
            return Err(MediaError::Identity);
        }
        Ok(())
    }
    fn revoke<T>(&mut self, error: MediaError) -> Result<T, MediaError> {
        self.policy.ready = false;
        // SAFETY: the sole owner synchronously fences/silences native resources.
        unsafe {
            kiki_media_end(self.owner);
        }
        Err(error)
    }
    pub(crate) fn new_operation(&mut self, operation: &str) -> Result<(), MediaError> {
        if !self.is_ready() {
            return Err(MediaError::Device);
        }
        self.policy
            .new_operation(operation, self.capture.is_some() || self.output.is_some())
    }
    pub(crate) fn admit(&mut self, operation: &str, utterance: &str) -> Result<(), MediaError> {
        self.check(operation)?;
        self.policy
            .admit_capture(operation, utterance, self.capture.is_some())?;
        let policy = CapturePolicy::new(operation, utterance)?;
        // SAFETY: exclusively owned live handle; no borrowed context escapes.
        if unsafe { kiki_media_capture(self.owner, 1) } != 0 {
            return self.revoke(MediaError::Stream);
        }
        self.capture = Some(Capture {
            policy,
            wire: CaptureFrames::new(),
        });
        Ok(())
    }
    fn read_samples(&mut self) -> Result<(), MediaError> {
        for _ in 0..64 {
            let mut pcm = [0; FRAME];
            // SAFETY: Swift copies at most capacity samples synchronously and
            // retains neither this stack pointer nor any Rust callback context.
            let count = unsafe { kiki_media_read(self.owner, pcm.as_mut_ptr(), FRAME as u32) };
            if count < 0 || count as usize > FRAME {
                return self.revoke(MediaError::Loss);
            }
            if count == 0 {
                break;
            }
            let capture = self.capture.as_mut().ok_or(MediaError::Identity)?;
            for sample in &pcm[..count as usize] {
                if let Err(error) = capture.wire.push(*sample) {
                    return self.revoke(error);
                }
            }
        }
        Ok(())
    }
    pub(crate) fn drain_input(
        &mut self,
        operation: &str,
        utterance: &str,
    ) -> Result<Vec<Vec<i16>>, MediaError> {
        self.check(operation)?;
        self.capture
            .as_ref()
            .ok_or(MediaError::Identity)?
            .policy
            .check(operation, utterance)?;
        self.read_samples()?;
        let capture = self.capture.as_mut().ok_or(MediaError::Identity)?;
        let frames = std::mem::take(&mut capture.wire.frames);
        capture.policy.account(&frames, None)?;
        Ok(frames)
    }
    pub(crate) fn release(
        &mut self,
        operation: &str,
        utterance: &str,
    ) -> Result<FinalAudio, MediaError> {
        self.check(operation)?;
        self.capture
            .as_ref()
            .ok_or(MediaError::Identity)?
            .policy
            .check(operation, utterance)?;
        self.policy.retire_capture(utterance);
        // SAFETY: release closes native ingress before mute/tap removal and EOF.
        if unsafe { kiki_media_capture(self.owner, 0) } != 0 {
            return self.revoke(MediaError::Loss);
        }
        self.read_samples()?;
        let mut capture = self.capture.take().ok_or(MediaError::Identity)?;
        let audio = capture.wire.finish();
        capture
            .policy
            .account(&audio.frames, Some(audio.final_samples))?;
        Ok(audio)
    }
    pub(crate) fn begin_output(&mut self, operation: &str, output: &str) -> Result<(), MediaError> {
        self.check(operation)?;
        self.policy
            .admit_output(operation, output, self.is_ready(), self.output.is_some())?;
        let policy = PlaybackPolicy::new(operation, output)?;
        // SAFETY: scalar admission borrows only this exclusively retained handle.
        if unsafe { kiki_media_output(self.owner) } != 0 {
            return self.revoke(MediaError::Stream);
        }
        self.output = Some(Output {
            policy,
            ranges: CompletionRanges::new(),
        });
        Ok(())
    }
    fn check_output(&self, operation: &str, output: &str) -> Result<(), MediaError> {
        self.check(operation)?;
        self.policy.check_output(output)?;
        self.output
            .as_ref()
            .ok_or(MediaError::Retired)?
            .policy
            .check(operation, output)
    }
    pub(crate) fn queue_output(
        &mut self,
        operation: &str,
        output: &str,
        start: u64,
        pcm: &[i16],
    ) -> Result<(), MediaError> {
        self.check_output(operation, output)?;
        let current = self.output.as_mut().ok_or(MediaError::Retired)?;
        let admission = current
            .policy
            .validate_queue(operation, output, start, pcm.len())
            .and_then(|end| current.ranges.admit(start, end).map(|()| end));
        let end = match admission {
            Ok(end) => end,
            Err(error) => return self.revoke(error),
        };
        // SAFETY: the native monotonic clock returns a scalar in the same domain
        // as qualified completion events, without retaining a pointer.
        let queued_at_ns = unsafe { kiki_media_now() };
        // SAFETY: checked readable PCM is copied by Swift before returning.
        if unsafe { kiki_media_queue(self.owner, pcm.as_ptr(), pcm.len() as u32, start) } != 0 {
            return self.revoke(MediaError::Overflow);
        }
        let current = self.output.as_mut().unwrap();
        let was_empty = current.policy.received == current.policy.rendered;
        current.policy.commit_queue(end);
        if was_empty {
            current.policy.wait_started_ns = Some(queued_at_ns);
        }
        Ok(())
    }
    pub(crate) fn done_output(
        &mut self,
        operation: &str,
        output: &str,
        count: u64,
    ) -> Result<(), MediaError> {
        self.check_output(operation, output)?;
        if let Err(error) = self
            .output
            .as_mut()
            .unwrap()
            .policy
            .done(operation, output, count)
        {
            return self.revoke(error);
        }
        Ok(())
    }
    pub(crate) fn progress(&mut self) -> Result<Progress, MediaError> {
        let current = self.output.as_mut().ok_or(MediaError::Retired)?;
        let mut cursor = current.policy.rendered;
        let mut completed_at_ns = None;
        let mut lost = false;
        for _ in 0..RETIRED_CAP {
            let (mut start, mut end, mut completed) = (0, 0, 0);
            // SAFETY: native evidence is copied into writable scalars during
            // this synchronous call. Callbacks retain native ranges only.
            match unsafe { kiki_media_event(self.owner, &mut start, &mut end, &mut completed) } {
                0 => break,
                1 => match current.ranges.complete(start, end, completed) {
                    Ok((value, timestamp)) => {
                        cursor = value;
                        completed_at_ns = timestamp;
                    }
                    Err(error) => return self.revoke(error),
                },
                _ => {
                    lost = true;
                    break;
                }
            }
        }
        // SAFETY: scalar native time shares the event timestamp's clock/units.
        let now = unsafe { kiki_media_now() };
        match current.policy.observe_qualified(
            &self.policy.operation,
            &current.policy.output.clone(),
            now,
            cursor,
            completed_at_ns,
        ) {
            Ok(_) if lost => self.revoke(MediaError::Loss),
            Ok(progress) => Ok(progress),
            Err(error) => self.revoke(error),
        }
    }
    pub(crate) fn finish_output(
        &mut self,
        operation: &str,
        output: &str,
    ) -> Result<(), MediaError> {
        self.check_output(operation, output)?;
        self.progress()?.require_complete()?;
        // SAFETY: stop fences callbacks before synchronous native cleanup. Its
        // result is explicit; readiness alone cannot turn failed cleanup success.
        let stopped = unsafe { kiki_media_stop_output(self.owner) } == 0;
        let cleaned = stopped && self.is_ready();
        self.output
            .take()
            .unwrap()
            .policy
            .retire(operation, output)?;
        self.policy.complete_output(output, cleaned)
    }
    pub(crate) fn interrupt(&mut self, operation: &str, output: &str) -> Result<u64, MediaError> {
        self.policy.check_retirement(output)?;
        let current = self.output.as_ref().ok_or(MediaError::Retired)?;
        current.policy.check_identity(operation, output)?;
        // Drain qualified evidence before fencing, even if readiness was lost.
        // Failure keeps only the previously confirmed conservative prefix.
        let _ = self.progress();
        // SAFETY: the sole retained owner fences native playback synchronously.
        let stopped = unsafe { kiki_media_stop_output(self.owner) } == 0;
        let cursor = self
            .output
            .take()
            .unwrap()
            .policy
            .retire(operation, output)?;
        self.policy.retire_output(output);
        if !stopped {
            self.policy.ready = false;
        }
        Ok(cursor)
    }
    pub(crate) fn end(&mut self) {
        let ready = self.is_ready();
        // SAFETY: repeatable native End fences pending callbacks; Drop alone
        // releases the unique retained handle after this call.
        unsafe {
            kiki_media_end(self.owner);
        }
        self.capture = None;
        self.output = None;
        self.policy.ended = true;
        self.policy.ready = ready && self.is_ready();
    }
}

impl Drop for DeviceMedia {
    fn drop(&mut self) {
        self.end();
        // SAFETY: this is the sole release of the retained handle; End fenced
        // media first, and Swift callbacks own their native lifetimes separately.
        unsafe {
            kiki_media_destroy(self.owner);
        }
    }
}

// Called only by the existing native regression harness linked with --cfg test.
// It exercises real Rust finalization against the actual Swift C ABI. Swift owns
// the synthetic completed-output fixture; production has no test entry point.
/// # Safety
/// `owner` is an exclusively driven, retained Swift test fixture. This call
/// consumes that retained handle through DeviceMedia::drop, even on failure.
#[cfg(test)]
#[no_mangle]
pub unsafe extern "C" fn kiki_ios_test_finalize_output(owner: *mut c_void, scenario: u32) -> i32 {
    const OP: &str = "0123456789abcdef0123456789abcdef";
    // SAFETY: the Swift harness transfers one passRetained handle, serializes
    // fixture access, and does not release it. This DeviceMedia owns its single
    // End/destroy on Drop; all native calls borrow it only synchronously.
    let mut policy = OperationPolicy::ready();
    policy.new_operation(OP, false).unwrap();
    if scenario == 7 {
        // Swift supplies converted PCM through the actual bounded read ABI.
        let mut media = DeviceMedia {
            owner,
            token: 947,
            policy,
            capture: Some(Capture {
                policy: CapturePolicy::new(OP, "1").unwrap(),
                wire: CaptureFrames::new(),
            }),
            output: None,
        };
        let frames = media.drain_input(OP, "1").unwrap();
        let audio = media.release(OP, "1").unwrap();
        let correct = frames.iter().map(Vec::len).collect::<Vec<_>>() == [480, 480]
            && audio.frames.iter().map(Vec::len).collect::<Vec<_>>() == [7]
            && audio.final_samples == 967
            && media.admit(OP, "1") == Err(MediaError::Identity)
            && media.admit(OP, "2").is_ok()
            && media.release(OP, "2").unwrap().final_samples == 0;
        media.end();
        let next = "1123456789abcdef0123456789abcdef";
        return i32::from(
            correct
                && media.new_operation(next).is_ok()
                && media.admit(next, "1").is_ok()
                && media.release(next, "1").unwrap().final_samples == 0,
        );
    }
    let mut playback = PlaybackPolicy::new(OP, "1").unwrap();
    let end = playback.validate_queue(OP, "1", 0, 100).unwrap();
    playback.commit_queue(end);
    if scenario == 8 {
        let end = playback.validate_queue(OP, "1", 100, 100).unwrap();
        playback.commit_queue(end);
    }
    if scenario != 3 && scenario != 6 {
        playback
            .done(OP, "1", if scenario == 8 { 200 } else { 100 })
            .unwrap();
    }
    if scenario == 4 {
        // SAFETY: the fixture uses the production native monotonic clock.
        playback.wait_started_ns = Some(unsafe { kiki_media_now() }.saturating_sub(3_000_000_000));
    }
    let mut ranges = CompletionRanges::new();
    ranges.admit(0, 100).unwrap();
    if scenario == 8 {
        ranges.admit(100, 200).unwrap();
    }
    let mut media = DeviceMedia {
        owner,
        token: 940 + u64::from(scenario),
        policy,
        capture: None,
        output: Some(Output {
            policy: playback,
            ranges,
        }),
    };
    let correct = media.is_ready()
        && match scenario {
            2 => {
                media.interrupt(OP, "1") == Ok(100)
                    && !media.is_ready()
                    && media.output.is_none()
                    && media.policy.check_output("1") == Err(MediaError::Retired)
            }
            3 => {
                media.finish_output(OP, "1") == Err(MediaError::Sequence)
                    && media
                        .output
                        .as_ref()
                        .is_some_and(|output| output.policy.rendered == 100)
                    && media.is_ready()
            }
            4 => media.progress() == Err(MediaError::NoProgress) && !media.is_ready(),
            8 => {
                media.progress() == Err(MediaError::NoProgress)
                    && media.output.as_ref().unwrap().policy.rendered == 100
                    && !media.is_ready()
            }
            5 => media.progress() == Err(MediaError::Timing) && !media.is_ready(),
            6 => {
                media.queue_output(OP, "1", 1, &[0]) == Err(MediaError::Sequence)
                    && !media.is_ready()
            }
            _ => {
                let result = media.finish_output(OP, "1");
                let retired = media.output.is_none()
                    && media.policy.check_output("1") == Err(MediaError::Retired);
                if scenario == 0 {
                    result == Err(MediaError::Stream) && !media.is_ready() && retired
                } else {
                    result.is_ok() && media.is_ready() && retired
                }
            }
        };
    i32::from(correct)
}
