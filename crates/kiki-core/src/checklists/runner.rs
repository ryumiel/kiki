use crate::checklists::{ChecklistRuntime, ChecklistStatus};
use crate::context_v2::ContextSnapshotV2;

pub struct ChecklistEngine {
    runtime: ChecklistRuntime,
}

impl Default for ChecklistEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl ChecklistEngine {
    pub fn new() -> Self {
        Self {
            runtime: ChecklistRuntime::new(),
        }
    }

    pub fn maybe_start(&mut self, snapshot: &ContextSnapshotV2, checklist_id: &str) {
        if self.runtime.active.is_some() {
            return;
        }

        if let Some(definition) = crate::checklists::find_definition(checklist_id) {
            self.runtime.start(definition);
            let confidence = sanitize_confidence(snapshot.derived.phase_confidence);
            if confidence < 0.4 {
                self.runtime.abort();
            }
        }
    }

    pub fn advance_if_confident(&mut self, snapshot: &ContextSnapshotV2) {
        let confidence = sanitize_confidence(snapshot.derived.phase_confidence);
        if confidence < 0.6 {
            return;
        }

        if let Some(state) = &self.runtime.active {
            if state.status == ChecklistStatus::Active {
                self.runtime.advance();
            }
        }
    }

    pub fn status(&self) -> Option<ChecklistStatus> {
        self.runtime.active.as_ref().map(|state| state.status)
    }

    pub fn current_step(&self) -> Option<&str> {
        self.runtime.current_step()
    }

    pub fn next_step(&self) -> Option<&str> {
        self.runtime
            .active
            .as_ref()
            .and_then(|state| state.definition.steps.get(state.current_index + 1))
            .map(String::as_str)
    }
}

/// Treat non-finite confidence (NaN, +/-Inf) as 0.0 so comparisons fail
/// closed: low confidence aborts the checklist and blocks advancement.
/// This only rejects non-finite values; finite out-of-range values are
/// left unchanged (thresholds still compare correctly against them).
fn sanitize_confidence(value: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context_v2::{ContextSnapshotV2, DerivedState};

    fn snapshot_with_confidence(confidence: f32) -> ContextSnapshotV2 {
        ContextSnapshotV2 {
            derived: DerivedState {
                phase_confidence: confidence,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn nan_confidence_aborts_on_start() {
        let mut engine = ChecklistEngine::new();
        let snapshot = snapshot_with_confidence(f32::NAN);
        engine.maybe_start(&snapshot, "CHK.LANDING");
        assert_eq!(engine.status(), Some(ChecklistStatus::Aborted));
    }

    #[test]
    fn nan_confidence_blocks_advance() {
        let mut engine = ChecklistEngine::new();
        let good = snapshot_with_confidence(0.9);
        engine.maybe_start(&good, "CHK.LANDING");
        assert_eq!(engine.status(), Some(ChecklistStatus::Active));

        let step_before = engine.current_step().map(String::from);
        let nan = snapshot_with_confidence(f32::NAN);
        engine.advance_if_confident(&nan);
        assert_eq!(engine.current_step().map(String::from), step_before);
    }

    #[test]
    fn infinity_confidence_aborts_on_start() {
        let mut engine = ChecklistEngine::new();
        let snapshot = snapshot_with_confidence(f32::INFINITY);
        engine.maybe_start(&snapshot, "CHK.LANDING");
        // +Inf > 0.4, so without the guard it would NOT abort. The guard
        // normalizes to 0.0 and 0.0 < 0.4 triggers abort (fail closed).
        assert_eq!(engine.status(), Some(ChecklistStatus::Aborted));
    }

    #[test]
    fn infinity_confidence_blocks_advance() {
        let mut engine = ChecklistEngine::new();
        let good = snapshot_with_confidence(0.9);
        engine.maybe_start(&good, "CHK.LANDING");
        let step_before = engine.current_step().map(String::from);
        let inf = snapshot_with_confidence(f32::INFINITY);
        engine.advance_if_confident(&inf);
        assert_eq!(engine.current_step().map(String::from), step_before);
    }

    #[test]
    fn neg_infinity_confidence_blocks_advance() {
        let mut engine = ChecklistEngine::new();
        let good = snapshot_with_confidence(0.9);
        engine.maybe_start(&good, "CHK.LANDING");
        let step_before = engine.current_step().map(String::from);
        let neg_inf = snapshot_with_confidence(f32::NEG_INFINITY);
        engine.advance_if_confident(&neg_inf);
        assert_eq!(engine.current_step().map(String::from), step_before);
    }

    #[test]
    fn neg_infinity_confidence_aborts_on_start() {
        let mut engine = ChecklistEngine::new();
        let snapshot = snapshot_with_confidence(f32::NEG_INFINITY);
        engine.maybe_start(&snapshot, "CHK.LANDING");
        assert_eq!(engine.status(), Some(ChecklistStatus::Aborted));
    }

    #[test]
    fn normal_confidence_does_not_abort() {
        let mut engine = ChecklistEngine::new();
        let snapshot = snapshot_with_confidence(0.8);
        engine.maybe_start(&snapshot, "CHK.LANDING");
        assert_eq!(engine.status(), Some(ChecklistStatus::Active));
    }

    #[test]
    fn low_confidence_aborts_on_start() {
        let mut engine = ChecklistEngine::new();
        let snapshot = snapshot_with_confidence(0.3);
        engine.maybe_start(&snapshot, "CHK.LANDING");
        assert_eq!(engine.status(), Some(ChecklistStatus::Aborted));
    }

    #[test]
    fn high_confidence_allows_advance() {
        let mut engine = ChecklistEngine::new();
        let snapshot = snapshot_with_confidence(0.9);
        engine.maybe_start(&snapshot, "CHK.LANDING");
        assert_eq!(engine.status(), Some(ChecklistStatus::Active));

        let step_before = engine.current_step().map(String::from);
        engine.advance_if_confident(&snapshot);
        assert_ne!(engine.current_step().map(String::from), step_before);
    }

    #[test]
    fn threshold_boundaries_are_exclusive_below() {
        // 0.4 is NOT less than 0.4, so start should not abort.
        let mut engine = ChecklistEngine::new();
        engine.maybe_start(&snapshot_with_confidence(0.4), "CHK.LANDING");
        assert_eq!(engine.status(), Some(ChecklistStatus::Active));

        // 0.6 is NOT less than 0.6, so advance should proceed.
        let mut engine = ChecklistEngine::new();
        engine.maybe_start(&snapshot_with_confidence(0.9), "CHK.LANDING");
        let step_before = engine.current_step().map(String::from);
        engine.advance_if_confident(&snapshot_with_confidence(0.6));
        assert_ne!(engine.current_step().map(String::from), step_before);
    }
}
