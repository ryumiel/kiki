use crate::context::{ContextSnapshot, FlightPhase};
use crate::rules::{RuleEngine, RuleOutcome};

pub fn run_snapshot_harness() -> Vec<String> {
    let mut engine = RuleEngine::new();
    let snapshot = ContextSnapshot {
        phase: FlightPhase::Approach,
        ..Default::default()
    };

    engine
        .evaluate(&snapshot)
        .into_iter()
        .map(format_outcome)
        .collect()
}

fn format_outcome(outcome: RuleOutcome) -> String {
    match outcome {
        RuleOutcome::ChecklistSuggested(id) => format!("ChecklistSuggested:{id}"),
        RuleOutcome::Callout(message) => format!("Callout:{message}"),
    }
}
