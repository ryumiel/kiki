//! Native Windows pipe and current-account security primitives.
use std::{
    ffi::c_void,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
};

#[derive(Debug)]
pub(super) enum NativeError {
    Security,
    Io(std::io::Error),
    Owned(Pipe),
}
type Handle = *mut c_void;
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
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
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
    fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
    fn LocalFree(memory: Handle) -> Handle;
    fn GetNamedPipeServerProcessId(pipe: Handle, pid: *mut u32) -> i32;
    fn GetNamedPipeClientProcessId(pipe: Handle, pid: *mut u32) -> i32;
    fn CreateNamedPipeW(
        name: *const u16,
        open_mode: u32,
        pipe_mode: u32,
        max_instances: u32,
        out_size: u32,
        in_size: u32,
        timeout: u32,
        security: Handle,
    ) -> Handle;
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        security: Handle,
        creation: u32,
        flags: u32,
        template: Handle,
    ) -> Handle;
}
struct Local(Handle);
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
struct TokenUser(Vec<u64>);
impl TokenUser {
    fn from_process(process: Handle) -> Result<Self, NativeError> {
        let mut raw = ptr::null_mut();
        // SAFETY: process is a live process handle and raw is a writable output.
        if unsafe { OpenProcessToken(process, 8, &mut raw) } == 0 {
            return Err(NativeError::Security);
        }
        // SAFETY: successful OpenProcessToken transfers a unique handle.
        let token = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut n = 0;
        // SAFETY: this is the documented bounded size query.
        unsafe {
            GetTokenInformation(token.as_raw_handle(), 1, ptr::null_mut(), 0, &mut n);
        }
        if !(16..=65536).contains(&n) {
            return Err(NativeError::Security);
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
            return Err(NativeError::Security);
        }
        let user = Self(buffer);
        // SAFETY: TOKEN_USER owns the pointed-to SID while its buffer lives.
        if unsafe { IsValidSid(user.sid()) } == 0 {
            return Err(NativeError::Security);
        }
        Ok(user)
    }
    fn current() -> Result<Self, NativeError> {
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
struct SecurityAttributes {
    length: u32,
    descriptor: Handle,
    inherit: i32,
}
#[repr(C)]
struct AclSize {
    count: u32,
    used: u32,
    free: u32,
}
fn descriptor() -> Result<Local, NativeError> {
    let user = TokenUser::current()?;
    let mut text = ptr::null_mut();
    // SAFETY: the current user SID is valid and text is a writable output.
    if unsafe { ConvertSidToStringSidW(user.sid(), &mut text) } == 0 {
        return Err(NativeError::Security);
    }
    let text = Local(text.cast());
    let mut len = 0;
    // SAFETY: the system returned a NUL-terminated SID string.
    unsafe {
        while *text.0.cast::<u16>().add(len) != 0 {
            len += 1;
            if len > 184 {
                return Err(NativeError::Security);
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
        return Err(NativeError::Security);
    }
    Ok(sd)
}

pub(crate) fn create_private_stream(
    name: &str,
) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeServer> {
    let security = || std::io::Error::other("private pipe security unconfirmed");
    let sd = descriptor().map_err(|_| security())?;
    let mut attributes = SecurityAttributes {
        length: std::mem::size_of::<SecurityAttributes>() as u32,
        descriptor: sd.0,
        inherit: 0,
    };
    // SAFETY: the non-inheritable attributes and their descriptor are live
    // through creation. The returned pipe owns its handle.
    let pipe = unsafe {
        tokio::net::windows::named_pipe::ServerOptions::new()
            .first_pipe_instance(true)
            .max_instances(1)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(
                name,
                (&mut attributes as *mut SecurityAttributes).cast(),
            )
    }?;
    validate_handle(pipe.as_raw_handle()).map_err(|_| security())?;
    Ok(pipe)
}
fn validate_handle(handle: Handle) -> Result<(), NativeError> {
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
        return Err(NativeError::Security);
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
        return Err(NativeError::Security);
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
        return Err(NativeError::Security);
    }
    let mut ace: Handle = ptr::null_mut();
    // SAFETY: index zero is present in the validated one-entry ACL.
    if unsafe { GetAce(dacl, 0, &mut ace) } == 0 || ace.is_null() {
        return Err(NativeError::Security);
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
        return Err(NativeError::Security);
    }
    Ok(())
}
fn peer(handle: Handle, server: bool) -> Result<(), NativeError> {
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
        return Err(NativeError::Security);
    }
    // SAFETY: PID comes from the pipe and only limited query access is requested.
    let raw = unsafe { OpenProcess(0x0010_1000, 0, pid) };
    if raw.is_null() {
        return Err(NativeError::Security);
    }
    // SAFETY: successful OpenProcess returned a uniquely owned handle.
    let process = unsafe { OwnedHandle::from_raw_handle(raw) };
    // A retained process handle prevents recycling its identity during these checks.
    // SAFETY: the process handle is live; zero timeout observes rather than waits.
    if unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } != 258 {
        return Err(NativeError::Security);
    }
    let remote = TokenUser::from_process(process.as_raw_handle())?;
    if !TokenUser::current()?.same(remote.sid()) {
        return Err(NativeError::Security);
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
        return Err(NativeError::Security);
    }
    Ok(())
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetTickCount64() -> u64;
    fn WaitNamedPipeW(name: *const u16, timeout: u32) -> i32;
    fn ConnectNamedPipe(pipe: Handle, overlapped: Handle) -> i32;
    fn SetNamedPipeHandleState(
        pipe: Handle,
        mode: *const u32,
        max: *const u32,
        timeout: *const u32,
    ) -> i32;
    fn ReadFile(pipe: Handle, buffer: Handle, size: u32, read: *mut u32, overlapped: Handle)
        -> i32;
    fn WriteFile(
        pipe: Handle,
        buffer: *const c_void,
        size: u32,
        written: *mut u32,
        overlapped: Handle,
    ) -> i32;
    fn DisconnectNamedPipe(pipe: Handle) -> i32;
}

/// Names are scoped to the current native account, never the selected data root.
pub(super) fn tick() -> u64 {
    // SAFETY: GetTickCount64 takes no arguments and has no preconditions.
    unsafe { GetTickCount64() }
}

/// Corroborate exact native name occupancy without connecting to custody.
pub(super) fn wait_custody(name: &str, deadline: u64) -> bool {
    let remaining = deadline.saturating_sub(tick());
    if remaining == 0 {
        return false;
    }
    let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    // SAFETY: the pipe name is terminated and the finite timeout is nonzero.
    unsafe { WaitNamedPipeW(name.as_ptr(), remaining.min(u32::MAX as u64) as u32) != 0 }
}
pub(super) fn names() -> Result<(String, String), NativeError> {
    let user = TokenUser::current()?;
    let mut text = ptr::null_mut();
    // SAFETY: user retains a validated SID and text is an output pointer.
    if unsafe { ConvertSidToStringSidW(user.sid(), &mut text) } == 0 {
        return Err(NativeError::Security);
    }
    let text = Local(text.cast());
    let mut len = 0;
    // SAFETY: the system allocated a terminated SID string.
    unsafe {
        while *text.0.cast::<u16>().add(len) != 0 {
            len += 1;
            if len > 184 {
                return Err(NativeError::Security);
            }
        }
    }
    // SAFETY: the measured slice is within the retained allocation.
    let sid = String::from_utf16(unsafe { std::slice::from_raw_parts(text.0.cast::<u16>(), len) })
        .map_err(|_| NativeError::Security)?;
    Ok((
        format!(r"\\.\pipe\kiki-frontend-custody-v1-{sid}"),
        format!(r"\\.\pipe\kiki-frontend-show-v1-{sid}"),
    ))
}

/// A uniquely owned first pipe instance. It is never inherited or recycled.
#[derive(Debug)]
pub(super) struct Pipe(OwnedHandle);
impl Pipe {
    pub fn claim(name: &str) -> Result<Self, NativeError> {
        Self::create(name, true, 1)
    }
    pub fn show(name: &str, first: bool) -> Result<Self, NativeError> {
        Self::create(name, first, 2)
    }
    fn create(name: &str, first: bool, max_instances: u32) -> Result<Self, NativeError> {
        Self::create_validated(name, first, max_instances, validate_handle)
    }
    #[cfg(test)]
    pub fn claim_failing_validation(
        name: &str,
        after_create: impl FnOnce(),
    ) -> Result<Self, NativeError> {
        Self::create_validated(name, true, 1, |_| {
            after_create();
            Err(NativeError::Security)
        })
    }
    #[cfg(test)]
    pub fn show_failing_validation(name: &str) -> Result<Self, NativeError> {
        Self::create_validated(name, true, 2, |_| Err(NativeError::Security))
    }
    fn create_validated(
        name: &str,
        first: bool,
        max_instances: u32,
        validate: impl FnOnce(Handle) -> Result<(), NativeError>,
    ) -> Result<Self, NativeError> {
        let sd = descriptor()?;
        let mut attr = SecurityAttributes {
            length: std::mem::size_of::<SecurityAttributes>() as u32,
            descriptor: sd.0,
            inherit: 0,
        };
        let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        // SAFETY: the name, descriptor and attributes remain live during creation.
        let raw = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                3 | if first { 0x0008_0000 } else { 0 },
                0x4 | 0x2 | 0x8 | 0x1,
                max_instances,
                4096,
                4096,
                0,
                (&mut attr as *mut SecurityAttributes).cast(),
            )
        };
        if raw as isize == -1 {
            return Err(NativeError::Io(std::io::Error::last_os_error()));
        }
        // SAFETY: success transfers ownership of the new native handle immediately.
        let pipe = Self(unsafe { OwnedHandle::from_raw_handle(raw) });
        if validate(pipe.0.as_raw_handle()).is_err() {
            return Err(NativeError::Owned(pipe));
        }
        Ok(pipe)
    }
    /// Poll connection establishment separately from peer authorization.
    /// An error after a connection requires retiring this exact instance.
    pub fn accept(&self) -> Result<bool, NativeError> {
        // SAFETY: this instance owns a live nonblocking pipe handle.
        if unsafe { ConnectNamedPipe(self.0.as_raw_handle(), ptr::null_mut()) } == 0 {
            let e = std::io::Error::last_os_error();
            match e.raw_os_error() {
                Some(536) => return Ok(false), // ERROR_PIPE_LISTENING
                Some(535) => (),               // ERROR_PIPE_CONNECTED
                _ => return Err(NativeError::Io(e)),
            }
        } else {
            let mut pid = 0;
            // SAFETY: the live server handle and output pointer are valid. A
            // successful PIPE_NOWAIT connect can still mean only listening.
            if unsafe { GetNamedPipeClientProcessId(self.0.as_raw_handle(), &mut pid) } == 0
                || pid == 0
            {
                return Ok(false);
            }
        }
        validate_handle(self.0.as_raw_handle())?;
        peer(self.0.as_raw_handle(), true)?;
        Ok(true)
    }
    pub fn read(&self, limit: usize) -> Result<Option<Vec<u8>>, NativeError> {
        read_message(self.0.as_raw_handle(), limit)
    }
    pub fn write(&self, bytes: &[u8]) -> Result<(), NativeError> {
        write_message(self.0.as_raw_handle(), bytes)
    }
    pub fn connected(&self) -> bool {
        // PIPE_NOWAIT ReadFile does not block; it also rejects queued extra
        // records, including an empty record, without a separate peek.
        matches!(read_message(self.0.as_raw_handle(), 0), Ok(None))
    }
    pub fn disconnect(&self) -> Result<(), NativeError> {
        // SAFETY: this object owns the exact server instance to disconnect.
        if unsafe { DisconnectNamedPipe(self.0.as_raw_handle()) } == 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() != Some(233) {
                return Err(NativeError::Io(error));
            }
        }
        Ok(())
    }
}

