use super::{
    identity::{self, IdentityAdmission},
    observation,
};
use crate::{
    application::{
        settings_session::{SessionScope, SettingsSessionCode, SettingsSessionOwner},
        DesktopApplication,
    },
    configuration::{
        ConfigurationCommit, ConfigurationError, ConfigurationOwner, ConfigurationProjection,
        ConfigurationResource, ConfigurationUpdate,
    },
};
use futures_util::future::BoxFuture;
#[cfg(target_os = "macos")]
use kiki_api::integration_admin::Limits;
use kiki_api::integration_admin::{
    AdminClient, AdminError, AdminOwner, AdminServer, DomainReply, Endpoint, Identity,
    ProjectionOwner, Request,
};
use kiki_core::paths::AppPaths;
#[cfg(target_os = "macos")]
use nix::libc;
use parking_lot::Mutex;
use serde_json::{json, Map, Value};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Weak,
};
#[cfg(target_os = "macos")]
use std::time::Duration;
#[cfg(target_os = "macos")]
use std::{
    ffi::{CStr, CString},
    fs::{self, File},
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Path, PathBuf},
};
use tokio::{sync::watch, task::JoinHandle};
use uuid::Uuid;

const APPLICATION: &str = "configuration_application";
const OPERATIONS: &str = "operations";

#[cfg(target_os = "macos")]
fn locator(paths: &AppPaths) -> Result<PathBuf, AdminError> {
    let endpoint = paths.integration_admin_endpoint();
    Endpoint::check_path_length(&endpoint)?;
    Ok(endpoint)
}

#[cfg(target_os = "macos")]
pub(super) async fn show_existing(paths: &AppPaths) -> Result<bool, AdminError> {
    let endpoint = locator(paths)?;
    match fs::symlink_metadata(&endpoint) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
        Ok(_) => {}
    }
    let identity = identity::committed_identity(paths).map_err(|_| AdminError::Security)?;
    let credential = identity
        .admin_credential()
        .map_err(|_| AdminError::Security)?;
    let endpoint = Endpoint::new(endpoint.parent().ok_or(AdminError::Security)?)?;
    let deadline = Duration::from_millis(Limits::default().request_timeout_ms);
    tokio::time::timeout(deadline, async {
        let client = AdminClient::connect(
            &endpoint,
            &identity.target_id.to_string(),
            &credential,
            vec![],
        )
        .await?;
        client.request("show", json!({})).await?;
        Ok(true)
    })
    .await
    .map_err(|_| AdminError::Timeout)?
}

#[cfg(windows)]
pub(super) async fn show_existing(paths: &AppPaths) -> Result<bool, AdminError> {
    let identity = identity::committed_identity(paths).map_err(|_| AdminError::Security)?;
    let credential = identity
        .admin_credential()
        .map_err(|_| AdminError::Security)?;
    let endpoint = Endpoint::new(&paths.root)?;
    let client = match AdminClient::connect(
        &endpoint,
        &identity.target_id.to_string(),
        &credential,
        vec![],
    )
    .await
    {
        Ok(client) => client,
        Err(AdminError::Unavailable) => return Ok(false),
        Err(error) => return Err(error),
    };
    client.request("show", json!({})).await?;
    Ok(true)
}

pub(super) async fn connect_settings(
    paths: &AppPaths,
    selected: Option<Uuid>,
) -> Result<AdminClient, AdminError> {
    connect(paths, selected, vec![OPERATIONS.into(), APPLICATION.into()]).await
}

pub(super) async fn connect(
    paths: &AppPaths,
    selected: Option<Uuid>,
    domains: Vec<String>,
) -> Result<AdminClient, AdminError> {
    let target = selected.ok_or(AdminError::Security)?;
    #[cfg(target_os = "macos")]
    let endpoint = locator(paths)?;
    let identity = identity::committed_identity(paths).map_err(|_| AdminError::Security)?;
    if identity.target_id != target {
        return Err(AdminError::Security);
    }
    let credential = identity
        .admin_credential()
        .map_err(|_| AdminError::Security)?;
    #[cfg(target_os = "macos")]
    let endpoint = Endpoint::new(endpoint.parent().ok_or(AdminError::Security)?)?;
    #[cfg(windows)]
    let endpoint = Endpoint::new(&paths.root)?;
    AdminClient::connect(&endpoint, &target.to_string(), &credential, domains).await
}

