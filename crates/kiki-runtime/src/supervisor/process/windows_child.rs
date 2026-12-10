use std::borrow::Cow;
use std::cmp::Ordering;
use std::ffi::OsStr;
use std::io;
use std::marker::PhantomData;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::process::Command;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{BOOL, HANDLE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Globalization::{
    CompareStringOrdinal, CSTR_EQUAL, CSTR_GREATER_THAN, CSTR_LESS_THAN,
};
use windows::Win32::System::JobObjects::{
    IsProcessInJob, JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetCurrentProcess,
    InitializeProcThreadAttributeList, ResumeThread, TerminateProcess, UpdateProcThreadAttribute,
    WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT,
    EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST, STARTF_USESTDHANDLES,
    STARTUPINFOEXW,
};

pub(crate) struct Child {
    process: OwnedHandle,
    thread: Option<OwnedHandle>,
    pid: u32,
    output: Option<super::windows_output::PendingOutput>,
    output_stop: Option<tokio::sync::oneshot::Sender<()>>,
}

impl Child {
    pub(super) fn id(&self) -> u32 {
        self.pid
    }

    pub(super) fn process_handle(&self) -> std::os::windows::io::BorrowedHandle<'_> {
        use std::os::windows::io::AsHandle;
        self.process.as_handle()
    }

    pub(crate) fn confirm_job(&self, job: HANDLE) -> io::Result<()> {
        let mut assigned = BOOL::default();
        // SAFETY: the supervisor owns job, self owns the process handle,
        // and assigned is a writable BOOL output.
        unsafe { IsProcessInJob(handle(&self.process), job, &mut assigned) }
            .map_err(io::Error::other)?;
        if !assigned.as_bool() {
            return Err(io::Error::other("child job membership unconfirmed"));
        }
        Ok(())
    }

    pub(super) fn watch_output(
        &mut self,
        log: impl FnMut(Option<&str>) + Send + 'static,
        status: impl FnMut(Option<&str>) + Send + 'static,
    ) -> io::Result<()> {
        if let Some(output) = self.output.take() {
            self.output_stop =
                Some(output.start(self.process.try_clone()?, self.pid, log, status)?);
        }
        Ok(())
    }

    pub(crate) fn resume(&mut self) -> io::Result<()> {
        let thread = self.thread.take().expect("Rio starts suspended");
        // SAFETY: the retained primary thread handle has suspend/resume access.
        if unsafe { ResumeThread(handle(&thread)) } != 1 {
            return Err(io::Error::other("child primary thread resume unconfirmed"));
        }
        Ok(())
    }

    pub(crate) fn has_exited(&self) -> io::Result<bool> {
        // SAFETY: the owned process handle has synchronization access.
        match unsafe { WaitForSingleObject(handle(&self.process), 0) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            WAIT_FAILED => Err(io::Error::last_os_error()),
            _ => Err(io::Error::other("unexpected Rio process wait result")),
        }
    }

    pub(crate) fn kill(&mut self) -> io::Result<()> {
        // SAFETY: the owned process handle has termination access.
        unsafe { TerminateProcess(handle(&self.process), 1) }.map_err(io::Error::other)
    }

    pub(crate) fn exit_code(&self) -> io::Result<u32> {
        let mut code = 0;
        // SAFETY: the process handle and output pointer are valid.
        unsafe {
            windows::Win32::System::Threading::GetExitCodeProcess(handle(&self.process), &mut code)
        }
        .map_err(io::Error::other)?;
        Ok(code)
    }

    #[cfg(test)]
    pub(super) fn wait(&self) -> io::Result<()> {
        // SAFETY: the owned process handle remains live for this wait.
        if unsafe { WaitForSingleObject(handle(&self.process), u32::MAX) } == WAIT_OBJECT_0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    #[cfg(test)]
    pub(super) fn wait_for_fixture_exit(&self, milliseconds: u32) -> io::Result<bool> {
        // SAFETY: the owned process handle remains live for this wait.
        match unsafe { WaitForSingleObject(handle(&self.process), milliseconds) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

struct Attributes<'a> {
    _storage: Vec<usize>,
    raw: LPPROC_THREAD_ATTRIBUTE_LIST,
    _handles: PhantomData<&'a [HANDLE]>,
}

impl<'a> Attributes<'a> {
    fn new(count: u32) -> io::Result<Self> {
        let mut bytes = 0;
        // SAFETY: a null list queries the required size into a valid output.
        let _ = unsafe {
            InitializeProcThreadAttributeList(
                LPPROC_THREAD_ATTRIBUTE_LIST::default(),
                count,
                0,
                &mut bytes,
            )
        };
        if bytes == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut storage = vec![0_usize; bytes.div_ceil(size_of::<usize>())];
        let raw = LPPROC_THREAD_ATTRIBUTE_LIST(storage.as_mut_ptr().cast());
        // SAFETY: storage is aligned and has at least the requested byte count.
        unsafe { InitializeProcThreadAttributeList(raw, count, 0, &mut bytes) }
            .map_err(io::Error::other)?;
        Ok(Self {
            _storage: storage,
            raw,
            _handles: PhantomData,
        })
    }

    fn set_handles(&self, attribute: u32, handles: &'a [HANDLE]) -> io::Result<()> {
        // SAFETY: the caller keeps this array live through creation and list
        // deletion. Both attributes take arrays of native HANDLE values.
        unsafe {
            UpdateProcThreadAttribute(
                self.raw,
                0,
                attribute as usize,
                Some(handles.as_ptr().cast()),
                size_of_val(handles),
                None,
                None,
            )
        }
        .map_err(io::Error::other)
    }
}

impl Drop for Attributes<'_> {
    fn drop(&mut self) {
        // SAFETY: raw names this object's successfully initialized list.
        unsafe { DeleteProcThreadAttributeList(self.raw) };
    }
}

const CREATE_RIO_IN_JOB: &str = "create suspended Rio child in Job";

#[derive(Clone, Copy, Debug, Default)]
pub(super) enum ForegroundStart {
    #[default]
    First,
    Replacement {
        prior_exit_code: Option<u32>,
    },
}

impl ForegroundStart {
    fn description(self) -> String {
        match self {
            Self::First => "first launch".into(),
            Self::Replacement { prior_exit_code } => {
                format!("replacement, prior child exited, exit_code={prior_exit_code:?}")
            }
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{operation}{diagnostic}")]
struct SpawnOperation {
    operation: Cow<'static, str>,
    diagnostic: String,
    #[source]
    source: io::Error,
}

fn spawn_error(operation: impl Into<Cow<'static, str>>, source: io::Error) -> io::Error {
    io::Error::new(
        source.kind(),
        SpawnOperation {
            operation: operation.into(),
            diagnostic: String::new(),
            source,
        },
    )
}

pub(super) fn diagnose_foreground_create_failure(
    error: &mut io::Error,
    job: HANDLE,
    start: ForegroundStart,
) {
    let Some(operation) = error
        .get_mut()
        .and_then(|source| source.downcast_mut::<SpawnOperation>())
        .filter(|operation| operation.operation == CREATE_RIO_IN_JOB)
    else {
        return;
    };
    operation.diagnostic = format!(
        " [{}; creator pid={}; owned job: {}; creator immediate job: {}]",
        start.description(),
        std::process::id(),
        job_state(job),
        job_state(HANDLE::default()),
    );
    let hresult = operation
        .source
        .get_ref()
        .and_then(|source| source.downcast_ref::<windows::core::Error>())
        .map(windows::core::Error::code);
    log::warn!(
        "[Supervisor] {} {hresult:?}{}",
        operation.operation,
        operation.diagnostic,
    );
}

fn job_state(job: HANDLE) -> String {
    let mut member = BOOL::default();
    let mut accounting = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    // SAFETY: job is supervisor-owned or NULL (any membership and the creator's
    // immediate job). Each query has initialized storage of the requested type.
    let (membership, active, limits) = unsafe {
        let membership =
            IsProcessInJob(GetCurrentProcess(), job, &mut member).map(|()| member.as_bool());
        let active = QueryInformationJobObject(
            job,
            JobObjectBasicAccountingInformation,
            (&mut accounting as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
            size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
            None,
        )
        .map(|()| accounting.ActiveProcesses);
        let limits = QueryInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&mut limits as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            None,
        )
        .map(|()| {
            let basic = limits.BasicLimitInformation;
            (basic.LimitFlags.0, basic.ActiveProcessLimit)
        });
        (membership, active, limits)
    };
    format!(
        "creator_member={:?}, active={:?}, (limit_flags, active_limit)={:?}",
        membership.map_err(|error| error.code().0),
        active.map_err(|error| error.code().0),
        limits.map_err(|error| error.code().0),
    )
}

pub(super) fn spawn(command: Command, job: HANDLE, managed_output: bool) -> io::Result<Child> {
    spawn_prepared(command, job, managed_output, || {})
}

pub(super) fn spawn_prepared(
    mut command: Command,
    job: HANDLE,
    managed_output: bool,
    prepared: impl FnOnce(),
) -> io::Result<Child> {
    let output = managed_output
        .then(|| super::windows_output::PendingOutput::bind(&mut command))
        .transpose()
        .map_err(|e| spawn_error("open Rio output channels", e))?;
    let mut child = spawn_in_job(&command, job, None, prepared)?;
    child.output = output;
    Ok(child)
}

pub(super) fn spawn_foreground(
    command: &Command,
    job: HANDLE,
) -> io::Result<(Child, io::PipeReader, io::PipeWriter)> {
    use std::os::windows::io::AsHandle;

    let (reader, writer) = io::pipe()?;
    let (lifetime_read, lifetime_write) = io::pipe()?;
    let lifetime_read = inheritable_copy(lifetime_read.as_handle())?;
    let null = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("NUL")?;
    let writer = inheritable_copy(writer.as_handle())?;
    let null = inheritable_copy(null.as_handle())?;
    let child = spawn_in_job(command, job, Some((&writer, &null, &lifetime_read)), || {})?;
    Ok((child, reader, lifetime_write))
}

fn inheritable_copy(source: std::os::windows::io::BorrowedHandle<'_>) -> io::Result<OwnedHandle> {
    use windows::Win32::Foundation::{DuplicateHandle, DUPLICATE_SAME_ACCESS};

    let mut duplicate = HANDLE::default();
    // SAFETY: source is borrowed for this call. Both process arguments refer to
    // this process and duplicate receives a new owned handle on success.
    unsafe {
        let process = GetCurrentProcess();
        DuplicateHandle(
            process,
            HANDLE(source.as_raw_handle()),
            process,
            &mut duplicate,
            0,
            true,
            DUPLICATE_SAME_ACCESS,
        )
        .map_err(io::Error::other)?;
        Ok(OwnedHandle::from_raw_handle(duplicate.0))
    }
}

fn spawn_in_job(
    command: &Command,
    job: HANDLE,
    stdio: Option<(&OwnedHandle, &OwnedHandle, &OwnedHandle)>,
    prepared: impl FnOnce(),
) -> io::Result<Child> {
    let program = system_executable(command.get_program(), stdio.is_some())
        .map_err(|e| spawn_error("resolve Rio executable", e))?;
    let application = wide_nul(program.as_os_str())?;
    let mut line = command_line(program.as_os_str(), command)?;
    let directory = command
        .get_current_dir()
        .map(|dir| wide_nul(dir.as_os_str()))
        .transpose()?;
    let environment = environment_block(command)?;
    let jobs = [job];
    let inherited =
        stdio.map(|(stdout, null, stdin)| [handle(stdout), handle(null), handle(stdin)]);
    let attributes = Attributes::new(if inherited.is_some() { 2 } else { 1 })?;
    attributes.set_handles(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)?;
    let mut startup = startup_info(&attributes);
    if let Some(handles) = &inherited {
        attributes.set_handles(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, handles)?;
        startup.StartupInfo.dwFlags |= STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdOutput = handles[0];
        startup.StartupInfo.hStdInput = handles[2];
        startup.StartupInfo.hStdError = handles[1];
    }
    prepared();
    let info = create_suspended_process(
        &application,
        &mut line,
        directory.as_deref(),
        &environment,
        &startup,
    )
    .map_err(|e| spawn_error(CREATE_RIO_IN_JOB, e))?;
    Ok(owned_child(info))
}

/// Start the fixed native preview executable suspended and inside its
/// lease's job. No standard handles from the application are inherited.
pub(crate) fn spawn_preview(command: &Command, job: HANDLE) -> io::Result<Child> {
    let program = std::path::Path::new(command.get_program());
    if !program.is_absolute() || program.file_name() != Some(OsStr::new("preview.exe")) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid preview executable",
        ));
    }
    let application = wide_nul(program.as_os_str())?;
    let mut line = command_line(program.as_os_str(), command)?;
    let directory = wide_nul(program.parent().expect("absolute executable").as_os_str())?;
    let environment = environment_block(command)?;
    let jobs = [job];
    let attributes = Attributes::new(1)?;
    attributes.set_handles(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)?;
    let info = create_suspended_process(
        &application,
        &mut line,
        Some(&directory),
        &environment,
        &startup_info(&attributes),
    )?;
    Ok(owned_child(info))
}

fn create_suspended_process(
    application: &[u16],
    line: &mut [u16],
    directory: Option<&[u16]>,
    environment: &[u16],
    startup: &STARTUPINFOEXW,
) -> io::Result<PROCESS_INFORMATION> {
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: all buffers are live and terminated as required. The caller
    // retains the startup attribute list and the handles referenced by it.
    unsafe {
        CreateProcessW(
            PCWSTR(application.as_ptr()),
            PWSTR(line.as_mut_ptr()),
            None,
            None,
            startup.StartupInfo.dwFlags.contains(STARTF_USESTDHANDLES),
            CREATE_SUSPENDED
                | CREATE_UNICODE_ENVIRONMENT
                | EXTENDED_STARTUPINFO_PRESENT
                | CREATE_NO_WINDOW,
            Some(environment.as_ptr().cast()),
            directory.map_or(PCWSTR::null(), |dir| PCWSTR(dir.as_ptr())),
            &startup.StartupInfo,
            &mut info,
        )
    }
    .map_err(io::Error::other)?;
    Ok(info)
}

fn owned_child(info: PROCESS_INFORMATION) -> Child {
    // SAFETY: all callers pass successful process creation outputs, once.
    let (process, thread) = unsafe { take_process_handles(info) };
    Child {
        process,
        thread: Some(thread),
        pid: info.dwProcessId,
        output: None,
        output_stop: None,
    }
}

fn startup_info(attributes: &Attributes<'_>) -> STARTUPINFOEXW {
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.lpAttributeList = attributes.raw;
    startup
}

unsafe fn take_process_handles(info: PROCESS_INFORMATION) -> (OwnedHandle, OwnedHandle) {
    // SAFETY: callers only pass successful CreateProcessW outputs, once.
    unsafe {
        (
            OwnedHandle::from_raw_handle(info.hProcess.0),
            OwnedHandle::from_raw_handle(info.hThread.0),
        )
    }
}

fn handle(owned: &OwnedHandle) -> HANDLE {
    HANDLE(owned.as_raw_handle())
}

fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let value: Vec<_> = value.encode_wide().collect();
    if value.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "NUL in Rio launch input",
        ));
    }
    Ok(value)
}

