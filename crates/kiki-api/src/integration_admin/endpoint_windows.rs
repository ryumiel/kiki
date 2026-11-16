//! Test-only Windows transport. Production admission remains disabled until composition qualifies.
use super::AdminError;
use kiki_core::configuration_storage::{IdentityRoot, RootFingerprint};
use std::{
    ffi::c_void,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
    ptr,
};
use tokio::net::windows::named_pipe::{NamedPipeClient, NamedPipeServer, ServerOptions};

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
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
    fn LocalFree(memory: Handle) -> Handle;
    fn GetNamedPipeServerProcessId(pipe: Handle, pid: *mut u32) -> i32;
    fn GetNamedPipeClientProcessId(pipe: Handle, pid: *mut u32) -> i32;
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
fn descriptor() -> Result<Local, AdminError> {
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
    let mut sddl: Vec<u16> = "D:P(A;;GA;;;".encode_utf16().collect();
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
fn validate_handle(handle: Handle) -> Result<(), AdminError> {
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
fn peer(handle: Handle, server: bool) -> Result<(), AdminError> {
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
    let raw = unsafe { OpenProcess(0x1000, 0, pid) };
    if raw.is_null() {
        return Err(AdminError::Security);
    }
    // SAFETY: successful OpenProcess returned a uniquely owned handle.
    let process = unsafe { OwnedHandle::from_raw_handle(raw) };
    let remote = TokenUser::from_process(process.as_raw_handle())?;
    if !TokenUser::current()?.same(remote.sid()) {
        return Err(AdminError::Security);
    }
    Ok(())
}

pub struct Credential(String);
impl Credential {
    pub fn from_native(value: String) -> Result<Self, AdminError> {
        if value.is_empty() || value.chars().count() > 512 {
            Err(AdminError::Security)
        } else {
            Ok(Self(value))
        }
    }
    pub(crate) fn value(&self) -> &str {
        &self.0
    }
    pub(crate) fn matches(&self, other: &str) -> bool {
        let a = self.0.as_bytes();
        let b = other.as_bytes();
        let mut diff = a.len() ^ b.len();
        for i in 0..2048 {
            diff |= usize::from(a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0));
        }
        diff == 0
    }
}
#[derive(Clone)]
pub struct Endpoint {
    root: std::sync::Arc<IdentityRoot>,
    name: String,
}
impl Endpoint {
    pub fn new(path: &Path) -> Result<Self, AdminError> {
        let root = IdentityRoot::inspect(path)
            .map_err(|_| AdminError::Security)?
            .ok_or(AdminError::Security)?;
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
        Ok(Self {
            root: std::sync::Arc::new(root),
            name: format!(r"\\.\pipe\kiki-admin-v2-{volume_serial:016x}-{id}"),
        })
    }
    fn verify_root(&self) -> Result<(), AdminError> {
        self.root
            .observe()
            .map(|_| ())
            .map_err(|_| AdminError::Security)
    }
    fn create(&self, first: bool) -> Result<NamedPipeServer, AdminError> {
        self.verify_root()?;
        let sd = descriptor()?;
        let mut attr = SecurityAttributes {
            length: std::mem::size_of::<SecurityAttributes>() as u32,
            descriptor: sd.0,
            inherit: 0,
        };
        // SAFETY: attributes and the descriptor stay live through native creation.
        let pipe = unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(
                    &self.name,
                    (&mut attr as *mut SecurityAttributes).cast(),
                )
        }?;
        validate_handle(pipe.as_raw_handle())?;
        Ok(pipe)
    }
    pub(crate) fn bind(&self) -> Result<BoundEndpoint, AdminError> {
        Ok(BoundEndpoint {
            endpoint: self.clone(),
            listener: Some(self.create(true)?),
        })
    }
    pub(crate) async fn connect(&self) -> Result<NamedPipeClient, AdminError> {
        self.verify_root()?;
        let name: Vec<u16> = self.name.encode_utf16().chain(Some(0)).collect();
        // Specific file rights deliberately exclude FILE_CREATE_PIPE_INSTANCE (0x4).
        let raw = open_native(&name, 0x0012_0083, 0x4000_0000 | 0x0010_0000 | 0x0001_0000);
        if raw as isize == -1 {
            return Err(std::io::Error::last_os_error().into());
        }
        // SAFETY: CreateFileW returned a unique live handle.
        let owned = unsafe { OwnedHandle::from_raw_handle(raw) };
        validate_handle(owned.as_raw_handle())?;
        peer(owned.as_raw_handle(), false)?;
        self.verify_root()?;
        use std::os::windows::io::IntoRawHandle;
        // SAFETY: ownership of the overlapped pipe handle transfers to Tokio.
        Ok(unsafe { NamedPipeClient::from_raw_handle(owned.into_raw_handle()) }?)
    }
}
#[cfg(test)]
static OPEN_ARGUMENTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
fn open_native(name: &[u16], access: u32, flags: u32) -> Handle {
    #[cfg(test)]
    OPEN_ARGUMENTS.store(
        (u64::from(access) << 32) | u64::from(flags),
        std::sync::atomic::Ordering::SeqCst,
    );
    unsafe {
        CreateFileW(
            name.as_ptr(),
            access,
            0,
            ptr::null_mut(),
            3,
            flags,
            ptr::null_mut(),
        )
    }
}
pub(crate) fn check_peer(stream: &NamedPipeServer) -> Result<(), AdminError> {
    validate_handle(stream.as_raw_handle())?;
    peer(stream.as_raw_handle(), true)
}
pub(crate) struct BoundEndpoint {
    endpoint: Endpoint,
    listener: Option<NamedPipeServer>,
}
impl BoundEndpoint {
    pub(crate) async fn accept(&mut self) -> Result<NamedPipeServer, AdminError> {
        self.listener
            .as_ref()
            .ok_or(AdminError::Unavailable)?
            .connect()
            .await?;
        let next = self.endpoint.create(false)?;
        self.listener.replace(next).ok_or(AdminError::Unavailable)
    }
    pub(crate) fn retire(&mut self) -> Result<(), AdminError> {
        self.listener.take();
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn unprotected_foreign_pipe_is_not_trusted() {
        let path = std::path::PathBuf::from(std::env::var_os("USERPROFILE").unwrap())
            .join(format!(".kiki-pipe-foreign-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        let endpoint = Endpoint::new(&path).unwrap();
        let foreign = ServerOptions::new()
            .first_pipe_instance(true)
            .create(&endpoint.name)
            .unwrap();
        assert!(endpoint.bind().is_err());
        assert!(matches!(
            endpoint.connect().await,
            Err(AdminError::Security)
        ));
        drop(foreign);
        let mut reclaimed = endpoint.bind().unwrap();
        reclaimed.retire().unwrap();
        drop(reclaimed);
        drop(endpoint);
        std::fs::remove_dir(path).unwrap();
    }
    #[tokio::test]
    async fn native_endpoint_binds_and_checks_a_local_connection() {
        let path = std::path::PathBuf::from(std::env::var_os("USERPROFILE").unwrap())
            .join(format!(".kiki-pipe-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        let endpoint = Endpoint::new(&path).unwrap();
        assert_eq!(endpoint.name, Endpoint::new(&path).unwrap().name);
        let mut bound = endpoint.bind().unwrap();
        assert!(endpoint.bind().is_err());
        let task = tokio::spawn(async move {
            let stream = bound.accept().await.unwrap();
            check_peer(&stream).unwrap();
            drop(stream);
            bound.retire().unwrap();
        });
        let client = endpoint.connect().await.unwrap();
        drop(client);
        task.await.unwrap();
        drop(endpoint);
        std::fs::remove_dir(&path).unwrap();
    }
}

#[cfg(test)]
mod process_tests {
    use super::*;
    use crate::integration_admin::{
        AdminClient, AdminOwner, AdminServer, DomainReply, ProjectionOwner, Request,
    };
    use futures_util::future::BoxFuture;
    use serde_json::{json, Value};
    use std::{
        io::{BufRead, BufReader, Write},
        process::{Command, Stdio},
        sync::{
            atomic::{AtomicUsize, Ordering::SeqCst},
            Arc,
        },
    };
    struct ChildGuard(std::process::Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    struct Owner(AtomicUsize);
    impl AdminOwner for Owner {
        fn capabilities(&self) -> Vec<String> {
            vec!["settings_read".into()]
        }
        fn runtime(&self) -> (Option<String>, bool) {
            (None, false)
        }
        fn handle(&self, _: Request) -> BoxFuture<'_, Result<DomainReply, AdminError>> {
            self.0.fetch_add(1, SeqCst);
            Box::pin(async {
                Ok(DomainReply::new(
                    "settings_reply",
                    json!({"resource":"runtime_settings","revision":"1","document":{}})
                        .as_object()
                        .unwrap()
                        .clone(),
                ))
            })
        }
    }
    fn credential(value: &str) -> Credential {
        Credential::from_native(value.into()).unwrap()
    }
    #[test]
    fn native_child() {
        let Some(root) = std::env::var_os("KIKI_PIPE_CHILD_ROOT") else {
            return;
        };
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let endpoint = Endpoint::new(Path::new(&root)).unwrap();
            let owner = Arc::new(Owner(AtomicUsize::new(0)));
            let projections = ProjectionOwner::new();
            projections
                .publish("devices", None, json!({}).as_object().unwrap().clone())
                .unwrap();
            let server = AdminServer::new(
                endpoint,
                "target".into(),
                credential("secret"),
                owner.clone(),
                projections,
            )
            .unwrap()
            .bind()
            .unwrap();
            let (stop, receiver) = tokio::sync::watch::channel(false);
            let task = tokio::spawn(server.serve(receiver));
            println!("PIPE_CHILD_READY");
            std::io::stdout().flush().unwrap();
            let _ = tokio::task::spawn_blocking(|| {
                let mut line = String::new();
                std::io::stdin().read_line(&mut line).unwrap();
            })
            .await;
            stop.send_replace(true);
            task.await.unwrap().unwrap();
            assert_eq!(owner.0.load(SeqCst), 2);
        });
    }
    #[tokio::test]
    async fn native_process_matched_v2_and_access_flags() {
        let path = std::path::PathBuf::from(std::env::var_os("USERPROFILE").unwrap())
            .join(format!(".kiki-pipe-peer-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        let endpoint = Endpoint::new(&path).unwrap();
        let mut child = ChildGuard(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "integration_admin::endpoint::process_tests::native_child",
                    "--nocapture",
                ])
                .env("KIKI_PIPE_CHILD_ROOT", &path)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let stdout = child.0.stdout.take().unwrap();
        let (ready, wait) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut stdout = BufReader::new(stdout);
            loop {
                let mut line = String::new();
                if stdout.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                if line.contains("PIPE_CHILD_READY") {
                    let _ = ready.send(());
                }
            }
        });
        wait.recv_timeout(std::time::Duration::from_secs(10))
            .expect("child did not bind");
        assert!(
            AdminClient::connect(&endpoint, "wrong", &credential("secret"), vec![])
                .await
                .is_err()
        );
        assert!(
            AdminClient::connect(&endpoint, "target", &credential("wrong"), vec![])
                .await
                .is_err()
        );
        let client = AdminClient::connect(
            &endpoint,
            "target",
            &credential("secret"),
            vec!["devices".into()],
        )
        .await
        .unwrap();
        let arguments = OPEN_ARGUMENTS.load(SeqCst);
        let access = (arguments >> 32) as u32;
        let flags = arguments as u32;
        assert_eq!(access & (0x4 | 0xf000_0000 | 0x0200_0000), 0);
        assert_eq!(flags & 0x001f_0000, 0x0011_0000);
        client.ready_identity().await.unwrap();
        let mut observation = client.observation();
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            observation.wait_for(|state| {
                state.status == crate::integration_admin::ObservationStatus::Current
            }),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(matches!(
            client
                .request(
                    "settings_read",
                    json!({"resource":"runtime_settings", "extra": "x".repeat(1024 * 1024)})
                )
                .await,
            Err(AdminError::Overflow)
        ));
        let other = AdminClient::connect(&endpoint, "target", &credential("secret"), vec![])
            .await
            .unwrap();
        let (a, b) = tokio::join!(
            client.request("settings_read", json!({"resource":"runtime_settings"})),
            other.request("settings_read", json!({"resource":"runtime_settings"}))
        );
        assert_eq!(a.unwrap()["revision"], Value::String("1".into()));
        assert!(b.is_ok());
        client.close().await.unwrap();
        other.close().await.unwrap();
        let reconnected = AdminClient::connect(&endpoint, "target", &credential("secret"), vec![])
            .await
            .unwrap();
        reconnected.ready_identity().await.unwrap();
        reconnected.close().await.unwrap();
        writeln!(child.0.stdin.as_mut().unwrap(), "stop").unwrap();
        assert!(child.0.wait().unwrap().success());
        let mut reclaimed = endpoint.bind().unwrap();
        reclaimed.retire().unwrap();
        drop(reclaimed);
        drop(endpoint);
        std::fs::remove_dir(&path).unwrap();
    }
}
