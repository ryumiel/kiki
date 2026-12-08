use crate::checklists::{ChecklistRuntime, ChecklistStatus};
use crate::context_v2::ContextSnapshotV2;

const LANDING_CHECKLIST_ID: &str = "CHK.LANDING";
const LANDING_GEAR_STEP: &str = "Gear — DOWN";

/// Bounded telemetry evidence for the only checklist step that currently has
/// an approved automatic predicate.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChecklistEvidence {
    pub landing_gear: (Option<bool>, Option<bool>, Option<bool>),
}

impl ChecklistEvidence {
    pub fn with_landing_gear(left: Option<bool>, nose: Option<bool>, right: Option<bool>) -> Self {
        Self {
            landing_gear: (left, nose, right),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChecklistOperationReason {
    Started,
    Advanced,
    Aborted,
    Reset,
    UnknownChecklist,
    AlreadyActive,
    WrongChecklist,
    Inactive,
    Terminal,
    EvidenceMismatch,
    EvidenceUnavailable,
}

/// Outcome data for runtime feedback and intent-response mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChecklistOperationResult {
    pub executed: bool,
    pub reason: ChecklistOperationReason,
    pub status: Option<ChecklistStatus>,
}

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
        let _ = snapshot;
        // Retained for the current runtime caller until it is migrated to the
        // receipt-aware evaluation API. Confidence is never completion proof.
    }

    /// Explicit pilot start. A terminal checklist may restart, but an active
    /// checklist is never replaced.
    pub fn start(&mut self, checklist_id: &str) -> ChecklistOperationResult {
        let Some(definition) = crate::checklists::find_definition(checklist_id) else {
            return self.result(false, ChecklistOperationReason::UnknownChecklist);
        };

        if self.runtime.start(definition) {
            self.result(true, ChecklistOperationReason::Started)
        } else {
            self.result(false, ChecklistOperationReason::AlreadyActive)
        }
    }

    /// Evaluate the active step from current evidence. Unavailable evidence is
    /// intentionally left for explicit pilot fallback.
    pub fn evaluate(&mut self, evidence: ChecklistEvidence) -> ChecklistOperationResult {
        match self.current_step_evidence(evidence) {
            Ok(StepEvidence::Satisfied) => {
                self.runtime.advance();
                self.result(true, ChecklistOperationReason::Advanced)
            }
            Ok(StepEvidence::Mismatch) => {
                self.result(false, ChecklistOperationReason::EvidenceMismatch)
            }
            Ok(StepEvidence::Unavailable) => {
                self.result(false, ChecklistOperationReason::EvidenceUnavailable)
            }
            Err(reason) => self.result(false, reason),
        }
    }

    /// Explicit pilot advancement. Known mismatches hold the current step;
    /// unavailable or unsupported evidence permits one fallback step.
    pub fn advance(
        &mut self,
        checklist_id: &str,
        evidence: ChecklistEvidence,
    ) -> ChecklistOperationResult {
        if let Err(reason) = self.require_active(checklist_id) {
            return self.result(false, reason);
        }

        if self.current_step_evidence(evidence) == Ok(StepEvidence::Mismatch) {
            return self.result(false, ChecklistOperationReason::EvidenceMismatch);
        }

        self.runtime.advance();
        self.result(true, ChecklistOperationReason::Advanced)
    }

    /// Explicit pilot abort for the matching active checklist.
    pub fn abort(&mut self, checklist_id: &str) -> ChecklistOperationResult {
        if let Err(reason) = self.require_active(checklist_id) {
            return self.result(false, reason);
        }

        self.runtime.abort();
        self.result(true, ChecklistOperationReason::Aborted)
    }

