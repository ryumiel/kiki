use super::AdminError;
use std::{
    ffi::c_void,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
    time::Duration,
};
pub(super) type Handle = *mut c_void;
#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: Handle, access: u32, token: *mut Handle) -> i32;
    fn GetTokenInformation(
        token: Handle,
        class: u32,
        output: Handle,
        length: u32,
        required: *mut u32,
    ) -> i32;
    fn EqualSid(a: Handle, b: Handle) -> i32;
    fn IsValidSid(sid: Handle) -> i32;
    fn ConvertSidToStringSidW(sid: Handle, string: *mut *mut u16) -> i32;
    pub(super) fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        sddl: *const u16,
        revision: u32,
        descriptor: *mut Handle,
        size: *mut u32,
    ) -> i32;
    fn GetSecurityInfo(
        handle: Handle,
        kind: u32,
        information: u32,
        owner: *mut Handle,
        group: *mut Handle,
        dacl: *mut Handle,
        sacl: *mut Handle,
        descriptor: *mut Handle,
    ) -> u32;
    fn GetSecurityDescriptorControl(
        descriptor: Handle,
        control: *mut u16,
        revision: *mut u32,
    ) -> i32;
    fn IsValidAcl(acl: Handle) -> i32;
    fn GetAclInformation(acl: Handle, information: Handle, length: u32, class: u32) -> i32;
    fn GetAce(acl: Handle, index: u32, ace: *mut Handle) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> Handle;
    pub(super) fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
    fn GetExitCodeProcess(process: Handle, code: *mut u32) -> i32;
    fn CreateEventW(security: Handle, manual: i32, initial: i32, name: *const u16) -> Handle;
    fn OpenEventW(access: u32, inherit: i32, name: *const u16) -> Handle;
    fn SetEvent(event: Handle) -> i32;
    fn SetLastError(error: u32);
    fn GetLastError() -> u32;
    pub(super) fn CancelIoEx(handle: Handle, overlapped: Handle) -> i32;
    #[cfg(test)]
    pub(super) fn PeekNamedPipe(
        handle: Handle,
        buffer: Handle,
        size: u32,
        read: *mut u32,
        available: *mut u32,
        left: *mut u32,
    ) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
    fn LocalFree(memory: Handle) -> Handle;
    fn GetNamedPipeServerProcessId(pipe: Handle, pid: *mut u32) -> i32;
    fn GetNamedPipeClientProcessId(pipe: Handle, pid: *mut u32) -> i32;
    pub(super) fn CreateNamedPipeW(
        name: *const u16,
        open_mode: u32,
        pipe_mode: u32,
        max_instances: u32,
        out_size: u32,
        in_size: u32,
        timeout: u32,
        security: Handle,
    ) -> Handle;
    pub(super) fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        security: Handle,
        creation: u32,
        flags: u32,
        template: Handle,
    ) -> Handle;
}
pub(super) struct Local(pub(super) Handle);
impl Drop for Local {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: this guard uniquely owns the LocalAlloc result.
            unsafe {
                LocalFree(self.0);
            }
        }
    }
}
pub(super) struct TokenUser(Vec<u64>);
impl TokenUser {
    fn from_process(process: Handle) -> Result<Self, AdminError> {
        let mut raw = ptr::null_mut();
        // SAFETY: process is a live process handle and raw is a writable output.
        if unsafe { OpenProcessToken(process, 8, &mut raw) } == 0 {
            return Err(AdminError::Security);
        }
        // SAFETY: successful OpenProcessToken transfers a unique handle.
        let token = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut n = 0;
        // SAFETY: this is the documented bounded size query.
        unsafe {
            GetTokenInformation(token.as_raw_handle(), 1, ptr::null_mut(), 0, &mut n);
        }
        if !(16..=65536).contains(&n) {
            return Err(AdminError::Security);
        }
        let mut buffer = vec![0u64; (n as usize).div_ceil(8)];
        // SAFETY: the aligned buffer covers the reported token data size.
        if unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                1,
                buffer.as_mut_ptr().cast(),
                n,
                &mut n,
            )
        } == 0
        {
            return Err(AdminError::Security);
        }
        let user = Self(buffer);
        // SAFETY: TOKEN_USER owns the pointed-to SID while its buffer lives.
        if unsafe { IsValidSid(user.sid()) } == 0 {
            return Err(AdminError::Security);
        }
        Ok(user)
    }
    fn current() -> Result<Self, AdminError> {
        // SAFETY: GetCurrentProcess returns a valid process pseudo-handle.
        Self::from_process(unsafe { GetCurrentProcess() })
    }
    fn sid(&self) -> Handle {
        // SAFETY: TOKEN_USER begins with a SID_AND_ATTRIBUTES pointer.
        unsafe { ptr::read(self.0.as_ptr().cast::<Handle>()) }
    }
    fn same(&self, sid: Handle) -> bool {
        // SAFETY: both SIDs are validated native values retained by their owners.
        unsafe { EqualSid(self.sid(), sid) != 0 }
    }
}
#[repr(C)]
pub(super) struct SecurityAttributes {
    pub(super) length: u32,
    pub(super) descriptor: Handle,
    pub(super) inherit: i32,
}
#[repr(C)]
struct AclSize {
    count: u32,
    used: u32,
    free: u32,
}
pub(super) fn descriptor() -> Result<Local, AdminError> {
    let user = TokenUser::current()?;
    let mut text = ptr::null_mut();
    // SAFETY: the current user SID is valid and text is a writable output.
    if unsafe { ConvertSidToStringSidW(user.sid(), &mut text) } == 0 {
        return Err(AdminError::Security);
    }
    let text = Local(text.cast());
    let mut len = 0;
    // SAFETY: the system returned a NUL-terminated SID string.
    unsafe {
        while *text.0.cast::<u16>().add(len) != 0 {
            len += 1;
            if len > 184 {
                return Err(AdminError::Security);
            }
        }
    }
    // SAFETY: len was measured within the live native allocation.
    let sid = unsafe { std::slice::from_raw_parts(text.0.cast::<u16>(), len) };
    let mut sddl: Vec<u16> = "O:".encode_utf16().collect();
    sddl.extend_from_slice(sid);
    sddl.extend("D:P(A;;GA;;;".encode_utf16());
    sddl.extend_from_slice(sid);
    sddl.extend(")".encode_utf16());
    sddl.push(0);
    let mut sd = Local(ptr::null_mut());
    // SAFETY: SDDL is terminated and sd is a writable descriptor output.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut sd.0,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(AdminError::Security);
    }
    Ok(sd)
}
pub(super) fn validate_handle(handle: Handle) -> Result<(), AdminError> {
    let mut owner = ptr::null_mut();
    let mut dacl = ptr::null_mut();
    let mut sd = Local(ptr::null_mut());
    // SAFETY: handle is live; outputs remain borrowed from the guarded descriptor.
    if unsafe {
        GetSecurityInfo(
            handle,
            6,
            1 | 4,
            &mut owner,
            ptr::null_mut(),
            &mut dacl,
            ptr::null_mut(),
            &mut sd.0,
        )
    } != 0
        || owner.is_null()
        || dacl.is_null()
    {
        return Err(AdminError::Security);
    }
    let user = TokenUser::current()?;
    let mut control = 0;
    let mut revision = 0;
    // SAFETY: owner and dacl came from the retained security descriptor.
    if unsafe { IsValidSid(owner) } == 0
        || !user.same(owner)
        || unsafe { IsValidAcl(dacl) } == 0
        || unsafe { GetSecurityDescriptorControl(sd.0, &mut control, &mut revision) } == 0
        || control & 0x1000 == 0
    {
        return Err(AdminError::Security);
    }
    let mut size = AclSize {
        count: 0,
        used: 0,
        free: 0,
    };
    // SAFETY: the ACL is valid and the output has ACL_SIZE_INFORMATION layout.
    if unsafe { GetAclInformation(dacl, (&mut size as *mut AclSize).cast(), 12, 2) } == 0
        || size.count != 1
    {
        return Err(AdminError::Security);
    }
    let mut ace: Handle = ptr::null_mut();
    // SAFETY: index zero is present in the validated one-entry ACL.
    if unsafe { GetAce(dacl, 0, &mut ace) } == 0 || ace.is_null() {
        return Err(AdminError::Security);
    }
    let bytes = ace.cast::<u8>();
    // An explicit basic allow ACE for the current user is the only admitted entry.
    // SAFETY: the validated ACL retains a basic ACE and its embedded SID.
    if unsafe {
        *bytes != 0
            || *bytes.add(1) != 0
            || IsValidSid(bytes.add(8).cast()) == 0
            || !user.same(bytes.add(8).cast())
    } {
        return Err(AdminError::Security);
    }
    Ok(())
}
pub(super) fn peer(handle: Handle, server: bool) -> Result<(), AdminError> {
    peer_process(handle, server).map(|_| ())
}

