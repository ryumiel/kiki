use std::borrow::Cow;
use std::cmp::Ordering;
use std::ffi::OsStr;
use std::io::{self, PipeReader, PipeWriter};
use std::marker::PhantomData;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::process::Command;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    DuplicateHandle, BOOL, DUPLICATE_SAME_ACCESS, HANDLE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Globalization::{
    CompareStringOrdinal, CSTR_EQUAL, CSTR_GREATER_THAN, CSTR_LESS_THAN,
};
use windows::Win32::System::Console::{GetConsoleMode, CONSOLE_MODE};
use windows::Win32::System::JobObjects::IsProcessInJob;
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetCurrentProcess,
    InitializeProcThreadAttributeList, ResumeThread, TerminateProcess, UpdateProcThreadAttribute,
    WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT,
    EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
    PROC_THREAD_ATTRIBUTE_JOB_LIST, PROC_THREAD_ATTRIBUTE_PARENT_PROCESS, STARTF_USESTDHANDLES,
    STARTUPINFOEXW,
};

pub(crate) struct Child {
    process: OwnedHandle,
    thread: Option<OwnedHandle>,
    donor: Option<Donor>,
    pid: u32,
    pub(super) stdout: Option<PipeReader>,
    pub(super) stderr: Option<PipeReader>,
}