    /// Lifecycle reset for a terminal checklist after the owning runtime has
    /// observed a new phase episode. Active checklists remain intact.
    pub fn reset(&mut self) -> ChecklistOperationResult {
        if self.runtime.reset_terminal() {
            self.result(true, ChecklistOperationReason::Reset)
        } else if self.runtime.active.is_some() {
            self.result(false, ChecklistOperationReason::AlreadyActive)
        } else {
            self.result(false, ChecklistOperationReason::Inactive)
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

    pub fn state(&self) -> Option<&super::ChecklistState> {
        self.runtime.active.as_ref()
    }

    pub fn active_checklist_id(&self) -> Option<&str> {
        self.runtime
            .active
            .as_ref()
            .map(|state| state.definition.id.as_str())
    }

    fn result(&self, executed: bool, reason: ChecklistOperationReason) -> ChecklistOperationResult {
        ChecklistOperationResult {
            executed,
            reason,
            status: self.status(),
        }
    }

    fn require_active(&self, checklist_id: &str) -> Result<(), ChecklistOperationReason> {
        let Some(state) = self.runtime.active.as_ref() else {
            return Err(ChecklistOperationReason::Inactive);
        };
        if state.definition.id != checklist_id {
            return Err(ChecklistOperationReason::WrongChecklist);
        }
        if state.status != ChecklistStatus::Active {
            return Err(ChecklistOperationReason::Terminal);
        }
        Ok(())
    }

    fn current_step_evidence(
        &self,
        evidence: ChecklistEvidence,
    ) -> Result<StepEvidence, ChecklistOperationReason> {
        let Some(state) = self.runtime.active.as_ref() else {
            return Err(ChecklistOperationReason::Inactive);
        };
        if state.status != ChecklistStatus::Active {
            return Err(ChecklistOperationReason::Terminal);
        }
        if state.definition.id != LANDING_CHECKLIST_ID
            || self.current_step() != Some(LANDING_GEAR_STEP)
        {
            return Ok(StepEvidence::Unavailable);
        }

        let (left, nose, right) = evidence.landing_gear;
        match (left, nose, right) {
            (Some(true), Some(true), Some(true)) => Ok(StepEvidence::Satisfied),
            (Some(_), Some(_), Some(_)) => Ok(StepEvidence::Mismatch),
            _ => Ok(StepEvidence::Unavailable),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StepEvidence {
    Satisfied,
    Mismatch,
    Unavailable,
}

/// Treat non-finite confidence (NaN, +/-Inf) as 0.0 so automatic starts
/// fail closed and abort rather than creating an active checklist.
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
    fn automatic_low_confidence_start_aborts_without_advancing() {
        let mut engine = ChecklistEngine::new();
        let snapshot = snapshot_with_confidence(f32::NAN);
        engine.maybe_start(&snapshot, "CHK.LANDING");
        assert_eq!(engine.status(), Some(ChecklistStatus::Aborted));
    }

    #[test]
    fn confidence_never_advances_a_checklist() {
        let mut engine = ChecklistEngine::new();
        let high = snapshot_with_confidence(0.9);
        engine.maybe_start(&high, "CHK.LANDING");
        assert_eq!(engine.status(), Some(ChecklistStatus::Active));

        let step_before = engine.current_step().map(String::from);
        engine.advance_if_confident(&high);
        engine.advance_if_confident(&high);
        assert_eq!(engine.current_step().map(String::from), step_before);
    }

    #[test]
    fn explicit_start_begins_known_checklist_at_its_first_step() {
        let mut engine = ChecklistEngine::new();
        let result = engine.start("CHK.LANDING");

        assert!(result.executed);
        assert_eq!(engine.current_step(), Some("Fuel state — CHECK"));
    }

    #[test]
    fn only_complete_true_gear_lamps_auto_verify_landing_gear() {
        let mut engine = ChecklistEngine::new();
        engine.start("CHK.LANDING");
        let unavailable = ChecklistEvidence::default();
        engine.advance("CHK.LANDING", unavailable);
        engine.advance("CHK.LANDING", unavailable);
        assert_eq!(engine.current_step(), Some("Gear — DOWN"));

        let result = engine.evaluate(ChecklistEvidence::with_landing_gear(
            Some(true),
            Some(true),
            Some(true),
        ));

        assert!(result.executed);
        assert_eq!(engine.current_step(), Some("Flaps — FULL"));
    }

    #[test]
    fn landing_gear_mismatch_holds_even_for_explicit_advance() {
        let mut engine = ChecklistEngine::new();
        engine.start("CHK.LANDING");
        engine.advance("CHK.LANDING", ChecklistEvidence::default());
        engine.advance("CHK.LANDING", ChecklistEvidence::default());
        let result = engine.advance(
            "CHK.LANDING",
            ChecklistEvidence::with_landing_gear(Some(true), Some(false), Some(true)),
        );

        assert!(!result.executed);
        assert_eq!(result.reason, ChecklistOperationReason::EvidenceMismatch);
        assert_eq!(engine.current_step(), Some("Gear — DOWN"));
    }

    #[test]
    fn unavailable_gear_evidence_permits_one_explicit_fallback_advance() {
        let mut engine = ChecklistEngine::new();
        engine.start("CHK.LANDING");
        engine.advance("CHK.LANDING", ChecklistEvidence::default());
        engine.advance("CHK.LANDING", ChecklistEvidence::default());

        let result = engine.advance(
            "CHK.LANDING",
            ChecklistEvidence::with_landing_gear(Some(true), None, Some(true)),
        );

        assert!(result.executed);
        assert_eq!(engine.current_step(), Some("Flaps — FULL"));
    }

    #[test]
    fn partial_gear_evidence_never_auto_verifies() {
        let mut engine = ChecklistEngine::new();
        engine.start("CHK.LANDING");
        engine.advance("CHK.LANDING", ChecklistEvidence::default());
        engine.advance("CHK.LANDING", ChecklistEvidence::default());

        let result = engine.evaluate(ChecklistEvidence::with_landing_gear(
            Some(true),
            None,
            Some(true),
        ));

        assert!(!result.executed);
        assert_eq!(result.reason, ChecklistOperationReason::EvidenceUnavailable);
        assert_eq!(engine.current_step(), Some("Gear — DOWN"));
    }

    #[test]
    fn active_start_unknown_target_and_active_reset_are_inert() {
        let mut engine = ChecklistEngine::new();
        let unknown = engine.start("CHK.UNKNOWN");
        assert!(!unknown.executed);
        assert_eq!(unknown.reason, ChecklistOperationReason::UnknownChecklist);

        assert!(engine.start("CHK.LANDING").executed);
        let repeated_start = engine.start("CHK.STARTUP");
        assert!(!repeated_start.executed);
        assert_eq!(
            repeated_start.reason,
            ChecklistOperationReason::AlreadyActive
        );
        assert_eq!(engine.active_checklist_id(), Some("CHK.LANDING"));

        let wrong_advance = engine.advance("CHK.STARTUP", ChecklistEvidence::default());
        assert!(!wrong_advance.executed);
        assert_eq!(
            wrong_advance.reason,
            ChecklistOperationReason::WrongChecklist
        );

        let active_reset = engine.reset();
        assert!(!active_reset.executed);
        assert_eq!(active_reset.reason, ChecklistOperationReason::AlreadyActive);
        assert_eq!(engine.current_step(), Some("Fuel state — CHECK"));
    }

    #[test]
    fn reset_only_clears_a_terminal_checklist() {
        let mut engine = ChecklistEngine::new();
        engine.start("CHK.LANDING");
        engine.abort("CHK.LANDING");

        let reset = engine.reset();
        assert!(reset.executed);
        assert_eq!(reset.reason, ChecklistOperationReason::Reset);
        assert_eq!(engine.status(), None);

        let inactive_reset = engine.reset();
        assert!(!inactive_reset.executed);
        assert_eq!(inactive_reset.reason, ChecklistOperationReason::Inactive);
    }

    #[test]
    fn unsupported_landing_steps_never_auto_verify() {
        let mut engine = ChecklistEngine::new();
        engine.start("CHK.LANDING");

        let result = engine.evaluate(ChecklistEvidence::with_landing_gear(
            Some(true),
            Some(true),
            Some(true),
        ));

        assert!(!result.executed);
        assert_eq!(result.reason, ChecklistOperationReason::EvidenceUnavailable);
        assert_eq!(engine.current_step(), Some("Fuel state — CHECK"));
    }

    #[test]
    fn wrong_target_and_terminal_operations_are_inert_but_terminal_restart_is_allowed() {
        let mut engine = ChecklistEngine::new();
        engine.start("CHK.LANDING");
        let first_session = engine.state().unwrap().session_id;
        let wrong_target = engine.abort("CHK.STARTUP");
        assert!(!wrong_target.executed);
        assert_eq!(
            wrong_target.reason,
            ChecklistOperationReason::WrongChecklist
        );
        assert_eq!(engine.status(), Some(ChecklistStatus::Active));

        assert!(engine.abort("CHK.LANDING").executed);
        let terminal_advance = engine.advance("CHK.LANDING", ChecklistEvidence::default());
        assert!(!terminal_advance.executed);
        assert_eq!(terminal_advance.reason, ChecklistOperationReason::Terminal);

        assert!(engine.start("CHK.LANDING").executed);
        assert_ne!(engine.state().unwrap().session_id, first_session);
        assert_eq!(engine.current_step(), Some("Fuel state — CHECK"));
    }
}
