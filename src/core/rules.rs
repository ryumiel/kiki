use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::context::{ContextSnapshot, FlightPhase};
use super::context_v2::ContextSnapshotV2;

pub struct RuleEngine {
    cooldowns: HashMap<String, Instant>,
}

pub enum RuleOutcome {
    ChecklistSuggested(String),
    Callout(String),
}

/// Temporary conversion helper: converts v1 ContextSnapshot to v2 ContextSnapshotV2
/// This is used during the migration period (T10-T12) until all callers are updated to v2.
/// TODO(T12): Remove this after CoreRuntime is migrated to ContextSnapshotV2
fn snapshot_v1_to_v2(v1: &ContextSnapshot) -> ContextSnapshotV2 {
    ContextSnapshotV2 {
        phase: v1.phase,
        phase_confidence: v1.phase_confidence,
        ..Default::default()
    }
}

impl RuleEngine {
    pub fn new() -> Self {
        Self {
            cooldowns: HashMap::new(),
        }
    }

    pub fn evaluate(&mut self, snapshot: &ContextSnapshotV2) -> Vec<RuleOutcome> {
        let mut outcomes = Vec::new();

        if snapshot.phase == FlightPhase::Approach
            && self.should_trigger("CHK.LANDING", Duration::from_secs(30))
        {
            outcomes.push(RuleOutcome::ChecklistSuggested("CHK.LANDING".to_string()));
        }

        if snapshot.phase == FlightPhase::Refuel
            && self.should_trigger("COACH.REFUEL", Duration::from_secs(15))
        {
            outcomes.push(RuleOutcome::Callout(
                "Maintain stable closure and lineup".to_string(),
            ));
        }

        outcomes
    }

    /// Temporary wrapper for v1 ContextSnapshot (migration bridge for T10-T12)
    /// TODO(T12): Remove this after CoreRuntime is migrated to ContextSnapshotV2
    pub fn evaluate_v1(&mut self, snapshot: &ContextSnapshot) -> Vec<RuleOutcome> {
        let v2 = snapshot_v1_to_v2(snapshot);
        self.evaluate(&v2)
    }

    fn should_trigger(&mut self, key: &str, cooldown: Duration) -> bool {
        let now = Instant::now();
        let next_allowed = self
            .cooldowns
            .get(key)
            .map(|last| last.elapsed() >= cooldown)
            .unwrap_or(true);

        if next_allowed {
            self.cooldowns.insert(key.to_string(), now);
        }

        next_allowed
    }

    /// Reset all cooldowns (useful for testing)
    #[cfg(test)]
    pub fn reset_cooldowns(&mut self) {
        self.cooldowns.clear();
    }
}

impl Default for RuleEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::super::context_v2::ContextSnapshotV2;
    use super::*;

    fn make_snapshot(phase: FlightPhase) -> ContextSnapshotV2 {
        ContextSnapshotV2 {
            phase,
            phase_confidence: 0.8,
            ..Default::default()
        }
    }

    #[test]
    fn test_approach_triggers_landing_checklist() {
        let mut engine = RuleEngine::new();
        let snapshot = make_snapshot(FlightPhase::Approach);

        let outcomes = engine.evaluate(&snapshot);

        assert_eq!(outcomes.len(), 1);
        match &outcomes[0] {
            RuleOutcome::ChecklistSuggested(id) => assert_eq!(id, "CHK.LANDING"),
            _ => panic!("Expected ChecklistSuggested"),
        }
    }

    #[test]
    fn test_refuel_triggers_callout() {
        let mut engine = RuleEngine::new();
        let snapshot = make_snapshot(FlightPhase::Refuel);

        let outcomes = engine.evaluate(&snapshot);

        assert_eq!(outcomes.len(), 1);
        match &outcomes[0] {
            RuleOutcome::Callout(msg) => {
                assert!(msg.contains("stable closure"));
            }
            _ => panic!("Expected Callout"),
        }
    }

    #[test]
    fn test_startup_triggers_nothing() {
        let mut engine = RuleEngine::new();
        let snapshot = make_snapshot(FlightPhase::Startup);

        let outcomes = engine.evaluate(&snapshot);

        assert!(outcomes.is_empty());
    }

    #[test]
    fn test_enroute_triggers_nothing() {
        let mut engine = RuleEngine::new();
        let snapshot = make_snapshot(FlightPhase::Enroute);

        let outcomes = engine.evaluate(&snapshot);

        assert!(outcomes.is_empty());
    }

    #[test]
    fn test_cooldown_prevents_duplicate_trigger() {
        let mut engine = RuleEngine::new();
        let snapshot = make_snapshot(FlightPhase::Approach);

        // First evaluation should trigger
        let outcomes1 = engine.evaluate(&snapshot);
        assert_eq!(outcomes1.len(), 1);

        // Immediate second evaluation should NOT trigger (cooldown active)
        let outcomes2 = engine.evaluate(&snapshot);
        assert!(outcomes2.is_empty());
    }

    #[test]
    fn test_cooldown_expires_allows_retrigger() {
        let mut engine = RuleEngine::new();
        let snapshot = make_snapshot(FlightPhase::Refuel);

        // First trigger
        let outcomes1 = engine.evaluate(&snapshot);
        assert_eq!(outcomes1.len(), 1);

        // Wait for cooldown to expire (refuel is 15s, but we'll test the mechanism)
        // For unit test, we reset cooldowns to simulate time passage
        engine.reset_cooldowns();

        // Should trigger again
        let outcomes2 = engine.evaluate(&snapshot);
        assert_eq!(outcomes2.len(), 1);
    }

    #[test]
    fn test_different_phases_have_independent_cooldowns() {
        let mut engine = RuleEngine::new();

        // Trigger approach checklist
        let approach = make_snapshot(FlightPhase::Approach);
        let outcomes1 = engine.evaluate(&approach);
        assert_eq!(outcomes1.len(), 1);

        // Trigger refuel callout (different rule, should not be blocked)
        let refuel = make_snapshot(FlightPhase::Refuel);
        let outcomes2 = engine.evaluate(&refuel);
        assert_eq!(outcomes2.len(), 1);
    }

    #[test]
    fn test_all_phases_coverage() {
        let mut engine = RuleEngine::new();

        let phases = [
            FlightPhase::Startup,
            FlightPhase::Taxi,
            FlightPhase::Takeoff,
            FlightPhase::Enroute,
            FlightPhase::Bfm,
            FlightPhase::Refuel,
            FlightPhase::Approach,
            FlightPhase::Landing,
            FlightPhase::Shutdown,
        ];

        for phase in phases {
            let snapshot = make_snapshot(phase);
            // Should not panic for any phase
            let _ = engine.evaluate(&snapshot);
            engine.reset_cooldowns();
        }
    }
}
