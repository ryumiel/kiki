#[cfg(any(target_os = "macos", windows))]
use crate::{
    application::settings_session::{parse_id, SettingsLease, SettingsRead},
    configuration::{
        ConfigurationApplication, ConfigurationCommit, ConfigurationResource, CredentialStatus,
    },
};
use crate::{
    application::settings_session::{
        unavailable, SettingsAction, SettingsOutcome, SettingsSession, SettingsSessionCode,
        ViewGate,
    },
    configuration::ConfigurationError,
};
use kiki_core::paths::AppPaths;
use parking_lot::Mutex;
use uuid::Uuid;

#[cfg(any(target_os = "macos", windows))]
use kiki_api::integration_admin::{AdminClient, AdminError, Identity, ObservationStatus};
#[cfg(any(target_os = "macos", windows))]
use serde_json::{json, Value};

#[derive(Default)]
pub struct FrontendSettings {
    views: Mutex<Views>,
    #[cfg(any(target_os = "macos", windows))]
    retirement: std::sync::Arc<tokio::sync::watch::Sender<Retirement>>,
}

#[derive(Default)]
struct Views {
    gate: ViewGate<Attachment>,
    #[cfg(any(target_os = "macos", windows))]
    pending: Option<PendingConnection>,
    #[cfg(any(target_os = "macos", windows))]
    quitting: bool,
}

#[cfg(any(target_os = "macos", windows))]
struct PendingConnection {
    generation: u32,
    _cancel_on_drop: tokio::sync::oneshot::Sender<()>,
}

