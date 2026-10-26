//! iOS device owner. Rust owns identities; Swift owns engines and copied PCM.
use crate::error::NativeMediaError as MediaError;
use std::collections::HashSet;
use std::ffi::c_void;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);
static RETIRED_OWNER: AtomicU64 = AtomicU64::new(0);

// No borrowed pointer or callback context is retained by Swift.
extern "C" {
    fn kiki_media_create(
        token: u64,
        rate: u32,
        frame: u32,
        input_cap: u32,
        output_cap: u32,
        ranges: u32,
    ) -> *mut c_void;
    fn kiki_media_destroy(owner: *mut c_void);
    fn kiki_media_ready(owner: *mut c_void) -> i32;
    fn kiki_media_capture(owner: *mut c_void, start: i32) -> i32;
    fn kiki_media_read(owner: *mut c_void, pcm: *mut i16, capacity: u32) -> i32;
    fn kiki_media_total(owner: *mut c_void) -> u64;
    fn kiki_media_output(owner: *mut c_void) -> i32;
    fn kiki_media_queue(owner: *mut c_void, pcm: *const i16, count: u32, start: u64) -> i32;
    fn kiki_media_done(owner: *mut c_void, count: u64) -> i32;
    fn kiki_media_progress(owner: *mut c_void, cursor: *mut u64) -> i32;
    fn kiki_media_stop_output(owner: *mut c_void) -> u64;
    fn kiki_media_end(owner: *mut c_void);
}

