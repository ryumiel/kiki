use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

#[derive(Debug, Default)]
pub(super) struct MissionTimers {
    elapsed: Option<(u64, f64, Instant)>,
    sequence: u64,
    completions: VecDeque<(u64, String)>,
    generation: Option<u64>,
    timers: HashMap<String, (u64, f64)>,
}

impl MissionTimers {
    pub(super) fn observe(&mut self, generation: u64, elapsed: Option<f64>) -> Vec<String> {
        if self.generation != Some(generation) {
            self.timers.clear();
            self.completions.clear();
            self.generation = Some(generation);
        }
        self.elapsed = elapsed
            .filter(|value| value.is_finite() && *value >= 0.0)
            .map(|value| (generation, value, Instant::now()));
        let Some((_, elapsed, _)) = self.elapsed else {
            return Vec::new();
        };
        let mut expired = Vec::new();
        self.timers.retain(|id, (_, deadline)| {
            if elapsed >= *deadline {
                expired.push(id.clone());
                false
            } else {
                true
            }
        });
        expired.sort();
        for id in &expired {
            self.sequence = self.sequence.saturating_add(1);
            self.completions.push_back((self.sequence, id.clone()));
            if self.completions.len() > 128 {
                self.completions.pop_front();
            }
        }
        expired
    }

    pub(super) fn start(&mut self, generation: u64, duration: u64) -> Option<String> {
        let (observed_generation, elapsed, observed_at) = self.elapsed?;
        if observed_generation != generation
            || duration == 0
            || observed_at.elapsed()
                > Duration::from_secs(kiki_core::world_model_types::SOURCE_STALE_AFTER_SECS)
        {
            return None;
        }
        let deadline = elapsed + duration as f64;
        if !deadline.is_finite() {
            return None;
        }
        let id = format!("mission-timer-{}", uuid::Uuid::new_v4());
        self.timers.insert(id.clone(), (generation, deadline));
        Some(id)
    }

    pub(super) fn cancel(&mut self, generation: u64, id: &str) -> bool {
        if self
            .timers
            .get(id)
            .is_some_and(|(owner, _)| *owner == generation)
        {
            self.timers.remove(id);
            true
        } else {
            false
        }
    }

    pub(super) fn completions(&self, generation: u64) -> Vec<(u64, String)> {
        if self.generation != Some(generation) {
            return Vec::new();
        }
        self.completions.iter().cloned().collect()
    }

    pub(super) fn invalidate_clock(&mut self) {
        self.elapsed = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_mission_clock_advance_expires_once() {
        let mut timers = MissionTimers::default();
        timers.observe(1, Some(1200.0));
        let id = timers.start(1, 300).unwrap();
        assert!(timers.observe(1, Some(1200.0)).is_empty());
        assert!(timers.observe(1, Some(1499.0)).is_empty());
        assert_eq!(timers.observe(1, Some(1503.0)), vec![id]);
        assert!(timers.observe(1, Some(1504.0)).is_empty());
    }

    #[test]
    fn cancellation_and_mission_change_prevent_expiry() {
        let mut timers = MissionTimers::default();
        timers.observe(1, Some(10.0));
        let cancelled = timers.start(1, 1).unwrap();
        assert!(timers.cancel(1, &cancelled));
        let old = timers.start(1, 1).unwrap();
        assert!(timers.observe(2, Some(50.0)).is_empty());
        assert!(!timers.cancel(2, &old));
        timers.invalidate_clock();
        assert!(timers.start(2, 1).is_none());
    }

    #[test]
    fn snapshot_recovers_only_current_mission_completions() {
        let mut world = super::super::WorldModel::default();
        world.context.active("mission-one", Some("player-one"));
        world.observe_mission_clock(Some(0.0), Some(1200.0));
        let id = world.start_mission_timer(300).unwrap();
        world.observe_mission_clock(Some(0.0), Some(1503.0));
        let snapshot = world.context_snapshot();
        assert_eq!(snapshot.mission_timer_completions, vec![id]);
        let serialized = serde_json::to_value(snapshot).unwrap();
        assert!(serialized["mission_timer_completions"].is_array());
        world.context.active("mission-two", Some("player-one"));
        assert!(world
            .context_snapshot()
            .mission_timer_completions
            .is_empty());
    }
}