impl Views {
    #[cfg(any(target_os = "macos", windows))]
    fn cancel_pending(&mut self, generation: Option<u32>) {
        if self.pending.as_ref().is_some_and(|pending| {
            generation.is_none_or(|generation| pending.generation == generation)
        }) {
            self.pending = None;
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
#[derive(Clone, Copy, Default)]
struct Retirement {
    pending: usize,
    local_unconfirmed: bool,
    remote_unconfirmed: bool,
}

#[cfg(any(target_os = "macos", windows))]
struct Work(std::sync::Arc<tokio::sync::watch::Sender<Retirement>>);

#[cfg(any(target_os = "macos", windows))]
impl Work {
    fn new(state: &std::sync::Arc<tokio::sync::watch::Sender<Retirement>>) -> Self {
        state.send_modify(|status| status.pending += 1);
        Self(state.clone())
    }
}

#[cfg(any(target_os = "macos", windows))]
impl Drop for Work {
    fn drop(&mut self) {
        self.0.send_modify(|status| status.pending -= 1);
    }
}

struct Attachment {
    #[cfg(any(target_os = "macos", windows))]
    connection: Connection,
    #[cfg(any(target_os = "macos", windows))]
    identity: Identity,
}

#[cfg(any(target_os = "macos", windows))]
struct Closing {
    work: Work,
    receipt: Option<bool>,
}

#[cfg(any(target_os = "macos", windows))]
impl Closing {
    fn record(mut self, receipt: Option<bool>) {
        self.receipt = receipt;
    }
}

#[cfg(any(target_os = "macos", windows))]
impl Drop for Closing {
    fn drop(&mut self) {
        self.work.0.send_modify(|status| match self.receipt {
            Some(true) => {}
            Some(false) => status.remote_unconfirmed = true,
            None => status.local_unconfirmed = true,
        });
    }
}

#[cfg(any(target_os = "macos", windows))]
struct Connection {
    client: AdminClient,
    executor: tokio::runtime::Handle,
    retirement: std::sync::Arc<tokio::sync::watch::Sender<Retirement>>,
}

#[cfg(any(target_os = "macos", windows))]
impl Drop for Connection {
    fn drop(&mut self) {
        let closing = Closing {
            work: Work::new(&self.retirement),
            receipt: None,
        };
        let result = self.client.begin_retirement();
        self.executor.spawn(async move {
            closing.record(result.await);
        });
    }
}

impl FrontendSettings {
    pub async fn open_frontend_settings(
        &self,
        paths: &AppPaths,
        selected: Option<Uuid>,
        generation: u32,
    ) -> Result<SettingsSession, SettingsSessionCode> {
        #[cfg(any(target_os = "macos", windows))]
        {
            self.open_with(
                generation,
                super::administration::connect_settings(paths, selected),
            )
            .await
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = (paths, selected, generation);
            Err(SettingsSessionCode::Unsupported)
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    async fn open_with(
        &self,
        generation: u32,
        connect: impl std::future::Future<Output = Result<AdminClient, AdminError>>,
    ) -> Result<SettingsSession, SettingsSessionCode> {
        let (cancel_on_drop, cancelled) = tokio::sync::oneshot::channel();
        let (id, _work) = {
            let mut views = self.views.lock();
            if views.quitting {
                return Err(SettingsSessionCode::Unavailable);
            }
            let (id, previous) = views
                .gate
                .open(generation)
                .ok_or(SettingsSessionCode::Unavailable)?;
            views.pending = Some(PendingConnection {
                generation,
                _cancel_on_drop: cancel_on_drop,
            });
            drop(previous);
            (id, Work::new(&self.retirement))
        };
        let attachment = tokio::select! {
            biased;
            _ = cancelled => Err(SettingsSessionCode::Unavailable),
            result = async {
                let client = connect.await.map_err(|_| SettingsSessionCode::Unavailable)?;
                let connection = Connection {
                    client,
                    executor: tokio::runtime::Handle::current(),
                    retirement: self.retirement.clone(),
                };
                let identity = connection.client.ready_identity().await
                    .map_err(|_| SettingsSessionCode::Unavailable)?;
                Ok(Attachment { connection, identity })
            } => result,
        };
        let mut views = self.views.lock();
        views.cancel_pending(Some(generation));
        views
            .gate
            .publish(id, attachment?)
            .map_err(|_| SettingsSessionCode::Unavailable)?;
        Ok(crate::application::settings_session::production_session(id))
    }

    pub fn retire_settings_view(&self, generation: Option<u32>) {
        let mut views = self.views.lock();
        #[cfg(any(target_os = "macos", windows))]
        views.cancel_pending(generation);
        let _ = match generation {
            Some(generation) => views.gate.retire(generation),
            None => views.gate.hide(),
        };
    }

    pub fn close_settings_session(&self, id: Uuid) {
        let mut views = self.views.lock();
        let _ = views.gate.close(id);
    }

    #[cfg(any(target_os = "macos", windows))]
    pub fn fence_quit(&self) {
        let mut views = self.views.lock();
        views.quitting = true;
        views.cancel_pending(None);
        drop(views.gate.hide());
    }

    /// Wait for local ownership only. Remote uncertainty remains an independent
    /// diagnostic, and transport completion never proves server lease cleanup.
    #[cfg(any(target_os = "macos", windows))]
    pub async fn wait_for_local_retirement(&self) -> bool {
        let mut retirement = self.retirement.subscribe();
        let request_timeout = std::time::Duration::from_millis(
            kiki_api::integration_admin::Limits::default().request_timeout_ms,
        );
        // The coordinator can finish an in-flight write and then attempt
        // unsubscribe. Leave time after both windows to join its reader.
        let deadline = request_timeout
            .saturating_mul(2)
            .saturating_add(std::time::Duration::from_secs(1));
        let result =
            tokio::time::timeout(deadline, retirement.wait_for(|status| status.pending == 0)).await;
        match result {
            Ok(Ok(status)) => {
                if status.remote_unconfirmed {
                    log::warn!(
                        "Frontend Settings closed locally with remote unsubscribe unconfirmed"
                    );
                }
                !status.local_unconfirmed
            }
            _ => false,
        }
    }

    pub async fn request(
        &self,
        session: Uuid,
        action: SettingsAction,
    ) -> Result<SettingsOutcome, ConfigurationError> {
        #[cfg(any(target_os = "macos", windows))]
        {
            let (client, identity) = self
                .views
                .lock()
                .gate
                .get(session)
                .map(|attachment| {
                    (
                        attachment.connection.client.clone(),
                        attachment.identity.clone(),
                    )
                })
                .ok_or_else(unavailable)?;
            let result = request(&client, &identity, action).await;
            if self.views.lock().gate.get(session).is_none() {
                return Err(unavailable());
            }
            result
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = (session, action);
            Err(unavailable())
        }
    }

    pub async fn wait_for_disconnect(&self, session: Uuid) {
        #[cfg(any(target_os = "macos", windows))]
        {
            let observation = self
                .views
                .lock()
                .gate
                .get(session)
                .map(|attachment| attachment.connection.client.observation());
            if let Some(mut observation) = observation {
                let _ = observation
                    .wait_for(|state| state.status == ObservationStatus::Unavailable)
                    .await;
                self.close_settings_session(session);
            }
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = session;
    }
}

#[cfg(any(target_os = "macos", windows))]
fn error(error: AdminError) -> ConfigurationError {
    let code = match &error {
        AdminError::OutcomeUnknown => "outcome_unknown",
        AdminError::Rejected(code)
            if matches!(
                code.as_str(),
                "unsupported"
                    | "busy"
                    | "cleanup_unconfirmed"
                    | "stale_revision"
                    | "invalid_request"
                    | "persistence_failed"
                    | "apply_failed"
                    | "shutting_down"
            ) =>
        {
            code
        }
        _ => "unavailable",
    };
    ConfigurationError { code: code.into() }
}

#[cfg(any(target_os = "macos", windows))]
async fn request(
    client: &AdminClient,
    identity: &Identity,
    action: SettingsAction,
) -> Result<SettingsOutcome, ConfigurationError> {
    use SettingsAction as Action;
    use SettingsOutcome as Outcome;
    let submit = |op, payload| async move { client.request(op, payload).await.map_err(error) };
    match action {
        Action::Read { resource } => {
            let reply = submit("settings_read", json!(resource)).await?;
            if read_resource(&reply)? != resource {
                return Err(unavailable());
            }
            let document = parse(json!({"kind":reply["resource"],"value":reply["document"]}))?;
            Ok(Outcome::Read(SettingsRead {
                resource,
                revision: parse(reply["revision"].clone())?,
                document,
                defaults: None,
            }))
        }
        Action::Update { update } => {
            let mut payload = json!(update.resource);
            payload["expected_revision"] = json!(update.expected_revision);
            payload["document"] = json!(update.document)["value"].clone();
            let reply = submit("settings_update", payload).await?;
            let result = &reply["results"][0];
            let resource = read_resource(result)?;
            if resource != update.resource
                || reply["results"].as_array().is_none_or(|r| r.len() != 1)
            {
                return Err(unavailable());
            }
            Ok(Outcome::Commit(ConfigurationCommit {
                resource,
                status: parse(result["status"].clone())?,
                revision: parse(result["revision"].clone())?,
                application: parse(result["application"].clone())?,
                error: result["error"]
                    .as_str()
                    .map(|code| ConfigurationError { code: code.into() }),
                fields: Vec::new(),
            }))
        }
        Action::ApplicationState { resource, revision } => {
            let mut observation = client.observation();
            let matching = |state: &kiki_api::integration_admin::Observation| -> Result<Vec<ConfigurationCommit>, ConfigurationError> {
                if state.status != ObservationStatus::Current {
                    return Err(unavailable());
                }
                let projection = state.projections.get("configuration_application")
                    .filter(|projection| &projection.identity == identity).ok_or_else(unavailable)?;
                let commits: Vec<ConfigurationCommit> = parse(projection.state["applications"].clone())?;
                Ok(commits.into_iter().filter(|commit| {
                    resource.as_ref().is_none_or(|resource| &commit.resource == resource)
                        && revision.as_ref().is_none_or(|revision| commit.revision.as_ref() == Some(revision))
                }).collect())
            };
            let update = async {
                loop {
                    let result = matching(&observation.borrow_and_update());
                    if result
                        .as_ref()
                        .is_ok_and(|commits| revision.is_none() || !commits.is_empty())
                    {
                        return result;
                    }
                    if observation.borrow().status == ObservationStatus::Unavailable {
                        return Err(unavailable());
                    }
                    observation.changed().await.map_err(|_| unavailable())?;
                }
            };
            let commits =
                match tokio::time::timeout(std::time::Duration::from_secs(2), update).await {
                    Ok(result) => result?,
                    Err(_) => matching(&observation.borrow())?,
                };
            Ok(Outcome::ApplicationState(commits))
        }
        Action::CredentialStatus { key } => {
            let reply = submit("credential_status", json!({"key":key})).await?;
            Ok(Outcome::CredentialStatus(credential(&key, reply)?))
        }
        Action::ReplaceCredential {
            key,
            expected_revision,
            value,
        } => {
            let result = client
                .request(
                    "credential_replace",
                    json!({
                        "key":key, "expected_revision":expected_revision, "value":value,
                    }),
                )
                .await;
            Ok(Outcome::Commit(credential_mutation_result(&key, result)?))
        }
        Action::RemoveCredential {
            key,
            expected_revision,
        } => {
            let result = client
                .request(
                    "credential_remove",
                    json!({
                        "key":key, "expected_revision":expected_revision,
                    }),
                )
                .await;
            Ok(Outcome::Commit(credential_mutation_result(&key, result)?))
        }
        Action::Acquire {
            parameters,
            acquire_request_id,
        } => {
            let mut payload = json!(parameters);
            payload["subscription_id"] = json!(identity.subscription_id);
            payload["acquire_request_id"] = json!(acquire_request_id);
            let reply = submit("lease_acquire", payload).await?;
            let unknown_outcome = || error(AdminError::OutcomeUnknown);
            if reply["acquire_request_id"] != acquire_request_id {
                return Err(unknown_outcome());
            }
            let lease = read_lease(reply).map_err(|_| unknown_outcome())?;
            Ok(Outcome::Lease(lease))
        }
        Action::Choices { category } => {
            let reply = submit(
                "settings_choices",
                json!({"category":category,"subscription_id":identity.subscription_id}),
            )
            .await?;
            Ok(Outcome::Choices(read_choices(reply, category)?))
        }
        Action::LeaseRead { lease_id } => {
            if let Some(lease_id) = &lease_id {
                parse_id(lease_id)?;
            }
            let reply = submit(
                "lease_read",
                json!({"lease_id":lease_id,"subscription_id":identity.subscription_id}),
            )
            .await?;
            let snapshot = parse(json!({"revision":reply["revision"], "leases":reply["leases"]}))?;
            Ok(Outcome::LeaseStatus(snapshot))
        }
        Action::Renew { lease_id } => {
            parse_id(&lease_id)?;
            let reply = submit(
                "lease_renew",
                json!({"lease_id":lease_id,"subscription_id":identity.subscription_id}),
            )
            .await?;
            Ok(Outcome::Lease(read_lease(reply)?))
        }
        Action::Release { lease_id } => {
            parse_id(&lease_id)?;
            let reply = submit(
                "lease_release",
                json!({"lease_id":lease_id,"subscription_id":identity.subscription_id}),
            )
            .await?;
            if reply["lease_id"] != lease_id {
                return Err(unavailable());
            }
            Ok(Outcome::Released)
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
fn parse<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, ConfigurationError> {
    serde_json::from_value(value).map_err(|_| unavailable())
}

#[cfg(any(target_os = "macos", windows))]
fn read_resource(value: &Value) -> Result<ConfigurationResource, ConfigurationError> {
    let mut resource = json!({"resource":value["resource"]});
    if let Some(key) = value.get("resource_key") {
        resource["resource_key"] = key.clone();
    }
    parse(resource)
}

#[cfg(any(target_os = "macos", windows))]
fn credential(key: &str, value: Value) -> Result<CredentialStatus, ConfigurationError> {
    let mut status = value["status"].clone();
    if status["key"] != key {
        return Err(unavailable());
    }
    status["revision"] = value["revision"].clone();
    parse(status)
}

#[cfg(any(target_os = "macos", windows))]
fn credential_mutation_result(
    key: &str,
    reply: Result<Value, AdminError>,
) -> Result<ConfigurationCommit, ConfigurationError> {
    match reply {
        Ok(value) => credential_commit(key, value),
        Err(rejected @ AdminError::Rejected(_)) => Ok(ConfigurationCommit {
            resource: ConfigurationResource::RuntimeEnvironment,
            status: "rejected".into(),
            revision: None,
            application: ConfigurationApplication::NotApplicable,
            error: Some(error(rejected)),
            fields: Vec::new(),
        }),
        Err(other) => Err(error(other)),
    }
}

#[cfg(any(target_os = "macos", windows))]
fn credential_commit(key: &str, value: Value) -> Result<ConfigurationCommit, ConfigurationError> {
    let status = credential(key, value)?;
    Ok(ConfigurationCommit {
        resource: ConfigurationResource::RuntimeEnvironment,
        status: "committed".into(),
        revision: Some(status.revision),
        application: ConfigurationApplication::RestartRequired,
        error: None,
        fields: Vec::new(),
    })
}

#[cfg(any(target_os = "macos", windows))]
fn read_choices(
    reply: Value,
    category: crate::application::settings_session::SettingsChoiceCategory,
) -> Result<crate::application::settings_session::SettingsChoices, ConfigurationError> {
    if reply["category"] != json!(category) {
        return Err(unavailable());
    }
    parse(json!({
        "category":reply["category"],
        "generation":reply["generation"],
        "supported_kinds":reply["supported_kinds"],
        "admission_health":reply["admission_health"],
        "entries":reply["entries"],
    }))
}

#[cfg(all(test, windows))]
mod choice_tests {
    use super::*;
    use crate::application::settings_session::{SavedSelection, SettingsChoiceCategory};

    #[test]
    fn frontend_preserves_wire_mapping_and_rejects_wrong_category() {
        let reply = json!({"category":"audio_input", "generation":"g", "supported_kinds":[],
            "admission_health":"available", "entries":[{"id":"input-0", "label":"Headset", "is_default":false,
            "availability":"unavailable", "saved_selection":{"status":"name", "name":"Native headset"}}]});
        let choices = read_choices(reply.clone(), SettingsChoiceCategory::AudioInput).unwrap();
        assert_eq!(
            choices.entries[0].saved_selection,
            Some(SavedSelection::Name {
                name: "Native headset".into()
            })
        );
        assert!(read_choices(reply, SettingsChoiceCategory::AudioOutput).is_err());
    }
}

#[cfg(any(target_os = "macos", windows))]
fn read_lease(value: Value) -> Result<SettingsLease, ConfigurationError> {
    parse(json!({
        "lease_id":value["lease_id"],
        "acquire_request_id":value["acquire_request_id"],
        "admission":value["admission"],
        "kind":value["kind"],
        "remaining_ms":value["remaining_ms"],
        "maximum_remaining_ms":value["maximum_remaining_ms"]
    }))
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn hiding_a_pending_view_cancels_its_connection_without_retiring_the_successor() {
        let settings = std::sync::Arc::new(FrontendSettings::default());
        let open = |generation| {
            let settings = settings.clone();
            let (started, waiting) = tokio::sync::oneshot::channel();
            let task = tokio::spawn(async move {
                settings
                    .open_with(generation, async {
                        started.send(()).unwrap();
                        std::future::pending().await
                    })
                    .await
            });
            (task, waiting)
        };
        let (first, waiting) = open(1);
        waiting.await.unwrap();
        settings.retire_settings_view(None);
        let (mut successor, waiting) = open(2);
        waiting.await.unwrap();
        settings.retire_settings_view(Some(1));

        let deadline = std::time::Duration::from_secs(1);
        assert!(matches!(
            tokio::time::timeout(deadline, first).await,
            Ok(Ok(Err(SettingsSessionCode::Unavailable)))
        ));
        assert!(tokio::time::timeout(deadline, &mut successor)
            .await
            .is_err());
        settings.retire_settings_view(Some(2));
        assert!(matches!(
            tokio::time::timeout(deadline, successor).await,
            Ok(Ok(Err(SettingsSessionCode::Unavailable)))
        ));
        assert_eq!(settings.retirement.borrow().pending, 0);
    }

    #[tokio::test]
    async fn quit_fences_pending_connection_and_refuses_later_opens() {
        let settings = std::sync::Arc::new(FrontendSettings::default());
        let (started, waiting) = tokio::sync::oneshot::channel();
        let pending = tokio::spawn({
            let settings = settings.clone();
            async move {
                settings
                    .open_with(1, async {
                        started.send(()).unwrap();
                        std::future::pending().await
                    })
                    .await
            }
        });
        waiting.await.unwrap();
        settings.fence_quit();
        assert!(settings.wait_for_local_retirement().await);
        assert!(matches!(
            pending.await.unwrap(),
            Err(SettingsSessionCode::Unavailable)
        ));
        assert!(matches!(
            settings
                .open_with(2, async { panic!("Quit must fence connection before I/O") })
                .await,
            Err(SettingsSessionCode::Unavailable)
        ));
    }

    #[tokio::test]
    async fn quit_requires_a_local_receipt_but_not_a_remote_acknowledgement() {
        let settings = FrontendSettings::default();
        settings.fence_quit();
        Closing {
            work: Work::new(&settings.retirement),
            receipt: None,
        }
        .record(Some(false));
        assert!(settings.wait_for_local_retirement().await);
        assert!(settings.retirement.borrow().remote_unconfirmed);

        drop(Closing {
            work: Work::new(&settings.retirement),
            receipt: None,
        });
        assert!(!settings.wait_for_local_retirement().await);
    }

    #[tokio::test]
    async fn quit_confirms_local_retirement_when_the_peer_never_acknowledges() {
        use kiki_api::integration_admin::{Credential, Endpoint};
        use std::os::unix::fs::PermissionsExt;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::UnixListener;

        let (_directory, paths) = super::super::tests::fixture();
        std::fs::set_permissions(&paths.root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let endpoint = Endpoint::new(&paths.root).unwrap();
        let listener = UnixListener::bind(endpoint.path()).unwrap();
        std::fs::set_permissions(endpoint.path(), std::fs::Permissions::from_mode(0o600)).unwrap();
        let peer = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (reader, mut writer) = stream.into_split();
            let mut lines = BufReader::new(reader).lines();
            let hello: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            let response = json!({
                "type": "hello_reply", "request_id": hello["request_id"],
                "protocol": "integration-admin", "version": 4, "target_id": "target",
                "instance_id": "instance", "connection_id": "connection",
                "retirement_event": null,
                "runtime_instance_id": null, "runtime_ready": false,
                "capabilities": ["subscribe", "unsubscribe"]
            });
            writer
                .write_all(format!("{response}\n").as_bytes())
                .await
                .unwrap();
            let subscribe: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(subscribe["type"], "subscribe");
            let ready = json!({
                "type": "subscription_ready", "request_id": subscribe["request_id"],
                "identity": {
                    "target_id": "target", "instance_id": "instance",
                    "connection_id": "connection", "subscription_id": subscribe["subscription_id"],
                }
            });
            writer
                .write_all(format!("{ready}\n").as_bytes())
                .await
                .unwrap();

            // Keep the writer alive but send nothing while the client waits for an ack.
            let mut unsubscribed = false;
            while let Some(line) = lines.next_line().await.unwrap() {
                let request: Value = serde_json::from_str(&line).unwrap();
                unsubscribed |= request["type"] == "unsubscribe";
            }
            assert!(unsubscribed);
            drop(writer);
        });
        let settings = FrontendSettings::default();
        let credential = Credential::from_native("test-fixture".into()).unwrap();
        settings
            .open_with(
                1,
                AdminClient::connect(&endpoint, "target", &credential, vec![]),
            )
            .await
            .unwrap();

        tokio::time::pause();
        settings.fence_quit();
        assert!(settings.wait_for_local_retirement().await);
        assert!(settings.retirement.borrow().remote_unconfirmed);
        peer.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn bounded_quit_wait_can_be_retried_after_local_work_finishes() {
        let settings = FrontendSettings::default();
        let work = Work::new(&settings.retirement);
        settings.fence_quit();
        assert!(!settings.wait_for_local_retirement().await);
        drop(work);
        assert!(settings.wait_for_local_retirement().await);
    }
}