#[cfg(target_os = "macos")]
struct EndpointDirectory<'a> {
    path: &'a Path,
    file: File,
    created: bool,
}

#[cfg(target_os = "macos")]
impl EndpointDirectory<'_> {
    fn confirm(&self) -> Result<(), AdminError> {
        let observed = Endpoint::open_protected_ancestor(self.path)
            .map_err(|_| AdminError::CleanupUnconfirmed)?
            .metadata()
            .map_err(|_| AdminError::CleanupUnconfirmed)?;
        let held = self
            .file
            .metadata()
            .map_err(|_| AdminError::CleanupUnconfirmed)?;
        if observed.dev() != held.dev() || observed.ino() != held.ino() {
            return Err(AdminError::CleanupUnconfirmed);
        }
        if self.created && held.mode() & 0o077 != 0 {
            return Err(AdminError::CleanupUnconfirmed);
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn directory_name(path: &Path) -> Result<CString, AdminError> {
    CString::new(path.file_name().ok_or(AdminError::Security)?.as_bytes())
        .map_err(|_| AdminError::Security)
}

#[cfg(target_os = "macos")]
fn open_directory(parent: &File, name: &CStr) -> io::Result<File> {
    // SAFETY: the parent owns the fd and name is a NUL-terminated basename.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returned a new owned descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

// Hold the root and each protected child before making a deeper change. The
// transport separately owns the socket and its bind receipt.
#[cfg(target_os = "macos")]
struct EndpointAcquisition<'a> {
    owner: &'a ProductOwner,
    root: EndpointDirectory<'a>,
    directories: Vec<EndpointDirectory<'a>>,
}

#[cfg(target_os = "macos")]
impl<'a> EndpointAcquisition<'a> {
    fn new(owner: &'a ProductOwner, endpoint: &'a Path) -> Result<Self, AdminError> {
        let root = endpoint.ancestors().nth(3).ok_or(AdminError::Security)?;
        let acquisition = Self {
            owner,
            root: EndpointDirectory {
                path: root,
                file: Endpoint::open_protected_ancestor(root)?,
                created: false,
            },
            directories: Vec::new(),
        };
        acquisition.confirm()?;
        Ok(acquisition)
    }

    fn parent(&self) -> &EndpointDirectory<'a> {
        self.directories.last().unwrap_or(&self.root)
    }

    fn create_directory(&mut self, path: &'a Path) -> Result<(), AdminError> {
        self.confirm()?;
        let parent = self.parent();
        if path.parent() != Some(parent.path) {
            return Err(AdminError::Security);
        }
        let name = directory_name(path)?;
        // SAFETY: parent owns the directory fd and name is its immediate child.
        let created = match unsafe { libc::mkdirat(parent.file.as_raw_fd(), name.as_ptr(), 0o700) }
        {
            0 => true,
            _ => {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::AlreadyExists {
                    return Err(error.into());
                }
                false
            }
        };
        let directory = (|| {
            let file = open_directory(&parent.file, &name)?;
            let protected = Endpoint::open_protected_ancestor(path)?.metadata()?;
            let held = file.metadata()?;
            if protected.dev() != held.dev() || protected.ino() != held.ino() {
                return Err(AdminError::CleanupUnconfirmed);
            }
            if created && (held.uid() != parent.file.metadata()?.uid() || held.mode() & 0o077 != 0)
            {
                return Err(AdminError::CleanupUnconfirmed);
            }
            Ok(EndpointDirectory {
                path,
                file,
                created,
            })
        })();
        match directory {
            Ok(directory) => {
                self.directories.push(directory);
                self.confirm()
            }
            Err(_) if created => Err(AdminError::CleanupUnconfirmed),
            Err(error) => Err(error),
        }
    }

    fn reconcile(&mut self) -> Result<(), AdminError> {
        self.confirm()?;
        while let Some(directory) = self.directories.pop() {
            if directory.created {
                let name =
                    directory_name(directory.path).map_err(|_| AdminError::CleanupUnconfirmed)?;
                self.confirm()?;
                directory.confirm()?;
                let parent = &self.parent().file;
                let linked = open_directory(parent, &name)
                    .and_then(|file| file.metadata())
                    .map_err(|_| AdminError::CleanupUnconfirmed)?;
                let held = directory
                    .file
                    .metadata()
                    .map_err(|_| AdminError::CleanupUnconfirmed)?;
                if linked.dev() != held.dev() || linked.ino() != held.ino() {
                    return Err(AdminError::CleanupUnconfirmed);
                }
                // SAFETY: the held parent owns the fd; name is the proven immediate child
                // and AT_REMOVEDIR refuses non-directories and nonempty directories.
                if unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), libc::AT_REMOVEDIR) }
                    != 0
                {
                    return Err(AdminError::CleanupUnconfirmed);
                }
            }
        }
        self.confirm()
    }

    fn confirm(&self) -> Result<(), AdminError> {
        self.owner
            .configuration
            .verify_integration_custody(self.root.path)
            .map_err(|_| AdminError::CleanupUnconfirmed)?;
        self.root.confirm()?;
        for directory in &self.directories {
            directory.confirm()?;
        }
        Ok(())
    }
}