#[no_mangle]
pub extern "C" fn kiki_ios_media_retired(token: u64) {
    RETIRED_OWNER.store(token, Ordering::Release);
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
pub(crate) struct FinalAudio {
    pub frames: Vec<Vec<i16>>,
    pub final_samples: u64,
}
pub(crate) struct Progress {
    pub cursor: u64,
    pub complete: bool,
}

pub(crate) struct DeviceMedia {
    owner: *mut c_void,
    token: u64,
    frame: usize,
    operation: Option<String>,
    capture: Option<String>,
    output: Option<String>,
    retired_inputs: HashSet<String>,
    retired_outputs: HashSet<String>,
    queued: u64,
    played: u64,
    final_count: Option<u64>,
}
// SAFETY: the worker exclusively owns this retained handle and may move it
// between threads without concurrent Rust access. Swift serializes native state
// and callbacks; synchronous C ABI calls never retain borrowed Rust buffers.
unsafe impl Send for DeviceMedia {}
impl DeviceMedia {
    pub(crate) fn ready(input: &str, output: &str) -> Result<Self, MediaError> {
        if input != "ios-input" || output != "ios-output" {
            let _ = writeln!(
                std::io::stdout(),
                "KIKI_MEDIA_PREPARE result=selected_device_rejected"
            );
            return Err(MediaError::Device);
        }
        let profile: serde_json::Value =
            serde_json::from_str(include_str!("../../../contracts/native-client-v2.json"))
                .map_err(|_| MediaError::Device)?;
        let number = |value: &serde_json::Value| {
            value
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or(MediaError::Device)
        };
        let rate = number(&profile["audio"]["sample_rate_hz"])?;
        let frame = number(&profile["audio"]["max_frame_samples"])?;
        let cap = number(&profile["limits"]["max_utterance_samples"])?;
        if rate == 0 || frame == 0 || cap == 0 {
            return Err(MediaError::Device);
        }
        let token = NEXT_OWNER.fetch_add(1, Ordering::Relaxed);
        let began = Instant::now();
        let _ = writeln!(
            std::io::stdout(),
            "KIKI_MEDIA_PREPARE token={token} phase=create"
        );
        // SAFETY: validated scalar limits cross a synchronous constructor; Swift
        // returns a retained owner or null and receives no borrowed Rust pointer.
        let owner = unsafe { kiki_media_create(token, rate, frame, cap, 48_000, 256) };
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
            frame: frame as usize,
            operation: None,
            capture: None,
            output: None,
            retired_inputs: HashSet::new(),
            retired_outputs: HashSet::new(),
            queued: 0,
            played: 0,
            final_count: None,
        };
        // Preparation runs asynchronously on main. This wait is on the socket
        // worker, before hello media_ready, and never waits for permission UI.
        // Real-device session setup exceeded 300 ms with a valid granted route.
        // Keep this finite and below the worker's two-second retirement wait.
        let deadline = Instant::now() + Duration::from_millis(1500);
        while !media.is_ready() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        if !media.is_ready() {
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
        unsafe { kiki_media_ready(self.owner) == 1 }
    }
    pub(crate) fn is_capturing(&self) -> bool {
        self.capture.is_some()
    }
    fn check(&self, operation: &str) -> Result<(), MediaError> {
        if !self.is_ready() {
            return Err(MediaError::Device);
        }
        if self.operation.as_deref() != Some(operation) {
            return Err(MediaError::Identity);
        }
        Ok(())
    }
    pub(crate) fn new_operation(&mut self, operation: &str) -> Result<(), MediaError> {
        if !self.is_ready() {
            return Err(MediaError::Device);
        }
        if self.operation.is_some()
            || operation.len() != 32
            || !operation
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(MediaError::Identity);
        }
        self.operation = Some(operation.into());
        self.retired_inputs.clear();
        self.retired_outputs.clear();
        Ok(())
    }
    pub(crate) fn admit(&mut self, operation: &str, utterance: &str) -> Result<(), MediaError> {
        self.check(operation)?;
        if self.capture.is_some()
            || !valid_id(utterance)
            || self.retired_inputs.contains(utterance)
            || self.retired_inputs.len() >= 256
        {
            return Err(MediaError::Identity);
        }
        // SAFETY: this worker owns the live retained handle; Swift serializes
        // capture admission and borrows it only for this synchronous call.
        if unsafe { kiki_media_capture(self.owner, 1) } != 0 {
            return Err(MediaError::Stream);
        }
        self.capture = Some(utterance.into());
        Ok(())
    }
    pub(crate) fn drain_input(
        &mut self,
        operation: &str,
        utterance: &str,
    ) -> Result<Vec<Vec<i16>>, MediaError> {
        self.check(operation)?;
        if self.capture.as_deref() != Some(utterance) {
            return Err(MediaError::Identity);
        }
        self.read_frames()
    }
    fn read_frames(&mut self) -> Result<Vec<Vec<i16>>, MediaError> {
        let mut frames = Vec::new();
        for _ in 0..64 {
            let mut pcm = vec![0; self.frame];
            // SAFETY: the owned handle is live and pcm provides frame writable
            // samples; Swift bounds its write by capacity and retains no pointer.
            let count = unsafe { kiki_media_read(self.owner, pcm.as_mut_ptr(), self.frame as u32) };
            if count < 0 || count as usize > self.frame {
                return Err(MediaError::Loss);
            }
            if count == 0 {
                return Ok(frames);
            }
            pcm.truncate(count as usize);
            frames.push(pcm);
        }
        // A full bounded drain is valid; the native queue itself never exceeds 64 frames.
        Ok(frames)
    }
    pub(crate) fn release(
        &mut self,
        operation: &str,
        utterance: &str,
    ) -> Result<FinalAudio, MediaError> {
        self.check(operation)?;
        if self.capture.as_deref() != Some(utterance) {
            return Err(MediaError::Identity);
        }
        self.retired_inputs.insert(utterance.into());
        self.capture = None;
        // SAFETY: this worker owns the retained handle through synchronous
        // capture release; Swift serializes callbacks and retains no Rust state.
        if unsafe { kiki_media_capture(self.owner, 0) } != 0 {
            return Err(MediaError::Loss);
        }
        let frames = self.read_frames()?;
        Ok(FinalAudio {
            frames,
            // SAFETY: the retained handle remains owned by self; Swift locks
            // its scalar counter read and borrows no Rust memory.
            final_samples: unsafe { kiki_media_total(self.owner) },
        })
    }
    pub(crate) fn begin_output(&mut self, operation: &str, output: &str) -> Result<(), MediaError> {
        self.check(operation)?;
        if self.output.is_some()
            || !valid_id(output)
            || self.retired_outputs.contains(output)
            || self.retired_outputs.len() >= 256
        {
            return Err(MediaError::Identity);
        }
        // SAFETY: self exclusively owns the retained handle; synchronous Swift
        // output admission serializes native state and retains no Rust pointer.
        if unsafe { kiki_media_output(self.owner) } != 0 {
            return Err(MediaError::Stream);
        }
        self.output = Some(output.into());
        self.queued = 0;
        self.played = 0;
        self.final_count = None;
        Ok(())
    }
    fn check_output(&self, operation: &str, output: &str) -> Result<(), MediaError> {
        self.check(operation)?;
        if self.output.as_deref() != Some(output) || self.retired_outputs.contains(output) {
            return Err(MediaError::Retired);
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
        self.check_output(operation, output)?;
        if pcm.is_empty()
            || pcm.len() > self.frame
            || start != self.queued
            || self.final_count.is_some()
        {
            return Err(MediaError::Sequence);
        }
        // SAFETY: pcm is readable for its checked count throughout this call;
        // Swift copies samples before returning and self owns the live handle.
        if unsafe { kiki_media_queue(self.owner, pcm.as_ptr(), pcm.len() as u32, start) } != 0 {
            return Err(MediaError::Overflow);
        }
        self.queued += pcm.len() as u64;
        Ok(())
    }
    pub(crate) fn done_output(
        &mut self,
        operation: &str,
        output: &str,
        count: u64,
    ) -> Result<(), MediaError> {
        self.check_output(operation, output)?;
        if count != self.queued
            || self.final_count.is_some()
            // SAFETY: self owns the retained handle through this synchronous
            // scalar update; Swift serializes it with native callbacks.
            || unsafe { kiki_media_done(self.owner, count) } != 0
        {
            return Err(MediaError::Sequence);
        }
        self.final_count = Some(count);
        Ok(())
    }
    pub(crate) fn progress(&mut self) -> Result<Progress, MediaError> {
        let mut cursor = 0;
        // SAFETY: self owns the retained handle and cursor is writable for this
        // synchronous call; Swift neither retains nor asynchronously writes it.
        let result = unsafe { kiki_media_progress(self.owner, &mut cursor) };
        if result < 0 {
            return Err(MediaError::NoProgress);
        }
        if cursor < self.played || cursor > self.queued {
            return Err(MediaError::Timing);
        }
        self.played = cursor;
        Ok(Progress {
            cursor,
            complete: result == 1 && self.final_count == Some(cursor),
        })
    }
    pub(crate) fn finish_output(
        &mut self,
        operation: &str,
        output: &str,
    ) -> Result<(), MediaError> {
        self.check_output(operation, output)?;
        if !self.progress()?.complete {
            return Err(MediaError::Sequence);
        }
        // SAFETY: this worker exclusively owns the retained native handle;
        // stop_output is synchronous and retains no Rust pointer or buffer.
        unsafe {
            kiki_media_stop_output(self.owner);
        }
        if !self.is_ready() {
            return Err(MediaError::Device);
        }
        self.retired_outputs.insert(output.into());
        self.output = None;
        Ok(())
    }
    pub(crate) fn interrupt(&mut self, operation: &str, output: &str) -> Result<u64, MediaError> {
        // Retirement may already have revoked readiness; return only the last
        // measured prefix, never queued samples, and keep identity checks.
        if self.operation.as_deref() != Some(operation) || self.output.as_deref() != Some(output) {
            return Err(MediaError::Identity);
        }
        // SAFETY: self owns the retained handle even after readiness retirement;
        // Swift synchronously fences/stops output and retains no Rust pointer.
        let cursor = unsafe { kiki_media_stop_output(self.owner) }.min(self.queued);
        self.retired_outputs.insert(output.into());
        self.output = None;
        Ok(cursor)
    }
    pub(crate) fn end(&mut self) {
        // SAFETY: self still owns the retained handle; Swift serializes this
        // repeatable synchronous cleanup and retains no Rust pointer.
        unsafe {
            kiki_media_end(self.owner);
        }
        self.capture = None;
        self.output = None;
        self.operation = None;
    }
}
fn valid_id(id: &str) -> bool {
    id.parse::<i32>()
        .is_ok_and(|n| n > 0 && n.to_string() == id)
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
    let mut media = DeviceMedia {
        owner,
        token: 940 + u64::from(scenario),
        frame: 480,
        operation: Some(OP.into()),
        capture: None,
        output: Some("1".into()),
        retired_inputs: HashSet::new(),
        retired_outputs: HashSet::new(),
        queued: 100,
        played: 0,
        final_count: Some(100),
    };
    let correct = media.is_ready()
        && if scenario == 2 {
            media.interrupt(OP, "1").is_ok_and(|cursor| cursor == 100)
                && !media.is_ready()
                && media.output.is_none()
                && media.retired_outputs.contains("1")
        } else {
            let result = media.finish_output(OP, "1");
            let measured_drain = media.played == 100;
            if scenario == 0 {
                measured_drain
                    && matches!(result, Err(MediaError::Device))
                    && !media.is_ready()
                    && media.output.as_deref() == Some("1")
                    && !media.retired_outputs.contains("1")
            } else {
                measured_drain
                    && result.is_ok()
                    && media.is_ready()
                    && media.output.is_none()
                    && media.retired_outputs.contains("1")
            }
        };
    // Drop crosses the same native End/destroy boundary and releases the fixture.
    i32::from(correct)
}