fn wide_nul(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut value = wide(value)?;
    value.push(0);
    Ok(value)
}

fn system_executable(program: &OsStr, foreground: bool) -> io::Result<PathBuf> {
    let path = std::path::Path::new(program);
    if foreground
        && path.is_absolute()
        && path.file_name() == Some(super::FOREGROUND_RIO_BINARY.as_ref())
    {
        return Ok(path.to_owned());
    }
    if program == "node" {
        return std::env::var_os("PATH")
            .into_iter()
            .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
            .filter(|directory| directory.is_absolute())
            .map(|directory| directory.join("node.exe"))
            .find(|candidate| candidate.is_file())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "node.exe not found on PATH"));
    }
    #[cfg(test)]
    if path.is_absolute() {
        return Ok(path.to_owned());
    }
    let file = match program.to_str() {
        Some("cmd") => "cmd.exe",
        #[cfg(test)]
        Some("powershell") => r"WindowsPowerShell\v1.0\powershell.exe",
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unknown Rio launch executable",
            ))
        }
    };
    let mut buffer = vec![0_u16; 260];
    loop {
        // SAFETY: the buffer is writable for the supplied length.
        let length = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        if length < buffer.len() {
            let directory = std::ffi::OsString::from_wide(&buffer[..length]);
            return Ok(PathBuf::from(directory).join(file));
        }
        buffer.resize(length + 1, 0);
    }
}