pub(super) struct Administration {
    #[cfg(windows)]
    retirement_signal: kiki_api::integration_admin::RetirementSignal,
    owner: Arc<ProductOwner>,
    shutdown: watch::Sender<bool>,
    retirement: watch::Receiver<Option<bool>>,
    observation: watch::Sender<Option<Weak<DesktopApplication>>>,
    _worker: JoinHandle<()>,
}

impl Administration {
    pub(super) fn bind(
        paths: &AppPaths,
        configuration: Arc<ConfigurationOwner>,
        settings: Arc<SettingsSessionOwner>,
        identity: IdentityAdmission,
        show: impl Fn() -> BoxFuture<'static, bool> + Send + Sync + 'static,
    ) -> Result<Self, AdminError> {
        #[cfg(target_os = "macos")]
        let endpoint = locator(paths)?;
        let IdentityAdmission::Committed(identity) = identity else {
            return Err(AdminError::Security);
        };
        let owner = Arc::new(ProductOwner {
            #[cfg(windows)]
            lifecycle: Mutex::new(None),
            configuration,
            settings,
            show: Box::new(show),
            application: Mutex::new(Weak::new()),
            retiring: AtomicBool::new(false),
        });
        let (snapshot, changes) = owner.configuration.observe();
        let projections = ProjectionOwner::new();
        publish(&projections, &snapshot)?;
        observation::publish_unavailable(&projections)?;
        projections.publish(
            OPERATIONS,
            None,
            object(json!({"operations": [], "availability": "retained"})),
        )?;

        #[cfg(target_os = "macos")]
        let mut acquisition = EndpointAcquisition::new(&owner, &endpoint)?;
        #[cfg(target_os = "macos")]
        let directory = endpoint.parent().ok_or(AdminError::Security)?;
        #[cfg(target_os = "macos")]
        let runtime = directory.parent().ok_or(AdminError::Security)?;
        #[cfg(target_os = "macos")]
        let bound = (|| {
            acquisition.create_directory(runtime)?;
            acquisition.create_directory(directory)?;
            acquisition.confirm()?;
            let endpoint = Endpoint::new(directory)?;
            AdminServer::new(
                endpoint,
                identity.target_id.to_string(),
                identity
                    .admin_credential()
                    .map_err(|_| AdminError::Security)?,
                owner.clone(),
                projections.clone(),
            )?
            .bind()
        })();
        #[cfg(target_os = "macos")]
        let bound = match bound {
            Ok(bound) => bound,
            Err(AdminError::CleanupUnconfirmed) => return Err(AdminError::CleanupUnconfirmed),
            Err(error) => {
                acquisition.reconcile()?;
                return Err(error);
            }
        };
        #[cfg(target_os = "macos")]
        acquisition.confirm()?;
        #[cfg(windows)]
        let bound = AdminServer::new(
            Endpoint::new(&paths.root)?,
            identity.target_id.to_string(),
            identity
                .admin_credential()
                .map_err(|_| AdminError::Security)?,
            owner.clone(),
            projections.clone(),
        )?
        .bind()?;
        #[cfg(windows)]
        let retirement_signal = bound.retirement_signal();
        log::info!("[administration] protected listener bound");
        let (shutdown, stop) = watch::channel(false);
        let (result, retirement) = watch::channel(None);
        let worker_owner = owner.clone();
        let (terminal, terminal_stop) = watch::channel(false);
        let (observation, mut application) =
            watch::channel::<Option<Weak<DesktopApplication>>>(None);
        let worker = tokio::spawn(async move {
            let server_stop = terminal.clone();
            let server_owner = worker_owner.clone();
            let server = async move {
                let served = bound
                    .serve_with_fence(terminal_stop, || server_owner.fence())
                    .await;
                server_stop.send_replace(true);
                served
            };
            let forwarder = forward(
                worker_owner.configuration.clone(),
                projections.clone(),
                snapshot.revision,
                changes,
                terminal.subscribe(),
            );
            let work = async {
                let mut stop = stop;
                if !*stop.borrow() {
                    let _ = stop.changed().await;
                }
                terminal.send_replace(true);
            };
            let forwarder = async {
                let forwarded = forwarder.await;
                worker_owner.fence();
                terminal.send_replace(true);
                forwarded
            };
            let mut observation_stop = terminal.subscribe();
            let observing = async {
                let registered = tokio::select! {
                    _ = observation_stop.wait_for(|stopped| *stopped) => return Ok(()),
                    ready = application.wait_for(Option::is_some) => ready.ok().and_then(|value| value.as_ref().and_then(Weak::upgrade)),
                };
                if let Some(registered) = registered {
                    observation::forward(registered, projections, observation_stop).await
                } else {
                    Ok(())
                }
            };
            let observe = async {
                if let Err(error) = observing.await {
                    log::warn!("[administration] DCS observation unavailable: {error}");
                }
            };
            let mut pair = std::pin::pin!(async { tokio::join!(server, forwarder, observe) });
            let (served, forwarded, ()) = tokio::select! {
                results = &mut pair => results,
                () = work => pair.await,
            };
            result.send_replace(Some(served.is_ok() && forwarded.is_ok()));
        });
        Ok(Self {
            #[cfg(windows)]
            retirement_signal,
            owner,
            shutdown,
            retirement,
            observation,
            _worker: worker,
        })
    }