pub(super) fn connect(name: &str) -> Result<OwnedHandle, NativeError> {
    let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    // Specific rights omit FILE_CREATE_PIPE_INSTANCE; SQOS is identification-only.
    // SAFETY: name is terminated and arguments request a non-inheritable local handle.
    let raw = unsafe {
        CreateFileW(
            name.as_ptr(),
            0x0012_0183,
            0,
            ptr::null_mut(),
            3,
            0x0010_0000 | 0x0001_0000,
            ptr::null_mut(),
        )
    };
    if raw as isize == -1 {
        return Err(NativeError::Io(std::io::Error::last_os_error()));
    }
    // SAFETY: success transfers ownership immediately.
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mode = 0x2 | 0x1; // message reads, nonblocking polling
                          // SAFETY: handle is live and mode points to an initialized value.
    if unsafe { SetNamedPipeHandleState(handle.as_raw_handle(), &mode, ptr::null(), ptr::null()) }
        == 0
    {
        return Err(NativeError::Io(std::io::Error::last_os_error()));
    }
    validate_handle(handle.as_raw_handle())?;
    peer(handle.as_raw_handle(), false)?;
    Ok(handle)
}

/// Poll one native message without blocking or allowing a buffered prefetch.
/// None means no message is queued; oversized records fail closed.
pub(super) fn read_message(handle: Handle, limit: usize) -> Result<Option<Vec<u8>>, NativeError> {
    let mut bytes = vec![0u8; limit + 1];
    let mut read = 0;
    // SAFETY: buffer covers the specified capacity and handle is a live pipe.
    if unsafe {
        ReadFile(
            handle,
            bytes.as_mut_ptr().cast(),
            bytes.len() as u32,
            &mut read,
            ptr::null_mut(),
        )
    } == 0
    {
        let error = std::io::Error::last_os_error();
        return if error.raw_os_error() == Some(232) {
            Ok(None)
        } else {
            Err(NativeError::Io(error))
        };
    }
    if read as usize > limit {
        return Err(NativeError::Security);
    }
    bytes.truncate(read as usize);
    Ok(Some(bytes))
}
pub(super) fn write_message(handle: Handle, bytes: &[u8]) -> Result<(), NativeError> {
    let mut written = 0;
    // SAFETY: bytes and the output remain live for the synchronous nonblocking write.
    if unsafe {
        WriteFile(
            handle,
            bytes.as_ptr().cast(),
            bytes.len() as u32,
            &mut written,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(NativeError::Io(std::io::Error::last_os_error()));
    }
    if written as usize != bytes.len() {
        return Err(NativeError::Security);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_instance_is_exclusive_and_rebinds_after_disconnect() {
        let name = format!(r"\\.\pipe\kiki-frontend-test-{}", uuid::Uuid::new_v4());
        let server = Pipe::claim(&name).unwrap();
        assert!(Pipe::claim(&name).is_err());
        let client = connect(&name).unwrap();
        assert!(server.accept().unwrap());
        server.disconnect().unwrap();
        drop(server);
        let replacement = Pipe::claim(&name).unwrap();
        drop(replacement);
        drop(client);
    }
    #[test]
    fn show_renews_while_accepted_instance_remains_owned() {
        let name = format!(r"\\.\pipe\kiki-frontend-show-test-{}", uuid::Uuid::new_v4());
        let accepted = Pipe::show(&name, true).unwrap();
        let client = connect(&name).unwrap();
        assert!(accepted.accept().unwrap());
        let listener = Pipe::show(&name, false).unwrap();
        assert!(Pipe::show(&name, false).is_err());
        assert!(Pipe::show(&name, true).is_err());
        accepted.disconnect().unwrap();
        drop(accepted);
        drop(listener);
        let rebind = Pipe::show(&name, true).unwrap();
        drop(rebind);
        drop(client);
    }
    #[test]
    fn nonblocking_native_reads_preserve_message_boundaries() {
        let name = format!(
            r"\\.\pipe\kiki-frontend-frame-test-{}",
            uuid::Uuid::new_v4()
        );
        let server = Pipe::show(&name, true).unwrap();
        let client = connect(&name).unwrap();
        assert!(server.accept().unwrap());
        assert_eq!(read_message(server.0.as_raw_handle(), 4).unwrap(), None);
        write_message(client.as_raw_handle(), &[1, 2]).unwrap();
        write_message(client.as_raw_handle(), &[3]).unwrap();
        assert_eq!(
            read_message(server.0.as_raw_handle(), 4).unwrap(),
            Some(vec![1, 2])
        );
        assert_eq!(
            read_message(server.0.as_raw_handle(), 4).unwrap(),
            Some(vec![3])
        );
        write_message(client.as_raw_handle(), &[1, 2, 3, 4, 5, 6]).unwrap();
        assert!(read_message(server.0.as_raw_handle(), 4).is_err());
        server.disconnect().unwrap();
    }
    #[test]
    fn connected_unsafe_pipe_is_rejected_before_request() {
        let name = format!(
            r"\\.\pipe\kiki-frontend-unsafe-test-{}",
            uuid::Uuid::new_v4()
        );
        let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let sddl: Vec<u16> = "D:(A;;GA;;;WD)".encode_utf16().chain(Some(0)).collect();
        let mut sd = Local(ptr::null_mut());
        // SAFETY: the SDDL and output pointer are live and correctly terminated.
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
        let mut attr = SecurityAttributes {
            length: std::mem::size_of::<SecurityAttributes>() as u32,
            descriptor: sd.0,
            inherit: 0,
        };
        // SAFETY: the name and descriptor remain live through creation.
        let raw = unsafe {
            CreateNamedPipeW(
                wide.as_ptr(),
                3 | 0x0008_0000,
                0x4 | 0x2 | 0x8 | 1,
                1,
                4096,
                4096,
                0,
                (&mut attr as *mut SecurityAttributes).cast(),
            )
        };
        assert_ne!(raw as isize, -1);
        // SAFETY: creation transferred ownership of this unique handle.
        let _server = unsafe { OwnedHandle::from_raw_handle(raw) };
        // SAFETY: this is a restricted native open of the fixture pipe.
        let raw_client = unsafe {
            CreateFileW(
                wide.as_ptr(),
                0x0012_0183,
                0,
                ptr::null_mut(),
                3,
                0x0010_0000 | 0x0001_0000,
                ptr::null_mut(),
            )
        };
        assert_ne!(
            raw_client as isize, -1,
            "fixture must establish a connection"
        );
        // SAFETY: CreateFile transferred ownership of this unique handle.
        let client = unsafe { OwnedHandle::from_raw_handle(raw_client) };
        assert!(validate_handle(client.as_raw_handle()).is_err());
        drop(client);
        // SAFETY: retire only the fixture's own server connection.
        assert_ne!(unsafe { DisconnectNamedPipe(_server.as_raw_handle()) }, 0);
        drop(_server);
        // Create a fresh unsafe instance for the adapter's actual open.
        let raw = unsafe {
            CreateNamedPipeW(
                wide.as_ptr(),
                3 | 0x0008_0000,
                0x4 | 0x2 | 0x8 | 1,
                1,
                4096,
                4096,
                0,
                (&mut attr as *mut SecurityAttributes).cast(),
            )
        };
        assert_ne!(raw as isize, -1);
        // SAFETY: the newly created handle is uniquely owned.
        let _fresh_server = unsafe { OwnedHandle::from_raw_handle(raw) };
        assert!(matches!(connect(&name), Err(NativeError::Security)));
    }
    #[test]
    fn native_client_has_specific_access_and_identification_sqos() {
        #[link(name = "ntdll")]
        unsafe extern "system" {
            fn NtQueryObject(
                handle: Handle,
                class: u32,
                output: Handle,
                len: u32,
                returned: *mut u32,
            ) -> i32;
        }
        #[link(name = "advapi32")]
        unsafe extern "system" {
            fn ImpersonateNamedPipeClient(pipe: Handle) -> i32;
            fn OpenThreadToken(
                thread: Handle,
                access: u32,
                open_as_self: i32,
                token: *mut Handle,
            ) -> i32;
            fn RevertToSelf() -> i32;
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentThread() -> Handle;
        }
        let name = format!(
            r"\\.\pipe\kiki-frontend-rights-test-{}",
            uuid::Uuid::new_v4()
        );
        let server = Pipe::show(&name, true).unwrap();
        let client = connect(&name).unwrap();
        assert!(server.accept().unwrap());
        let mut basic = [0u32; 14];
        // SAFETY: the live client and fixed-size object-information buffer are valid.
        assert_eq!(
            unsafe {
                NtQueryObject(
                    client.as_raw_handle(),
                    0,
                    basic.as_mut_ptr().cast(),
                    std::mem::size_of_val(&basic) as u32,
                    ptr::null_mut(),
                )
            },
            0
        );
        assert_eq!(basic[1] & 0x0012_0183, 0x0012_0183);
        assert_eq!(basic[1] & 0x4, 0, "client cannot create pipe instances");
        write_message(client.as_raw_handle(), &[1]).unwrap();
        assert_eq!(
            read_message(server.0.as_raw_handle(), 1).unwrap(),
            Some(vec![1])
        );
        // SAFETY: a connected client has sent a message; revert on every path.
        assert_ne!(
            unsafe { ImpersonateNamedPipeClient(server.0.as_raw_handle()) },
            0
        );
        let mut raw = ptr::null_mut();
        let opened = unsafe { OpenThreadToken(GetCurrentThread(), 8, 1, &mut raw) };
        let mut level = u32::MAX;
        let mut size = 0;
        let queried = if opened != 0 {
            // SAFETY: OpenThreadToken transferred ownership of this token handle.
            let token = unsafe { OwnedHandle::from_raw_handle(raw) };
            unsafe {
                GetTokenInformation(
                    token.as_raw_handle(),
                    9,
                    (&mut level as *mut u32).cast(),
                    4,
                    &mut size,
                )
            }
        } else {
            0
        };
        assert_ne!(unsafe { RevertToSelf() }, 0);
        assert_ne!(opened, 0);
        assert_ne!(queried, 0);
        assert_eq!(level, 1, "native client supplied identification-only SQOS");
        server.disconnect().unwrap();
    }
    #[test]
    fn native_names_are_distinct_and_stable() {
        let first = names().unwrap();
        assert_ne!(first.0, first.1);
        assert_eq!(first, names().unwrap());
    }
}