fn retirement_event_name(target: &str, instance: &str) -> Result<String, AdminError> {
    if target.is_empty()
        || target.len() > 128
        || target.chars().any(|ch| matches!(ch, '\\' | '\0'))
        || !uuid::Uuid::parse_str(instance).is_ok_and(|id| id.to_string() == instance)
    {
        return Err(AdminError::Security);
    }
    let name = format!(r"Local\kiki-retired-{target}-{instance}");
    if name.encode_utf16().count() > 240 {
        return Err(AdminError::Security);
    }
    Ok(name)
}

/// The existing cleanup owner retains this capability after listener retirement.
#[derive(Clone)]
pub struct RetirementSignal {
    event: std::sync::Arc<OwnedHandle>,
    name: String,
}
impl RetirementSignal {
    pub(super) fn create(target: &str, instance: &str) -> Result<Self, AdminError> {
        let name = retirement_event_name(target, instance)?;
        let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let sd = descriptor()?;
        let mut attributes = SecurityAttributes {
            length: std::mem::size_of::<SecurityAttributes>() as u32,
            descriptor: sd.0,
            inherit: 0,
        };
        // SAFETY: name/descriptor/attributes are live; request one nonsignaled,
        // manual-reset, noninheritable event with the protected current-SID DACL.
        let (raw, error) = unsafe {
            SetLastError(0);
            let raw = CreateEventW(
                (&mut attributes as *mut SecurityAttributes).cast(),
                1,
                0,
                wide.as_ptr(),
            );
            (raw, GetLastError())
        };
        if raw.is_null() {
            return Err(AdminError::Security);
        }
        // SAFETY: a nonnull result transfers one owned handle, including when an
        // existing object was opened. The latter must be closed, never reused.
        let event = unsafe { OwnedHandle::from_raw_handle(raw) };
        if error == 183 {
            return Err(AdminError::Security);
        }
        validate_handle(event.as_raw_handle())?;
        Ok(Self {
            event: std::sync::Arc::new(event),
            name,
        })
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    /// Publish only after the existing product owner confirms all owned cleanup.
    pub fn publish(&self) -> Result<(), AdminError> {
        // SAFETY: the writer retains the event's creation handle and modify right.
        if unsafe { SetEvent(self.event.as_raw_handle()) } == 0 {
            return Err(AdminError::Unavailable);
        }
        Ok(())
    }
}

/// Passive read-only custody of this authenticated incarnation's cleanup proof.
pub struct RetirementObserver(OwnedHandle);
impl RetirementObserver {
    pub(super) fn open(target: &str, instance: &str, name: &str) -> Result<Self, AdminError> {
        if retirement_event_name(target, instance)? != name {
            return Err(AdminError::Security);
        }
        let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        // SAFETY: terminated name; request only READ_CONTROL|SYNCHRONIZE and no inheritance.
        let raw = unsafe { OpenEventW(0x0002_0000 | 0x0010_0000, 0, wide.as_ptr()) };
        if raw.is_null() {
            return Err(AdminError::Security);
        }
        // SAFETY: OpenEventW returned one owned handle.
        let event = unsafe { OwnedHandle::from_raw_handle(raw) };
        validate_handle(event.as_raw_handle())?;
        Ok(Self(event))
    }