    pub(super) fn start_application(
        &self,
        start: impl FnOnce() -> Arc<DesktopApplication>,
    ) -> Result<Arc<DesktopApplication>, AdminError> {
        let mut registered = self.owner.application.lock();
        if self.owner.retiring.load(Ordering::Acquire) {
            return Err(AdminError::Unavailable);
        }
        let application = start();
        *registered = Arc::downgrade(&application);
        self.observation
            .send_replace(Some(Arc::downgrade(&application)));
        Ok(application)
    }

    pub(super) fn allows_settings(&self) -> bool {
        !self.owner.retiring.load(Ordering::Acquire)
    }

    #[cfg(windows)]
    pub(super) fn set_lifecycle_dispatcher(&self, dispatch: super::LifecycleDispatcher) {
        *self.owner.lifecycle.lock() = Some(dispatch);
    }

    #[cfg(windows)]
    pub(super) fn publish_retirement(&self) -> Result<(), AdminError> {
        if *self.retirement.borrow() != Some(true) {
            return Err(AdminError::Unavailable);
        }
        self.retirement_signal.publish()
    }

    #[cfg(windows)]
    pub(super) fn retire(&self) -> impl std::future::Future<Output = bool> + '_ {
        self.owner.fence();
        self.shutdown.send_replace(true);
        let mut result = self.retirement.clone();
        async move {
            result
                .wait_for(Option::is_some)
                .await
                .is_ok_and(|value| *value == Some(true))
        }
    }
    #[cfg(target_os = "macos")]
    pub(super) async fn retire(&self) -> bool {
        self.owner.fence();
        self.shutdown.send_replace(true);
        let mut result = self.retirement.clone();
        result
            .wait_for(Option::is_some)
            .await
            .is_ok_and(|value| *value == Some(true))
    }
}

