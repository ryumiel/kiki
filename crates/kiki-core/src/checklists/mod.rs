pub mod runner;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChecklistDefinition {
    pub id: String,
    pub title: String,
    pub steps: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChecklistFile {
    pub version: String,
    pub checklists: Vec<ChecklistDefinition>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChecklistStatus {
    Inactive,
    Active,
    Completed,
    Aborted,
}

#[derive(Debug, Clone)]
pub struct ChecklistState {
    pub session_id: uuid::Uuid,
    pub definition: ChecklistDefinition,
    pub status: ChecklistStatus,
    pub current_index: usize,
}

#[derive(Debug, Default)]
pub struct ChecklistRuntime {
    pub active: Option<ChecklistState>,
}

pub fn find_definition(checklist_id: &str) -> Option<ChecklistDefinition> {
    load_definitions()
        .checklists
        .into_iter()
        .find(|definition| definition.id == checklist_id)
}

impl ChecklistRuntime {
    pub fn new() -> Self {
        Self { active: None }
    }

    pub fn start(&mut self, definition: ChecklistDefinition) -> bool {
        if matches!(self.active.as_ref(), Some(state) if state.status == ChecklistStatus::Active) {
            return false;
        }

        self.active = Some(ChecklistState {
            session_id: uuid::Uuid::new_v4(),
            definition,
            status: ChecklistStatus::Active,
            current_index: 0,
        });
        true
    }

    pub fn advance(&mut self) -> bool {
        if let Some(state) = &mut self.active {
            if state.status != ChecklistStatus::Active {
                return false;
            }
            if state.current_index + 1 >= state.definition.steps.len() {
                state.status = ChecklistStatus::Completed;
            } else {
                state.current_index += 1;
            }
            return true;
        }
        false
    }

    pub fn abort(&mut self) -> bool {
        if let Some(state) = &mut self.active {
            if state.status != ChecklistStatus::Active {
                return false;
            }
            state.status = ChecklistStatus::Aborted;
            return true;
        }
        false
    }

    /// Clear only a terminal state. Active checklists are owned by the
    /// lifecycle controller and must not disappear on a phase transition.
    pub fn reset_terminal(&mut self) -> bool {
        if matches!(self.active.as_ref(), Some(state) if matches!(state.status, ChecklistStatus::Completed | ChecklistStatus::Aborted))
        {
            self.active = None;
            return true;
        }
        false
    }

    pub fn current_step(&self) -> Option<&str> {
        self.active
            .as_ref()
            .and_then(|state| state.definition.steps.get(state.current_index))
            .map(String::as_str)
    }
}

pub fn load_definitions() -> ChecklistFile {
    let payload = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../contracts/checklists.json"
    ));

    serde_json::from_str(payload).unwrap_or_else(|_| ChecklistFile {
        version: "unknown".to_string(),
        checklists: Vec::new(),
    })
}

