//! Windows shortcut registration and preparation for protected Desktop attachments.

use super::{
    saved_program_catalog::{read_catalog, verify_source, Confirmation, Feedback},
    saved_programs::{valid_identifier, ProgramError},
    saved_shortcuts::{self, DispatchError, PreparedShortcut, ShortcutTarget},
};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, fs::File, path::PathBuf, time::Instant};
use windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    device: String,
    #[serde(default)]
    feedback: Feedback,
    shortcuts: Vec<Definition>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    id: String,
    description: String,
    keys: Vec<u16>,
    target_executable: Option<PathBuf>,
    #[serde(default)]
    allow_paired_invocation: bool,
    #[serde(default)]
    confirmation: Confirmation,
    feedback: Option<Feedback>,
}

struct LocalShortcut {
    keys: Vec<VIRTUAL_KEY>,
    target: Option<ShortcutTarget>,
}

pub(super) struct ShortcutCatalog {
    shortcuts: HashMap<String, LocalShortcut>,
    descriptions: Vec<Value>,
    source: PathBuf,
    pub(super) digest: [u8; 32],
    pub(super) device: String,
}

pub(super) struct ShortcutInvocation {
    prepared: PreparedShortcut,
    source: PathBuf,
    digest: [u8; 32],
}

impl ShortcutInvocation {
    pub(super) fn verify_for_dispatch(self) -> CheckedShortcut {
        let source = verify_source(&self.source, self.digest).map_err(|err| match err {
            ProgramError::DefinitionChanged => DispatchError::DefinitionChanged,
            _ => DispatchError::Unavailable,
        });
        CheckedShortcut {
            prepared: self.prepared,
            source,
        }
    }
}

pub(super) struct CheckedShortcut {
    prepared: PreparedShortcut,
    source: Result<File, DispatchError>,
}

impl CheckedShortcut {
    pub(super) fn dispatch(self) -> Result<(), DispatchError> {
        // Keep the verified manifest pinned through dispatch.
        let _guard = self.source?;
        self.prepared.dispatch()
    }
}

impl ShortcutCatalog {
    pub(super) fn load_file(source: PathBuf, programs: &[Value]) -> Option<Self> {
        let (_, bytes) = read_catalog(&source).ok()?;
        let document: Document = serde_json::from_slice(&bytes).ok()?;
        let device = document.device;
        if device.is_empty()
            || device.trim() != device
            || device.chars().count() > 64
            || device.chars().any(char::is_control)
            || programs
                .iter()
                .any(|item| item["saved_program"]["device"] != device)
        {
            return None;
        }
        let mut catalog = Self {
            shortcuts: HashMap::new(),
            descriptions: Vec::new(),
            device: device.clone(),
            source,
            digest: Sha256::digest(bytes).into(),
        };
        for entry in document
            .shortcuts
            .into_iter()
            .filter(|entry| entry.allow_paired_invocation)
        {
            if programs.len() + catalog.descriptions.len() >= 15
                || entry.id == "read_device_clock"
                || !valid_identifier(&entry.id)
                || catalog.shortcuts.contains_key(&entry.id)
                || programs.iter().any(|item| item["id"] == entry.id)
                || entry.description.trim().is_empty()
                || entry.description.chars().count() > 512
            {
                return None;
            }
            let keys: Vec<_> = entry.keys.into_iter().map(VIRTUAL_KEY).collect();
            if !saved_shortcuts::valid_keys(&keys) {
                return None;
            }
            let target = entry
                .target_executable
                .map(ShortcutTarget::bind)
                .transpose()
                .ok()?;
            catalog.descriptions.push(json!({
                "id": entry.id, "readOnly": false,
                "saved_program": {
                    "device": device,
                    "confirmation": entry.confirmation.wire_name(),
                    "success": "dispatched",
                    "feedback": entry.feedback.unwrap_or(document.feedback).wire_name(),
                },
                "tool": {
                    "type": "function", "name": entry.id, "description": entry.description,
                    "parameters": {
                        "type": "object", "properties": {}, "required": [], "additionalProperties": false,
                    },
                },
            }));
            catalog
                .shortcuts
                .insert(entry.id, LocalShortcut { keys, target });
        }
        Some(catalog)
    }

    pub(super) fn descriptions(&self) -> &[Value] {
        &self.descriptions
    }

    pub(super) fn contains(&self, id: &str) -> bool {
        self.shortcuts.contains_key(id)
    }

    pub(super) fn prepare(
        &self,
        id: &str,
        arguments: &Map<String, Value>,
        deadline: Instant,
    ) -> Result<ShortcutInvocation, ProgramError> {
        let shortcut = self.shortcuts.get(id).ok_or(ProgramError::Unavailable)?;
        if !arguments.is_empty() {
            return Err(ProgramError::InvalidInputs);
        }
        let _source = verify_source(&self.source, self.digest)?;
        let prepared = saved_shortcuts::prepare(&shortcut.keys, shortcut.target.as_ref(), deadline)
            .map_err(|error| match error {
                DispatchError::TargetChanged => ProgramError::TargetChanged,
                DispatchError::DeadlineElapsed => ProgramError::DeadlineElapsed,
                DispatchError::InvalidShortcut => ProgramError::InvalidInputs,
                _ => ProgramError::Unavailable,
            })?;
        Ok(ShortcutInvocation {
            prepared,
            source: self.source.clone(),
            digest: self.digest,
        })
    }
}

pub(super) fn settle(mut reply: Value, result: Result<(), DispatchError>) -> Value {
    match result {
        Ok(()) => {
            reply["result"] = json!("executed");
            reply["output"] = json!({ "status": "dispatched" });
        }
        Err(DispatchError::Partial) => {
            reply["result"] = json!("unknown");
            reply["reason"] = json!("dispatch_unconfirmed");
        }
        Err(error) => {
            let reason = match error {
                DispatchError::DefinitionChanged => "definition_changed_before_execution",
                DispatchError::DeadlineElapsed => "deadline_elapsed",
                DispatchError::InvalidShortcut => "invalid_inputs",
                _ => "unavailable",
            };
            reply["result"] = json!("rejected");
            reply["reason"] = json!(reason);
        }
    }
    reply
}