async fn forward(
    owner: Arc<ConfigurationOwner>,
    projections: ProjectionOwner,
    mut revision: u32,
    mut changes: tokio::sync::broadcast::Receiver<ConfigurationProjection>,
    mut shutdown: watch::Receiver<bool>,
) -> Result<(), AdminError> {
    loop {
        if *shutdown.borrow() {
            return Ok(());
        }
        let snapshot = tokio::select! {
            biased;
            _ = shutdown.changed() => return Ok(()),
            change = changes.recv() => match change {
                Ok(snapshot) => snapshot,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    let (snapshot, receiver) = owner.observe();
                    changes = receiver;
                    snapshot
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return Err(AdminError::Unavailable),
            },
        };
        if snapshot.revision > revision {
            publish(&projections, &snapshot)?;
            revision = snapshot.revision;
        }
    }
}

fn publish(
    projections: &ProjectionOwner,
    snapshot: &ConfigurationProjection,
) -> Result<(), AdminError> {
    projections.publish(
        APPLICATION,
        None,
        object(json!({"applications": snapshot.applications})),
    )?;
    Ok(())
}

struct ProductOwner {
    #[cfg(windows)]
    lifecycle: Mutex<Option<super::LifecycleDispatcher>>,
    configuration: Arc<ConfigurationOwner>,
    settings: Arc<SettingsSessionOwner>,
    show: Box<dyn Fn() -> BoxFuture<'static, bool> + Send + Sync>,
    application: Mutex<Weak<DesktopApplication>>,
    retiring: AtomicBool,
}