pub fn load_runtime() -> ChecklistRuntime {
    ChecklistRuntime::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_definition(id: &str, steps: Vec<&str>) -> ChecklistDefinition {
        ChecklistDefinition {
            id: id.to_string(),
            title: format!("{} Checklist", id),
            steps: steps.into_iter().map(String::from).collect(),
        }
    }

    #[test]
    fn test_runtime_starts_inactive() {
        let runtime = ChecklistRuntime::new();
        assert!(runtime.active.is_none());
        assert!(runtime.current_step().is_none());
    }

    #[test]
    fn test_start_activates_checklist() {
        let mut runtime = ChecklistRuntime::new();
        let def = make_definition("TEST", vec!["Step 1", "Step 2", "Step 3"]);

        runtime.start(def);

        assert!(runtime.active.is_some());
        let state = runtime.active.as_ref().unwrap();
        assert_eq!(state.status, ChecklistStatus::Active);
        assert_eq!(state.current_index, 0);
    }

    #[test]
    fn test_current_step_returns_first_step() {
        let mut runtime = ChecklistRuntime::new();
        let def = make_definition("TEST", vec!["Gear Down", "Flaps Full"]);

        runtime.start(def);

        assert_eq!(runtime.current_step(), Some("Gear Down"));
    }

    #[test]
    fn test_advance_moves_to_next_step() {
        let mut runtime = ChecklistRuntime::new();
        let def = make_definition("TEST", vec!["Step 1", "Step 2", "Step 3"]);

        runtime.start(def);
        assert_eq!(runtime.current_step(), Some("Step 1"));

        runtime.advance();
        assert_eq!(runtime.current_step(), Some("Step 2"));

        runtime.advance();
        assert_eq!(runtime.current_step(), Some("Step 3"));
    }

    #[test]
    fn test_advance_past_last_step_completes() {
        let mut runtime = ChecklistRuntime::new();
        let def = make_definition("TEST", vec!["Only Step"]);

        runtime.start(def);
        assert_eq!(
            runtime.active.as_ref().unwrap().status,
            ChecklistStatus::Active
        );

        runtime.advance();
        assert_eq!(
            runtime.active.as_ref().unwrap().status,
            ChecklistStatus::Completed
        );
    }

    #[test]
    fn test_abort_sets_aborted_status() {
        let mut runtime = ChecklistRuntime::new();
        let def = make_definition("TEST", vec!["Step 1", "Step 2"]);

        runtime.start(def);
        runtime.abort();

        assert_eq!(
            runtime.active.as_ref().unwrap().status,
            ChecklistStatus::Aborted
        );
    }

    #[test]
    fn test_advance_on_empty_runtime_is_safe() {
        let mut runtime = ChecklistRuntime::new();
        runtime.advance();
        assert!(runtime.active.is_none());
    }

    #[test]
    fn test_abort_on_empty_runtime_is_safe() {
        let mut runtime = ChecklistRuntime::new();
        runtime.abort();
        assert!(runtime.active.is_none());
    }

    #[test]
    fn terminal_runtime_operations_are_inert() {
        let mut runtime = ChecklistRuntime::new();
        runtime.start(make_definition("TEST", vec!["Only step"]));
        assert!(runtime.advance());
        assert_eq!(
            runtime.active.as_ref().unwrap().status,
            ChecklistStatus::Completed
        );

        assert!(!runtime.advance());
        assert!(!runtime.abort());
        assert_eq!(
            runtime.active.as_ref().unwrap().status,
            ChecklistStatus::Completed
        );
    }

    #[test]
    fn test_multi_step_completion() {
        let mut runtime = ChecklistRuntime::new();
        let def = make_definition(
            "LANDING",
            vec!["Gear - DOWN", "Flaps - FULL", "Hook - DOWN", "DLC - ON"],
        );

        runtime.start(def);

        for i in 0..3 {
            assert_eq!(
                runtime.active.as_ref().unwrap().status,
                ChecklistStatus::Active
            );
            assert_eq!(runtime.active.as_ref().unwrap().current_index, i);
            runtime.advance();
        }

        runtime.advance();
        assert_eq!(
            runtime.active.as_ref().unwrap().status,
            ChecklistStatus::Completed
        );
    }

    #[test]
    fn test_find_definition_returns_known_checklist() {
        let def = find_definition("CHK.LANDING");
        assert!(def.is_some());
        let def = def.unwrap();
        assert_eq!(def.id, "CHK.LANDING");
        assert!(!def.steps.is_empty());
    }

    #[test]
    fn test_find_definition_returns_none_for_unknown() {
        let def = find_definition("UNKNOWN.CHECKLIST");
        assert!(def.is_none());
    }

    #[test]
    fn test_load_definitions_has_expected_checklists() {
        let file = load_definitions();
        assert!(!file.checklists.is_empty());

        let ids: Vec<&str> = file.checklists.iter().map(|c| c.id.as_str()).collect();
        assert!(ids.contains(&"CHK.LANDING"));
        assert!(ids.contains(&"CHK.STARTUP"));
    }
}