impl Child {
    pub(super) fn id(&self) -> u32 {
        self.pid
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

    pub(super) fn release_donor(&mut self) -> io::Result<()> {
        if let Some(donor) = &self.donor {
            donor.stop()?;
            self.donor = None;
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

#[derive(Debug, thiserror::Error)]
#[error("{operation}")]
struct SpawnOperation {
    operation: Cow<'static, str>,
    #[source]
    source: io::Error,
}

fn spawn_error(operation: impl Into<Cow<'static, str>>, source: io::Error) -> io::Error {
    io::Error::new(
        source.kind(),
        SpawnOperation {
            operation: operation.into(),
            source,
        },
    )
}

pub(super) fn spawn(command: &Command, job: HANDLE, inherit_output: bool) -> io::Result<Child> {
    spawn_with_donor(command, job, inherit_output, || {})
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
        false,
        true,
    )?;
    Ok(owned_child(info, None, None, None))
}

fn spawn_with_donor(
    command: &Command,
    job: HANDLE,
    inherit_output: bool,
    prepared: impl FnOnce(),
) -> io::Result<Child> {
    let program = system_executable(command.get_program())
        .map_err(|e| spawn_error("resolve Rio executable", e))?;
    let application =
        wide_nul(program.as_os_str()).map_err(|e| spawn_error("encode executable path", e))?;
    let mut line = command_line(program.as_os_str(), command)
        .map_err(|e| spawn_error("encode command line", e))?;
    let directory = command
        .get_current_dir()
        .map(|dir| wide_nul(dir.as_os_str()))
        .transpose()
        .map_err(|e| spawn_error("encode working directory", e))?;
    let environment =
        environment_block(command).map_err(|e| spawn_error("encode environment block", e))?;
    let child_creation_error = |e| {
        let name = program.file_name().unwrap_or_default().to_string_lossy();
        spawn_error(format!("create suspended child {name}"), e)
    };
    let stdin = std::io::stdin().as_raw_handle();
    let stdout = std::io::stdout().as_raw_handle();
    let stderr = std::io::stderr().as_raw_handle();
    let [console_in, console_out, console_err] = [stdin, stdout, stderr].map(is_console);

    // Without redirection, let Windows supply the attached console handles.
    // These handles cannot be duplicated into another process.
    if inherit_output
        && [stdin, stdout, stderr]
            .into_iter()
            .all(|raw| HANDLE(raw).is_invalid() || is_console(raw))
    {
        let jobs = [job];
        let attributes = Attributes::new(1)
            .map_err(|e| spawn_error("initialize child startup attributes", e))?;
        attributes
            .set_handles(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)
            .map_err(|e| spawn_error("set child job attribute", e))?;
        prepared();
        let info = create_suspended_process(
            &application,
            &mut line,
            directory.as_deref(),
            &environment,
            &startup_info(&attributes),
            false,
            false,
        )
        .map_err(child_creation_error)?;
        return Ok(owned_child(info, None, None, None));
    }

    let (stdout_reader, stdout_writer) =
        output(inherit_output && !console_out).map_err(|e| spawn_error("open stdout pipe", e))?;
    let (stderr_reader, stderr_writer) =
        output(inherit_output && !console_err).map_err(|e| spawn_error("open stderr pipe", e))?;
    // The donor's handle table is isolated from unrelated spawns in this
    // process. Rio inherits the donor's job and its dedicated standard handles.
    let donor = Donor::new(job)?;
    let stdin = if console_in {
        std::ptr::null_mut()
    } else {
        stdin
    };
    let stdout_handle = stdout_writer
        .as_ref()
        .map_or(stdout, AsRawHandle::as_raw_handle);
    let stderr_handle = stderr_writer
        .as_ref()
        .map_or(stderr, AsRawHandle::as_raw_handle);
    let standard = [
        donor
            .duplicate(stdin)
            .map_err(|e| spawn_error("duplicate stdin into donor", e))?,
        donor
            .duplicate(stdout_handle)
            .map_err(|e| spawn_error("duplicate stdout into donor", e))?,
        donor
            .duplicate(stderr_handle)
            .map_err(|e| spawn_error("duplicate stderr into donor", e))?,
    ];
    let inherit = standard.iter().any(|handle| !handle.is_invalid());
    let parents = [handle(&donor.0)];
    let attributes =
        Attributes::new(1).map_err(|e| spawn_error("initialize child startup attributes", e))?;
    attributes
        .set_handles(PROC_THREAD_ATTRIBUTE_PARENT_PROCESS, &parents)
        .map_err(|e| spawn_error("set child parent attribute", e))?;
    let mut startup = startup_info(&attributes);
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    [
        startup.StartupInfo.hStdInput,
        startup.StartupInfo.hStdOutput,
        startup.StartupInfo.hStdError,
    ] = standard;
    prepared();
    let info = create_suspended_process(
        &application,
        &mut line,
        directory.as_deref(),
        &environment,
        &startup,
        inherit,
        true,
    )
    .map_err(child_creation_error)?;
    #[allow(unused_mut)] // Test-only diagnostics terminate the child on failure.
    let mut child = owned_child(info, Some(donor), stdout_reader, stderr_reader);
    #[cfg(test)]
    for (index, source) in [stdout_writer.as_ref(), stderr_writer.as_ref()]
        .into_iter()
        .enumerate()
    {
        if let Some(source) = source {
            if let Err(error) =
                verify_inherited_writer(handle(&child.process), standard[index + 1], source)
            {
                let _ = child.kill();
                return Err(spawn_error(
                    ["verify inherited stdout", "verify inherited stderr"][index],
                    error,
                ));
            }
        }
    }
    Ok(child)
}

#[cfg(test)]
fn verify_inherited_writer(
    process: HANDLE,
    inherited: HANDLE,
    source: &PipeWriter,
) -> io::Result<()> {
    let mut duplicate = HANDLE::default();
    // SAFETY: the suspended child owns inherited, and the current process
    // receives a duplicate that is closed by OwnedHandle below.
    unsafe {
        DuplicateHandle(
            process,
            inherited,
            GetCurrentProcess(),
            &mut duplicate,
            0,
            false,
            DUPLICATE_SAME_ACCESS,
        )
    }
    .map_err(io::Error::other)?;
    // SAFETY: DuplicateHandle returned a new owned handle.
    let duplicate = unsafe { OwnedHandle::from_raw_handle(duplicate.0) };
    // SAFETY: both handles remain live during comparison.
    if !unsafe {
        windows::Win32::Foundation::CompareObjectHandles(
            handle(&duplicate),
            HANDLE(source.as_raw_handle()),
        )
    }
    .as_bool()
    {
        return Err(io::Error::other(
            "child standard writer differs from source",
        ));
    }
    Ok(())
}

fn create_suspended_process(
    application: &[u16],
    line: &mut [u16],
    directory: Option<&[u16]>,
    environment: &[u16],
    startup: &STARTUPINFOEXW,
    inherit: bool,
    no_window: bool,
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
            inherit,
            CREATE_SUSPENDED
                | CREATE_UNICODE_ENVIRONMENT
                | EXTENDED_STARTUPINFO_PRESENT
                | if no_window {
                    CREATE_NO_WINDOW
                } else {
                    Default::default()
                },
            Some(environment.as_ptr().cast()),
            directory.map_or(PCWSTR::null(), |dir| PCWSTR(dir.as_ptr())),
            &startup.StartupInfo,
            &mut info,
        )
    }
    .map_err(io::Error::other)?;
    Ok(info)
}

fn owned_child(
    info: PROCESS_INFORMATION,
    donor: Option<Donor>,
    stdout: Option<PipeReader>,
    stderr: Option<PipeReader>,
) -> Child {
    // SAFETY: all callers pass successful process creation outputs, once.
    let (process, thread) = unsafe { take_process_handles(info) };
    Child {
        process,
        thread: Some(thread),
        donor,
        pid: info.dwProcessId,
        stdout,
        stderr,
    }
}

fn is_console(raw: std::os::windows::io::RawHandle) -> bool {
    let mut mode = CONSOLE_MODE::default();
    // SAFETY: raw is a standard handle value. An absent or redirected handle
    // simply fails the query. mode is a valid writable output.
    unsafe { GetConsoleMode(HANDLE(raw), &mut mode) }.is_ok()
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

struct Donor(OwnedHandle);

#[cfg(test)]
thread_local! {
    pub(super) static DONOR_PROBE_ORDINAL: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn job_counts(job: HANDLE) -> windows::core::Result<[u32; 3]> {
    use windows::Win32::System::JobObjects::{
        JobObjectBasicAccountingInformation, QueryInformationJobObject,
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    };
    let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
    // SAFETY: the manager owns the job throughout this call and info is writable.
    unsafe {
        QueryInformationJobObject(
            job,
            JobObjectBasicAccountingInformation,
            (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
            size_of_val(&info) as u32,
            None,
        )?;
    }
    Ok([
        info.TotalProcesses,
        info.ActiveProcesses,
        info.TotalTerminatedProcesses,
    ])
}

impl Donor {
    fn new(job: HANDLE) -> io::Result<Self> {
        let jobs = [job];
        let attributes = Attributes::new(1)
            .map_err(|e| spawn_error("initialize donor startup attributes", e))?;
        attributes
            .set_handles(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)
            .map_err(|e| spawn_error("set donor job attribute", e))?;
        let startup = startup_info(&attributes);
        let system_cmd = system_executable(OsStr::new("cmd"))
            .map_err(|e| spawn_error("resolve donor executable", e))?;
        let application = wide_nul(system_cmd.as_os_str())
            .map_err(|e| spawn_error("encode donor executable path", e))?;
        let mut info = PROCESS_INFORMATION::default();
        #[cfg(test)]
        let probe = DONOR_PROBE_ORDINAL.take().map(|ordinal| {
            static ORIGIN: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
            let origin = ORIGIN.get_or_init(std::time::Instant::now);
            let mut member = BOOL::default();
            // SAFETY: a null job tests membership in any job for the current process.
            let membership =
                unsafe { IsProcessInJob(GetCurrentProcess(), HANDLE::default(), &mut member) }
                    .map(|()| member.as_bool());
            let immediate = if matches!(membership, Ok(true)) {
                use windows::Win32::System::JobObjects::{
                    JobObjectBasicLimitInformation, QueryInformationJobObject,
                    JOBOBJECT_BASIC_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
                };
                let mut info = JOBOBJECT_BASIC_LIMIT_INFORMATION::default();
                // SAFETY: a null job queries the creator's immediate job; info is writable.
                let limit = unsafe {
                    QueryInformationJobObject(
                        HANDLE::default(),
                        JobObjectBasicLimitInformation,
                        (&mut info as *mut JOBOBJECT_BASIC_LIMIT_INFORMATION).cast(),
                        size_of_val(&info) as u32,
                        None,
                    )
                }
                .map(|()| {
                    info.LimitFlags
                        .contains(JOB_OBJECT_LIMIT_ACTIVE_PROCESS)
                        .then_some(info.ActiveProcessLimit)
                });
                let active = job_counts(HANDLE::default()).map(|counts| counts[1]);
                Some((limit, active))
            } else {
                None
            };
            (
                ordinal,
                origin,
                membership,
                immediate,
                job_counts(job),
                origin.elapsed(),
            )
        });
        // SAFETY: the donor starts suspended inside the job with no inherited
        // handles. The API takes pointers to live inputs and writes info.
        let created = unsafe {
            CreateProcessW(
                PCWSTR(application.as_ptr()),
                PWSTR::null(),
                None,
                None,
                false,
                CREATE_SUSPENDED | CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT,
                None,
                PCWSTR::null(),
                &startup.StartupInfo,
                &mut info,
            )
        };
        #[cfg(test)]
        if let Some((ordinal, origin, membership, immediate, before, start)) = probe {
            // CreateProcessW's binding already captured GetLastError in created.
            let end = origin.elapsed();
            let after = job_counts(job);
            let hr = created
                .as_ref()
                .err()
                .map_or(0, |error| error.code().0 as u32);
            eprintln!(
                "DONOR_ACCOUNTING pid={} tid={} ordinal={ordinal} start_us={} end_us={} hr=0x{hr:08X} counts=[total,active,limit_terminated] before={before:?} after={after:?} creator_member={membership:?} immediate_job=(active_limit,active_count):{immediate:?}",
                std::process::id(),
                // SAFETY: the current thread ID requires no inputs.
                unsafe { windows::Win32::System::Threading::GetCurrentThreadId() },
                start.as_micros(),
                end.as_micros(),
            );
        }
        created.map_err(|e| spawn_error("create suspended cmd.exe donor", io::Error::other(e)))?;
        // SAFETY: CreateProcessW succeeded and owns both returned handles.
        let (process, _thread) = unsafe { take_process_handles(info) };
        Ok(Self(process))
    }

    fn stop(&self) -> io::Result<()> {
        // SAFETY: self owns a valid process handle with termination access.
        let kill = unsafe { TerminateProcess(handle(&self.0), 1) };
        let wait_ms = if kill.is_ok() {
            super::STOP_WAIT.as_millis() as u32
        } else {
            0
        };
        // SAFETY: self retains the process handle for this bounded wait.
        match unsafe { WaitForSingleObject(handle(&self.0), wait_ms) } {
            WAIT_OBJECT_0 => Ok(()),
            WAIT_TIMEOUT => match kill {
                Ok(()) => Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Rio handle donor stop unconfirmed",
                )),
                Err(error) => Err(io::Error::other(error)),
            },
            _ => Err(io::Error::last_os_error()),
        }
    }

    fn duplicate(&self, raw: std::os::windows::io::RawHandle) -> io::Result<HANDLE> {
        let source = HANDLE(raw);
        if source.is_invalid() {
            return Ok(HANDLE::default());
        }
        let mut duplicate = HANDLE::default();
        // SAFETY: source is live in the caller. The returned handle value is
        // owned by the donor process and only used in its inheritance table.
        unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                source,
                handle(&self.0),
                &mut duplicate,
                0,
                true,
                DUPLICATE_SAME_ACCESS,
            )
        }
        .map_err(io::Error::other)?;
        Ok(duplicate)
    }
}