impl AdminOwner for ProductOwner {
    fn capabilities(&self) -> Vec<String> {
        let capabilities = [
            "show",
            "history",
            "settings_read",
            "settings_update",
            "credential_status",
            "credential_replace",
            "credential_remove",
            "settings_choices",
            "lease_read",
            "lease_acquire",
            "lease_renew",
            "lease_release",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
        #[cfg(windows)]
        let capabilities = capabilities
            .into_iter()
            .chain(["hide", "quit", "lifecycle_status"].map(str::to_owned))
            .collect();
        capabilities
    }

    fn runtime(&self) -> (Option<String>, bool) {
        self.application
            .lock()
            .upgrade()
            .and_then(|application| application.wiring())
            .map_or((None, false), |wiring| {
                (Some(wiring.runtime_instance_id.clone()), true)
            })
    }

    fn admit_subscription_identity(
        &self,
        identity: &Identity,
        admission: Uuid,
    ) -> Result<(), AdminError> {
        self.settings
            .attach(identity, admission)
            .map_err(lease_error)
    }

    fn retire_subscription_identity(&self, identity: &Identity, admission: Uuid) {
        self.settings.detach(identity, admission);
    }

    fn handle_lease(
        &self,
        identity: Identity,
        admission: Uuid,
        request: Request,
    ) -> BoxFuture<'_, Result<DomainReply, AdminError>> {
        Box::pin(async move {
            let scope = SessionScope::Remote {
                identity,
                admission,
            };
            let lease_id = || {
                Uuid::parse_str(string(request.value(), "lease_id")?)
                    .map_err(|_| AdminError::InvalidFrame)
            };
            let lease = match request.operation() {
                "settings_choices" => {
                    let category = serde_json::from_value(request.value()["category"].clone())
                        .map_err(|_| AdminError::InvalidFrame)?;
                    let choices = self
                        .settings
                        .choices(&scope, category)
                        .map_err(lease_error)?;
                    return Ok(reply("settings_choices_reply", json!(choices)));
                }
                "lease_read" => {
                    let id = if request.value()["lease_id"].is_null() {
                        None
                    } else {
                        Some(lease_id()?)
                    };
                    let status = self
                        .settings
                        .lease_status(&scope, id)
                        .map_err(lease_error)?;
                    return Ok(reply("lease_status_reply", json!(status)));
                }
                "lease_acquire" => {
                    let parameters = serde_json::from_value(json!({
                        "kind": request.value()["kind"],
                        "parameters": request.value()["parameters"],
                    }))
                    .map_err(|_| AdminError::InvalidFrame)?;
                    let acquire_request_id =
                        string(request.value(), "acquire_request_id")?.to_owned();
                    self.settings
                        .acquire_for_session(scope, parameters, acquire_request_id)
                        .await
                }
                "lease_renew" => self.settings.renew(&scope, lease_id()?),
                "lease_release" => {
                    self.settings
                        .release(&scope, lease_id()?)
                        .map_err(lease_error)?;
                    return Ok(reply(
                        "lease_release_ack",
                        json!({"lease_id":request.value()["lease_id"]}),
                    ));
                }
                _ => return Err(AdminError::Rejected("unsupported".into())),
            }
            .map_err(lease_error)?;
            Ok(reply("lease_reply", json!(lease)))
        })
    }

    fn handle(&self, request: Request) -> BoxFuture<'_, Result<DomainReply, AdminError>> {
        Box::pin(async move {
            #[cfg(windows)]
            if matches!(request.operation(), "hide" | "quit" | "lifecycle_status") {
                use super::LifecycleControl;
                let operation = request.operation();
                if operation == "hide" && self.retiring.load(Ordering::Acquire) {
                    return Err(AdminError::Rejected("shutting_down".into()));
                }
                let dispatch = self.lifecycle.lock().clone();
                if operation == "quit" {
                    let dispatch = dispatch.ok_or(AdminError::Unavailable)?;
                    // An initializing GUI without an exit dispatcher cannot admit Quit.
                    dispatch(LifecycleControl::Status).await?;
                    // Fence now, but let the transport attempt its acknowledgement
                    // before the existing GUI exit continuation closes the endpoint.
                    self.fence();
                    return Ok(reply("ack", json!({"operation":"quit"})).after_delivery(
                        move || {
                            tokio::spawn(async move {
                                if let Err(error) = dispatch(LifecycleControl::Quit).await {
                                    log::error!("Integration Quit dispatch unavailable: {error}");
                                }
                            });
                        },
                    ));
                }
                let state = match dispatch {
                    Some(dispatch) => {
                        dispatch(match operation {
                            "hide" => LifecycleControl::Hide,
                            _ => LifecycleControl::Status,
                        })
                        .await?
                    }
                    None if operation == "lifecycle_status" => json!({
                        "presentation_state":"initializing", "retirement_state":"not_requested"
                    }),
                    None => return Err(AdminError::Unavailable),
                };
                if operation == "lifecycle_status" {
                    let application = self.application.lock().upgrade();
                    let (runtime, phase) = application
                        .as_ref()
                        .map_or((None, "not_started"), |app| app.lifecycle_snapshot());
                    return Ok(reply(
                        "lifecycle_status_reply",
                        json!({
                            "process_id": std::process::id(), "runtime_instance_id":runtime,
                            "runtime_state":phase, "presentation_state":state["presentation_state"],
                            "retirement_state":state["retirement_state"]
                        }),
                    ));
                }
                return Ok(reply("ack", json!({"operation":operation})));
            }
            if self.retiring.load(Ordering::Acquire) {
                return Err(AdminError::Rejected("shutting_down".into()));
            }
            match request.operation() {
                "show" if (self.show)().await => Ok(reply("ack", json!({"operation": "show"}))),
                "show" => Err(AdminError::Unavailable),
                "history" => {
                    let application = self.application.lock().upgrade();
                    observation::history(application, &request).await
                }
                op => self.configuration_request(op, request.value()),
            }
        })
    }
}

