use crate::context::ContextSnapshot;

pub struct RuleEngine;

pub enum RuleOutcome {
    ChecklistSuggested(String),
    Callout(String),
}

impl RuleEngine {
    pub fn new() -> Self {
        Self
    }

    pub fn evaluate(&self, _snapshot: &ContextSnapshot) -> Vec<RuleOutcome> {
        Vec::new()
    }
}
