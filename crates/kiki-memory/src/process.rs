use std::io;
use tokio::process::{Child, Command};

pub(super) struct ProcessTree {
    #[cfg(unix)]
    pid: Option<i32>,
    #[cfg(windows)]
    job: windows::Job,
}

impl ProcessTree {
    pub(super) fn new() -> io::Result<Self> {
        Ok(Self {
            #[cfg(unix)]
            pid: None,
            #[cfg(windows)]
            job: windows::Job::new()?,
        })
    }

    pub(super) fn prepare(&self, command: &mut Command) {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.as_std_mut().process_group(0);
        }
        #[cfg(windows)]
        self.job.prepare(command);
    }

    pub(super) fn start(&mut self, child: &Child) -> io::Result<()> {
        #[cfg(unix)]
        {
            self.pid = child.id().and_then(|pid| i32::try_from(pid).ok());
            Ok(())
        }
        #[cfg(windows)]
        self.job.start(child)
    }

    pub(super) fn reaped(&mut self) {
        #[cfg(unix)]
        {
            self.pid = None;
        }
    }
}

#[cfg(unix)]
impl Drop for ProcessTree {
    fn drop(&mut self) {
        if let Some(pid) = self.pid {
            // SAFETY: the child starts in its own process group with this positive
            // PID. The negative value addresses that group, and kill takes no pointers.
            unsafe { libc::kill(-pid, libc::SIGKILL) };
        }
    }
}

#[cfg(windows)]
mod windows {
    use std::{
        io,
        mem::{size_of, zeroed},
        ptr::null,
    };
    use tokio::process::{Child, Command};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD,
                THREADENTRY32,
            },
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
                SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            },
            Threading::{
                OpenThread, ResumeThread, CREATE_NO_WINDOW, CREATE_SUSPENDED, THREAD_SUSPEND_RESUME,
            },
        },
    };

    struct Handle(HANDLE);

    impl Handle {
        fn new(handle: HANDLE) -> io::Result<Self> {
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(handle))
        }
    }

    // SAFETY: Handle uniquely owns a Windows kernel handle. It can be moved and
    // closed from another thread, and no reference to its raw value is shared.
    unsafe impl Send for Handle {}

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: only successful Win32 calls construct Handle, and Drop
            // closes its owned handle once after all borrows have ended.
            unsafe { CloseHandle(self.0) };
        }
    }

    pub(super) struct Job(Handle);

    impl Job {
        pub(super) fn new() -> io::Result<Self> {
            // SAFETY: null security attributes and name request an unnamed job
            // with default security. Handle takes ownership of a successful result.
            let job = Handle::new(unsafe { CreateJobObjectW(null(), null()) })?;
            // SAFETY: this C structure contains numeric fields and numeric
            // substructures that accept zero initialization.
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: job is live, and the pointer and byte length describe
            // the initialized extended-info structure for the duration of the call.
            let configured = unsafe {
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            };
            if configured == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(job))
        }

        pub(super) fn prepare(&self, command: &mut Command) {
            command.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
        }

        pub(super) fn start(&self, child: &Child) -> io::Result<()> {
            let pid = child
                .id()
                .ok_or_else(|| io::Error::other("missing memory Git PID"))?;
            let handle = child
                .raw_handle()
                .ok_or_else(|| io::Error::other("missing memory Git process handle"))?;
            // SAFETY: self owns a live job and child owns the suspended
            // process handle. The call borrows both before the child is resumed.
            if unsafe { AssignProcessToJobObject(self.0 .0, handle) } == 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: the thread-snapshot flag accepts PID zero for the system
            // thread list. Handle owns the returned handle after success.
            let snapshot = Handle::new(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) })?;
            // SAFETY: THREADENTRY32 is a C structure of integer fields. The
            // required size is set before passing it to the enumeration API.
            let mut entry: THREADENTRY32 = unsafe { zeroed() };
            entry.dwSize = size_of::<THREADENTRY32>() as u32;
            // SAFETY: snapshot is a live thread snapshot, and entry is writable
            // storage with the size required by Thread32First.
            let mut available = unsafe { Thread32First(snapshot.0, &mut entry) };
            while available != 0 {
                if entry.th32OwnerProcessID == pid {
                    // SAFETY: the ID comes from a successfully enumerated entry
                    // for the child. OpenThread validates the ID and access mask.
                    let thread = Handle::new(unsafe {
                        OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID)
                    })?;
                    // SAFETY: thread owns a live handle opened with suspend/resume
                    // rights. Resuming does not transfer ownership of that handle.
                    if unsafe { ResumeThread(thread.0) } == u32::MAX {
                        return Err(io::Error::last_os_error());
                    }
                    return Ok(());
                }
                entry.dwSize = size_of::<THREADENTRY32>() as u32;
                // SAFETY: the same snapshot and size-initialized writable entry
                // remain live for the next enumeration call.
                available = unsafe { Thread32Next(snapshot.0, &mut entry) };
            }
            Err(io::Error::other("missing suspended memory Git thread"))
        }
    }
}