impl ProductOwner {
    fn fence(&self) {
        let application = {
            let registered = self.application.lock();
            self.retiring.store(true, Ordering::Release);
            registered.upgrade()
        };
        self.settings.stop();
        if let Some(application) = application {
            let _ = application.quit();
        }
    }

    fn configuration_request(
        &self,
        operation: &str,
        request: &Value,
    ) -> Result<DomainReply, AdminError> {
        let owner = &self.configuration;
        match operation {
            "settings_read" => {
                let snapshot = owner.read(resource(request)?).map_err(rejected)?;
                let mut data = object(json!(snapshot.resource));
                data.insert("revision".into(), json!(snapshot.revision));
                data.insert("document".into(), json!(snapshot.document)["value"].clone());
                Ok(DomainReply::new("settings_reply", data))
            }
            "settings_update" => {
                let resource = resource(request)?;
                let document = serde_json::from_value(json!({
                    "kind": request["resource"],
                    "value": request["document"]
                }))
                .map_err(|_| AdminError::InvalidFrame)?;
                let commit = owner.update(ConfigurationUpdate {
                    resource,
                    document,
                    expected_revision: string(request, "expected_revision")?.into(),
                });
                Ok(reply(
                    "mutation_reply",
                    json!({"results": [commit_summary(commit)]}),
                ))
            }
            "credential_status" | "credential_replace" | "credential_remove" => {
                let key = string(request, "key")?;
                if operation != "credential_status" {
                    let value = if operation == "credential_replace" {
                        Some(string(request, "value")?)
                    } else {
                        None
                    };
                    let result =
                        owner.credential(key, string(request, "expected_revision")?.into(), value);
                    if let Some(error) = result.error {
                        return Err(rejected(error));
                    }
                    let revision = result.revision.ok_or(AdminError::Unavailable)?;
                    return Ok(reply(
                        "credential_reply",
                        json!({
                            "revision": revision,
                            "status": {"key":key, "configured":value.is_some(), "available":true}
                        }),
                    ));
                }
                let status = owner.credential_status(key).map_err(rejected)?;
                Ok(reply(
                    "credential_reply",
                    json!({
                        "revision": status.revision,
                        "status": { "key": status.key, "configured": status.configured, "available": status.available }
                    }),
                ))
            }
            _ => Err(AdminError::Rejected("unsupported".into())),
        }
    }
}

fn resource(request: &Value) -> Result<ConfigurationResource, AdminError> {
    match string(request, "resource")? {
        "runtime_settings" => Ok(ConfigurationResource::RuntimeSettings),
        "runtime_environment" => Ok(ConfigurationResource::RuntimeEnvironment),
        "aircraft_bindings" => Ok(ConfigurationResource::AircraftBindings {
            resource_key: string(request, "resource_key")?.into(),
        }),
        _ => Err(AdminError::InvalidFrame),
    }
}

fn string<'a>(request: &'a Value, name: &str) -> Result<&'a str, AdminError> {
    request[name].as_str().ok_or(AdminError::InvalidFrame)
}

fn error_code(error: &ConfigurationError) -> &str {
    match error.code.as_str() {
        "invalid_request" | "stale_revision" | "busy" | "unavailable" | "persistence_failed"
        | "apply_failed" => &error.code,
        _ => "unavailable",
    }
}

