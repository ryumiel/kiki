//! Logical playback state for one native client worker.
use crate::media_policy::{Progress, FRAME, OUTPUT_CAP};
use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

const MAX_BUFFERED: usize = 2_880_000;

pub(super) struct Output {
    pub(super) id: i32,
    pub(super) count: u64,
    pub(super) played: u64,
    pub(super) done: bool,
    last_report: Instant,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Receipt {
    pub(super) report: bool,
    pub(super) complete: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Delivery {
    Audio(i32, u64, Vec<i16>),
    Finish(i32, u64),
}

#[derive(Default)]
pub(super) struct Playback {
    active: Option<Output>,
    retired: HashSet<i32>,
    samples: VecDeque<i16>,
    final_count: Option<u64>,
}

impl Playback {
    pub(super) fn active(&self) -> Option<&Output> {
        self.active.as_ref()
    }

    pub(super) fn is_retired(&self, id: i32) -> bool {
        self.retired.contains(&id)
    }

    pub(super) fn new_operation(&mut self) {
        self.retired.clear();
    }

    pub(super) fn begin(&mut self, id: i32, now: Instant) {
        self.active = Some(Output {
            id,
            count: 0,
            played: 0,
            done: false,
            last_report: now,
        });
    }

    pub(super) fn accept(
        &mut self,
        id: i32,
        start: u64,
        pcm: &[i16],
        buffered: bool,
    ) -> Result<(), &'static str> {
        if self
            .active()
            .is_none_or(|o| o.id != id || o.done || o.count + self.samples.len() as u64 != start)
        {
            return Err("output sequence failed");
        }
        if buffered {
            if self.final_count.is_some() || self.samples.len() + pcm.len() > MAX_BUFFERED {
                return Err("v3 playback buffer capacity or sequence exceeded");
            }
            self.samples.extend(pcm);
        }
        Ok(())
    }

    pub(super) fn queued(&mut self, count: usize) {
        if let Some(output) = &mut self.active {
            output.count += count as u64;
        }
    }

    pub(super) fn buffer_end(&mut self, id: i32, count: u64) -> bool {
        if self.final_count.is_some()
            || self.active().is_none_or(|o| {
                o.id != id || o.done || o.count + self.samples.len() as u64 != count
            })
        {
            return false;
        }
        self.final_count = Some(count);
        true
    }

    pub(super) fn next_delivery(&mut self) -> Option<Delivery> {
        let output = self.active.as_ref()?;
        if self.samples.is_empty() {
            return self
                .final_count
                .take()
                .map(|count| Delivery::Finish(output.id, count));
        }
        let free = OUTPUT_CAP.saturating_sub(output.count - output.played) as usize;
        let count = self.samples.len().min(FRAME).min(free);
        (count > 0).then(|| {
            Delivery::Audio(
                output.id,
                output.count,
                self.samples.drain(..count).collect(),
            )
        })
    }

    pub(super) fn finished_input(&mut self) {
        if let Some(output) = &mut self.active {
            output.done = true;
        }
    }

    // The worker samples the current device synchronously. The identity also fences
    // observations collected for a stream which has since been interrupted.
    pub(super) fn observe(
        &mut self,
        id: i32,
        progress: Progress,
        now: Instant,
    ) -> Result<Option<Receipt>, &'static str> {
        let Some(output) = self.active.as_mut().filter(|o| o.id == id) else {
            return Ok(None);
        };
        if progress.cursor < output.played || progress.cursor > output.count {
            return Err("device cursor regressed");
        }
        let complete = progress.complete && output.done && progress.cursor == output.count;
        let report = progress.cursor > output.played
            || complete
            || now.duration_since(output.last_report) >= Duration::from_millis(100);
        output.played = progress.cursor;
        if report {
            output.last_report = now;
        }
        Ok(Some(Receipt { report, complete }))
    }

    pub(super) fn retire(&mut self) -> Option<Output> {
        self.samples.clear();
        self.final_count = None;
        let output = self.active.take()?;
        self.retired.insert(output.id);
        Some(output)
    }

    #[cfg(test)]
    pub(super) fn buffered_samples(&self) -> usize {
        self.samples.len()
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retirement_discards_the_backlog_and_late_completion_of_the_old_output() {
        let now = Instant::now();
        let mut playback = Playback::default();
        playback.begin(7, now);
        playback.accept(7, 0, &[1; FRAME + 1], true).unwrap();
        assert!(playback.buffer_end(7, (FRAME + 1) as u64));
        assert_eq!(
            playback.next_delivery(),
            Some(Delivery::Audio(7, 0, vec![1; FRAME]))
        );
        playback.queued(FRAME);
        let partial = Progress {
            cursor: 3,
            complete: false,
        };
        assert_eq!(
            playback.observe(7, partial, now).unwrap(),
            Some(Receipt {
                report: true,
                complete: false
            })
        );
        assert_eq!(playback.retire().unwrap().played, 3);
        assert!(playback.is_retired(7));
        assert_eq!(playback.buffered_samples(), 0);
        assert_eq!(playback.next_delivery(), None);

        playback.begin(8, now);
        playback.accept(8, 0, &[9], true).unwrap();
        assert!(playback.buffer_end(8, 1));
        assert_eq!(
            playback.next_delivery(),
            Some(Delivery::Audio(8, 0, vec![9]))
        );
        playback.queued(1);
        assert_eq!(playback.next_delivery(), Some(Delivery::Finish(8, 1)));
        playback.finished_input();
        let finished = Progress {
            cursor: 1,
            complete: true,
        };
        assert_eq!(playback.observe(7, finished, now).unwrap(), None);
        assert_eq!(playback.active().unwrap().played, 0);
        assert_eq!(
            playback.observe(8, finished, now).unwrap(),
            Some(Receipt {
                report: true,
                complete: true
            })
        );
        playback.retire();
        assert_eq!(playback.observe(8, finished, now).unwrap(), None);
    }
}
