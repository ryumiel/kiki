//! Protected Windows named-pipe transport.
use super::AdminError;
use kiki_core::configuration_storage::IdentityRoot;
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
    ptr,
    time::Duration,
};
use tokio::net::windows::named_pipe::{NamedPipeClient, NamedPipeServer, ServerOptions};

use super::endpoint_windows_native::*;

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
        super::credential_matches(&self.0, other)
    }
}
#[cfg(test)]
type AttachmentOutcome = std::sync::mpsc::Sender<Result<(), AdminError>>;
#[cfg(test)]
type OutcomeObserver = std::sync::Arc<std::sync::Mutex<Option<AttachmentOutcome>>>;

#[derive(Clone)]
pub struct Endpoint {
    root: std::sync::Arc<IdentityRoot>,
    pub(super) name: String,
    #[cfg(test)]
    evidence: Option<std::sync::Arc<std::sync::Mutex<Option<OpenEvidence>>>>,
    #[cfg(test)]
    outcome: Option<OutcomeObserver>,
}
#[cfg(test)]
#[derive(Clone, Copy)]
struct OpenEvidence {
    handle: usize,
    access: u32,
    flags: u32,
    attached: bool,
}
impl Endpoint {
    pub fn new(path: &Path) -> Result<Self, AdminError> {
        let root = IdentityRoot::inspect(path)
            .map_err(|_| AdminError::Security)?
            .ok_or(AdminError::Security)?;
        let name = super::endpoint_windows_native::name(&root)?;
        Ok(Self {
            root: std::sync::Arc::new(root),
            name,
            #[cfg(test)]
            evidence: None,
            #[cfg(test)]
            outcome: None,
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
    #[cfg(test)]
    fn observe_attachment(mut self, sender: AttachmentOutcome) -> Self {
        self.outcome = Some(std::sync::Arc::new(std::sync::Mutex::new(Some(sender))));
        self
    }
    #[cfg(test)]
    pub(crate) fn take_outcome_observer(&self) -> Option<AttachmentOutcome> {
        self.outcome.as_ref()?.lock().unwrap().take()
    }
    #[cfg(test)]
    fn observe_open(mut self) -> Self {
        self.evidence = Some(std::sync::Arc::new(std::sync::Mutex::new(None)));
        self
    }
    #[cfg(test)]
    pub(crate) fn confirm_attached(&self, handle: usize) {
        if let Some(trace) = &self.evidence {
            let mut trace = trace.lock().unwrap();
            let entry = trace.as_mut().expect("native open evidence");
            assert_eq!(
                entry.handle, handle,
                "attached handle differs from native open"
            );
            entry.attached = true;
        }
    }
    #[cfg(test)]
    pub(crate) async fn connect(&self) -> Result<NamedPipeClient, AdminError> {
        self.connect_observed().await.map(|(stream, _)| stream)
    }
    pub(crate) async fn connect_observed(
        &self,
    ) -> Result<(NamedPipeClient, PeerProcess), AdminError> {
        self.verify_root()?;
        let name: Vec<u16> = self.name.encode_utf16().chain(Some(0)).collect();
        // Specific file rights deliberately exclude FILE_CREATE_PIPE_INSTANCE (0x4).
        let raw = open_native(
            &name,
            0x0012_0083,
            0x4000_0000 | 0x0010_0000 | 0x0001_0000,
            #[cfg(test)]
            self.evidence.as_ref(),
        );
        if raw as isize == -1 {
            return Err(classify_open_error(
                std::io::Error::last_os_error().raw_os_error(),
            ));
        }
        // SAFETY: CreateFileW returned a unique live handle.
        let owned = unsafe { OwnedHandle::from_raw_handle(raw) };
        validate_handle(owned.as_raw_handle())?;
        let process = peer_process(owned.as_raw_handle(), false)?;
        self.verify_root()?;
        use std::os::windows::io::IntoRawHandle;
        // SAFETY: ownership of the overlapped pipe handle transfers to Tokio.
        Ok((
            unsafe { NamedPipeClient::from_raw_handle(owned.into_raw_handle()) }?,
            process,
        ))
    }
}
fn classify_open_error(code: Option<i32>) -> AdminError {
    match code {
        Some(2 | 3) => AdminError::Unavailable,
        Some(231) => AdminError::Io(std::io::Error::from_raw_os_error(231)),
        _ => AdminError::Security,
    }
}

pub(crate) struct FencedStream {
    stream: NamedPipeServer,
    graceful: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
impl FencedStream {
    fn new(stream: NamedPipeServer) -> Self {
        Self {
            stream,
            graceful: Default::default(),
        }
    }
    pub(crate) fn graceful(&self) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        self.graceful.clone()
    }
    pub(crate) fn check_peer(&self) -> Result<(), AdminError> {
        check_peer(&self.stream)
    }
}
impl tokio::io::AsyncRead for FencedStream {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}
impl tokio::io::AsyncWrite for FencedStream {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.stream).poll_write(cx, buf)
    }
    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.stream).poll_flush(cx)
    }
    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}
