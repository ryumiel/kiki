//! Windows provider-side preparation and execution for locally saved programs.

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{File, OpenOptions},
    io::{self, Read},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
        process::CommandExt,
    },
    path::{Component, Path, PathBuf, Prefix},
    process::{Child, Command, Stdio},
    sync::Arc,
    time::Instant,
};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{HANDLE, WAIT_OBJECT_0},
        Storage::FileSystem::{
            GetDriveTypeW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_SHARE_READ, FILE_SHARE_WRITE,
        },
        System::Threading::{WaitForSingleObject, CREATE_NO_WINDOW},
    },
};

const MAX_NAMED_INPUTS: usize = 16;
const MAX_ARGUMENTS: usize = 64;
const MAX_ARGUMENT_UNITS: usize = 4096;
const MAX_COMMAND_LINE_UNITS: usize = 32_767;
const MAX_INTEGER: i64 = 2_147_483_647;
const DRIVE_FIXED: u32 = 3;

/// The OS observation that constitutes success for this command.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SuccessProof {
    Started,
    Completed,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum ProgramOutcome {
    Confirmed(SuccessProof),
    Unconfirmed(SuccessProof),
    FailedExit(Option<i32>),
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum ProgramError {
    InvalidDefinition,
    Unavailable,
    DefinitionChanged,
    InvalidInputs,
    UnsupportedTarget,
    TargetUnavailable,
    TargetChanged,
    DeadlineElapsed,
    StartFailed,
}

pub(super) enum InputType {
    String,
    Boolean,
    Number,
    Integer,
}

/// A saved slot inserts one value into argv. Its optional static option is
/// emitted only when the named value is present.
pub(super) enum ArgumentSlot {
    Fixed(String),
    Named {
        name: String,
        kind: InputType,
        required: bool,
        option: Option<String>,
    },
}

pub(super) struct LocalProgram {
    pub(super) executable: PathBuf,
    pub(super) arguments: Vec<ArgumentSlot>,
    pub(super) allow_paired_invocation: bool,
    pub(super) success: SuccessProof,
}

struct Registration {
    definition: LocalProgram,
    fingerprint: Fingerprint,
}

#[derive(Default)]
pub(super) struct SavedPrograms {
    registrations: HashMap<String, Arc<Registration>>,
}

/// This value is consumed once. The caller owns authenticated attachment and
/// call-ID checks before preparing it, and dispatch approval before launch.
pub(super) struct PreparedProgram {
    id: String,
    registration: Arc<Registration>,
    argv: Vec<String>,
}

impl SavedPrograms {
    /// Called only from the provider's local configuration path.
    pub(super) fn save(
        &mut self,
        id: String,
        definition: LocalProgram,
    ) -> Result<(), ProgramError> {
        if !valid_identifier(&id) || !valid_slots(&definition.arguments) {
            return Err(ProgramError::InvalidDefinition);
        }
        let fingerprint = PinnedExecutable::open(&definition.executable)?.fingerprint()?;
        self.registrations.insert(
            id,
            Arc::new(Registration {
                definition,
                fingerprint,
            }),
        );
        Ok(())
    }

    pub(super) fn prepare(
        &self,
        id: &str,
        inputs: &Map<String, Value>,
    ) -> Result<PreparedProgram, ProgramError> {
        let registration = self
            .registrations
            .get(id)
            .filter(|entry| entry.definition.allow_paired_invocation)
            .ok_or(ProgramError::Unavailable)?;
        let argv = render_arguments(&registration.definition, inputs)?;
        Ok(PreparedProgram {
            id: id.to_owned(),
            registration: Arc::clone(registration),
            argv,
        })
    }

    /// The configuration owner serializes this check and spawn with edits.
    /// The caller authorizes launch after validation, while the target is pinned.
    /// Waiting for a result can then happen outside the configuration lock.
    pub(super) fn launch(
        &self,
        prepared: PreparedProgram,
        deadline: Instant,
        may_launch: impl FnOnce() -> bool,
    ) -> Result<ProgramInvocation, ProgramError> {
        let current = self
            .registrations
            .get(&prepared.id)
            .filter(|entry| Arc::ptr_eq(entry, &prepared.registration))
            .ok_or(ProgramError::DefinitionChanged)?;
        check_deadline(deadline)?;
        let definition = &current.definition;
        let mut target = PinnedExecutable::open(&definition.executable)?;
        if target.fingerprint()? != current.fingerprint {
            return Err(ProgramError::TargetChanged);
        }
        let mut command = Command::new(&target.path);
        command
            .current_dir(
                target
                    .path
                    .parent()
                    .ok_or(ProgramError::UnsupportedTarget)?,
            )
            .args(prepared.argv)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0);
        if let Some(system_root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", system_root);
        }
        check_deadline(deadline)?;
        // This opens the pinned target directly under this app's Windows token.
        // Keep the file and namespace handles alive until spawn returns.
        if !may_launch() {
            return Err(ProgramError::Unavailable);
        }
        let child = command.spawn().map_err(|_| ProgramError::StartFailed)?;
        Ok(ProgramInvocation {
            child,
            spawned_at: Instant::now(),
            deadline,
            proof: definition.success,
        })
    }
}