fn command_line(program: &OsStr, command: &Command) -> io::Result<Vec<u16>> {
    const SPACE: u16 = b' ' as u16;
    const QUOTE: u16 = b'"' as u16;
    const SLASH: u16 = b'\\' as u16;
    let mut line = Vec::new();
    for argument in std::iter::once(program).chain(command.get_args()) {
        let argument = wide(argument)?;
        if !line.is_empty() {
            line.push(SPACE);
        }
        let quoted =
            argument.is_empty() || argument.iter().any(|&c| matches!(c, SPACE | 9 | QUOTE));
        if quoted {
            line.push(QUOTE);
        }
        let mut slashes = 0;
        for c in argument {
            if c == SLASH {
                slashes += 1;
                continue;
            }
            line.extend(std::iter::repeat_n(
                SLASH,
                if c == QUOTE { 2 * slashes + 1 } else { slashes },
            ));
            line.push(c);
            slashes = 0;
        }
        line.extend(std::iter::repeat_n(
            SLASH,
            if quoted { 2 * slashes } else { slashes },
        ));
        if quoted {
            line.push(QUOTE);
        }
    }
    line.push(0);
    Ok(line)
}

fn compare_names(left: &[u16], right: &[u16]) -> Ordering {
    // SAFETY: both slices describe live UTF-16 data of environment key length.
    match unsafe { CompareStringOrdinal(left, right, true) } {
        CSTR_EQUAL => Ordering::Equal,
        CSTR_LESS_THAN => Ordering::Less,
        CSTR_GREATER_THAN => Ordering::Greater,
        _ => left.cmp(right),
    }
}

