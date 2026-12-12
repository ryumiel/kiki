//! Local Windows registration for the Desktop provider.

use super::saved_programs::{
    ArgumentSlot, InputType, LocalProgram, ProgramError, ProgramInvocation, ProgramOutcome,
    SavedPrograms, SuccessProof,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::PathBuf,
    time::Instant,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
};

const MAX_CATALOG_BYTES: u64 = 64 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    device: String,
    #[serde(default)]
    feedback: Feedback,
    programs: Vec<Definition>,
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

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Feedback {
    #[default]
    Spoken,
    Sound,
    Quiet,
}

impl Feedback {
    pub(super) fn wire_name(self) -> &'static str {
        match self {
            Self::Spoken => "spoken",
            Self::Sound => "sound",
            Self::Quiet => "quiet",
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Confirmation {
    #[default]
    Inherit,
    Always,
    Never,
}

impl Confirmation {
    pub(super) fn wire_name(self) -> &'static str {
        match self {
            Self::Inherit => "inherit",
            Self::Always => "always",
            Self::Never => "never",
        }
    }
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
    descriptions: Vec<Value>,
    source: PathBuf,
    pub(super) digest: [u8; 32],
    pub(super) device: String,
}

impl ProgramCatalog {
    pub(super) fn load_file(source: PathBuf) -> Option<Self> {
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
            descriptions: Vec::new(),
            device: device.clone(),
            source,
            digest: Sha256::digest(bytes).into(),
        };
        for entry in document
            .programs
            .into_iter()
            .filter(|entry| entry.allow_paired_invocation)
        {
            if catalog.descriptions.len() >= 15
                || entry.id == "read_device_clock"
                || catalog
                    .descriptions
                    .iter()
                    .any(|desc| desc["id"] == entry.id)
                || entry.description.trim().is_empty()
                || entry.description.chars().count() > 512
            {
                return None;
            }
            catalog.register(&device, entry, document.feedback).ok()?;
        }
        Some(catalog)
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
        let confirmation = entry.confirmation.wire_name();
        let (success, proof) = match entry.success {
            Proof::Started => ("started", SuccessProof::Started),
            Proof::Completed => ("completed", SuccessProof::Completed),
        };
        let feedback = entry.feedback.unwrap_or(feedback).wire_name();
        self.programs.save(
            entry.id.clone(),
            LocalProgram {
                executable: entry.executable,
                arguments: slots,
                allow_paired_invocation: entry.allow_paired_invocation,
                success: proof,
            },
        )?;
        self.descriptions.push(json!({
            "id": entry.id, "readOnly": false,
            "saved_program": {"device": device, "confirmation": confirmation, "success": success, "feedback": feedback},
            "tool": {"type": "function", "name": entry.id, "description": entry.description,
                "parameters": {"type": "object", "properties": properties, "required": required_inputs, "additionalProperties": false}}
        }));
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
        may_launch: impl FnOnce() -> bool,
    ) -> Result<ProgramInvocation, ProgramError> {
        let _source = verify_source(&self.source, self.digest)?;
        // Keep the original local configuration pinned through the spawn call.
        self.programs
            .launch(self.programs.prepare(id, arguments)?, deadline, may_launch)
    }
}

/// Keep the verified definition pinned until the OS action has been submitted.
pub(super) fn verify_source(
    path: &std::path::Path,
    digest: [u8; 32],
) -> Result<File, ProgramError> {
    let (file, bytes) = read_catalog(path).map_err(|err| {
        if err.kind() == io::ErrorKind::NotFound {
            ProgramError::DefinitionChanged
        } else {
            ProgramError::Unavailable
        }
    })?;
    if digest != <[u8; 32]>::from(Sha256::digest(bytes)) {
        return Err(ProgramError::DefinitionChanged);
    }
    Ok(file)
}

pub(super) fn read_catalog(path: &std::path::Path) -> io::Result<(File, Vec<u8>)> {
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
        Err(ProgramError::DefinitionChanged) => "definition_changed_before_execution",
        Err(ProgramError::TargetChanged) => "target_changed",
        Err(ProgramError::DeadlineElapsed) => "deadline_elapsed",
        Err(ProgramError::StartFailed) => "start_failed",
        Err(_) => "unavailable",
    };
    reply["reason"] = json!(reason);
    reply
}