pub(super) struct ProgramInvocation {
    child: Child,
    spawned_at: Instant,
    deadline: Instant,
    proof: SuccessProof,
}

impl ProgramInvocation {
    /// Observes only this child. Timeout releases the handle and leaves the
    /// process running under Windows, which may complete after this outcome.
    pub(super) fn observe(mut self) -> ProgramOutcome {
        if self.spawned_at >= self.deadline {
            return ProgramOutcome::Unconfirmed(self.proof);
        }
        if self.proof == SuccessProof::Started {
            return ProgramOutcome::Confirmed(self.proof);
        }
        let Some(remaining) = self.deadline.checked_duration_since(Instant::now()) else {
            return ProgramOutcome::Unconfirmed(self.proof);
        };
        let millis = remaining
            .as_nanos()
            .div_ceil(1_000_000)
            .min(u128::from(u32::MAX - 1)) as u32;
        // SAFETY: the child owns this process handle through the wait.
        let wait = unsafe { WaitForSingleObject(HANDLE(self.child.as_raw_handle()), millis) };
        if wait != WAIT_OBJECT_0 {
            return ProgramOutcome::Unconfirmed(self.proof);
        }
        let status = self.child.try_wait();
        if Instant::now() >= self.deadline {
            return ProgramOutcome::Unconfirmed(self.proof);
        }
        match status {
            Ok(Some(status)) if status.success() => ProgramOutcome::Confirmed(self.proof),
            Ok(Some(status)) => ProgramOutcome::FailedExit(status.code()),
            _ => ProgramOutcome::Unconfirmed(self.proof),
        }
    }
}

fn check_deadline(deadline: Instant) -> Result<(), ProgramError> {
    if Instant::now() < deadline {
        Ok(())
    } else {
        Err(ProgramError::DeadlineElapsed)
    }
}

