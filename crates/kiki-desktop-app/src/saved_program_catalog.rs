//! Local Windows registration for the Desktop provider.

use super::saved_programs::{
    valid_identifier, ArgumentSlot, InputType, LocalProgram, ProgramError, ProgramInvocation,
    ProgramOutcome, SavedPrograms, SuccessProof,
};
use super::saved_shortcuts::{self, DispatchError};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    io::{self, Read},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::PathBuf,
    time::Instant,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
};
use windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY;

const MAX_CATALOG_BYTES: u64 = 64 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    device: String,
    #[serde(default)]
    feedback: Feedback,
    #[serde(default)]
    programs: Vec<Definition>,
    #[serde(default)]
    shortcuts: Vec<ShortcutDefinition>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    id: String,
    description: String,
    executable: PathBuf,
    #[serde(default)]
    allow_paired_invocation: bool,
    #[serde(default)]
    confirmation: Confirmation,
    success: Proof,
    feedback: Option<Feedback>,
    #[serde(default)]
    arguments: Vec<Slot>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShortcutDefinition {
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
    target_executable: Option<PathBuf>,
}

pub(super) enum CommandInvocation {
    Program(ProgramInvocation),
    Shortcut(Result<(), DispatchError>),
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Feedback {
    #[default]
    Spoken,
    Sound,
    Quiet,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Confirmation {
    #[default]
    Inherit,
    Always,
    Never,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Proof {
    Started,
    Completed,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Slot {
    Fixed {
        value: String,
    },
    Named {
        name: String,
        value_type: Scalar,
        #[serde(default)]
        required: bool,
        option: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Scalar {
    String,
    Boolean,
    Number,
    Integer,
}

pub(super) struct ProgramCatalog {
    programs: SavedPrograms,
    shortcuts: HashMap<String, LocalShortcut>,
    descriptions: Vec<Value>,
    source: PathBuf,
    digest: [u8; 32],
}

impl ProgramCatalog {
    pub(super) fn load(shortcut_support: bool) -> Option<Self> {
        let source = PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("Kiki")
            .join("SavedPrograms")
            .join("commands.json");
        if !source.is_absolute() {
            return None;
        }
        Self::load_file(source, shortcut_support)
    }

    pub(super) fn load_file(source: PathBuf, shortcut_support: bool) -> Option<Self> {
        let (_, bytes) = read_catalog(&source).ok()?;
        let document: Document = serde_json::from_slice(&bytes).ok()?;
        let device = document.device;
        if device.is_empty()
            || device.trim() != device
            || device.chars().count() > 64
            || device.chars().any(char::is_control)
        {
            return None;
        }
        let mut catalog = Self {
            programs: SavedPrograms::default(),
            shortcuts: HashMap::new(),
            descriptions: Vec::new(),
            source,
            digest: Sha256::digest(bytes).into(),
        };
        for entry in document
            .programs
            .into_iter()
            .filter(|entry| entry.allow_paired_invocation)
        {
            catalog
                .validate_registration(&entry.id, &entry.description)
                .ok()?;
            catalog.register(&device, entry, document.feedback).ok()?;
        }
        if shortcut_support {
            for entry in document
                .shortcuts
                .into_iter()
                .filter(|entry| entry.allow_paired_invocation)
            {
                catalog
                    .validate_registration(&entry.id, &entry.description)
                    .ok()?;
                catalog
                    .register_shortcut(&device, entry, document.feedback)
                    .ok()?;
            }
        }
        Some(catalog)
    }

    fn validate_registration(&self, id: &str, description: &str) -> Result<(), ProgramError> {
        if self.descriptions.len() >= 15
            || id == "read_device_clock"
            || !valid_identifier(id)
            || self.descriptions.iter().any(|desc| desc["id"] == id)
            || description.trim().is_empty()
            || description.chars().count() > 512
        {
            return Err(ProgramError::InvalidDefinition);
        }
        Ok(())
    }

    fn register_shortcut(
        &mut self,
        device: &str,
        entry: ShortcutDefinition,
        feedback: Feedback,
    ) -> Result<(), ProgramError> {
        let keys: Vec<_> = entry.keys.into_iter().map(VIRTUAL_KEY).collect();
        if !saved_shortcuts::valid_keys(&keys)
            || entry
                .target_executable
                .as_ref()
                .is_some_and(|target| !target.is_absolute())
        {
            return Err(ProgramError::InvalidDefinition);
        }
        self.descriptions.push(descriptor(
            device,
            &entry.id,
            &entry.description,
            entry.confirmation,
            "dispatched",
            entry.feedback.unwrap_or(feedback),
            json!({ "type": "object", "properties": {}, "required": [], "additionalProperties": false }),
        ));
        self.shortcuts.insert(
            entry.id,
            LocalShortcut {
                keys,
                target_executable: entry.target_executable,
            },
        );
        Ok(())
    }

    fn register(
        &mut self,
        device: &str,
        entry: Definition,
        feedback: Feedback,
    ) -> Result<(), ProgramError> {
        let mut properties = Map::new();
        let mut required_inputs = Vec::new();
        let mut slots = Vec::new();
        for slot in entry.arguments {
            slots.push(match slot {
                Slot::Fixed { value } => ArgumentSlot::Fixed(value),
                Slot::Named {
                    name,
                    value_type,
                    required,
                    option,
                } => {
                    let (kind, name_in_schema) = match value_type {
                        Scalar::String => (InputType::String, "string"),
                        Scalar::Boolean => (InputType::Boolean, "boolean"),
                        Scalar::Number => (InputType::Number, "number"),
                        Scalar::Integer => (InputType::Integer, "integer"),
                    };
                    properties.insert(name.clone(), json!({"type": name_in_schema}));
                    if required {
                        required_inputs.push(name.clone());
                    }
                    ArgumentSlot::Named {
                        name,
                        kind,
                        required,
                        option,
                    }
                }
            });
        }
        let (success, proof) = match entry.success {
            Proof::Started => ("started", SuccessProof::Started),
            Proof::Completed => ("completed", SuccessProof::Completed),
        };
        self.programs.save(
            entry.id.clone(),
            LocalProgram {
                executable: entry.executable,
                arguments: slots,
                allow_paired_invocation: entry.allow_paired_invocation,
                success: proof,
            },
        )?;
        self.descriptions.push(descriptor(
            device,
            &entry.id,
            &entry.description,
            entry.confirmation,
            success,
            entry.feedback.unwrap_or(feedback),
            json!({ "type": "object", "properties": properties, "required": required_inputs, "additionalProperties": false }),
        ));
        Ok(())
    }

    pub(super) fn descriptions(&self) -> &[Value] {
        &self.descriptions
    }

    pub(super) fn launch(
        &self,
        id: &str,
        arguments: &Map<String, Value>,
        deadline: Instant,
    ) -> Result<CommandInvocation, ProgramError> {
        let (_source, bytes) =
            read_catalog(&self.source).map_err(|_| ProgramError::DefinitionChanged)?;
        if self.digest != <[u8; 32]>::from(Sha256::digest(bytes)) {
            return Err(ProgramError::DefinitionChanged);
        }
        // The original local configuration stays pinned through dispatch or process creation.
        if let Some(shortcut) = self.shortcuts.get(id) {
            if !arguments.is_empty() {
                return Err(ProgramError::InvalidInputs);
            }
            return Ok(CommandInvocation::Shortcut(saved_shortcuts::dispatch(
                &shortcut.keys,
                shortcut.target_executable.as_deref(),
                deadline,
            )));
        }
        self.programs
            .launch(self.programs.prepare(id, arguments)?, deadline)
            .map(CommandInvocation::Program)
    }
}

fn descriptor(
    device: &str,
    id: &str,
    description: &str,
    confirmation: Confirmation,
    success: &str,
    feedback: Feedback,
    parameters: Value,
) -> Value {
    let confirmation = match confirmation {
        Confirmation::Inherit => "inherit",
        Confirmation::Always => "always",
        Confirmation::Never => "never",
    };
    let feedback = match feedback {
        Feedback::Spoken => "spoken",
        Feedback::Sound => "sound",
        Feedback::Quiet => "quiet",
    };
    json!({
        "id": id, "readOnly": false,
        "saved_program": {"device": device, "confirmation": confirmation, "success": success, "feedback": feedback},
        "tool": {"type": "function", "name": id, "description": description, "parameters": parameters}
    })
}

pub(super) fn settle_shortcut(mut reply: Value, result: Result<(), DispatchError>) -> Value {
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

fn read_catalog(path: &std::path::Path) -> io::Result<(File, Vec<u8>)> {
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "saved programs config is not a regular file",
        ));
    }
    let mut bytes = Vec::new();
    file.by_ref()
        .take(MAX_CATALOG_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_CATALOG_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "saved programs config exceeds its size limit",
        ));
    }
    Ok((file, bytes))
}

pub(super) fn settle(mut reply: Value, result: Result<ProgramOutcome, ProgramError>) -> Value {
    let reason = match result {
        Ok(ProgramOutcome::Confirmed(proof)) => {
            let status = match proof {
                SuccessProof::Started => "started",
                SuccessProof::Completed => "completed",
            };
            reply["result"] = json!("executed");
            reply["output"] = json!({"status": status});
            return reply;
        }
        Ok(ProgramOutcome::Unconfirmed(proof)) => {
            reply["result"] = json!("unknown");
            match proof {
                SuccessProof::Started => "start_unconfirmed",
                SuccessProof::Completed => "completion_unconfirmed",
            }
        }
        Ok(ProgramOutcome::FailedExit(_)) => "nonzero_exit",
        Err(ProgramError::InvalidInputs) => "invalid_inputs",
        Err(ProgramError::DefinitionChanged | ProgramError::TargetChanged) => "target_changed",
        Err(ProgramError::DeadlineElapsed) => "deadline_elapsed",
        Err(ProgramError::StartFailed) => "start_failed",
        Err(_) => "unavailable",
    };
    reply["reason"] = json!(reason);
    reply
}
