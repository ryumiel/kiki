use super::identity::{self, IdentityAdmission};
use crate::{
    application::DesktopApplication,
    configuration::{
        ConfigurationCommit, ConfigurationError, ConfigurationOwner, ConfigurationProjection,
        ConfigurationResource, ConfigurationUpdate,
    },
};
use futures_util::future::BoxFuture;
use kiki_api::integration_admin::{
    AdminClient, AdminError, AdminOwner, AdminServer, DomainReply, Endpoint, Limits,
    ProjectionOwner, Request,
};
use kiki_core::paths::AppPaths;
use parking_lot::Mutex;
use serde_json::{json, Map, Value};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Weak,
    },
    time::Duration,
};
use tokio::{sync::watch, task::JoinHandle};

const APPLICATION: &str = "configuration_application";
const OPERATIONS: &str = "operations";

fn locator(paths: &AppPaths) -> Result<PathBuf, AdminError> {
    let endpoint = paths.integration_admin_endpoint();
    Endpoint::check_path_length(&endpoint)?;
    Ok(endpoint)
}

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

// Track directory creation separately from the transport's socket ownership.
struct EndpointAcquisition<'a> {
    owner: &'a ProductOwner,
    root: &'a Path,
    created: Vec<(&'a Path, fs::Metadata)>,
}

impl<'a> EndpointAcquisition<'a> {
    fn new(owner: &'a ProductOwner, endpoint: &'a Path) -> Result<Self, AdminError> {
        let root = endpoint.ancestors().nth(3).ok_or(AdminError::Security)?;
        let acquisition = Self {
            owner,
            root,
            created: Vec::new(),
        };
        acquisition.confirm()?;
        Ok(acquisition)
    }

    fn create_directory(&mut self, path: &'a Path) -> Result<(), AdminError> {
        self.confirm_created()?;
        match fs::DirBuilder::new().mode(0o700).create(path) {
            Ok(()) => {
                let metadata =
                    fs::symlink_metadata(path).map_err(|_| AdminError::CleanupUnconfirmed)?;
                let root =
                    fs::symlink_metadata(self.root).map_err(|_| AdminError::CleanupUnconfirmed)?;
                if !metadata.is_dir()
                    || metadata.uid() != root.uid()
                    || metadata.mode() & 0o077 != 0
                {
                    return Err(AdminError::CleanupUnconfirmed);
                }
                self.created.push((path, metadata));
                Ok(())
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                if fs::symlink_metadata(path)?.is_dir() {
                    Ok(())
                } else {
                    Err(AdminError::Security)
                }
            }
            Err(error) => Err(error.into()),
        }
    }

    fn confirm_directory(path: &Path, expected: &fs::Metadata) -> Result<(), AdminError> {
        let observed = fs::symlink_metadata(path).map_err(|_| AdminError::CleanupUnconfirmed)?;
        if !observed.is_dir()
            || observed.dev() != expected.dev()
            || observed.ino() != expected.ino()
            || observed.uid() != expected.uid()
            || observed.mode() & 0o077 != 0
        {
            return Err(AdminError::CleanupUnconfirmed);
        }
        Ok(())
    }

    fn confirm_created(&self) -> Result<(), AdminError> {
        self.confirm()?;
        for (path, metadata) in &self.created {
            Self::confirm_directory(path, metadata)?;
        }
        Ok(())
    }

    fn reconcile(&self) -> Result<(), AdminError> {
        for (path, metadata) in self.created.iter().rev() {
            self.confirm()?;
            Self::confirm_directory(path, metadata)?;
            fs::remove_dir(path).map_err(|_| AdminError::CleanupUnconfirmed)?;
        }
        self.confirm()
    }

    fn confirm(&self) -> Result<(), AdminError> {
        self.owner
            .configuration
            .verify_integration_custody(self.root)
            .map_err(|_| AdminError::CleanupUnconfirmed)
    }
}

pub(super) struct Administration {
    owner: Arc<ProductOwner>,
    shutdown: watch::Sender<bool>,
    retirement: watch::Receiver<Option<bool>>,
    _worker: JoinHandle<()>,
}