pub(super) fn valid_identifier(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn valid_argument(value: &str) -> bool {
    !value.contains('\0') && value.encode_utf16().count() <= MAX_ARGUMENT_UNITS
}

fn valid_slots(slots: &[ArgumentSlot]) -> bool {
    let mut names = HashSet::new();
    slots.len() <= MAX_ARGUMENTS
        && slots.iter().all(|slot| match slot {
            ArgumentSlot::Fixed(value) => valid_argument(value),
            ArgumentSlot::Named { name, option, .. } => {
                valid_identifier(name)
                    && names.insert(name)
                    && option.as_deref().is_none_or(valid_argument)
            }
        })
        && names.len() <= MAX_NAMED_INPUTS
}

fn render_arguments(
    definition: &LocalProgram,
    inputs: &Map<String, Value>,
) -> Result<Vec<String>, ProgramError> {
    let mut used = 0;
    let mut argv = Vec::new();
    for slot in &definition.arguments {
        match slot {
            ArgumentSlot::Fixed(value) => argv.push(value.clone()),
            ArgumentSlot::Named {
                name,
                kind,
                required,
                option,
            } => {
                let Some(value) = inputs.get(name) else {
                    if *required {
                        return Err(ProgramError::InvalidInputs);
                    }
                    continue;
                };
                used += 1;
                argv.extend(option.iter().cloned());
                argv.push(kind.render(value).ok_or(ProgramError::InvalidInputs)?);
            }
        }
    }
    // Windows adds quoting and may double backslashes. Use an upper bound
    // that also covers separators, argv[0], and the terminating NUL.
    let command_line_units = argv
        .iter()
        .map(|arg| 2 * arg.encode_utf16().count() + 3)
        .sum::<usize>()
        + 2 * definition.executable.as_os_str().encode_wide().count()
        + 8;
    if used != inputs.len()
        || argv.len() > MAX_ARGUMENTS
        || command_line_units > MAX_COMMAND_LINE_UNITS
    {
        return Err(ProgramError::InvalidInputs);
    }
    Ok(argv)
}

impl InputType {
    fn render(&self, value: &Value) -> Option<String> {
        match self {
            Self::String => value
                .as_str()
                .filter(|text| valid_argument(text))
                .map(str::to_owned),
            Self::Boolean => value.as_bool().map(|value| value.to_string()),
            Self::Number => {
                let number = value.as_f64()?;
                if !number.is_finite() {
                    return None;
                }
                Some(if number == 0.0 {
                    "0".into()
                } else {
                    number.to_string()
                })
            }
            Self::Integer => {
                let number = value.as_f64()?;
                (number.fract() == 0.0 && number.abs() <= MAX_INTEGER as f64)
                    .then(|| (number as i64).to_string())
            }
        }
    }
}

#[derive(Eq, PartialEq)]
struct Fingerprint {
    volume: u32,
    file_index: (u32, u32),
    digest: [u8; 32],
}

struct PinnedExecutable {
    path: PathBuf,
    _directories: Vec<File>,
    file: File,
}

impl PinnedExecutable {
    fn open(selected: &Path) -> Result<Self, ProgramError> {
        let (mut path, components) = local_executable_path(selected)?;
        let (file_name, parents) = components
            .split_last()
            .ok_or(ProgramError::UnsupportedTarget)?;
        let mut directories = vec![open_component(&path, true)?];
        for component in parents {
            path.push(component);
            directories.push(open_component(&path, true)?);
        }
        path.push(file_name);
        let file = open_component(&path, false)?;
        Ok(Self {
            path,
            _directories: directories,
            file,
        })
    }

    fn fingerprint(&mut self) -> Result<Fingerprint, ProgramError> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the live file owns its handle and info is a valid out parameter.
        unsafe { GetFileInformationByHandle(HANDLE(self.file.as_raw_handle()), &mut info) }
            .map_err(|_| ProgramError::TargetUnavailable)?;
        let mut digest = Sha256::new();
        io::copy(&mut Read::by_ref(&mut self.file), &mut digest)
            .map_err(|_| ProgramError::TargetUnavailable)?;
        Ok(Fingerprint {
            volume: info.dwVolumeSerialNumber,
            file_index: (info.nFileIndexHigh, info.nFileIndexLow),
            digest: digest.finalize().into(),
        })
    }
}

fn local_executable_path(
    selected: &Path,
) -> Result<(PathBuf, Vec<&std::ffi::OsStr>), ProgramError> {
    let mut parts = selected.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(ProgramError::UnsupportedTarget);
    };
    let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
        return Err(ProgramError::UnsupportedTarget);
    };
    if parts.next() != Some(Component::RootDir) {
        return Err(ProgramError::UnsupportedTarget);
    }
    let components = parts
        .map(|part| match part {
            Component::Normal(name)
                if name.to_str().is_some_and(|name| {
                    !name.ends_with(['.', ' ']) && !name.contains([':', '\0'])
                }) =>
            {
                Ok(name)
            }
            _ => Err(ProgramError::UnsupportedTarget),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let name = components
        .last()
        .and_then(|name| name.to_str())
        .ok_or(ProgramError::UnsupportedTarget)?
        .to_ascii_lowercase();
    if !name.ends_with(".exe")
        || matches!(
            name.as_str(),
            "cmd.exe"
                | "powershell.exe"
                | "pwsh.exe"
                | "wscript.exe"
                | "cscript.exe"
                | "mshta.exe"
                | "rundll32.exe"
                | "regsvr32.exe"
                | "bash.exe"
                | "sh.exe"
                | "wsl.exe"
        )
    {
        return Err(ProgramError::UnsupportedTarget);
    }
    let root = [u16::from(drive), b':' as u16, b'\\' as u16, 0];
    // SAFETY: root points to a NUL-terminated Windows drive root.
    if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != DRIVE_FIXED {
        return Err(ProgramError::UnsupportedTarget);
    }
    Ok((
        PathBuf::from(format!(r"\\?\{}:\", char::from(drive))),
        components,
    ))
}

fn open_component(path: &Path, directory: bool) -> Result<File, ProgramError> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
    if directory {
        options
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
            .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).0);
    }
    let file = options
        .open(path)
        .map_err(|_| ProgramError::TargetUnavailable)?;
    let metadata = file
        .metadata()
        .map_err(|_| ProgramError::TargetUnavailable)?;
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        || if directory {
            !metadata.is_dir()
        } else {
            !metadata.is_file()
        }
    {
        return Err(ProgramError::UnsupportedTarget);
    }
    Ok(file)
}