    pub fn is_signaled(&self) -> Result<bool, AdminError> {
        // SAFETY: this observer retains the event with SYNCHRONIZE access.
        match unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) } {
            0 => Ok(true),
            258 => Ok(false),
            _ => Err(AdminError::Unavailable),
        }
    }

    /// One absolute caller-owned deadline; endpoint loss never replaces either handle.
    pub async fn wait_for_exit(
        &self,
        process: &PeerProcess,
        deadline: tokio::time::Instant,
    ) -> Result<Option<(u32, bool)>, AdminError> {
        loop {
            if tokio::time::Instant::now() >= deadline {
                return Ok(None);
            }
            if let Some(code) = process.exit_status()? {
                // Read the signal AFTER process exit, not an earlier racing snapshot.
                let confirmed = code == 0 && self.is_signaled()?;
                return Ok((tokio::time::Instant::now() < deadline).then_some((code, confirmed)));
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            tokio::time::sleep(remaining.min(std::time::Duration::from_millis(25))).await;
        }
    }
}

/// Passive custody of the exact process verified for a connected local pipe.
#[derive(Clone)]
pub struct PeerProcess {
    process: std::sync::Arc<OwnedHandle>,
    pid: u32,
}

impl PeerProcess {
    pub fn id(&self) -> u32 {
        self.pid
    }

    /// A missing status is still running, never evidence of successful cleanup.
    pub fn exit_status(&self) -> Result<Option<u32>, AdminError> {
        // SAFETY: this observer retains the verified process handle.
        match unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) } {
            258 => Ok(None),
            0 => {
                let mut code = 0;
                // SAFETY: the process handle and writable output remain live.
                if unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) } == 0 {
                    return Err(AdminError::Unavailable);
                }
                Ok(Some(code))
            }
            _ => Err(AdminError::Unavailable),
        }
    }
}

