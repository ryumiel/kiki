use crate::local_rio_listener::LocalListener;
use std::{
    fs::{File, OpenOptions},
    io,
    mem::{offset_of, size_of},
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsHandle, AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle},
    },
    ptr,
    time::Duration,
};
use tokio::{io::BufReader, net::windows::named_pipe::NamedPipeClient};
use windows::{
    core::PWSTR,
    Win32::{
        Foundation::{LocalFree, HANDLE, HLOCAL, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Security::{
            AclSizeInformation,
            Authorization::{ConvertSidToStringSidW, GetSecurityInfo, SE_KERNEL_OBJECT},
            EqualSid, GetAce, GetAclInformation, GetSecurityDescriptorControl, GetTokenInformation,
            IsValidAcl, IsValidSid, TokenUser, ACCESS_ALLOWED_ACE, ACL_SIZE_INFORMATION,
            DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
            SE_DACL_PROTECTED, TOKEN_QUERY, TOKEN_USER,
        },
        Storage::FileSystem::{
            FILE_FLAG_OVERLAPPED, FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_WRITE_DATA,
            READ_CONTROL, SECURITY_IDENTIFICATION, SYNCHRONIZE,
        },
        System::{
            Pipes::GetNamedPipeServerProcessId,
            Threading::{
                GetCurrentProcess, GetExitCodeProcess, OpenProcess, OpenProcessToken,
                WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            },
        },
    },
};

pub(crate) struct Connection {
    pub(crate) stream: BufReader<NamedPipeClient>,
    pub(crate) process: ObservedProcess,
}

impl Connection {
    pub(crate) fn open() -> io::Result<Self> {
        Self::observe()?.require()
    }

    pub(crate) fn observe() -> io::Result<LocalListener<Self>> {
        #[cfg(test)]
        assert!(
            !super::super::tests::native_integration_fixture(),
            "isolated desktop attempted to contact installed Rio"
        );
        let suffix = management_suffix()?;
        let user = Account::read(unsafe { GetCurrentProcess() })?;
        let name = format!(r"\\.\pipe\{MANAGEMENT_NAME_PREFIX}{}{suffix}", user.text()?);
        // Match Rio's narrow access: in particular, omit FILE_CREATE_PIPE_INSTANCE,
        // which is covered by generic write, and prohibit impersonation.
        let open = OpenOptions::new()
            .access_mode(
                (READ_CONTROL
                    | SYNCHRONIZE
                    | FILE_READ_DATA
                    | FILE_WRITE_DATA
                    | FILE_READ_ATTRIBUTES)
                    .0,
            )
            .share_mode(0)
            .custom_flags(FILE_FLAG_OVERLAPPED.0)
            .security_qos_flags(SECURITY_IDENTIFICATION.0)
            .open(name);
        let file = match LocalListener::observe(open)? {
            LocalListener::Connected(file) => file,
            LocalListener::Absent(error) => return Ok(LocalListener::Absent(error)),
        };
        verify_pipe(&file, &user)?;
        let process = ObservedProcess::from_pipe(&file, &user)?;
        // SAFETY: unique overlapped handle ownership transfers to Tokio. Callers
        // run on the Tauri Tokio runtime before opening an endpoint.
        let pipe = unsafe { NamedPipeClient::from_raw_handle(file.into_raw_handle()) }
            .map_err(io::Error::other)?;
        Ok(LocalListener::Connected(Self {
            stream: BufReader::new(pipe),
            process,
        }))
    }
}

pub(crate) const VERIFICATION_NAMESPACE_ENV: &str = "KIKI_RIO_TEST_MANAGEMENT_NAMESPACE";

#[cfg(not(test))]
const MANAGEMENT_NAME_PREFIX: &str = "KikiRioLifecycle-";
#[cfg(test)]
const MANAGEMENT_NAME_PREFIX: &str = "KikiRioVerificationLifecycle-";

#[cfg(not(test))]
fn management_suffix() -> io::Result<String> {
    if std::env::var_os(VERIFICATION_NAMESPACE_ENV).is_some() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Rio management namespace requires a verification build",
        ));
    }
    Ok(String::new())
}

