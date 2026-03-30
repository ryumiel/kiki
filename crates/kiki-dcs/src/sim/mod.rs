use kiki_core::context::FlightPhase;
use kiki_core::context_v2::ContextSnapshotV2;
use kiki_core::rules::{RuleEngine, RuleOutcome};

pub fn run_snapshot_harness() -> Vec<String> {
    let mut engine = RuleEngine::new();
    let snapshot = ContextSnapshotV2 {
        derived: kiki_core::context_v2::DerivedState {
            phase: FlightPhase::Approach,
            ..Default::default()
        },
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