impl Administration {
    pub(super) fn bind(
        paths: &AppPaths,
        configuration: Arc<ConfigurationOwner>,
        identity: IdentityAdmission,
        show: impl Fn() -> BoxFuture<'static, bool> + Send + Sync + 'static,
    ) -> Result<Self, AdminError> {
        let endpoint = locator(paths)?;
        let IdentityAdmission::Committed(identity) = identity else {
            return Err(AdminError::Security);
        };
        let owner = Arc::new(ProductOwner {
            configuration,
            show: Box::new(show),
            application: Mutex::new(Weak::new()),
            retiring: AtomicBool::new(false),
        });
        let (snapshot, changes) = owner.configuration.observe();
        let projections = ProjectionOwner::new();
        publish(&projections, &snapshot)?;
        projections.publish(
            OPERATIONS,
            None,
            object(json!({"operations": [], "availability": "retained"})),
        )?;

        let mut acquisition = EndpointAcquisition::new(&owner, &endpoint)?;
        let directory = endpoint.parent().ok_or(AdminError::Security)?;
        let runtime = directory.parent().ok_or(AdminError::Security)?;
        let bound = (|| {
            acquisition.create_directory(runtime)?;
            acquisition.create_directory(directory)?;
            acquisition.confirm_created()?;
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
        let bound = match bound {
            Ok(bound) => bound,
            Err(AdminError::CleanupUnconfirmed) => return Err(AdminError::CleanupUnconfirmed),
            Err(error) => {
                acquisition.reconcile()?;
                return Err(error);
            }
        };
        acquisition.confirm_created()?;
        log::info!("[administration] protected listener bound");
        let (shutdown, stop) = watch::channel(false);
        let (result, retirement) = watch::channel(None);
        let worker_owner = owner.clone();
        let (terminal, terminal_stop) = watch::channel(false);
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
                projections,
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
            let mut pair = std::pin::pin!(async { tokio::join!(server, forwarder) });
            let (served, forwarded) = tokio::select! {
                results = &mut pair => results,
                () = work => pair.await,
            };
            result.send_replace(Some(served.is_ok() && forwarded.is_ok()));
        });
        Ok(Self {
            owner,
            shutdown,
            retirement,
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
        Ok(application)
    }

    pub(super) fn allows_settings(&self) -> bool {
        !self.owner.retiring.load(Ordering::Acquire)
    }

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
    configuration: Arc<ConfigurationOwner>,
    show: Box<dyn Fn() -> BoxFuture<'static, bool> + Send + Sync>,
    application: Mutex<Weak<DesktopApplication>>,
    retiring: AtomicBool,
}

impl AdminOwner for ProductOwner {
    fn capabilities(&self) -> Vec<String> {
        [
            "show",
            "settings_read",
            "settings_update",
            "credential_status",
            "credential_replace",
            "credential_remove",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect()
    }

    fn runtime(&self) -> (Option<String>, bool) {
        self.application
            .lock()
            .upgrade()
            .and_then(|application| application.wiring())
            .map_or((None, false), |wiring| {
                let instance = wiring
                    .world_model
                    .try_read()
                    .ok()
                    .map(|model| model.context.lifecycle.core_instance_id.clone());
                (instance, true)
            })
    }

    fn handle(&self, request: Request) -> BoxFuture<'_, Result<DomainReply, AdminError>> {
        Box::pin(async move {
            if self.retiring.load(Ordering::Acquire) {
                return Err(AdminError::Rejected("shutting_down".into()));
            }
            match request.operation() {
                "show" if (self.show)().await => Ok(reply("ack", json!({"operation": "show"}))),
                "show" => Err(AdminError::Unavailable),
                op => self.configuration_request(op, request.value()),
            }
        })
    }
}

impl ProductOwner {
    fn fence(&self) {
        let registered = self.application.lock();
        self.retiring.store(true, Ordering::Release);
        if let Some(application) = registered.upgrade() {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_acquisition_reconciles_only_its_proven_directory_effects() {
        let (_fixture, paths) = super::super::tests::fixture();
        let (configuration, _) = ConfigurationOwner::open_integration(&paths).unwrap();
        let owner = ProductOwner {
            configuration,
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
    }
}
