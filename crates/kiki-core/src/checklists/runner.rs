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
            if snapshot.derived.phase_confidence < 0.4 {
                self.runtime.abort();
            }
        }
    }

    pub fn advance_if_confident(&mut self, snapshot: &ContextSnapshotV2) {
        if snapshot.derived.phase_confidence < 0.6 {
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
