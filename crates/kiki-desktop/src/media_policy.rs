//! Logical native media policy shared by platform device owners.
//!
//! Device owners qualify playback evidence and stop native resources before
//! reconciling retirement. Submitted/dequeued samples are never played evidence.
use crate::error::NativeMediaError as MediaError;
use std::collections::HashSet;

pub(crate) const WIRE_RATE: u64 = 24_000;
pub(crate) const FRAME: usize = 480;
pub(crate) const INPUT_CAP: u64 = 480_000;
pub(crate) const OUTPUT_CAP: u64 = 48_000;
pub(crate) const RETIRED_CAP: usize = 256;
pub(crate) const PLAYBACK_STALL_TIMEOUT_NS: u64 = 2_000_000_000;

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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Progress {
    pub cursor: u64,
    pub complete: bool,
}

impl Progress {
    pub fn require_complete(self) -> Result<(), MediaError> {
        if !self.complete {
            return Err(MediaError::Sequence);
        }
        Ok(())
    }
}

pub(crate) struct OperationPolicy {
    pub operation: String,
    pub ended: bool,
    pub ready: bool,
    retired: HashSet<String>,
    retired_inputs: HashSet<String>,
}
impl OperationPolicy {
    pub fn ready() -> Self {
        Self {
            operation: String::new(),
            ended: true,
            ready: true,
            retired: HashSet::new(),
            retired_inputs: HashSet::new(),
        }
    }
    pub fn new_operation(&mut self, operation: &str, busy: bool) -> Result<(), MediaError> {
        if !valid_operation(operation) || operation == self.operation || !self.ended || busy {
            return Err(MediaError::Identity);
        }
        self.operation = operation.into();
        self.ended = false;
        self.retired.clear();
        self.retired_inputs.clear();
        Ok(())
    }
    pub fn admit_capture(
        &self,
        operation: &str,
        utterance: &str,
        busy: bool,
    ) -> Result<(), MediaError> {
        if self.ended
            || operation != self.operation
            || !valid_operation(operation)
            || !valid_media_id(utterance)
            || busy
            || self.retired_inputs.contains(utterance)
            || self.retired_inputs.len() >= RETIRED_CAP
        {
            return Err(MediaError::Identity);
        }
        Ok(())
    }
    pub fn check_output(&self, output: &str) -> Result<(), MediaError> {
        if self.retired.contains(output) {
            return Err(MediaError::Retired);
        }
        Ok(())
    }
    pub fn admit_output(
        &self,
        operation: &str,
        output: &str,
        ready: bool,
        busy: bool,
    ) -> Result<(), MediaError> {
        self.check_output(output)?;
        if !ready {
            return Err(MediaError::Device);
        }
        if self.retired.len() >= RETIRED_CAP {
            return Err(MediaError::Overflow);
        }
        if self.ended
            || !valid_operation(operation)
            || !valid_media_id(output)
            || operation != self.operation
            || busy
        {
            return Err(MediaError::Identity);
        }
        Ok(())
    }
    pub fn check_retirement(&self, output: &str) -> Result<(), MediaError> {
        self.check_output(output)?;
        if self.retired.len() >= RETIRED_CAP {
            return Err(MediaError::Overflow);
        }
        Ok(())
    }
    pub fn complete_output(
        &mut self,
        output: &str,
        cleanup_succeeded: bool,
    ) -> Result<(), MediaError> {
        self.retire_output(output);
        if !cleanup_succeeded {
            self.ready = false;
            return Err(MediaError::Stream);
        }
        Ok(())
    }
    pub fn retire_capture(&mut self, utterance: &str) {
        self.retired_inputs.insert(utterance.into());
    }
    pub fn retire_output(&mut self, output: &str) {
        self.retired.insert(output.into());
    }
}