// Tests must supply a private endpoint before this caller can open a pipe.
#[cfg(test)]
fn management_suffix() -> io::Result<String> {
    let namespace = std::env::var(VERIFICATION_NAMESPACE_ENV).unwrap_or_default();
    if namespace.len() != 32
        || !namespace
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Rio verification management namespace must be 32 lowercase hexadecimal characters",
        ));
    }
    Ok(format!("-verify-{namespace}"))
}

fn handle(owner: &impl AsRawHandle) -> HANDLE {
    HANDLE(owner.as_raw_handle())
}

struct Account(Vec<usize>);

impl Account {
    fn read(process: HANDLE) -> io::Result<Self> {
        let mut token = HANDLE::default();
        // SAFETY: process has query access and the output receives an owned token.
        unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }.map_err(native_error)?;
        let token = unsafe { OwnedHandle::from_raw_handle(token.0) };
        let mut bytes = 0;
        // SAFETY: a null buffer with zero size asks Windows for its required length.
        let _ = unsafe { GetTokenInformation(handle(&token), TokenUser, None, 0, &mut bytes) };
        if !(size_of::<TOKEN_USER>() as u32..=65536).contains(&bytes) {
            return Err(refused());
        }
        // The typed TOKEN_USER and its pointers require aligned, stable storage.
        let mut data = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
        // SAFETY: data has at least bytes writable bytes and is kept in Account.
        unsafe {
            GetTokenInformation(
                handle(&token),
                TokenUser,
                Some(data.as_mut_ptr().cast()),
                bytes,
                &mut bytes,
            )
        }
        .map_err(native_error)?;
        let account = Self(data);
        // SAFETY: the token SID points into the live token information allocation.
        if !unsafe { IsValidSid(account.sid()) }.as_bool() {
            return Err(refused());
        }
        Ok(account)
    }

    fn sid(&self) -> PSID {
        // SAFETY: only a successful, aligned TokenUser query constructs Account.
        unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }

    fn text(&self) -> io::Result<String> {
        let mut text = PWSTR::null();
        // SAFETY: SID is live and the output receives a local allocation on success.
        unsafe { ConvertSidToStringSidW(self.sid(), &mut text) }.map_err(native_error)?;
        let _allocation = LocalAllocation(HLOCAL(text.0.cast()));
        // SAFETY: the successful conversion returns NUL-terminated UTF-16.
        unsafe { text.to_string() }.map_err(io::Error::other)
    }

    fn matches(&self, other: PSID) -> bool {
        // SAFETY: callers retain an OS token or ACL containing other for this call.
        unsafe { IsValidSid(other).as_bool() && EqualSid(self.sid(), other).is_ok() }
    }
}

struct LocalAllocation(HLOCAL);

impl Drop for LocalAllocation {
    fn drop(&mut self) {
        // SAFETY: this is the sole owner of an allocation returned by Windows.
        unsafe { LocalFree(self.0) };
    }
}