#[cfg(test)]
mod retirement_tests {
    use super::*;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetHandleInformation(handle: Handle, flags: *mut u32) -> i32;
    }

    #[test]
    fn fresh_readonly_observer_retains_exact_manual_reset_signal() {
        let instance = uuid::Uuid::new_v4().to_string();
        let writer = RetirementSignal::create("target", &instance).unwrap();
        let observer = RetirementObserver::open("target", &instance, writer.name()).unwrap();
        assert!(!observer.is_signaled().unwrap());
        assert!(RetirementObserver::open("other", &instance, writer.name()).is_err());
        let next = uuid::Uuid::new_v4().to_string();
        assert!(RetirementObserver::open("target", &next, writer.name()).is_err());
        for handle in [writer.event.as_raw_handle(), observer.0.as_raw_handle()] {
            let mut flags = 0;
            // SAFETY: both handles are retained and flags is writable.
            assert_ne!(unsafe { GetHandleInformation(handle, &mut flags) }, 0);
            assert_eq!(flags & 1, 0, "native handles must not be inheritable");
        }
        // SAFETY: a live observer is deliberately missing EVENT_MODIFY_STATE.
        assert_eq!(unsafe { SetEvent(observer.0.as_raw_handle()) }, 0);
        writer.publish().unwrap();
        assert!(observer.is_signaled().unwrap());
        assert!(RetirementSignal::create("target", &instance).is_err());
        assert!(
            observer.is_signaled().unwrap(),
            "collision must not reset proof"
        );
        drop(writer);
        assert!(observer.is_signaled().unwrap());
        assert!(RetirementSignal::create("target", &instance).is_err());
        let replacement = RetirementSignal::create("target", &next).unwrap();
        let replacement_observer =
            RetirementObserver::open("target", &next, replacement.name()).unwrap();
        assert!(!replacement_observer.is_signaled().unwrap());
        assert!(observer.is_signaled().unwrap());
    }

    #[test]
    fn rejects_foreign_acl_and_unsafe_or_unbound_names() {
        for (target, instance) in [
            ("bad\\target", uuid::Uuid::new_v4().to_string()),
            ("target", "not-a-uuid".into()),
        ] {
            assert!(RetirementSignal::create(target, &instance).is_err());
        }
        let instance = uuid::Uuid::new_v4().to_string();
        let name = retirement_event_name("target", &instance).unwrap();
        let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let sddl: Vec<u16> = "D:P(A;;GA;;;WD)".encode_utf16().chain(Some(0)).collect();
        let mut sd = Local(ptr::null_mut());
        // SAFETY: valid terminated SDDL and writable LocalAlloc output. This
        // private test object deliberately grants Everyone access for rejection.
        assert_ne!(
            unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    1,
                    &mut sd.0,
                    ptr::null_mut(),
                )
            },
            0
        );
        let mut attributes = SecurityAttributes {
            length: std::mem::size_of::<SecurityAttributes>() as u32,
            descriptor: sd.0,
            inherit: 0,
        };
        // SAFETY: the descriptor, attributes and private name remain live.
        let raw = unsafe {
            CreateEventW(
                (&mut attributes as *mut SecurityAttributes).cast(),
                1,
                0,
                wide.as_ptr(),
            )
        };
        assert!(!raw.is_null());
        // SAFETY: creation transferred one owned handle.
        let _foreign = unsafe { OwnedHandle::from_raw_handle(raw) };
        assert!(RetirementObserver::open("target", &instance, &name).is_err());
        assert!(RetirementObserver::open("target", &instance, "Global\\unrelated").is_err());
    }
}

pub(super) fn peer_process(handle: Handle, server: bool) -> Result<PeerProcess, AdminError> {
    let mut pid = 0;
    // SAFETY: handle is a connected pipe and pid is a writable output.
    if unsafe {
        if server {
            GetNamedPipeClientProcessId(handle, &mut pid)
        } else {
            GetNamedPipeServerProcessId(handle, &mut pid)
        }
    } == 0
        || pid == 0
    {
        return Err(AdminError::Security);
    }
    // SAFETY: PID comes from the pipe and only limited query access is requested.
    let raw = unsafe { OpenProcess(0x0010_1000, 0, pid) };
    if raw.is_null() {
        return Err(AdminError::Security);
    }
    // SAFETY: successful OpenProcess returned a uniquely owned handle.
    let process = unsafe { OwnedHandle::from_raw_handle(raw) };
    // A retained process handle prevents recycling its identity during these checks.
    // SAFETY: the process handle is live; zero timeout observes rather than waits.
    if unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } != 258 {
        return Err(AdminError::Security);
    }
    let remote = TokenUser::from_process(process.as_raw_handle())?;
    if !TokenUser::current()?.same(remote.sid()) {
        return Err(AdminError::Security);
    }
    let mut again = 0;
    // SAFETY: both retained handles are live and again is a writable PID output.
    let associated = unsafe {
        if server {
            GetNamedPipeClientProcessId(handle, &mut again)
        } else {
            GetNamedPipeServerProcessId(handle, &mut again)
        }
    };
    // Re-query the same pipe end and confirm the retained process is still alive.
    if associated == 0
        || again != pid
        || unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } != 258
    {
        return Err(AdminError::Security);
    }
    Ok(PeerProcess {
        process: std::sync::Arc::new(process),
        pid,
    })
}