impl Drop for FencedStream {
    fn drop(&mut self) {
        if !self.graceful.load(std::sync::atomic::Ordering::SeqCst) {
            // SAFETY: the stream retains the live handle through cancellation and disconnect.
            unsafe {
                CancelIoEx(self.stream.as_raw_handle(), ptr::null_mut());
            }
            let _ = self.stream.disconnect();
        }
    }
}
fn open_native(
    name: &[u16],
    access: u32,
    flags: u32,
    #[cfg(test)] evidence: Option<&std::sync::Arc<std::sync::Mutex<Option<OpenEvidence>>>>,
) -> Handle {
    // SAFETY: name is NUL-terminated and the open arguments are fixed.
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            access,
            0,
            ptr::null_mut(),
            3,
            flags,
            ptr::null_mut(),
        )
    };
    #[cfg(test)]
    if handle as isize != -1 {
        if let Some(evidence) = evidence {
            *evidence.lock().unwrap() = Some(OpenEvidence {
                handle: handle as usize,
                access,
                flags,
                attached: false,
            });
        }
    }
    handle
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
    pub(crate) async fn accept(&mut self) -> Result<FencedStream, AdminError> {
        self.listener
            .as_ref()
            .ok_or(AdminError::Unavailable)?
            .connect()
            .await?;
        let stream = FencedStream::new(self.listener.take().ok_or(AdminError::Unavailable)?);
        self.listener = Some(self.endpoint.create(false)?);
        Ok(stream)
    }
    pub(crate) async fn retire_confirmed(&mut self) -> Result<(), AdminError> {
        self.retire_confirmed_with_timeout(Duration::from_millis(
            super::Limits::default().cleanup_timeout_ms,
        ))
        .await
    }
    async fn retire_confirmed_with_timeout(&mut self, timeout: Duration) -> Result<(), AdminError> {
        self.listener.take();
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            self.endpoint
                .verify_root()
                .map_err(|_| AdminError::CleanupUnconfirmed)?;
            if exclusive_probe(&self.endpoint.name)? {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(AdminError::CleanupUnconfirmed);
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    }
}
fn exclusive_probe(pipe_name: &str) -> Result<bool, AdminError> {
    let sd = descriptor().map_err(|_| AdminError::CleanupUnconfirmed)?;
    let mut attr = SecurityAttributes {
        length: std::mem::size_of::<SecurityAttributes>() as u32,
        descriptor: sd.0,
        inherit: 0,
    };
    let name: Vec<u16> = pipe_name.encode_utf16().chain(Some(0)).collect();
    // SAFETY: the name and attributes remain live during this synchronous exclusive probe.
    let raw = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            3 | 0x0008_0000,
            0x8,
            255,
            4096,
            4096,
            0,
            (&mut attr as *mut SecurityAttributes).cast(),
        )
    };
    if raw as isize != -1 {
        // SAFETY: the exclusive probe created this uniquely owned native handle.
        drop(unsafe { OwnedHandle::from_raw_handle(raw) });
        Ok(true)
    } else if matches!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(5 | 231)
    ) {
        Ok(false)
    } else {
        Err(AdminError::CleanupUnconfirmed)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn lifecycle_commands_retain_peer_without_subscription_admission() {
        struct Commands;
        impl super::super::AdminOwner for Commands {
            fn capabilities(&self) -> Vec<String> {
                vec!["hide".into(), "quit".into(), "lifecycle_status".into()]
            }
            fn runtime(&self) -> (Option<String>, bool) {
                (None, false)
            }
            fn admit_subscription(&self) -> Result<(), AdminError> {
                panic!("command-only clients must not subscribe")
            }
            fn handle(
                &self,
                request: super::super::Request,
            ) -> futures_util::future::BoxFuture<'_, Result<super::super::DomainReply, AdminError>>
            {
                Box::pin(async move {
                    Ok(super::super::DomainReply::new(
                        "ack",
                        serde_json::json!({"operation":request.operation()})
                            .as_object()
                            .unwrap()
                            .clone(),
                    ))
                })
            }
        }
        let path = std::path::PathBuf::from(std::env::var_os("APPDATA").unwrap())
            .join(format!("kiki-command-peer-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        let endpoint = Endpoint::new(&path).unwrap();
        let credential = || Credential::from_native("command-test-secret".into()).unwrap();
        let server = super::super::AdminServer::new(
            endpoint.clone(),
            "target".into(),
            credential(),
            std::sync::Arc::new(Commands),
            super::super::ProjectionOwner::new(),
        )
        .unwrap()
        .bind()
        .unwrap();
        let (stop, stopping) = tokio::sync::watch::channel(false);
        let worker = tokio::spawn(server.serve(stopping));
        let client =
            super::super::AdminClient::connect_commands(&endpoint, "target", &credential())
                .await
                .unwrap();
        assert_eq!(client.peer_process().id(), std::process::id());
        assert_eq!(client.peer_process().exit_status().unwrap(), None);
        let retirement = client.retirement_observer().unwrap();
        assert!(!retirement.is_signaled().unwrap());
        assert_eq!(
            retirement
                .wait_for_exit(&client.peer_process(), tokio::time::Instant::now())
                .await
                .unwrap(),
            None
        );
        for _ in 0..2 {
            assert_eq!(
                client.request("hide", serde_json::json!({})).await.unwrap()["operation"],
                "hide"
            );
        }
        assert!(client.close().await.is_ok());
        stop.send_replace(true);
        worker.await.unwrap().unwrap();
        drop(client);
        drop(endpoint);
        std::fs::remove_dir(path).unwrap();
    }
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
        reclaimed.retire_confirmed().await.unwrap();
        drop(reclaimed);
        drop(endpoint);
        std::fs::remove_dir(path).unwrap();
    }
    #[tokio::test]
    async fn connected_peer_closing_before_hello_is_not_native_absence() {
        use tokio::io::AsyncReadExt;
        let path = std::path::PathBuf::from(std::env::var_os("APPDATA").unwrap())
            .join(format!("kiki-hello-eof-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        let endpoint = Endpoint::new(&path).unwrap();
        let server = endpoint.create(true).unwrap();
        let task = tokio::spawn(async move {
            server.connect().await.unwrap();
            let mut stream = server;
            let mut request = [0u8; 4096];
            assert!(stream.read(&mut request).await.unwrap() > 0);
            drop(stream);
        });
        let credential = Credential::from_native("test-secret".into()).unwrap();
        let result =
            super::super::AdminClient::connect(&endpoint, "test-target", &credential, vec![]).await;
        assert!(
            matches!(result, Err(AdminError::InvalidFrame)),
            "{:?}",
            result.err()
        );
        task.await.unwrap();
        drop(endpoint);
        std::fs::remove_dir(path).unwrap();
    }
    #[tokio::test]
    async fn native_open_reports_absent_busy_and_untrusted() {
        let path = std::path::PathBuf::from(std::env::var_os("USERPROFILE").unwrap())
            .join(format!(".kiki-pipe-open-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        let endpoint = Endpoint::new(&path).unwrap();
        assert!(matches!(
            endpoint.connect().await,
            Err(AdminError::Unavailable)
        ));
        let sd = descriptor().unwrap();
        let mut attr = SecurityAttributes {
            length: std::mem::size_of::<SecurityAttributes>() as u32,
            descriptor: sd.0,
            inherit: 0,
        };
        // SAFETY: the descriptor and attributes live throughout creation.
        let server = unsafe {
            ServerOptions::new()
                .first_pipe_instance(true)
                .max_instances(1)
                .create_with_security_attributes_raw(
                    &endpoint.name,
                    (&mut attr as *mut SecurityAttributes).cast(),
                )
        }
        .unwrap();
        let first = endpoint.connect().await.unwrap();
        assert!(matches!(
            endpoint.connect().await,
            Err(AdminError::Io(error)) if error.raw_os_error() == Some(231)
        ));
        assert!(matches!(classify_open_error(None), AdminError::Security));
        drop(first);
        drop(server);
        let mut denied = endpoint.clone();
        denied.name.push_str("-denied");
        let text: Vec<u16> = "D:P(D;;GA;;;WD)(A;;GA;;;SY)"
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut denied_sd = Local(ptr::null_mut());
        // SAFETY: terminated SDDL and writable descriptor output.
        assert_ne!(
            unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    text.as_ptr(),
                    1,
                    &mut denied_sd.0,
                    ptr::null_mut(),
                )
            },
            0
        );
        let mut denied_attr = SecurityAttributes {
            length: std::mem::size_of::<SecurityAttributes>() as u32,
            descriptor: denied_sd.0,
            inherit: 0,
        };
        // SAFETY: security attributes and descriptor remain live for creation.
        let denied_server = unsafe {
            ServerOptions::new()
                .first_pipe_instance(true)
                .create_with_security_attributes_raw(
                    &denied.name,
                    (&mut denied_attr as *mut SecurityAttributes).cast(),
                )
        }
        .unwrap();
        assert!(matches!(denied.connect().await, Err(AdminError::Security)));
        drop(denied_server);
        drop(denied);
        drop(endpoint);
        std::fs::remove_dir(path).unwrap();
    }
    #[tokio::test]
    async fn retirement_fails_closed_while_an_instance_remains() {
        let path = std::path::PathBuf::from(std::env::var_os("USERPROFILE").unwrap())
            .join(format!(".kiki-pipe-busy-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        let endpoint = Endpoint::new(&path).unwrap();
        let mut bound = endpoint.bind().unwrap();
        let retained = endpoint.create(false).unwrap();
        let result = tokio::time::timeout(
            Duration::from_secs(7),
            bound.retire_confirmed_with_timeout(Duration::from_millis(250)),
        )
        .await
        .unwrap();
        assert!(matches!(result, Err(AdminError::CleanupUnconfirmed)));
        assert!(endpoint.bind().is_err());
        drop(retained);
        let mut reclaimed = endpoint.bind().unwrap();
        reclaimed.retire_confirmed().await.unwrap();
        drop(reclaimed);
        drop(bound);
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
            stream.check_peer().unwrap();
            drop(stream);
            bound.retire_confirmed().await.unwrap();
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
    struct ScratchRoot(std::path::PathBuf);
    impl Drop for ScratchRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir(&self.0);
        }
    }
    struct ChildGuard(std::process::Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            while std::time::Instant::now() < deadline {
                if self.0.try_wait().ok().flatten().is_some() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
    }
    struct Owner(AtomicUsize);
    impl AdminOwner for Owner {
        fn capabilities(&self) -> Vec<String> {
            vec!["settings_read".into(), "settings_choices".into()]
        }
        fn runtime(&self) -> (Option<String>, bool) {
            (None, false)
        }
        fn handle_lease(
            &self,
            _: crate::integration_admin::Identity,
            _: uuid::Uuid,
            request: Request,
        ) -> BoxFuture<'_, Result<DomainReply, AdminError>> {
            assert_eq!(request.operation(), "settings_choices");
            Box::pin(async {
                Ok(DomainReply::new("settings_choices_reply", json!({
                        "category":"audio_input", "generation":"g", "supported_kinds":[], "admission_health":"available",
                        "entries":[
                            {"id":"input-0", "label":"Same", "is_default":false, "availability":"available", "saved_selection":{"status":"name", "name":"Native A"}},
                            {"id":"input-1", "label":"Same", "is_default":false, "availability":"unavailable", "saved_selection":{"status":"ambiguous"}},
                            {"id":"input-2", "label":"Other", "is_default":true, "availability":"available"}
                        ]
                    }).as_object().unwrap().clone()))
            })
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
            loop {
                let line = tokio::task::spawn_blocking(|| {
                    let mut line = String::new();
                    std::io::stdin().read_line(&mut line).unwrap();
                    line
                })
                .await
                .unwrap();
                if line.trim() == "check" {
                    println!("PIPE_CHILD_EFFECTS {}", owner.0.load(SeqCst));
                    std::io::stdout().flush().unwrap();
                } else {
                    break;
                }
            }
            stop.send_replace(true);
            task.await.unwrap().unwrap();
            assert_eq!(owner.0.load(SeqCst), 2);
            println!("PIPE_CHILD_RETIRED");
            std::io::stdout().flush().unwrap();
            let _ = tokio::task::spawn_blocking(|| {
                let mut line = String::new();
                std::io::stdin().read_line(&mut line).unwrap();
            })
            .await;
        });
    }
    #[test]
    fn peer_liveness_child() {
        let Some(root) = std::env::var_os("KIKI_PIPE_LIVENESS_ROOT") else {
            return;
        };
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let endpoint = Endpoint::new(Path::new(&root)).unwrap();
            let stream = endpoint.connect().await.unwrap();
            println!("LIVENESS_READY");
            std::io::stdout().flush().unwrap();
            let _ = tokio::task::spawn_blocking(|| {
                let mut line = String::new();
                std::io::stdin().read_line(&mut line).unwrap();
            })
            .await;
            drop(stream);
        });
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn peer_verification_requires_a_live_associated_process() {
        let root = std::path::PathBuf::from(std::env::var_os("USERPROFILE").unwrap())
            .join(format!(".kiki-pipe-live-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let _scratch = ScratchRoot(root.clone());
        let endpoint = Endpoint::new(&root).unwrap();
        let mut bound = endpoint.bind().unwrap();
        let mut child = ChildGuard(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "integration_admin::endpoint::process_tests::peer_liveness_child",
                    "--nocapture",
                ])
                .env("KIKI_PIPE_LIVENESS_ROOT", &root)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let stdout = child.0.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if line.contains("LIVENESS_READY") {
                    let _ = tx.send(());
                }
            }
        });
        let stream = tokio::time::timeout(std::time::Duration::from_secs(10), bound.accept())
            .await
            .unwrap()
            .unwrap();
        rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        stream.check_peer().unwrap();
        writeln!(child.0.stdin.as_mut().unwrap(), "exit").unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            if let Some(status) = child.0.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            if std::time::Instant::now() >= deadline {
                panic!("liveness child did not exit");
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert!(matches!(stream.check_peer(), Err(AdminError::Security)));
        drop(stream);
        bound.retire_confirmed().await.unwrap();
        drop(bound);
        drop(endpoint);
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn nonreading_child() {
        let Some(root) = std::env::var_os("KIKI_PIPE_NONREADER_ROOT") else {
            return;
        };
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let endpoint = Endpoint::new(Path::new(&root)).unwrap();
            let stream = endpoint.connect().await.unwrap();
            let raw = stream.as_raw_handle() as usize;
            let (read, mut write) = tokio::io::split(stream);
            let mut read = tokio::io::BufReader::new(read);
            let limits = super::super::Limits::default();
            super::super::wire::write_frame(&mut write, &json!({"type":"hello","request_id":"h","protocol":"integration-admin","version":5,"role":"frontend","target_id":"target","credential":"secret"}), &limits, true).await.unwrap();
            let hello = super::super::wire::read_frame(&mut read, &limits, false).await.unwrap();
            super::super::wire::write_frame(&mut write, &json!({"type":"settings_read","request_id":"r","target_id":"target","instance_id":hello["instance_id"],"connection_id":hello["connection_id"],"resource":"runtime_settings"}), &limits, true).await.unwrap();
            super::super::wire::write_frame(&mut write, &json!({"type":"settings_read","request_id":"r2","target_id":"target","instance_id":hello["instance_id"],"connection_id":hello["connection_id"],"resource":"runtime_settings"}), &limits, true).await.unwrap();
            println!("NONREADER_READY"); std::io::stdout().flush().unwrap();
            let probe = tokio::task::spawn_blocking(|| { let mut line = String::new(); std::io::stdin().read_line(&mut line).unwrap(); line }).await.unwrap();
            assert_eq!(probe.trim(), "probe");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            loop {
                // SAFETY: both split halves retain the original client handle. Tokio/Mio may
                // prefetch bytes, but this observation neither consumes them nor starts a read.
                let ok = unsafe { PeekNamedPipe(raw as Handle, ptr::null_mut(), 0, ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) };
                if ok == 0 {
                    let error = std::io::Error::last_os_error().raw_os_error();
                    assert!(matches!(error, Some(109 | 233)), "unexpected PeekNamedPipe error: {error:?}");
                    println!("NONREADER_DISCONNECTED"); std::io::stdout().flush().unwrap();
                    break;
                }
                assert!(std::time::Instant::now() < deadline, "original pipe remained connected before shutdown");
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
            let _ = tokio::task::spawn_blocking(|| { let mut line = String::new(); std::io::stdin().read_line(&mut line).unwrap(); }).await;
            drop(read); drop(write);
        });
    }
    struct LargeOwner {
        retired: Arc<std::sync::atomic::AtomicBool>,
        child_ready: tokio::sync::watch::Receiver<bool>,
    }
    impl AdminOwner for LargeOwner {
        fn connection_retired(&self, _: &str) {
            self.retired.store(true, SeqCst);
        }
        fn capabilities(&self) -> Vec<String> {
            vec!["settings_read".into()]
        }
        fn runtime(&self) -> (Option<String>, bool) {
            (None, false)
        }
        fn handle(&self, _: Request) -> BoxFuture<'_, Result<DomainReply, AdminError>> {
            let mut child_ready = self.child_ready.clone();
            Box::pin(async move {
                child_ready
                    .wait_for(|ready| *ready)
                    .await
                    .map_err(|_| AdminError::Unavailable)?;
                Ok(DomainReply::new("settings_reply", json!({"resource":"runtime_settings","revision":"1","document":{"data":"x".repeat(900_000)}}).as_object().unwrap().clone()))
            })
        }
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn timed_out_attachment_disconnects_original_peer_before_shutdown() {
        use futures_util::FutureExt;
        let root = std::path::PathBuf::from(std::env::var_os("USERPROFILE").unwrap())
            .join(format!(".kiki-pipe-write-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let _scratch = ScratchRoot(root.clone());
        let (outcome_tx, outcome_rx) = std::sync::mpsc::channel();
        let endpoint = Endpoint::new(&root).unwrap().observe_attachment(outcome_tx);
        let retired = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (release_response, child_ready) = tokio::sync::watch::channel(false);
        let server = AdminServer::new(
            endpoint.clone(),
            "target".into(),
            credential("secret"),
            Arc::new(LargeOwner {
                retired: retired.clone(),
                child_ready,
            }),
            ProjectionOwner::new(),
        )
        .unwrap()
        .with_response_write_timeout(250)
        .bind()
        .unwrap();
        let (stop, shutdown) = tokio::sync::watch::channel(false);
        let mut task = tokio::spawn(server.serve(shutdown));
        let mut joined = false;
        let mut child: Option<ChildGuard> = None;
        let result = std::panic::AssertUnwindSafe(async {
            let spawned = std::time::Instant::now();
            child = Some(ChildGuard(
                Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "integration_admin::endpoint::process_tests::nonreading_child",
                        "--nocapture",
                    ])
                    .env("KIKI_PIPE_NONREADER_ROOT", &root)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap(),
            ));
            let child = child.as_mut().unwrap();
            let stdout = child.0.stdout.take().unwrap();
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if line.contains("NONREADER_READY") {
                        let _ = tx.send("ready");
                    }
                    if line.contains("NONREADER_DISCONNECTED") {
                        let _ = tx.send("disconnected");
                    }
                }
            });
            assert_eq!(
                rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap(),
                "ready"
            );
            let ready = spawned.elapsed();
            // The child has finished its requests and will not read either response.
            release_response.send_replace(true);
            // This observer is consumed by the first accepted fixture attachment only.
            assert!(matches!(
                outcome_rx.recv_timeout(std::time::Duration::from_secs(15)),
                Ok(Err(AdminError::Timeout))
            ));
            let timed_out = spawned.elapsed();
            writeln!(child.0.stdin.as_mut().unwrap(), "probe").unwrap();
            assert_eq!(
                rx.recv_timeout(std::time::Duration::from_secs(18))
                    .expect("original peer did not disconnect before shutdown"),
                "disconnected"
            );
            let disconnected = spawned.elapsed();
            assert!(retired.load(SeqCst));
            assert!(!task.is_finished());
            assert!(child.0.try_wait().unwrap().is_none());
            let other = AdminClient::connect(&endpoint, "target", &credential("secret"), vec![])
                .await
                .unwrap();
            other.ready_identity().await.unwrap();
            let replacement_ready = spawned.elapsed();
            eprintln!(
                "[pipe-timeout-phases] ready_ms={} timeout_ms={} disconnect_ms={} replacement_ms={}",
                ready.as_secs_f64() * 1_000.0,
                (timed_out - ready).as_secs_f64() * 1_000.0,
                (disconnected - timed_out).as_secs_f64() * 1_000.0,
                (replacement_ready - disconnected).as_secs_f64() * 1_000.0,
            );
            drop(other);
            stop.send_replace(true);
            let stopped = tokio::time::timeout(std::time::Duration::from_secs(7), &mut task)
                .await
                .unwrap();
            joined = true;
            stopped.unwrap().unwrap();
            assert!(child.0.try_wait().unwrap().is_none());
            let mut rebound = endpoint.bind().unwrap();
            rebound.retire_confirmed().await.unwrap();
            drop(rebound);
        })
        .catch_unwind()
        .await;
        stop.send_replace(true);
        if !joined
            && tokio::time::timeout(std::time::Duration::from_secs(7), &mut task)
                .await
                .is_err()
        {
            task.abort();
            let _ = task.await;
        }
        drop(child);
        drop(endpoint);
        let cleanup = std::fs::remove_dir(&root);
        if let Err(panic) = result {
            if let Err(error) = cleanup {
                eprintln!("timeout fixture cleanup failed: {error}");
            }
            std::panic::resume_unwind(panic);
        }
        cleanup.expect("remove timeout fixture root after cleanup");
    }
    #[tokio::test]
    async fn native_process_matched_v5_and_access_flags() {
        let path = std::path::PathBuf::from(std::env::var_os("USERPROFILE").unwrap())
            .join(format!(".kiki-pipe-peer-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        let _scratch = ScratchRoot(path.clone());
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
                    let _ = ready.send("ready".to_owned());
                }
                if line.contains("PIPE_CHILD_EFFECTS") {
                    let _ = ready.send(line.trim().to_owned());
                }
                if line.contains("PIPE_CHILD_RETIRED") {
                    let _ = ready.send("retired".to_owned());
                }
            }
        });
        wait.recv_timeout(std::time::Duration::from_secs(10))
            .expect("child did not bind");
        assert!(
            matches!(AdminClient::connect(&endpoint, "wrong", &credential("secret"), vec![]).await, Err(AdminError::Rejected(code)) if code == "target_mismatch")
        );
        assert!(
            matches!(AdminClient::connect(&endpoint, "target", &credential("wrong"), vec![]).await, Err(AdminError::Rejected(code)) if code == "unauthorized")
        );
        for version in [4, 6] {
            let stream = endpoint.connect().await.unwrap();
            let (read, mut write) = tokio::io::split(stream);
            let mut read = tokio::io::BufReader::new(read);
            let limits = super::super::Limits::default();
            super::super::wire::write_frame(&mut write, &json!({"type":"hello","request_id":"version-test","protocol":"integration-admin","version":version,"role":"frontend","target_id":"target","credential":"secret"}), &limits, true).await.unwrap();
            let reply = super::super::wire::read_frame(&mut read, &limits, false)
                .await
                .unwrap();
            assert_eq!(reply["code"], "version_mismatch");
        }
        // A valid attachment with a wrong binding receives its terminal reply.
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            let stream = endpoint.connect().await.unwrap();
            let (read, mut write) = tokio::io::split(stream);
            let mut read = tokio::io::BufReader::new(read);
            let limits = super::super::Limits::default();
            super::super::wire::write_frame(&mut write, &json!({"type":"hello","request_id":"binding-hello","protocol":"integration-admin","version":5,"role":"frontend","target_id":"target","credential":"secret"}), &limits, true).await.unwrap();
            let hello = super::super::wire::read_frame(&mut read, &limits, false)
                .await
                .unwrap();
            super::super::wire::write_frame(&mut write, &json!({"type":"settings_read","request_id":"binding","target_id":"target","instance_id":"wrong","connection_id":hello["connection_id"],"resource":"runtime_settings"}), &limits, true).await.unwrap();
            let reply = super::super::wire::read_frame(&mut read, &limits, false)
                .await
                .unwrap();
            assert_eq!(reply["code"], "instance_changed");
            assert_eq!(reply["request_id"], "binding");
        }).await.expect("wrong-binding exchange exceeded its budget");
        // Authenticate a real pipe, then send beyond the server's framed input budget.
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
        let stream = endpoint.connect().await.unwrap();
        let (read, mut write) = tokio::io::split(stream);
        let mut read = tokio::io::BufReader::new(read);
        let limits = super::super::Limits::default();
        super::super::wire::write_frame(&mut write, &json!({"type":"hello","request_id":"oversize","protocol":"integration-admin","version":5,"role":"frontend","target_id":"target","credential":"secret"}), &limits, true).await.unwrap();
        super::super::wire::read_frame(&mut read, &limits, false)
            .await
            .unwrap();
        let oversized = vec![b'x'; limits.max_frame_bytes_including_lf + 1];
        write.write_all(&oversized).await.unwrap();
        let mut byte = [0u8; 1];
        let closed = tokio::time::timeout(std::time::Duration::from_secs(5), read.read(&mut byte)).await.unwrap();
        assert!(matches!(closed, Ok(0)) || matches!(closed, Err(error) if matches!(error.raw_os_error(), Some(109 | 233))));
        drop(write);
        drop(read);
        }).await.expect("raw framing proof exceeded its budget");
        writeln!(child.0.stdin.as_mut().unwrap(), "check").unwrap();
        assert_eq!(
            wait.recv_timeout(std::time::Duration::from_secs(10))
                .unwrap(),
            "PIPE_CHILD_EFFECTS 0"
        );
        let traced = Endpoint::new(&path).unwrap().observe_open();
        let client = AdminClient::connect(
            &traced,
            "target",
            &credential("secret"),
            vec!["devices".into()],
        )
        .await
        .unwrap();
        let exact_process = client.peer_process();
        let retirement = client.retirement_observer().unwrap();
        assert_eq!(exact_process.id(), child.0.id());
        let evidence = traced.evidence.as_ref().unwrap().lock().unwrap().unwrap();
        assert!(evidence.attached);
        assert_eq!(evidence.access & (0x4 | 0xf000_0000 | 0x0200_0000), 0);
        assert_eq!(evidence.flags & 0x001f_0000, 0x0011_0000);
        let identity = client.ready_identity().await.unwrap();
        let choices = client
            .request(
                "settings_choices",
                json!({"category":"audio_input", "subscription_id":identity.subscription_id}),
            )
            .await
            .unwrap();
        assert_eq!(
            choices["entries"][0]["saved_selection"],
            json!({"status":"name", "name":"Native A"})
        );
        assert_eq!(
            choices["entries"][1]["saved_selection"],
            json!({"status":"ambiguous"})
        );
        assert!(choices["entries"][2].get("saved_selection").is_none());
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
        // Keep a live attachment and its pending read while the child retires its listener.
        writeln!(child.0.stdin.as_mut().unwrap(), "stop").unwrap();
        assert_eq!(
            wait.recv_timeout(std::time::Duration::from_secs(10))
                .unwrap(),
            "retired"
        );
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "server process exited before retirement proof"
        );
        assert_eq!(
            exact_process.exit_status().unwrap(),
            None,
            "endpoint disappearance alone cannot confirm process exit"
        );
        let mut reclaimed = endpoint.bind().unwrap();
        reclaimed.retire_confirmed().await.unwrap();
        drop(reclaimed);
        drop(reconnected);
        drop(traced);
        writeln!(child.0.stdin.as_mut().unwrap(), "exit").unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            if let Some(status) = child.0.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            if std::time::Instant::now() >= deadline {
                panic!("child did not exit within budget");
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        drop(endpoint);
        std::fs::remove_dir(&path).unwrap();
        assert_eq!(
            retirement
                .wait_for_exit(
                    &exact_process,
                    tokio::time::Instant::now() + std::time::Duration::from_secs(1)
                )
                .await
                .unwrap(),
            Some((0, false)),
            "transport retirement and process zero never publish product cleanup"
        );
    }
}