fn environment_block(command: &Command) -> io::Result<Vec<u16>> {
    let mut entries = std::env::vars_os()
        .map(|(key, value)| Ok((wide(&key)?, wide(&value)?)))
        .collect::<io::Result<Vec<_>>>()?;
    for (key, value) in command.get_envs() {
        let key = wide(key)?;
        entries.retain(|(existing, _)| compare_names(existing, &key) != Ordering::Equal);
        if let Some(value) = value {
            entries.push((key, wide(value)?));
        }
    }
    entries.sort_by(|(left, _), (right, _)| compare_names(left, right));
    let mut block = Vec::new();
    for (key, value) in entries {
        block.extend(key);
        block.push(b'=' as u16);
        block.extend(value);
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

#[cfg(test)]
mod tests {
    use super::super::ForegroundRoute;
    use super::*;

    #[test]
    fn spawn_diagnostic_retains_operation_and_hresult() {
        let directory = tempfile::tempdir().unwrap();
        let manager =
            super::super::ProcessManager::new(directory.path().into(), Default::default()).unwrap();
        let job = manager.job_handle;
        for (start, details) in [
            (ForegroundStart::First, "first launch"),
            (
                ForegroundStart::Replacement {
                    prior_exit_code: Some(1),
                },
                "replacement, prior child exited, exit_code=Some(1)",
            ),
            (
                ForegroundStart::Replacement {
                    prior_exit_code: None,
                },
                "replacement, prior child exited, exit_code=None",
            ),
        ] {
            let denied =
                windows::core::Error::from_hresult(windows::Win32::Foundation::E_ACCESSDENIED);
            let mut source = spawn_error(CREATE_RIO_IN_JOB, io::Error::other(denied));
            diagnose_foreground_create_failure(&mut source, job, start);
            let report = anyhow::Error::new(crate::RuntimeError::from(
                crate::ProcessError::ProcessSpawn { source },
            ));
            let native = report
                .chain()
                .find_map(|cause| {
                    cause
                        .downcast_ref::<io::Error>()?
                        .get_ref()?
                        .downcast_ref::<windows::core::Error>()
                })
                .expect("original Windows error");
            assert_eq!(native.code(), windows::Win32::Foundation::E_ACCESSDENIED);
            let message = format!("{report:#}");
            for expected in [
                CREATE_RIO_IN_JOB,
                "0x80070005",
                details,
                "owned job: creator_member=Ok(false), active=Ok(0)",
                "creator immediate job: creator_member=",
            ] {
                assert!(
                    message.contains(expected),
                    "missing {expected:?} in {message}"
                );
            }
        }

        let mut other = spawn_error("resolve Rio executable", io::Error::other("other stage"));
        diagnose_foreground_create_failure(&mut other, job, ForegroundStart::First);
        assert_eq!(other.to_string(), "resolve Rio executable");

        let missing_executable = || {
            let mut command =
                Command::new(directory.path().join(super::super::FOREGROUND_RIO_BINARY));
            command
                .arg("fixture-argument-must-not-escape")
                .env("KIKI_TEST_RIO_DIAGNOSTIC", "fixture-value-must-not-escape");
            let error = manager
                .start_foreground_locked(command, None, ForegroundRoute::Voice)
                .unwrap_err();
            format!("{:#}", anyhow::Error::new(error))
        };
        let report = missing_executable();
        assert!(report.contains(CREATE_RIO_IN_JOB), "{report}");
        assert!(report.contains("first launch"), "{report}");
        assert!(!report.contains("must-not-escape"), "{report}");
        assert!(!report.contains("KIKI_TEST_RIO_DIAGNOSTIC"), "{report}");

        let mut fixture = Command::new("cmd");
        fixture.args(["/D", "/C", "exit", "23"]);
        manager
            .start_foreground_locked(fixture, None, ForegroundRoute::Voice)
            .unwrap();
        assert!(manager
            .rio_process
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .child
            .wait_for_fixture_exit(5_000)
            .unwrap());
        manager.stop_rio().unwrap();

        let report = missing_executable();
        assert!(report.contains(CREATE_RIO_IN_JOB), "{report}");
        assert!(
            report.contains("replacement, prior child exited, exit_code=Some(23)"),
            "{report}"
        );
    }
}
