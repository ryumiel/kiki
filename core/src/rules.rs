use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::context::{ContextSnapshot, FlightPhase};

pub struct RuleEngine {
    cooldowns: HashMap<String, Instant>,
}

pub enum RuleOutcome {
    ChecklistSuggested(String),
    Callout(String),
}

impl RuleEngine {
    pub fn new() -> Self {
        Self {
            cooldowns: HashMap::new(),
        }
    }

    pub fn evaluate(&mut self, snapshot: &ContextSnapshot) -> Vec<RuleOutcome> {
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
}