fn lease_error(code: SettingsSessionCode) -> AdminError {
    AdminError::Rejected(
        match code {
            SettingsSessionCode::Unsupported => "unsupported",
            SettingsSessionCode::Unavailable => "unavailable",
            SettingsSessionCode::Busy => "busy",
            SettingsSessionCode::CleanupUnconfirmed => "cleanup_unconfirmed",
            SettingsSessionCode::InvalidRequest => "invalid_request",
            SettingsSessionCode::StaleRevision => "stale_revision",
        }
        .into(),
    )
}

fn rejected(error: ConfigurationError) -> AdminError {
    AdminError::Rejected(error_code(&error).into())
}

fn commit_summary(commit: ConfigurationCommit) -> Value {
    let mut data = object(json!(commit.resource));
    data.extend(object(json!({
        "status": commit.status,
        "revision": commit.revision,
        "application": commit.application,
        "error": commit.error.as_ref().map(error_code),
    })));
    Value::Object(data)
}

fn reply(kind: &str, payload: Value) -> DomainReply {
    DomainReply::new(kind, object(payload))
}

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(object) => object,
        _ => unreachable!("administration payloads are objects"),
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

    #[test]
    fn endpoint_acquisition_reconciles_only_its_proven_directory_effects() {
        let (_fixture, paths) = super::super::tests::fixture();
        let (configuration, _) = ConfigurationOwner::open_integration(&paths).unwrap();
        let owner = ProductOwner {
            configuration,
            settings: Arc::new(SettingsSessionOwner::default()),
            show: Box::new(|| Box::pin(async { false })),
            application: Mutex::new(Weak::new()),
            retiring: AtomicBool::new(false),
        };
        let endpoint = paths.integration_admin_endpoint();
        let child = endpoint.parent().unwrap();
        assert!(!paths.runtime.exists());

        let mut acquisition = EndpointAcquisition::new(&owner, &endpoint).unwrap();
        acquisition.create_directory(&paths.runtime).unwrap();
        acquisition.reconcile().unwrap();
        assert!(!paths.runtime.exists());

        let mut acquisition = EndpointAcquisition::new(&owner, &endpoint).unwrap();
        acquisition.create_directory(&paths.runtime).unwrap();
        acquisition.create_directory(child).unwrap();
        acquisition.reconcile().unwrap();
        assert!(!paths.runtime.exists());

        fs::DirBuilder::new()
            .mode(0o700)
            .create(&paths.runtime)
            .unwrap();
        let mut acquisition = EndpointAcquisition::new(&owner, &endpoint).unwrap();
        acquisition.create_directory(&paths.runtime).unwrap();
        acquisition.create_directory(child).unwrap();
        let displaced = paths.runtime.join("displaced");
        fs::rename(child, &displaced).unwrap();
        fs::DirBuilder::new().mode(0o700).create(child).unwrap();
        assert!(matches!(
            acquisition.reconcile(),
            Err(AdminError::CleanupUnconfirmed)
        ));
        assert!(child.is_dir());
        assert!(displaced.is_dir());

        let mut acquisition = EndpointAcquisition::new(&owner, &endpoint).unwrap();
        acquisition.create_directory(&paths.runtime).unwrap();
        let moved_runtime = paths.root.join("displaced-runtime");
        fs::rename(&paths.runtime, &moved_runtime).unwrap();
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&paths.runtime)
            .unwrap();
        assert!(matches!(
            acquisition.create_directory(child),
            Err(AdminError::CleanupUnconfirmed)
        ));
        assert!(!child.exists());
        assert!(moved_runtime.join("integration-admin").is_dir());

        fs::set_permissions(&paths.runtime, fs::Permissions::from_mode(0o777)).unwrap();
        let mut acquisition = EndpointAcquisition::new(&owner, &endpoint).unwrap();
        assert!(matches!(
            acquisition.create_directory(&paths.runtime),
            Err(AdminError::Security)
        ));
        assert!(!child.exists());
    }
}
