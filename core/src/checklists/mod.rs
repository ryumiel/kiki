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

    pub fn start(&mut self, definition: ChecklistDefinition) {
        self.active = Some(ChecklistState {
            definition,
            status: ChecklistStatus::Active,
            current_index: 0,
        });
    }

    pub fn advance(&mut self) {
        if let Some(state) = &mut self.active {
            if state.current_index + 1 >= state.definition.steps.len() {
                state.status = ChecklistStatus::Completed;
            } else {
                state.current_index += 1;
            }
        }
    }

    pub fn abort(&mut self) {
        if let Some(state) = &mut self.active {
            state.status = ChecklistStatus::Aborted;
        }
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
        "/../shared/contracts/checklists.json"
    ));

    serde_json::from_str(payload).unwrap_or_else(|_| ChecklistFile {
        version: "unknown".to_string(),
        checklists: Vec::new(),
    })
}

pub fn load_runtime() -> ChecklistRuntime {
    ChecklistRuntime::new()
}