fn verify_pipe(pipe: &File, account: &Account) -> io::Result<()> {
    let mut owner = PSID::default();
    let mut dacl = ptr::null_mut();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: pipe is live and all outputs are initialized writable storage.
    unsafe {
        GetSecurityInfo(
            handle(pipe),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            Some(&mut dacl),
            None,
            Some(&mut descriptor),
        )
    }
    .ok()
    .map_err(native_error)?;
    let _allocation = LocalAllocation(HLOCAL(descriptor.0));
    if dacl.is_null() || !account.matches(owner) {
        return Err(refused());
    }
    let mut control = 0;
    let mut revision = 0;
    let mut acl = ACL_SIZE_INFORMATION::default();
    let mut ace = ptr::null_mut();
    // SAFETY: the descriptor owns both owner and DACL for the duration of the checks.
    unsafe {
        GetSecurityDescriptorControl(descriptor, &mut control, &mut revision)
            .map_err(native_error)?;
        if control & SE_DACL_PROTECTED.0 == 0 || !IsValidAcl(dacl).as_bool() {
            return Err(refused());
        }
        GetAclInformation(
            dacl,
            (&mut acl as *mut ACL_SIZE_INFORMATION).cast(),
            size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
        .map_err(native_error)?;
        if acl.AceCount != 1 {
            return Err(refused());
        }
        GetAce(dacl, 0, &mut ace).map_err(native_error)?;
    }
    // SAFETY: GetAce returned a pointer to a validated one-entry ACL.
    let header = unsafe { ace.cast::<windows::Win32::Security::ACE_HEADER>().as_ref() }
        .ok_or_else(refused)?;
    let sid_offset = offset_of!(ACCESS_ALLOWED_ACE, SidStart);
    // Basic, explicit allow ACE. An SID requires an eight-byte fixed header.
    if header.AceType != 0 || header.AceFlags != 0 || usize::from(header.AceSize) < sid_offset + 8 {
        return Err(refused());
    }
    // SAFETY: checked ACE type and length; its descriptor stays live.
    let sid = unsafe { ace.cast::<u8>().add(sid_offset) };
    // SAFETY: the SID header is in bounds. Its second byte gives the number
    // of four-byte sub-authorities. Check their bounds before calling SID APIs.
    let sub_authorities = usize::from(unsafe { *sid.add(1) });
    if 8 + 4 * sub_authorities > usize::from(header.AceSize) - sid_offset
        || !account.matches(PSID(sid.cast()))
    {
        return Err(refused());
    }
    Ok(())
}

pub(crate) struct ObservedProcess(OwnedHandle);

impl ObservedProcess {
    pub(super) fn verify_voice_stream(
        &self,
        stream: &tokio::net::TcpStream,
        advertised: std::net::SocketAddr,
    ) -> io::Result<()> {
        super::tcp_owner::verify_windows_rio_stream(self.0.as_handle(), advertised, stream)
    }

    fn from_pipe(pipe: &File, account: &Account) -> io::Result<Self> {
        let mut pid = 0;
        // SAFETY: live pipe and initialized PID output.
        unsafe { GetNamedPipeServerProcessId(handle(pipe), &mut pid) }.map_err(native_error)?;
        if pid == 0 {
            return Err(refused());
        }
        // SAFETY: the PID came from Windows and only query/wait rights are requested.
        let process = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                false,
                pid,
            )
        }
        .map_err(native_error)?;
        let owned = unsafe { OwnedHandle::from_raw_handle(process.0) };
        let peer = Account::read(handle(&owned))?;
        let mut current = 0;
        // SAFETY: both handles remain owned; zero time observes process liveness.
        unsafe { GetNamedPipeServerProcessId(handle(pipe), &mut current) }.map_err(native_error)?;
        if current != pid
            || !account.matches(peer.sid())
            || unsafe { WaitForSingleObject(handle(&owned), 0) } != WAIT_TIMEOUT
        {
            return Err(refused());
        }
        Ok(Self(owned))
    }

    pub(crate) async fn wait_clean_exit(&self) -> io::Result<()> {
        loop {
            // SAFETY: the process is pinned, and this is a nonblocking wait.
            match unsafe { WaitForSingleObject(handle(&self.0), 0) } {
                WAIT_OBJECT_0 => {
                    let mut code = 0;
                    // SAFETY: process is retained and code is valid writable storage.
                    unsafe { GetExitCodeProcess(handle(&self.0), &mut code) }
                        .map_err(native_error)?;
                    return if code == 0 {
                        Ok(())
                    } else {
                        Err(io::Error::other("Rio did not exit cleanly"))
                    };
                }
                WAIT_TIMEOUT => tokio::time::sleep(Duration::from_millis(20)).await,
                _ => return Err(io::Error::last_os_error()),
            }
        }
    }
}

fn native_error(error: windows::core::Error) -> io::Error {
    io::Error::other(error)
}

fn refused() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Rio local endpoint ownership could not be verified",
    )
}

pub(crate) const IO_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) async fn timed<T>(
    duration: Duration,
    future: impl std::future::Future<Output = io::Result<T>>,
) -> io::Result<T> {
    tokio::time::timeout(duration, future)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Local Rio did not respond in time"))?
}