/// Identity and wire-count reconciliation for an admitted capture use.
pub(crate) struct CapturePolicy {
    operation: String,
    pub utterance: String,
    delivered: u64,
}
impl CapturePolicy {
    pub fn new(operation: &str, utterance: &str) -> Result<Self, MediaError> {
        if !valid_operation(operation) || !valid_media_id(utterance) {
            return Err(MediaError::Identity);
        }
        Ok(Self {
            operation: operation.into(),
            utterance: utterance.into(),
            delivered: 0,
        })
    }
    pub fn check(&self, operation: &str, utterance: &str) -> Result<(), MediaError> {
        if operation != self.operation || utterance != self.utterance {
            return Err(MediaError::Identity);
        }
        Ok(())
    }
    pub fn account(
        &mut self,
        frames: &[Vec<i16>],
        final_count: Option<u64>,
    ) -> Result<(), MediaError> {
        let mut count = self.delivered;
        for (index, frame) in frames.iter().enumerate() {
            if frame.is_empty()
                || frame.len() > FRAME
                || (frame.len() != FRAME && (final_count.is_none() || index + 1 != frames.len()))
            {
                return Err(MediaError::Sequence);
            }
            count = count
                .checked_add(frame.len() as u64)
                .ok_or(MediaError::Overflow)?;
        }
        if count > INPUT_CAP {
            return Err(MediaError::Overflow);
        }
        if final_count.is_some_and(|expected| count != expected) {
            return Err(MediaError::Sequence);
        }
        self.delivered = count;
        Ok(())
    }
}

/// Framing of converted wire PCM. Conversion and raw device bounds stay local.
pub(crate) struct CaptureFrames {
    pub next_wire: u64,
    pub frames: Vec<Vec<i16>>,
    pub partial: Vec<i16>,
}
impl CaptureFrames {
    pub fn new() -> Self {
        Self {
            next_wire: 0,
            frames: Vec::new(),
            partial: Vec::with_capacity(FRAME),
        }
    }
    pub fn push(&mut self, sample: i16) -> Result<(), MediaError> {
        if self.next_wire >= INPUT_CAP {
            return Err(MediaError::Overflow);
        }
        self.partial.push(sample);
        self.next_wire += 1;
        if self.partial.len() == FRAME {
            self.frames.push(std::mem::replace(
                &mut self.partial,
                Vec::with_capacity(FRAME),
            ));
        }
        Ok(())
    }
    pub fn finish(mut self) -> FinalAudio {
        if !self.partial.is_empty() {
            self.frames.push(self.partial);
        }
        FinalAudio {
            frames: self.frames,
            final_samples: self.next_wire,
        }
    }
}

/// Bounded reconciliation of individually qualified native buffer completions.
/// Native owners retain generation fences; only the worker advances this prefix.
#[cfg(any(target_os = "ios", test))]
pub(crate) struct CompletionRanges {
    pending: std::collections::VecDeque<(u64, u64, Option<u64>)>,
    cursor: u64,
    completed_at_ns: Option<u64>,
}
#[cfg(any(target_os = "ios", test))]
impl CompletionRanges {
    pub fn new() -> Self {
        Self {
            pending: std::collections::VecDeque::new(),
            cursor: 0,
            completed_at_ns: None,
        }
    }
    pub fn admit(&mut self, start: u64, end: u64) -> Result<(), MediaError> {
        if self.pending.len() >= RETIRED_CAP {
            return Err(MediaError::Overflow);
        }
        if start != self.pending.back().map_or(self.cursor, |range| range.1) || end <= start {
            return Err(MediaError::Sequence);
        }
        self.pending.push_back((start, end, None));
        Ok(())
    }
    pub fn complete(
        &mut self,
        start: u64,
        end: u64,
        completed_at_ns: u64,
    ) -> Result<(u64, Option<u64>), MediaError> {
        if end <= self.cursor {
            return Ok((self.cursor, self.completed_at_ns));
        }
        let range = self
            .pending
            .iter_mut()
            .find(|range| range.0 == start && range.1 == end)
            .ok_or(MediaError::Timing)?;
        // Repeated evidence cannot refresh the original qualification time.
        range.2.get_or_insert(completed_at_ns);
        while self.pending.front().is_some_and(|range| range.2.is_some()) {
            let (_, end, completed) = self.pending.pop_front().unwrap();
            self.cursor = end;
            // Reordered callbacks advance only when the gap closes. The prefix
            // became contiguous at the latest qualifying callback in that prefix.
            self.completed_at_ns = Some(self.completed_at_ns.unwrap_or(0).max(completed.unwrap()));
        }
        Ok((self.cursor, self.completed_at_ns))
    }
}