impl Drop for Donor {
    fn drop(&mut self) {
        // SAFETY: the owned process handle has termination access. The donor
        // never ran, and the job retains it if termination cannot be confirmed.
        let _ = unsafe { TerminateProcess(handle(&self.0), 1) };
    }
}

fn handle(owned: &OwnedHandle) -> HANDLE {
    HANDLE(owned.as_raw_handle())
}

fn output(inherit: bool) -> io::Result<(Option<PipeReader>, Option<PipeWriter>)> {
    if inherit {
        return Ok((None, None));
    }
    let (reader, writer) = io::pipe()?;
    Ok((Some(reader), Some(writer)))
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

fn system_executable(program: &OsStr) -> io::Result<PathBuf> {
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
    use super::super::ProcessManager;
    use super::*;
    use kiki_core::config_registry::NetworkConfig;
    use std::io::Read;

    #[test]
    fn spawn_diagnostic_retains_operation_and_hresult() {
        let denied = windows::core::Error::from_hresult(windows::Win32::Foundation::E_ACCESSDENIED);
        let error = spawn_error("duplicate stdout into donor", io::Error::other(denied));
        let error = crate::RuntimeError::from(crate::ProcessError::ProcessSpawn { source: error });
        let report = anyhow::Error::new(error);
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
        assert!(message.contains("duplicate stdout into donor"), "{message}");
        assert!(message.contains("0x80070005"), "{message}");
    }

    #[test]
    fn concurrent_spawn_cannot_keep_rio_pipe_open() {
        let manager = ProcessManager::new(PathBuf::from("."), NetworkConfig::default()).unwrap();
        let mut command = Command::new("cmd");
        command.args(["/C", "echo", "rio"]);
        let mut unrelated = None;
        let mut rio = spawn_with_donor(&command, manager.job_handle, false, || {
            unrelated = Some(
                Command::new(system_executable(OsStr::new("powershell")).unwrap())
                    .args([
                        "-NoProfile",
                        "-NonInteractive",
                        "-Command",
                        "Start-Sleep -Seconds 60",
                    ])
                    .spawn()
                    .unwrap(),
            );
        })
        .unwrap();
        let mut unrelated = unrelated.unwrap();
        let observed = (|| {
            rio.release_donor()?;
            rio.resume()?;
            let mut output = rio.stdout.take().unwrap();
            let mut stderr = rio.stderr.take().unwrap();
            let (stderr_send, stderr_receive) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut text = String::new();
                let result = stderr.read_to_string(&mut text).map(|_| text);
                let _ = stderr_send.send(result);
            });
            let (send, receive) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut text = String::new();
                let result = output.read_to_string(&mut text).map(|_| text);
                let _ = send.send(result);
            });
            let text = receive
                .recv_timeout(super::super::STOP_WAIT)
                .map_err(io::Error::other)??;
            let error_text = stderr_receive
                .recv_timeout(super::super::STOP_WAIT)
                .map_err(io::Error::other)??;
            Ok::<_, io::Error>((
                text,
                unrelated.try_wait()?.is_none(),
                rio.exit_code(),
                error_text,
            ))
        })();
        let _ = unrelated.kill();
        let _ = unrelated.wait();
        let (text, still_running, exit_code, stderr) = observed.unwrap();
        assert_eq!(
            text.trim(),
            "rio",
            "exit code: {exit_code:?}, stderr: {stderr}"
        );
        assert!(still_running);
    }
}
