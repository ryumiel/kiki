//! Input admission and ordered upload progress for one native client worker.
use crate::media_policy::{FinalAudio, INPUT_CAP};
use std::collections::VecDeque;
use std::time::Instant;

#[derive(Default)]
pub(super) struct Capture {
    pending: Option<i32>,
    pressed: Option<i32>,
    desired: bool,
    held_since: Option<Instant>,
    capture_id: i32,
    discarded: bool,
    captured: u64,
    upload: Option<Upload>,
}

struct Upload {
    utterance: i32,
    frames: VecDeque<Vec<i16>>,
    final_count: Option<u64>,
    sent: u64,
}

impl Upload {
    fn new(utterance: i32) -> Self {
        Self {
            utterance,
            frames: VecDeque::new(),
            final_count: None,
            sent: 0,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Admission {
    Granted,
    Denied,
    AbortLateGrant,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Delivery<'a> {
    Audio {
        utterance: i32,
        start: u64,
        samples: &'a [i16],
    },
    Release {
        utterance: i32,
        count: u64,
    },
}

impl Capture {
    pub(super) fn pending(&self) -> Option<i32> {
        self.pending
    }
    pub(super) fn pressed(&self) -> Option<i32> {
        self.pressed
    }
    pub(super) fn holding(&self) -> bool {
        self.desired
    }
    pub(super) fn hold(&mut self, pressed: bool) {
        self.desired = pressed;
    }
    pub(super) fn request(&mut self, id: i32) {
        self.pending = Some(id);
    }
    pub(super) fn settle_request(&mut self) {
        self.pending = None;
    }
    pub(super) fn admit(&mut self, utterance: i32) {
        self.pressed = Some(utterance);
    }
    pub(super) fn capturing(&mut self, now: Instant) {
        self.held_since = Some(now);
    }
    pub(super) fn held_since(&self) -> Option<Instant> {
        self.held_since
    }
    pub(super) fn release(&mut self) -> Option<i32> {
        let utterance = self.pressed.take()?;
        self.held_since = None;
        Some(utterance)
    }
    pub(super) fn capture_id(&self) -> i32 {
        self.capture_id
    }
    pub(super) fn set_capture_id(&mut self, id: i32) {
        self.capture_id = id;
    }
    #[cfg(all(test, windows))]
    pub(super) fn discarding(&self) -> bool {
        self.discarded
    }
    pub(super) fn resolve_request(&mut self, granted: bool) -> Admission {
        self.pending = None;
        let discarded = std::mem::take(&mut self.discarded);
        match (granted, discarded) {
            (false, _) => Admission::Denied,
            (true, true) => Admission::AbortLateGrant,
            (true, false) => Admission::Granted,
        }
    }

    pub(super) fn can_press(&self) -> bool {
        self.pressed.is_none()
            && !self.discarded
            && (self.upload.is_none() || self.pending.is_some())
    }

    pub(super) fn begin_upload(&mut self, utterance: i32) {
        self.captured = 0;
        self.upload = Some(Upload::new(utterance));
    }

    pub(super) fn resume_upload(&mut self) {
        if let Some(upload) = &mut self.upload {
            upload.final_count = None;
        }
    }

    pub(super) fn utterance(&self) -> Option<i32> {
        self.upload.as_ref().map(|u| u.utterance)
    }

    pub(super) fn buffer(&mut self, frames: Vec<Vec<i16>>, v3: bool) -> Result<(), &'static str> {
        if v3 {
            self.captured += frames.iter().map(|frame| frame.len() as u64).sum::<u64>();
            if self.captured > INPUT_CAP {
                return Err("capture sample limit exceeded");
            }
        }
        if let Some(upload) = &mut self.upload {
            if !v3 && upload.frames.len() + frames.len() > 64 {
                return Err("capture upload capacity exhausted");
            }
            upload.frames.extend(frames);
        }
        Ok(())
    }

    pub(super) fn finish_buffered(&mut self) {
        if let Some(upload) = &mut self.upload {
            upload.final_count = Some(self.captured);
        }
    }

    pub(super) fn finish_legacy(&mut self, utterance: i32, audio: FinalAudio) {
        let upload = self.upload.get_or_insert_with(|| Upload::new(utterance));
        upload.frames.extend(audio.frames);
        upload.final_count = Some(audio.final_samples);
    }

    pub(super) fn next_delivery(&self) -> Result<Option<Delivery<'_>>, &'static str> {
        let Some(upload) = self.upload.as_ref().filter(|_| self.pending.is_none()) else {
            return Ok(None);
        };
        if let Some(samples) = upload.frames.front() {
            return Ok(Some(Delivery::Audio {
                utterance: upload.utterance,
                start: upload.sent,
                samples,
            }));
        }
        let Some(count) = upload.final_count else {
            return Ok(None);
        };
        if count != upload.sent {
            return Err("capture count mismatch");
        }
        Ok(Some(Delivery::Release {
            utterance: upload.utterance,
            count,
        }))
    }

    pub(super) fn audio_queued(&mut self) {
        if let Some(upload) = self.upload.as_mut() {
            if let Some(frame) = upload.frames.pop_front() {
                upload.sent += frame.len() as u64;
            }
        }
    }

    pub(super) fn clear_upload(&mut self) {
        self.upload = None;
    }

    pub(super) fn abort(&mut self) -> Option<i32> {
        self.pressed = None;
        self.held_since = None;
        self.upload.take().map(|u| u.utterance)
    }

    pub(super) fn retire_pending(&mut self) -> Option<i32> {
        let utterance = self.abort();
        if utterance.is_some() && self.pending.is_some() {
            self.discarded = true;
        }
        utterance
    }

    pub(super) fn end(&mut self) {
        *self = Self {
            capture_id: self.capture_id,
            ..Self::default()
        };
    }
    #[cfg(all(test, target_os = "macos"))]
    pub(super) fn queued_frames(&self) -> usize {
        self.upload.as_ref().map_or(0, |u| u.frames.len())
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn early_release_waits_for_admission_then_retries_the_same_samples() {
        let mut capture = Capture::default();
        capture.begin_upload(7);
        capture.request(10);
        capture.admit(7);
        capture.buffer(vec![vec![1, -2]], true).unwrap();
        assert_eq!(capture.release(), Some(7));
        capture.buffer(vec![vec![3]], true).unwrap();
        capture.finish_buffered();
        assert_eq!(capture.next_delivery().unwrap(), None);
        assert_eq!(capture.release(), None);

        assert_eq!(capture.resolve_request(true), Admission::Granted);
        for (start, samples) in [(0, &[1, -2][..]), (2, &[3][..])] {
            let expected = Some(Delivery::Audio {
                utterance: 7,
                start,
                samples,
            });
            assert_eq!(capture.next_delivery().unwrap(), expected);
            assert_eq!(capture.next_delivery().unwrap(), expected);
            capture.audio_queued();
        }
        assert_eq!(
            capture.next_delivery().unwrap(),
            Some(Delivery::Release {
                utterance: 7,
                count: 3
            })
        );
        capture.clear_upload();
        assert_eq!(capture.next_delivery().unwrap(), None);
    }

    #[test]
    fn denial_and_abort_discard_unsubmitted_samples_and_fence_late_grants() {
        let mut capture = Capture::default();
        capture.begin_upload(7);
        capture.request(10);
        capture.buffer(vec![vec![1, 2]], true).unwrap();
        assert_eq!(capture.resolve_request(false), Admission::Denied);
        assert_eq!(capture.retire_pending(), Some(7));
        assert_eq!(capture.next_delivery().unwrap(), None);

        capture.begin_upload(8);
        capture.request(11);
        capture.buffer(vec![vec![3]], true).unwrap();
        assert_eq!(capture.retire_pending(), Some(8));
        assert!(!capture.can_press());
        assert_eq!(capture.resolve_request(true), Admission::AbortLateGrant);
        assert!(capture.can_press());

        capture.begin_upload(9);
        capture.buffer(vec![vec![4], vec![5]], false).unwrap();
        assert_eq!(
            capture.next_delivery().unwrap(),
            Some(Delivery::Audio {
                utterance: 9,
                start: 0,
                samples: &[4]
            })
        );
        capture.audio_queued();
        assert_eq!(capture.abort(), Some(9));
        assert_eq!(capture.next_delivery().unwrap(), None);
        assert_eq!(capture.abort(), None);
    }
}