use kiki_core::configuration_storage::{ExclusiveConfigurationRoot, IdentityRoot, RootFingerprint};

pub(super) fn name(root: &IdentityRoot) -> Result<String, AdminError> {
    let (
        _,
        RootFingerprint::Windows {
            volume_serial,
            file_id,
        },
    ) = root.observe().map_err(|_| AdminError::Security)?
    else {
        return Err(AdminError::Security);
    };
    let mut id = String::new();
    for byte in file_id {
        use std::fmt::Write;
        write!(id, "{byte:02x}").unwrap();
    }
    Ok(format!(r"\\.\pipe\kiki-admin-v2-{volume_serial:016x}-{id}"))
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn DisconnectNamedPipe(pipe: Handle) -> i32;
}

struct OwnedPipe(Option<OwnedHandle>);
impl OwnedPipe {
    fn disconnect(&mut self) -> Result<(), AdminError> {
        if let Some(pipe) = self.0.take() {
            // SAFETY: this handle is the owned server end of the pipe.
            let result = unsafe { DisconnectNamedPipe(pipe.as_raw_handle()) };
            let error = if result == 0 {
                std::io::Error::last_os_error().raw_os_error()
            } else {
                None
            };
            drop(pipe);
            if result == 0 && !matches!(error, Some(233)) {
                return Err(AdminError::CleanupUnconfirmed);
            }
        }
        Ok(())
    }
}
impl Drop for OwnedPipe {
    fn drop(&mut self) {
        let _ = self.disconnect();
    }
}

fn create_owned(pipe_name: &str) -> Result<OwnedPipe, Option<i32>> {
    let sd = descriptor().map_err(|_| None)?;
    let mut attr = SecurityAttributes {
        length: std::mem::size_of::<SecurityAttributes>() as u32,
        descriptor: sd.0,
        inherit: 0,
    };
    let name: Vec<u16> = pipe_name.encode_utf16().chain(Some(0)).collect();
    // SAFETY: the name and protected security attributes remain live through creation.
    let raw = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            3 | 0x0008_0000,
            0x8,
            1,
            4096,
            4096,
            0,
            (&mut attr as *mut SecurityAttributes).cast(),
        )
    };
    if raw as isize == -1 {
        return Err(std::io::Error::last_os_error().raw_os_error());
    }
    // SAFETY: creation returned a unique server handle, immediately guarded.
    Ok(OwnedPipe(Some(unsafe {
        OwnedHandle::from_raw_handle(raw)
    })))
}

/// Exclusive, non-serving custody of the stopped Integration's local Admin name.
pub struct StoppedAdminReservation<'a> {
    root: &'a IdentityRoot,
    writer: &'a ExclusiveConfigurationRoot,
    name: String,
    pipe: OwnedPipe,
}
impl<'a> StoppedAdminReservation<'a> {
    pub fn acquire(
        root: &'a IdentityRoot,
        writer: &'a ExclusiveConfigurationRoot,
    ) -> Result<Self, AdminError> {
        Self::acquire_checked(
            root,
            writer,
            Duration::from_millis(super::Limits::default().cleanup_timeout_ms),
            |_| Ok(()),
        )
    }
    fn acquire_checked(
        root: &'a IdentityRoot,
        writer: &'a ExclusiveConfigurationRoot,
        cleanup_timeout: Duration,
        check: impl FnOnce(Handle) -> Result<(), AdminError>,
    ) -> Result<Self, AdminError> {
        let name = name(root)?;
        root.verify_custody(writer)
            .map_err(|_| AdminError::Security)?;
        let pipe = create_owned(&name).map_err(|code| {
            if matches!(code, Some(5 | 231)) {
                AdminError::Unavailable
            } else {
                AdminError::Security
            }
        })?;
        let mut reservation = Self {
            root,
            writer,
            name,
            pipe,
        };
        let validation = validate_handle(reservation.pipe.0.as_ref().unwrap().as_raw_handle())
            .and_then(|()| reservation.verify())
            .and_then(|()| check(reservation.pipe.0.as_ref().unwrap().as_raw_handle()));
        if let Err(error) = validation {
            return match reservation.cleanup(cleanup_timeout) {
                Ok(()) => Err(error),
                Err(_) => Err(AdminError::CleanupUnconfirmed),
            };
        }
        Ok(reservation)
    }
    fn verify(&self) -> Result<(), AdminError> {
        if name(self.root)? != self.name {
            return Err(AdminError::Security);
        }
        self.root
            .verify_custody(self.writer)
            .map_err(|_| AdminError::Security)
    }
    fn cleanup(&mut self, timeout: Duration) -> Result<(), AdminError> {
        self.pipe.disconnect()?;
        let deadline = std::time::Instant::now() + timeout;
        self.cleanup_until(deadline)
    }
    fn cleanup_until(&mut self, deadline: std::time::Instant) -> Result<(), AdminError> {
        loop {
            self.verify().map_err(|_| AdminError::CleanupUnconfirmed)?;
            if std::time::Instant::now() >= deadline {
                return Err(AdminError::CleanupUnconfirmed);
            }
            match create_owned(&self.name) {
                Ok(mut probe) => {
                    #[cfg(test)]
                    run_probe_hook(&self.name);
                    let validated =
                        validate_handle(probe.0.as_ref().unwrap().as_raw_handle()).is_ok();
                    probe.disconnect()?;
                    self.verify().map_err(|_| AdminError::CleanupUnconfirmed)?;
                    return if validated && std::time::Instant::now() < deadline {
                        Ok(())
                    } else {
                        Err(AdminError::CleanupUnconfirmed)
                    };
                }
                Err(Some(5 | 231)) => (),
                Err(_) => return Err(AdminError::CleanupUnconfirmed),
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Err(AdminError::CleanupUnconfirmed);
            }
            std::thread::sleep(remaining.min(std::time::Duration::from_millis(25)));
        }
    }
    pub fn retire_confirmed(mut self) -> Result<(), AdminError> {
        self.cleanup(Duration::from_millis(
            super::Limits::default().cleanup_timeout_ms,
        ))
    }
}

