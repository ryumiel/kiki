//! In-memory evidence of bounded capture sequence gaps for one producer registration.

pub const WINDOW_WIDTH: u64 = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GapStatus {
    Detected,
    Resolved,
    Confirmed,
}

/// Inclusive bounds in a single registration's capture sequence space.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct GapChange {
    pub first: u64,
    pub last: u64,
    pub status: GapStatus,
}

/// Pending intervals are bounded by the reordering window. Even a jump to
/// the maximum wire sequence requires only one interval, never one per number.
#[derive(Debug, Default, Clone)]
pub struct SequenceGaps {
    highest: Option<u64>,
    lowest: u64,
    pending: Vec<(u64, u64)>,
}

impl SequenceGaps {
    pub fn pending_ranges(&self) -> &[(u64, u64)] {
        &self.pending
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn observe(&mut self, sequence: u64) -> Vec<GapChange> {
        let Some(highest) = self.highest else {
            self.highest = Some(sequence);
            self.lowest = sequence;
            return Vec::new();
        };
        let mut changes = Vec::new();
        if sequence > highest {
            self.highest = Some(sequence);
            if sequence - highest > 1 {
                let (first, last) = (highest + 1, sequence - 1);
                self.pending.push((first, last));
                changes.push(GapChange {
                    first,
                    last,
                    status: GapStatus::Detected,
                });
            }
            let floor = sequence.saturating_sub(WINDOW_WIDTH - 1);
            self.pending.retain_mut(|(first, last)| {
                if *first < floor {
                    changes.push(GapChange {
                        first: *first,
                        last: (*last).min(floor - 1),
                        status: GapStatus::Confirmed,
                    });
                    *first = floor;
                }
                *first <= *last
            });
        } else if sequence < self.lowest && highest - sequence < WINDOW_WIDTH {
            // Reordering can reveal an earlier lower bound after the first receipt.
            if self.lowest - sequence > 1 {
                let (first, last) = (sequence + 1, self.lowest - 1);
                self.pending.insert(0, (first, last));
                changes.push(GapChange {
                    first,
                    last,
                    status: GapStatus::Detected,
                });
            }
            self.lowest = sequence;
        } else if let Some(index) = self
            .pending
            .iter()
            .position(|&(first, last)| (first..=last).contains(&sequence))
        {
            let (first, last) = self.pending.remove(index);
            if sequence < last {
                self.pending.insert(index, (sequence + 1, last));
            }
            if sequence > first {
                self.pending.insert(index, (first, sequence - 1));
            }
            changes.push(GapChange {
                first: sequence,
                last: sequence,
                status: GapStatus::Resolved,
            });
        }
        changes
    }

    /// Finalize only gaps with observed bounds. A silent tail has unknown length.
    pub fn close(&mut self) -> Vec<GapChange> {
        self.highest = None;
        self.pending
            .drain(..)
            .map(|(first, last)| GapChange {
                first,
                last,
                status: GapStatus::Confirmed,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(first: u64, last: u64, status: GapStatus) -> GapChange {
        GapChange {
            first,
            last,
            status,
        }
    }

    #[test]
    fn reordered_radio_resolves_only_observed_numbers_before_revocation() {
        let mut gaps = SequenceGaps::default();
        assert!(gaps.observe(41).is_empty());
        assert_eq!(gaps.observe(44), [change(42, 43, GapStatus::Detected)]);
        assert_eq!(gaps.observe(43), [change(43, 43, GapStatus::Resolved)]);
        assert!(gaps.observe(43).is_empty());
        assert_eq!(gaps.close(), [change(42, 42, GapStatus::Confirmed)]);
        assert!(gaps.close().is_empty());
        assert!(gaps.observe(1).is_empty());
    }

    #[test]
    fn delayed_lower_bound_reveals_a_gap_before_the_first_arrival() {
        let mut gaps = SequenceGaps::default();
        gaps.observe(44);
        assert_eq!(gaps.observe(41), [change(42, 43, GapStatus::Detected)]);
        assert_eq!(gaps.observe(42), [change(42, 42, GapStatus::Resolved)]);
        assert_eq!(gaps.close(), [change(43, 43, GapStatus::Confirmed)]);
    }

    #[test]
    fn large_jump_expires_only_the_part_outside_the_reordering_window() {
        let mut gaps = SequenceGaps::default();
        gaps.observe(1);
        assert_eq!(
            gaps.observe(10_000),
            [
                change(2, 9999, GapStatus::Detected),
                change(2, 8976, GapStatus::Confirmed),
            ]
        );
        assert!(gaps.observe(8976).is_empty());
        assert_eq!(
            gaps.observe(8977),
            [change(8977, 8977, GapStatus::Resolved)]
        );
        assert_eq!(
            gaps.observe(9000),
            [change(9000, 9000, GapStatus::Resolved)]
        );
        assert_eq!(
            gaps.close(),
            [
                change(8978, 8999, GapStatus::Confirmed),
                change(9001, 9999, GapStatus::Confirmed)
            ]
        );
    }
}