/// One output use. Only qualified, current backend evidence may advance rendered.
pub(crate) struct PlaybackPolicy {
    pub operation: String,
    pub output: String,
    pub received: u64,
    pub rendered: u64,
    pub final_count: Option<u64>,
    pub wait_started_ns: Option<u64>,
    pub last_progress_ns: Option<u64>,
    pub revoked: bool,
    pub fault: Option<MediaError>,
    last_evidence_ns: Option<u64>,
    retired: bool,
}
impl PlaybackPolicy {
    pub fn new(operation: &str, output: &str) -> Result<Self, MediaError> {
        if !valid_operation(operation) || !valid_media_id(output) {
            return Err(MediaError::Identity);
        }
        Ok(Self {
            operation: operation.into(),
            output: output.into(),
            received: 0,
            rendered: 0,
            final_count: None,
            wait_started_ns: None,
            last_progress_ns: None,
            revoked: false,
            fault: None,
            last_evidence_ns: None,
            retired: false,
        })
    }
    pub fn check(&self, operation: &str, output: &str) -> Result<(), MediaError> {
        if self.retired {
            return Err(MediaError::Retired);
        }
        if self.revoked {
            return Err(self.fault.unwrap_or(MediaError::Retired));
        }
        self.check_identity(operation, output)
    }
    pub fn check_identity(&self, operation: &str, output: &str) -> Result<(), MediaError> {
        if operation != self.operation || output != self.output {
            return Err(MediaError::Identity);
        }
        Ok(())
    }
    pub fn fail<T>(&mut self, error: MediaError) -> Result<T, MediaError> {
        self.revoked = true;
        self.fault = Some(error);
        Err(error)
    }
    /// Validate before backend effects; commit only after bounded native enqueue.
    pub fn validate_queue(
        &mut self,
        operation: &str,
        output: &str,
        start: u64,
        length: usize,
    ) -> Result<u64, MediaError> {
        self.check(operation, output)?;
        if length == 0 || length > FRAME || self.final_count.is_some() || start != self.received {
            return self.fail(MediaError::Sequence);
        }
        let end = self
            .received
            .checked_add(length as u64)
            .ok_or(MediaError::Overflow)?;
        if end.checked_sub(self.rendered).ok_or(MediaError::Overflow)? > OUTPUT_CAP {
            return self.fail(MediaError::Overflow);
        }
        Ok(end)
    }
    pub fn commit_queue(&mut self, end: u64) {
        if self.received == self.rendered {
            self.wait_started_ns = None;
            self.last_progress_ns = None;
        }
        self.received = end;
    }
    pub fn done(&mut self, operation: &str, output: &str, count: u64) -> Result<(), MediaError> {
        self.check(operation, output)?;
        if self.final_count.is_some() || count != self.received {
            return self.fail(MediaError::Sequence);
        }
        self.final_count = Some(count);
        Ok(())
    }
    #[cfg(any(target_os = "macos", test))]
    pub fn observe(
        &mut self,
        operation: &str,
        output: &str,
        now_ns: u64,
        cursor: u64,
    ) -> Result<Progress, MediaError> {
        self.observe_qualified(operation, output, now_ns, cursor, Some(now_ns))
    }
    /// Poll time and native completion time share one monotonic clock domain.
    /// Delayed delivery must not turn old playback evidence into new progress.
    #[cfg(any(target_os = "macos", target_os = "ios", test))]
    pub fn observe_qualified(
        &mut self,
        operation: &str,
        output: &str,
        now_ns: u64,
        cursor: u64,
        completed_at_ns: Option<u64>,
    ) -> Result<Progress, MediaError> {
        let progress = self.observe_position(operation, output, now_ns, cursor, completed_at_ns)?;
        if self.received > self.rendered {
            let base = self
                .last_progress_ns
                .unwrap_or(*self.wait_started_ns.get_or_insert(now_ns));
            if now_ns.saturating_sub(base) >= PLAYBACK_STALL_TIMEOUT_NS {
                return self.fail(MediaError::NoProgress);
            }
        }
        Ok(progress)
    }
    #[cfg(windows)]
    pub fn observe_estimated(
        &mut self,
        operation: &str,
        output: &str,
        now_ns: u64,
        cursor: u64,
    ) -> Result<Progress, MediaError> {
        self.observe_position(operation, output, now_ns, cursor, Some(now_ns))
    }
    fn observe_position(
        &mut self,
        operation: &str,
        output: &str,
        now_ns: u64,
        cursor: u64,
        completed_at_ns: Option<u64>,
    ) -> Result<Progress, MediaError> {
        self.check(operation, output)?;
        if self.last_evidence_ns.is_some_and(|last| now_ns < last)
            || cursor < self.rendered
            || cursor > self.received
        {
            return self.fail(MediaError::Timing);
        }
        if cursor > self.rendered {
            let Some(completed) = completed_at_ns else {
                return self.fail(MediaError::Timing);
            };
            if completed > now_ns
                || self.last_progress_ns.is_some_and(|last| completed < last)
                || self.wait_started_ns.is_some_and(|start| completed < start)
            {
                return self.fail(MediaError::Timing);
            }
            self.last_progress_ns = Some(completed);
        }
        self.last_evidence_ns = Some(now_ns);
        self.rendered = cursor;
        Ok(Progress {
            cursor: self.rendered,
            complete: self.final_count == Some(self.received) && self.rendered == self.received,
        })
    }
    pub fn retire(&mut self, operation: &str, output: &str) -> Result<u64, MediaError> {
        if self.retired {
            return Err(MediaError::Retired);
        }
        self.check_identity(operation, output)?;
        self.retired = true;
        self.revoked = true;
        self.fault = None;
        Ok(self.rendered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const OP: &str = "0123456789abcdef0123456789abcdef";
    const NEXT: &str = "1123456789abcdef0123456789abcdef";

    fn queue(policy: &mut PlaybackPolicy, start: u64, length: usize) -> Result<(), MediaError> {
        let end = policy.validate_queue(OP, "1", start, length)?;
        policy.commit_queue(end);
        Ok(())
    }

    #[test]
    fn qualified_ranges_reconcile_only_contiguous_prefix_and_ignore_duplicates() {
        let mut ranges = CompletionRanges::new();
        ranges.admit(0, 480).unwrap();
        ranges.admit(480, 960).unwrap();
        assert_eq!(ranges.complete(480, 960, 20), Ok((0, None)));
        assert_eq!(ranges.complete(480, 960, 30), Ok((0, None)));
        assert_eq!(ranges.complete(0, 480, 10), Ok((960, Some(20))));
        assert_eq!(ranges.complete(0, 480, 40), Ok((960, Some(20))));
        assert_eq!(ranges.complete(960, 961, 50), Err(MediaError::Timing));
        // Retained ranges stay bounded even when later native callbacks complete.
        let mut ranges = CompletionRanges::new();
        for index in 0..RETIRED_CAP as u64 {
            ranges.admit(index, index + 1).unwrap();
        }
        assert_eq!(ranges.admit(256, 257), Err(MediaError::Overflow));
    }

    #[test]
    fn delayed_qualified_prefix_does_not_extend_stalled_suffix_deadline() {
        let mut policy = PlaybackPolicy::new(OP, "1").unwrap();
        queue(&mut policy, 0, 100).unwrap();
        queue(&mut policy, 100, 100).unwrap();
        policy.wait_started_ns = Some(0);
        assert_eq!(
            policy.observe_qualified(OP, "1", 3_000_000_000, 100, Some(20_000_000)),
            Err(MediaError::NoProgress)
        );
        assert_eq!(policy.rendered, 100);
        assert_eq!(policy.last_progress_ns, Some(20_000_000));
    }

    #[test]
    fn qualified_prefix_rejects_missing_future_and_regressed_completion_time() {
        for completion in [None, Some(101), Some(9)] {
            let mut policy = PlaybackPolicy::new(OP, "1").unwrap();
            queue(&mut policy, 0, 100).unwrap();
            policy.wait_started_ns = Some(10);
            assert_eq!(
                policy.observe_qualified(OP, "1", 100, 50, completion),
                Err(MediaError::Timing)
            );
            assert_eq!(policy.rendered, 0);
        }
        let mut policy = PlaybackPolicy::new(OP, "1").unwrap();
        queue(&mut policy, 0, 100).unwrap();
        policy
            .observe_qualified(OP, "1", 100, 50, Some(50))
            .unwrap();
        assert_eq!(
            policy.observe_qualified(OP, "1", 110, 100, Some(49)),
            Err(MediaError::Timing)
        );
        assert_eq!(policy.rendered, 50);
    }

    #[test]
    fn repeated_ptt_requires_fresh_uses_and_new_operation_clears_retirements() {
        let mut policy = OperationPolicy::ready();
        policy.new_operation(OP, false).unwrap();
        for id in ["1", "2"] {
            policy.admit_capture(OP, id, false).unwrap();
            policy.retire_capture(id);
            assert_eq!(
                policy.admit_capture(OP, id, false),
                Err(MediaError::Identity)
            );
        }
        assert_eq!(
            policy.admit_capture(NEXT, "3", false),
            Err(MediaError::Identity)
        );
        for id in ["", "0", "01", "2147483648"] {
            assert_eq!(
                policy.admit_capture(OP, id, false),
                Err(MediaError::Identity)
            );
            assert_eq!(
                policy.admit_output(OP, id, true, false),
                Err(MediaError::Identity)
            );
        }
        policy.ended = true;
        policy.new_operation(NEXT, false).unwrap();
        policy.admit_capture(NEXT, "1", false).unwrap();
    }

    #[test]
    fn capture_framing_and_streamed_count_preserve_exact_partial_final() {
        let mut wire = CaptureFrames::new();
        for sample in 0..967 {
            wire.push(sample).unwrap();
        }
        let audio = wire.finish();
        assert_eq!(
            audio.frames.iter().map(Vec::len).collect::<Vec<_>>(),
            [480, 480, 7]
        );
        let mut capture = CapturePolicy::new(OP, "1").unwrap();
        capture.check(OP, "1").unwrap();
        assert_eq!(capture.check(NEXT, "1"), Err(MediaError::Identity));
        capture.account(&audio.frames[..2], None).unwrap();
        capture.account(&audio.frames[2..], Some(967)).unwrap();
        assert_eq!(capture.delivered, 967);
    }

    #[test]
    fn capture_rejects_nonfinal_partial_and_mismatched_final_without_accounting() {
        let mut capture = CapturePolicy::new(OP, "1").unwrap();
        assert_eq!(
            capture.account(&[vec![1; 7]], None),
            Err(MediaError::Sequence)
        );
        assert_eq!(
            capture.account(&[vec![1; 7]], Some(8)),
            Err(MediaError::Sequence)
        );
        assert_eq!(capture.delivered, 0);
        capture.account(&[vec![1; 7]], Some(7)).unwrap();
    }

    #[test]
    fn playback_rejects_gap_overlap_oversize_and_final_mismatch() {
        for start in [0, 2] {
            let mut policy = PlaybackPolicy::new(OP, "1").unwrap();
            queue(&mut policy, 0, 1).unwrap();
            assert_eq!(queue(&mut policy, start, 1), Err(MediaError::Sequence));
        }
        let mut policy = PlaybackPolicy::new(OP, "1").unwrap();
        assert_eq!(queue(&mut policy, 0, FRAME + 1), Err(MediaError::Sequence));
        let mut policy = PlaybackPolicy::new(OP, "1").unwrap();
        queue(&mut policy, 0, 7).unwrap();
        assert_eq!(policy.done(OP, "1", 8), Err(MediaError::Sequence));
    }

    #[test]
    fn playback_bounds_outstanding_wire_samples_and_admits_after_qualified_progress() {
        let mut policy = PlaybackPolicy::new(OP, "1").unwrap();
        for start in (0..OUTPUT_CAP).step_by(FRAME) {
            queue(&mut policy, start, FRAME).unwrap();
        }
        assert_eq!(queue(&mut policy, OUTPUT_CAP, 1), Err(MediaError::Overflow));
        let mut policy = PlaybackPolicy::new(OP, "1").unwrap();
        queue(&mut policy, 0, FRAME).unwrap();
        policy.observe(OP, "1", 10, FRAME as u64).unwrap();
        queue(&mut policy, FRAME as u64, FRAME).unwrap();
    }

    #[test]
    fn stale_identity_and_regressing_evidence_cannot_advance_playback() {
        let mut policy = PlaybackPolicy::new(OP, "1").unwrap();
        queue(&mut policy, 0, 7).unwrap();
        assert_eq!(policy.observe(NEXT, "1", 10, 7), Err(MediaError::Identity));
        assert_eq!(policy.observe(OP, "2", 10, 7), Err(MediaError::Identity));
        assert_eq!(policy.rendered, 0);
        policy.observe(OP, "1", 10, 3).unwrap();
        assert_eq!(policy.observe(OP, "1", 9, 7), Err(MediaError::Timing));
        assert_eq!(policy.rendered, 3);
        let mut policy = PlaybackPolicy::new(OP, "1").unwrap();
        queue(&mut policy, 0, 7).unwrap();
        policy.observe(OP, "1", 10, 3).unwrap();
        assert_eq!(policy.observe(OP, "1", 11, 2), Err(MediaError::Timing));
        assert_eq!(policy.rendered, 3);
    }

    #[test]
    fn repeated_observations_do_not_extend_no_progress_deadline() {
        let mut policy = PlaybackPolicy::new(OP, "1").unwrap();
        queue(&mut policy, 0, 7).unwrap();
        for tick in 0..20 {
            policy.observe(OP, "1", tick * 100_000_000, 0).unwrap();
        }
        assert_eq!(
            policy.observe(OP, "1", 2_000_000_000, 0),
            Err(MediaError::NoProgress)
        );
    }

    #[test]
    fn final_count_and_played_evidence_require_successful_cleanup_for_completion() {
        for cleanup in [true, false] {
            let mut operation = OperationPolicy::ready();
            operation.new_operation(OP, false).unwrap();
            operation.admit_output(OP, "1", true, false).unwrap();
            let mut policy = PlaybackPolicy::new(OP, "1").unwrap();
            queue(&mut policy, 0, 7).unwrap();
            policy.done(OP, "1", 7).unwrap();
            // Queueing and final submission supply no playback evidence.
            assert_eq!(
                policy.observe(OP, "1", 0, 0).unwrap().require_complete(),
                Err(MediaError::Sequence)
            );
            policy
                .observe(OP, "1", 10, 7)
                .unwrap()
                .require_complete()
                .unwrap();
            assert_eq!(
                operation.complete_output("1", cleanup),
                if cleanup {
                    Ok(())
                } else {
                    Err(MediaError::Stream)
                }
            );
            assert_eq!(operation.ready, cleanup);
            assert_eq!(
                operation.admit_output(OP, "1", true, false),
                Err(MediaError::Retired)
            );
            assert_eq!(policy.retire(OP, "1"), Ok(7));
            assert_eq!(policy.observe(OP, "1", 11, 7), Err(MediaError::Retired));
            assert_eq!(policy.done(OP, "1", 7), Err(MediaError::Retired));
        }
    }
}