#[cfg(test)]
type ProbeHook = (String, Box<dyn FnOnce() + Send>);
#[cfg(test)]
static PROBE_HOOK: std::sync::Mutex<Option<ProbeHook>> = std::sync::Mutex::new(None);
#[cfg(test)]
fn run_probe_hook(name: &str) {
    let hook = {
        let mut slot = PROBE_HOOK.lock().unwrap();
        if slot.as_ref().is_some_and(|(target, _)| target == name) {
            slot.take()
        } else {
            None
        }
    };
    if let Some((_, hook)) = hook {
        hook();
    }
}

#[cfg(test)]
mod reservation_tests {
    use super::*;
    use kiki_core::configuration_storage::IdentityRecord;
    static HOOK_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn scratch() -> Scratch {
        let path = std::path::PathBuf::from(std::env::var_os("APPDATA").unwrap())
            .join(format!("kiki-reservation-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        Scratch(path)
    }
    #[test]
    fn synchronous_publication_and_rebind() {
        let scratch = scratch();
        let path = scratch.0.join("Kiki");
        let (root, writer) = IdentityRoot::acquire(&path).unwrap();
        let stale = IdentityRoot::inspect(&path).unwrap().unwrap();
        let original = name(&root).unwrap();
        assert_eq!(
            super::super::endpoint::Endpoint::new(&path).unwrap().name,
            original
        );
        let other = IdentityRoot::acquire(&scratch.0.join("Other")).unwrap();
        assert_ne!(name(&other.0).unwrap(), original);
        let reservation = StoppedAdminReservation::acquire(&root, &writer).unwrap();
        assert!(matches!(
            StoppedAdminReservation::acquire(&root, &writer),
            Err(AdminError::Unavailable)
        ));
        root.publish(&writer, IdentityRecord::Marker, b"marker")
            .unwrap();
        root.publish(&writer, IdentityRecord::Credential, b"secret")
            .unwrap();
        root.reconfirm_pair(&writer).unwrap();
        assert_eq!(name(&root).unwrap(), original);
        assert_eq!(
            super::super::endpoint::Endpoint::new(&path).unwrap().name,
            original
        );
        assert!(stale.observe().is_err());
        reservation.retire_confirmed().unwrap();
        StoppedAdminReservation::acquire(&root, &writer)
            .unwrap()
            .retire_confirmed()
            .unwrap();
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateEventW(
            attributes: Handle,
            manual_reset: i32,
            initial_state: i32,
            name: *const u16,
        ) -> Handle;
        fn WriteFile(
            handle: Handle,
            buffer: *const u8,
            length: u32,
            written: *mut u32,
            overlapped: *mut Overlapped,
        ) -> i32;
        fn GetOverlappedResult(
            handle: Handle,
            overlapped: *mut Overlapped,
            written: *mut u32,
            wait: i32,
        ) -> i32;
        fn DuplicateHandle(
            source_process: Handle,
            source: Handle,
            target_process: Handle,
            target: *mut Handle,
            access: u32,
            inherit: i32,
            options: u32,
        ) -> i32;
    }
    #[test]
    fn post_creation_failure_requires_confirmed_cleanup() {
        let scratch = scratch();
        let (root, writer) = IdentityRoot::acquire(&scratch.0.join("Kiki")).unwrap();
        assert!(matches!(
            StoppedAdminReservation::acquire_checked(
                &root,
                &writer,
                Duration::from_millis(super::super::Limits::default().cleanup_timeout_ms),
                |_| Err(AdminError::Security),
            ),
            Err(AdminError::Security)
        ));
        let mut retained = None;
        let result = StoppedAdminReservation::acquire_checked(
            &root,
            &writer,
            Duration::from_millis(250),
            |handle| {
                let mut duplicate = ptr::null_mut();
                // SAFETY: duplicate the live owned server handle into the current process.
                assert_ne!(
                    unsafe {
                        DuplicateHandle(
                            GetCurrentProcess(),
                            handle,
                            GetCurrentProcess(),
                            &mut duplicate,
                            0,
                            0,
                            2,
                        )
                    },
                    0
                );
                // SAFETY: DuplicateHandle returned a unique handle.
                retained = Some(unsafe { OwnedHandle::from_raw_handle(duplicate) });
                Err(AdminError::Security)
            },
        );
        assert!(matches!(result, Err(AdminError::CleanupUnconfirmed)));
        drop(retained);
        StoppedAdminReservation::acquire(&root, &writer)
            .unwrap()
            .retire_confirmed()
            .unwrap();
    }
    struct ChildGuard(std::process::Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    #[repr(C)]
    struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u64,
        event: Handle,
    }
    #[test]
    fn raw_reservation_child() {
        use std::io::{BufRead, Write};
        let Some(name) = std::env::var_os("KIKI_RESERVATION_CHILD_NAME") else {
            return;
        };
        let name: Vec<u16> = name
            .to_string_lossy()
            .encode_utf16()
            .chain(Some(0))
            .collect();
        // SAFETY: name is terminated and rights and SQOS match the serving client.
        let raw = unsafe {
            CreateFileW(
                name.as_ptr(),
                0x0012_0083,
                0,
                ptr::null_mut(),
                3,
                0x4000_0000 | 0x0010_0000 | 0x0001_0000,
                ptr::null_mut(),
            )
        };
        assert_ne!(raw as isize, -1);
        // SAFETY: CreateFileW returned an owned client handle.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        let hello = serde_json::json!({"type":"hello","request_id":"h","protocol":"integration-admin","version":4,"role":"frontend","target_id":"dummy-target","credential":"dummy-credential"});
        super::super::wire::validate(&hello, true).unwrap();
        let frame = format!("{}\n", hello);
        assert!(frame.len() <= super::super::Limits::default().max_frame_bytes_including_lf);
        // SAFETY: a fresh unnamed event is owned until the write completes.
        let event = unsafe { CreateEventW(ptr::null_mut(), 1, 0, ptr::null()) };
        assert!(!event.is_null());
        // SAFETY: CreateEventW returned an owned handle.
        let event = unsafe { OwnedHandle::from_raw_handle(event) };
        let mut overlapped = Overlapped {
            internal: 0,
            internal_high: 0,
            offset: 0,
            event: event.as_raw_handle(),
        };
        let mut written = 0;
        // SAFETY: frame, output and OVERLAPPED remain live through completion.
        let started = unsafe {
            WriteFile(
                handle.as_raw_handle(),
                frame.as_ptr(),
                frame.len() as u32,
                &mut written,
                &mut overlapped,
            )
        };
        if started == 0 {
            assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(997));
            // SAFETY: the pending write and its buffers remain live.
            assert_ne!(
                unsafe {
                    GetOverlappedResult(handle.as_raw_handle(), &mut overlapped, &mut written, 1)
                },
                0
            );
        }
        assert_eq!(written as usize, frame.len());
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(200);
        while std::time::Instant::now() < deadline {
            let mut available = 0;
            // SAFETY: the client handle and output are live.
            assert_ne!(
                unsafe {
                    PeekNamedPipe(
                        handle.as_raw_handle(),
                        ptr::null_mut(),
                        0,
                        ptr::null_mut(),
                        &mut available,
                        ptr::null_mut(),
                    )
                },
                0
            );
            assert_eq!(available, 0);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut available = 0;
        // SAFETY: handle and output are live.
        assert_ne!(
            unsafe {
                PeekNamedPipe(
                    handle.as_raw_handle(),
                    ptr::null_mut(),
                    0,
                    ptr::null_mut(),
                    &mut available,
                    ptr::null_mut(),
                )
            },
            0
        );
        assert_eq!(available, 0);
        println!("RESERVATION_CHILD_READY");
        std::io::stdout().flush().unwrap();
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line).unwrap();
        // SAFETY: handle remains live while observing disconnect.
        assert_eq!(
            unsafe {
                PeekNamedPipe(
                    handle.as_raw_handle(),
                    ptr::null_mut(),
                    0,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            },
            0
        );
        assert!(matches!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(109 | 233)
        ));
        println!("RESERVATION_CHILD_DISCONNECTED");
        std::io::stdout().flush().unwrap();
        line.clear();
        std::io::stdin().lock().read_line(&mut line).unwrap();
    }
    fn child(name: &str) -> (ChildGuard, std::sync::mpsc::Receiver<String>) {
        use std::io::BufRead;
        use std::process::{Command, Stdio};
        let mut child = ChildGuard(Command::new(std::env::current_exe().unwrap()).args(["--exact", "integration_admin::endpoint_windows_native::reservation_tests::raw_reservation_child", "--nocapture"]).env("KIKI_RESERVATION_CHILD_NAME", name).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap());
        let stdout = child.0.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(stdout)
                .lines()
                .map_while(Result::ok)
            {
                if line.contains("RESERVATION_CHILD_READY") {
                    let _ = tx.send("ready".into());
                }
                if line.contains("RESERVATION_CHILD_DISCONNECTED") {
                    let _ = tx.send("disconnected".into());
                }
            }
        });
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap(),
            "ready"
        );
        (child, rx)
    }
    fn disconnected(child: &mut ChildGuard, rx: &std::sync::mpsc::Receiver<String>) {
        use std::io::Write;
        writeln!(child.0.stdin.as_mut().unwrap(), "probe").unwrap();
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap(),
            "disconnected"
        );
        assert!(child.0.try_wait().unwrap().is_none());
    }
    #[test]
    fn client_disconnect_and_probe_race() {
        let _guard = HOOK_TEST_LOCK.lock().unwrap();
        let scratch = scratch();
        let (root, writer) = IdentityRoot::acquire(&scratch.0.join("Kiki")).unwrap();
        let name = name(&root).unwrap();
        let reservation = StoppedAdminReservation::acquire(&root, &writer).unwrap();
        let (mut first, rx) = child(&name);
        reservation.retire_confirmed().unwrap();
        disconnected(&mut first, &rx);
        let second = std::sync::Arc::new(std::sync::Mutex::new(None));
        let capture = second.clone();
        let child_name = name.clone();
        *PROBE_HOOK.lock().unwrap() = Some((
            name.clone(),
            Box::new(move || {
                *capture.lock().unwrap() = Some(child(&child_name));
            }),
        ));
        StoppedAdminReservation::acquire(&root, &writer)
            .unwrap()
            .retire_confirmed()
            .unwrap();
        let (mut child, rx) = second.lock().unwrap().take().unwrap();
        disconnected(&mut child, &rx);
        StoppedAdminReservation::acquire(&root, &writer)
            .unwrap()
            .retire_confirmed()
            .unwrap();
    }
    #[test]
    fn exclusive_creation_preserves_live_holder() {
        let scratch = scratch();
        let (root, writer) = IdentityRoot::acquire(&scratch.0.join("Kiki")).unwrap();
        let name = name(&root).unwrap();
        let mut foreign = create_owned(&name).unwrap();
        assert!(matches!(
            StoppedAdminReservation::acquire(&root, &writer),
            Err(AdminError::Unavailable)
        ));
        let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let sd = descriptor().unwrap();
        let mut attr = SecurityAttributes {
            length: std::mem::size_of::<SecurityAttributes>() as u32,
            descriptor: sd.0,
            inherit: 0,
        };
        // SAFETY: name and descriptor are live; this attempts a non-first server instance.
        let other = unsafe {
            CreateNamedPipeW(
                wide.as_ptr(),
                3,
                8,
                1,
                4096,
                4096,
                0,
                (&mut attr as *mut SecurityAttributes).cast(),
            )
        };
        let error = std::io::Error::last_os_error().raw_os_error();
        if other as isize != -1 {
            // SAFETY: unexpected success still transfers ownership to this guard.
            let mut unexpected = OwnedPipe(Some(unsafe { OwnedHandle::from_raw_handle(other) }));
            let _ = unexpected.disconnect();
            panic!("non-first creation unexpectedly succeeded");
        }
        assert_eq!(error, Some(231));
        let (mut client, rx) = child(&name);
        foreign.disconnect().unwrap();
        disconnected(&mut client, &rx);
        StoppedAdminReservation::acquire(&root, &writer)
            .unwrap()
            .retire_confirmed()
            .unwrap();
    }
    #[test]
    fn late_probe_is_disconnected_but_not_confirmed() {
        let _guard = HOOK_TEST_LOCK.lock().unwrap();
        let scratch = scratch();
        let (root, writer) = IdentityRoot::acquire(&scratch.0.join("Kiki")).unwrap();
        let name = name(&root).unwrap();
        let mut reservation = StoppedAdminReservation::acquire(&root, &writer).unwrap();
        reservation.pipe.disconnect().unwrap();
        *PROBE_HOOK.lock().unwrap() = Some((
            name,
            Box::new(|| std::thread::sleep(std::time::Duration::from_millis(100))),
        ));
        let result = reservation
            .cleanup_until(std::time::Instant::now() + std::time::Duration::from_millis(40));
        assert!(matches!(result, Err(AdminError::CleanupUnconfirmed)));
        StoppedAdminReservation::acquire(&root, &writer)
            .unwrap()
            .retire_confirmed()
            .unwrap();
    }
}
