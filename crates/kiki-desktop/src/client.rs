//! Desktop projection of the bounded native Rio attachment.
#[cfg(any(windows, target_os = "macos"))]
#[path = "client_markdown_inspector.rs"]
mod markdown_inspector;
#[cfg(not(target_os = "ios"))]
use crate::bootstrap::ApplicationRole;
use crate::client_state::{Observation, SnapshotSource};
#[cfg(any(windows, target_os = "macos", target_os = "ios"))]
pub use crate::client_transport::client_activity_transport::{
    Invocation as ClientActivityInvocation, Module as ClientActivityModule,
    Operation as ClientActivityOperation,
};
#[cfg(any(windows, target_os = "macos", target_os = "ios"))]
pub use crate::client_transport::client_base_definition::{
    Definition as BaseDefinition, Identity as BaseDefinitionIdentity,
    Observation as BaseDefinitionObservation, Operation as BaseDefinitionOperation,
    StatusTool as BaseDefinitionStatusTool,
};
#[cfg(any(windows, target_os = "macos", target_os = "ios"))]
pub use crate::client_transport::client_private_task::{
    Dispatch as PrivateTaskDispatch, Operation as PrivateTaskOperation, Owner as PrivateTaskOwner,
    Status as PrivateTaskStatus, TaskReply as PrivateTaskReply,
};
#[cfg(any(windows, target_os = "macos", target_os = "ios"))]
use crate::client_transport::{ClientTransport, Command, Endpoint, OwnedEffectKind};
use crate::error::{DesktopCommandError, DesktopErrorCode};
#[cfg(any(windows, target_os = "macos", target_os = "ios"))]
use parking_lot::Mutex;
use serde::Deserialize;
#[cfg(any(windows, target_os = "macos", target_os = "ios"))]
use std::path::PathBuf;
use std::sync::Arc;
use tauri::State;

#[cfg(any(windows, target_os = "macos", target_os = "ios"))]
use kiki_desktop_contracts::client::NativeOwnedEffectKind;
#[cfg(any(windows, target_os = "macos", target_os = "ios", test))]
pub use kiki_desktop_contracts::client::NativeOwnedEffectReservation;
pub use kiki_desktop_contracts::client::{
    ClientSnapshot, ConfirmationOperation, ConversationMode, NativeOwnedEffectRequest,
    NativeStateEnvelope, NativeStateIdentity, NativeStateInvalidation, NativeStateSubscription,
};
#[cfg(any(windows, target_os = "macos", target_os = "ios", test))]
pub use kiki_desktop_contracts::client::{TranscriptEntry, TranscriptRole};

pub struct ClientState {
    inner: Arc<SnapshotSource>,
    observation: Observation,
    #[cfg(any(windows, target_os = "macos"))]
    markdown: markdown_inspector::Inspector,
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    targets: Mutex<std::collections::HashMap<Endpoint, String>>,
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    transport: Mutex<Option<Arc<ClientTransport>>>,
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    connection_change: Mutex<()>,
    #[cfg(any(windows, target_os = "macos"))]
    prompt_source: Option<crate::client_transport::PromptSource>,
}

#[cfg(any(windows, target_os = "macos"))]
pub(crate) struct SelectedAttachment {
    owner: Arc<ClientTransport>,
    epoch: String,
}

#[cfg(any(windows, target_os = "macos"))]
pub(crate) struct ManagedRecovery {
    pub(crate) endpoint: String,
    attachment: Option<SelectedAttachment>,
    detached_epoch: String,
}

#[cfg(any(windows, target_os = "macos"))]
impl SelectedAttachment {
    pub(crate) fn managed_instance(&self) -> Option<String> {
        self.owner.snapshot_source().managed_instance()
    }
}

#[cfg(any(windows, target_os = "macos", target_os = "ios"))]
pub(crate) fn requested_training_change(
    owner: crate::client_state::TrainingOwner,
    operation: &kiki_desktop_contracts::activity::Operation,
) -> Option<(ClientActivityOperation, &str)> {
    use kiki_desktop_contracts::activity::{Activity, Operation};
    match operation {
        Operation::Start {
            activity: Activity::FlightTraining,
            target: None,
            activity_revision,
        } if owner.ready => Some((
            ClientActivityOperation::TrainingStart {
                expected_revision: Some(activity_revision.clone()),
            },
            activity_revision,
        )),
        Operation::End {
            activity: Activity::FlightTraining,
            activity_revision,
        } if owner.active => Some((
            ClientActivityOperation::TrainingEnd {
                expected_revision: Some(activity_revision.clone()),
            },
            activity_revision,
        )),
        _ => None,
    }
}

impl ClientState {
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) async fn general_editor(
        &self,
    ) -> Option<kiki_desktop_contracts::general_settings::Editor> {
        let transport = self.transport.lock().clone()?;
        let (send, receive) = tokio::sync::oneshot::channel();
        transport.send(Command::GeneralEditor(send)).ok()?;
        let editor = receive.await.ok()??;
        self.transport
            .lock()
            .as_ref()
            .filter(|current| Arc::ptr_eq(current, &transport))
            .map(|_| editor)
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) async fn feedback(
        &self,
        connection: String,
        action: kiki_desktop_contracts::feedback::FeedbackDraft,
    ) -> Result<kiki_desktop_contracts::feedback::FeedbackReply, DesktopCommandError> {
        use kiki_desktop_contracts::feedback::{FeedbackDraft, FeedbackReply};
        let inspect = matches!(action, FeedbackDraft::Inspect);
        let Ok((transport, scope)) = self.private_task_attachment() else {
            let selected = self.transport.lock().clone();
            let source = selected.as_ref().map(|owner| owner.snapshot_source());
            let unsupported = source.as_ref().is_some_and(|s| s.feedback_unsupported());
            let snapshot = selected
                .as_ref()
                .map_or_else(|| self.snapshot(), |owner| owner.snapshot());
            let recovery = snapshot.recovery.to_lowercase();
            let revoked = recovery.contains("revoked")
                || recovery.contains("rejected this installation")
                || recovery.contains("fresh code");
            return Ok(FeedbackReply {
                result: if revoked {
                    "revoked"
                } else if unsupported || snapshot.authorized {
                    "unsupported"
                } else {
                    "offline"
                }
                .into(),
                ..Default::default()
            });
        };
        if !inspect && connection != scope.epoch {
            return Err(denied("The Rio connection changed"));
        }
        let (send, receive) = tokio::sync::oneshot::channel();
        let delivered = Arc::new(std::sync::atomic::AtomicBool::new(false));
        transport.send(Command::Feedback(
            scope.epoch.clone(),
            delivered.clone(),
            Box::new(action),
            send,
        ))?;
        let result = receive
            .await
            .map_err(|_| denied("Rio disconnected. Check status before submitting again."))?;
        // A saved original belongs to the attachment, independent of conversation.
        if !self.transport.lock().as_ref().is_some_and(|owner| {
            Arc::ptr_eq(owner, &transport)
                && owner
                    .snapshot_source()
                    .owns_authorized_attachment(&scope.epoch)
        }) {
            return Err(denied("The Rio connection changed"));
        }
        delivered.store(true, std::sync::atomic::Ordering::Release);
        result
    }

    /// Capture the protected attachment and conversation before starting private source work.
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    pub fn private_task_owner(&self) -> Result<PrivateTaskOwner, DesktopCommandError> {
        self.private_task_attachment().map(|(_, owner)| owner)
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) async fn markdown_inspector(
        &self,
        owner: &PrivateTaskOwner,
        action: kiki_desktop_contracts::markdown_inspector::MarkdownInspectorAction,
    ) -> Result<
        kiki_desktop_contracts::markdown_inspector::MarkdownInspectorView,
        DesktopCommandError,
    > {
        use kiki_desktop_contracts::markdown_inspector::MarkdownInspectorAction::*;
        self.require_private_task_owner(owner)?;
        let view = match action {
            Grant { source } => self.markdown.grant(self, owner, source).await,
            Refresh => self.markdown.refresh(self, owner).await,
            Summarize => self.markdown.summarize(self, owner).await,
            Inspect => self.markdown.inspect(self, owner).await,
            Revoke => self.markdown.revoke(self, owner).await,
        }?;
        self.require_private_task_owner(owner)?;
        Ok(view)
    }

    /// Submit, inspect or cancel a task on its original protected attachment.
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    pub async fn client_private_task(
        &self,
        owner: &PrivateTaskOwner,
        operation: PrivateTaskOperation,
    ) -> Result<PrivateTaskReply, DesktopCommandError> {
        let receive = self.begin_private_task(owner, operation)?;
        self.finish_private_task(owner, receive).await
    }

    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    fn begin_private_task(
        &self,
        owner: &PrivateTaskOwner,
        operation: PrivateTaskOperation,
    ) -> Result<
        tokio::sync::oneshot::Receiver<Result<PrivateTaskReply, DesktopCommandError>>,
        DesktopCommandError,
    > {
        let (transport, scope) = self.private_task_attachment()?;
        if owner != &scope {
            return Err(denied("The Rio task owner changed"));
        }
        let (send, receive) = tokio::sync::oneshot::channel();
        transport.send(Command::PrivateTask(
            scope.epoch,
            scope.conversation,
            operation,
            send,
        ))?;
        Ok(receive)
    }

    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    async fn finish_private_task(
        &self,
        owner: &PrivateTaskOwner,
        receive: tokio::sync::oneshot::Receiver<Result<PrivateTaskReply, DesktopCommandError>>,
    ) -> Result<PrivateTaskReply, DesktopCommandError> {
        let result = receive
            .await
            .map_err(|_| denied("The Rio task owner changed"))?;
        self.require_private_task_owner(owner)?;
        result
    }

    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    fn require_private_task_owner(
        &self,
        owner: &PrivateTaskOwner,
    ) -> Result<(), DesktopCommandError> {
        if owner != &self.private_task_owner()? {
            return Err(denied("The Rio task owner changed"));
        }
        Ok(())
    }

    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    fn private_task_attachment(
        &self,
    ) -> Result<(Arc<ClientTransport>, PrivateTaskOwner), DesktopCommandError> {
        let selected = self.transport.lock();
        let transport = selected
            .as_ref()
            .ok_or_else(|| denied("Connect to a shared Rio conversation"))?;
        let (epoch, conversation) = transport
            .snapshot_source()
            .authorized_conversation_scope()
            .ok_or_else(|| denied("Connect to a shared Rio conversation"))?;
        Ok((
            Arc::clone(transport),
            PrivateTaskOwner {
                epoch,
                conversation,
            },
        ))
    }

    /// Author a base definition on the current protected attachment.
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    pub async fn client_base_definition(
        &self,
        operation: BaseDefinitionOperation,
    ) -> Result<serde_json::Value, DesktopCommandError> {
        let (transport, epoch, conversation) = self.base_definition_attachment()?;
        let (send, receive) = tokio::sync::oneshot::channel();
        transport.send(Command::BaseDefinition(
            epoch,
            conversation,
            operation,
            send,
        ))?;
        receive
            .await
            .map_err(|_| denied("Rio did not confirm the base definition"))?
    }

    /// Drain source observations confirmed by the current attachment's admissions.
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    pub async fn take_base_definition_observations(
        &self,
    ) -> Result<Vec<BaseDefinitionObservation>, DesktopCommandError> {
        let (transport, epoch, conversation) = self.base_definition_attachment()?;
        let (send, receive) = tokio::sync::oneshot::channel();
        transport.send(Command::BaseObservations(epoch, conversation, send))?;
        receive
            .await
            .map_err(|_| denied("The Rio attachment changed"))?
    }

    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    fn base_definition_attachment(
        &self,
    ) -> Result<(Arc<ClientTransport>, String, String), DesktopCommandError> {
        let transport = self
            .transport
            .lock()
            .clone()
            .ok_or_else(|| denied("Connect to a shared Rio conversation"))?;
        let epoch = self.inner.attachment_epoch();
        let conversation = self
            .snapshot()
            .shared_conversation_id
            .ok_or_else(|| denied("Connect to a shared Rio conversation"))?;
        Ok((transport, epoch, conversation))
    }

    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    pub(crate) fn training_owner(&self) -> crate::client_state::TrainingOwner {
        self.inner.training_owner()
    }

    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    async fn change_owned_training(
        &self,
        epoch: String,
        conversation: String,
        operation: ClientActivityOperation,
        revision: &str,
    ) -> Result<kiki_desktop_contracts::activity::Snapshot, DesktopCommandError> {
        let snapshot = self.snapshot();
        if !self.inner.owns_authorized_attachment(&epoch)
            || snapshot.shared_conversation_id.as_deref() != Some(conversation.as_str())
            || !snapshot
                .shared_activity
                .as_ref()
                .is_some_and(|activity| activity.activity_revision.to_string() == revision)
        {
            return Err(denied("The displayed Rio activity changed"));
        }
        self.module_activity_for(epoch, conversation, operation)
            .await?;
        self.snapshot()
            .shared_activity
            .ok_or_else(|| denied("Rio did not confirm the Training activity"))
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn training_observer(
        address: std::net::SocketAddr,
        folder: PathBuf,
        inbox: crate::client_transport::VoiceInbox,
    ) -> Result<(Self, tokio::sync::watch::Receiver<u64>), DesktopCommandError> {
        let endpoint = Endpoint::TrainingObserver(address, folder);
        let state = Self::with_inventory(endpoint.label(), vec![], vec![]);
        state.inner.set_target(state.target_id(&endpoint));
        let (notice, losses) = tokio::sync::watch::channel(0);
        let transport = ClientTransport::spawn_training_observer(
            endpoint,
            Arc::clone(&state.inner),
            notice,
            inbox,
        )
        .map_err(|_| denied("Cannot start the Integration Training client"))?;
        *state.transport.lock() = Some(Arc::new(transport));
        Ok((state, losses))
    }

    /// Submit a module operation on the currently attached native client.
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    pub async fn client_module_activity(
        &self,
        operation: ClientActivityOperation,
    ) -> Result<serde_json::Value, DesktopCommandError> {
        let epoch = self.inner.attachment_epoch();
        let conversation = self
            .inner
            .lock()
            .shared_conversation_id
            .clone()
            .ok_or_else(|| denied("Connect to a shared Rio conversation"))?;
        self.module_activity_for(epoch, conversation, operation)
            .await
    }

    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    async fn module_activity_for(
        &self,
        epoch: String,
        conversation: String,
        operation: ClientActivityOperation,
    ) -> Result<serde_json::Value, DesktopCommandError> {
        let transport = self
            .transport
            .lock()
            .clone()
            .ok_or_else(|| denied("Connect to a shared Rio conversation"))?;
        let (send, receive) = tokio::sync::oneshot::channel();
        transport.send(Command::ClientActivity(
            epoch,
            conversation,
            operation,
            send,
        ))?;
        receive
            .await
            .map_err(|_| denied("Rio did not confirm the activity"))?
    }

    pub(crate) async fn retire_stale(&self, gate: &crate::client_state::DocumentGate) {
        self.observation.retire_stale(gate).await;
    }

    pub fn unavailable(endpoint: String) -> Self {
        #[cfg(target_os = "ios")]
        let configured =
            Endpoint::select(PathBuf::new(), Some(std::ffi::OsStr::new(&endpoint))).ok();
        #[cfg(windows)]
        let state = Self::with_inventory(endpoint, vec![], vec![]);
        #[cfg(not(windows))]
        let state = Self::with_inventory(
            endpoint,
            crate::native_media::available_devices(true),
            crate::native_media::available_devices(false),
        );
        #[cfg(target_os = "ios")]
        if let Some(configured) = configured {
            state.inner.set_target(state.target_id(&configured));
        }
        state
    }
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn attached_with_preferences(
        endpoint: PathBuf,
        preferences: crate::frontend_preferences::InitialPreferences,
        prompt_source: crate::client_transport::PromptSource,
    ) -> Self {
        let configured = std::env::var_os("KIKI_RIO_CLIENT_ENDPOINT");
        let local = Endpoint::local(endpoint);
        let managed = configured.is_none().then(|| local.clone());
        let mut state = Self::attach_with_devices(local, configured.as_deref(), Some(preferences));
        state.prompt_source = Some(prompt_source);
        if let Some(endpoint) = managed {
            match ClientTransport::try_spawn(
                endpoint,
                Arc::clone(&state.inner),
                state.prompt_source.clone(),
            ) {
                Ok(worker) => *state.transport.lock() = Some(Arc::new(worker)),
                Err(_) => {
                    state.inner.lock().recovery = "Cannot start the native client worker".into()
                }
            }
        }
        state
    }

    #[cfg(all(target_os = "macos", test))]
    fn attached_configured(endpoint: String, configured: Option<&std::ffi::OsStr>) -> Self {
        Self::attach_with_devices(Endpoint::from(PathBuf::from(endpoint)), configured, None)
    }
    #[cfg(any(windows, target_os = "macos"))]
    fn attach_with_devices(
        endpoint: Endpoint,
        configured: Option<&std::ffi::OsStr>,
        preferences: Option<crate::frontend_preferences::InitialPreferences>,
    ) -> Self {
        let selected = configured.map_or_else(
            || Ok(endpoint),
            |value| Endpoint::select(PathBuf::new(), Some(value)),
        );
        let selected = match selected {
            Ok(selected) => selected,
            Err(reason) => {
                // Invalid configuration must not enumerate or prepare audio devices.
                let state =
                    Self::with_inventory("Invalid KIKI_RIO_CLIENT_ENDPOINT".into(), vec![], vec![]);
                state.inner.lock().recovery = reason;
                return state;
            }
        };
        if cfg!(windows)
            || selected.is_v3()
            || preferences.as_ref().is_some_and(|prefs| !prefs.loaded)
        {
            let state = if matches!(selected, Endpoint::Managed(_))
                && preferences.as_ref().is_some_and(|prefs| prefs.loaded)
            {
                Self::with_inventory(
                    selected.label(),
                    crate::native_media::available_devices(true),
                    crate::native_media::available_devices(false),
                )
            } else {
                Self::with_inventory(selected.label(), vec![], vec![])
            };
            {
                let mut snapshot = state.inner.lock();
                if let Some(preferences) = preferences {
                    Self::apply_device_preferences(&mut snapshot, preferences);
                }
                snapshot.input_ready = false;
                snapshot.output_ready = false;
                snapshot.recovery =
                    "Select Connect / Recover to prepare native conversation".into();
            }
            state.inner.set_target(state.target_id(&selected));
            return state;
        }
        let state = Self::unavailable(selected.label());
        {
            let mut snapshot = state.inner.lock();
            if let Some(preferences) = preferences {
                Self::apply_device_preferences(&mut snapshot, preferences);
            }
            snapshot.recovery = "Checking the configured Rio endpoint".into();
            snapshot.input_ready = false;
            snapshot.output_ready = false;
        }
        state.inner.set_target(state.target_id(&selected));
        *state.transport.lock() = Some(Arc::new(ClientTransport::spawn(
            selected,
            Arc::clone(&state.inner),
        )));
        state
    }
    #[cfg(any(windows, target_os = "macos"))]
    fn apply_device_preferences(
        snapshot: &mut ClientSnapshot,
        preferences: crate::frontend_preferences::InitialPreferences,
    ) {
        if let Some(input) = preferences.input {
            snapshot.selected_input = snapshot.available_inputs.contains(&input).then_some(input);
        }
        if let Some(output) = preferences.output {
            snapshot.selected_output = snapshot
                .available_outputs
                .contains(&output)
                .then_some(output);
        }
    }

    fn with_inventory(endpoint: String, inputs: Vec<String>, outputs: Vec<String>) -> Self {
        let device_names = crate::native_media::device_names(&inputs, &outputs);
        let selected_input = inputs.first().cloned();
        let selected_output = outputs.first().cloned();
        let recovery = if cfg!(target_os = "ios") {
            if endpoint.starts_with("tcp://") {
                "Select Connect / Recover for the saved legacy TCP host, then Start."
            } else {
                "Enter the Rio Host address and select Pair with Rio for a new host. For a saved pairing, select Connect / Recover. Select Enable audio before Start."
            }
        } else if cfg!(target_os = "macos") {
            "Rio is unavailable. Start the separately configured native Rio service, then explicitly Start a new operation."
        } else {
            "Native client device media is unsupported on this platform. Use local-runtime mode."
        };
        let inner = Arc::new(SnapshotSource::new(ClientSnapshot {
            endpoint,
            service_ready: false,
            authorized: false,
            provider_ready: false,
            input_ready: !cfg!(target_os = "ios") && selected_input.is_some(),
            output_ready: !cfg!(target_os = "ios") && selected_output.is_some(),
            core_ready: false,
            conversation_mode: None,
            core_applicable: None,
            operation_active: false,
            operation_generation: 0,
            ptt_pressed: false,
            selected_input,
            selected_output,
            available_inputs: inputs,
            available_outputs: outputs,
            device_names,
            transcript: vec![],
            observed_actions: vec![],
            shared_conversation_id: None,
            shared_voice_role: None,
            shared_activity: None,
            general_definition_required: None,
            recovery: recovery.into(),
            restart_required: false,
        }));
        Self {
            observation: Observation::new(&inner),
            inner,
            #[cfg(any(windows, target_os = "macos"))]
            markdown: markdown_inspector::Inspector::default(),
            #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
            targets: Default::default(),
            #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
            transport: Mutex::new(None),
            #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
            connection_change: Mutex::new(()),
            #[cfg(any(windows, target_os = "macos"))]
            prompt_source: None,
        }
    }
    pub fn snapshot(&self) -> ClientSnapshot {
        #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
        if let Some(transport) = self.transport.lock().as_ref() {
            return transport.snapshot();
        }
        self.inner.lock().clone()
    }
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    fn target_id(&self, endpoint: &Endpoint) -> String {
        self.targets
            .lock()
            .entry(endpoint.clone())
            .or_insert_with(crate::client_state::fresh_id)
            .clone()
    }

    /// Validate before configuration or attachment changes. A replacement owns a
    /// separate snapshot so an old worker can never publish into its successor.
    #[cfg(all(test, any(target_os = "macos", target_os = "ios")))]
    pub fn connect(
        &self,
        endpoint: &str,
        path: &std::path::Path,
        #[cfg(any(windows, target_os = "macos"))] frontend: Option<(
            PathBuf,
            crate::frontend_preferences::InitialPreferences,
        )>,
        #[cfg(target_os = "ios")] foreground: Option<crate::ios_rio_profile::ForegroundActivity>,
    ) -> Result<ClientSnapshot, DesktopCommandError> {
        self.connect_selected(
            endpoint,
            path,
            #[cfg(any(windows, target_os = "macos"))]
            frontend,
            #[cfg(any(windows, target_os = "macos"))]
            None,
            #[cfg(any(windows, target_os = "macos"))]
            None,
            #[cfg(target_os = "ios")]
            foreground,
            #[cfg(any(windows, target_os = "macos"))]
            None,
        )
    }

    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    fn connect_selected(
        &self,
        endpoint: &str,
        path: &std::path::Path,
        #[cfg(any(windows, target_os = "macos"))] frontend: Option<(
            PathBuf,
            crate::frontend_preferences::InitialPreferences,
        )>,
        #[cfg(any(windows, target_os = "macos"))] recovery: Option<&ManagedRecovery>,
        #[cfg(any(windows, target_os = "macos"))] expected_instance: Option<String>,
        #[cfg(target_os = "ios")] foreground: Option<crate::ios_rio_profile::ForegroundActivity>,
        #[cfg(any(windows, target_os = "macos"))] protected_folder: Option<PathBuf>,
    ) -> Result<ClientSnapshot, DesktopCommandError> {
        #[cfg(any(windows, target_os = "macos"))]
        let local = frontend
            .as_ref()
            .and_then(|(path, _)| Endpoint::select_frontend_local(path, endpoint))
            .or_else(|| {
                endpoint
                    .strip_prefix("tls+v3://")
                    .and_then(Endpoint::protected_address)
                    .zip(protected_folder)
                    .map(|(address, folder)| Endpoint::ProtectedV3(address, folder))
            });
        #[cfg(target_os = "ios")]
        let local = Endpoint::protected_address(endpoint)
            .zip(path.parent())
            .map(|(address, folder)| Endpoint::ProtectedV3(address, folder.to_path_buf()));
        let selected = match local {
            Some(selected) => selected,
            None => Endpoint::select(PathBuf::new(), Some(std::ffi::OsStr::new(endpoint)))
                .map_err(|_| {
                    #[cfg(any(windows, target_os = "macos"))]
                    let message = "Invalid Rio Host: use a numeric tcp:// endpoint with a nonzero port, or tcp+v3://127.0.0.1:7202 (v3 loopback only)";
                    #[cfg(target_os = "ios")]
                    let message = "Invalid Rio Host: use a numeric address and nonzero port, such as tls+v3://192.168.1.20:7202 for paired Rio or an existing tcp:// endpoint";
                    denied(message)
                })?,
        };
        self.replace_selected(
            selected,
            path,
            #[cfg(any(windows, target_os = "macos"))]
            frontend,
            #[cfg(any(windows, target_os = "macos"))]
            recovery,
            #[cfg(any(windows, target_os = "macos"))]
            expected_instance,
            #[cfg(any(windows, target_os = "macos"))]
            None,
            #[cfg(target_os = "ios")]
            foreground,
        )
    }

    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    fn replace_selected(
        &self,
        selected: Endpoint,
        path: &std::path::Path,
        #[cfg(any(windows, target_os = "macos"))] frontend: Option<(
            PathBuf,
            crate::frontend_preferences::InitialPreferences,
        )>,
        #[cfg(any(windows, target_os = "macos"))] recovery: Option<&ManagedRecovery>,
        #[cfg(any(windows, target_os = "macos"))] expected_instance: Option<String>,
        #[cfg(any(windows, target_os = "macos"))] owned_connection: Option<
            kiki_runtime::supervisor::process::OwnedRioConnection,
        >,
        #[cfg(target_os = "ios")] foreground: Option<crate::ios_rio_profile::ForegroundActivity>,
    ) -> Result<ClientSnapshot, DesktopCommandError> {
        let _change = self.connection_change.lock();
        #[cfg(target_os = "ios")]
        if selected.is_v3()
            && !foreground.is_some_and(crate::ios_rio_profile::ForegroundActivity::is_current)
        {
            return Err(denied("Return to Kiki and explicitly Connect / Recover"));
        }
        #[cfg(any(windows, target_os = "macos"))]
        if recovery.is_some_and(|expected| !self.recovery_is_current(expected)) {
            return Err(denied("The selected Rio connection changed"));
        }
        // Keep the old worker reachable for exact Cleanup while Connect joins it.
        let owner = self.transport.lock().clone();
        let restart_required = owner.as_ref().map_or_else(
            || self.inner.lock().restart_required,
            |transport| transport.snapshot().restart_required,
        );
        if restart_required {
            return Err(denied(
                "Restart Kiki before reconnecting after a deployment change",
            ));
        }
        #[cfg(target_os = "ios")]
        let persist_endpoint = !matches!(selected, Endpoint::ProtectedV3(..));
        #[cfg(target_os = "ios")]
        let defer_endpoint_commit = persist_endpoint
            && owner.as_ref().is_some_and(|old| {
                Endpoint::protected_address(&old.snapshot_source().lock().endpoint).is_some()
            });
        #[cfg(any(windows, target_os = "macos"))]
        let (persist_endpoint, defer_endpoint_commit) = (
            owned_connection.is_none() && !matches!(selected, Endpoint::ProtectedV3(..)),
            false,
        );
        let pending = path.with_extension("pending");
        let storage_error =
            |_| denied("Cannot save endpoint configuration; check application storage");
        if cfg!(target_os = "ios") || persist_endpoint {
            let parent = path
                .parent()
                .ok_or_else(|| denied("Cannot resolve endpoint configuration directory"))?;
            std::fs::create_dir_all(parent)
                .map_err(|_| denied("Cannot create endpoint configuration directory"))?;
        }
        if persist_endpoint {
            std::fs::write(&pending, selected.label()).map_err(storage_error)?;
            if !defer_endpoint_commit {
                std::fs::rename(&pending, path).map_err(storage_error)?;
            }
        }
        if let Some(old) = &owner {
            #[cfg(any(windows, target_os = "macos"))]
            if let Some(selected) = recovery.and_then(|expected| expected.attachment.as_ref()) {
                if !old.detach_selected(selected.epoch.clone())? {
                    return Err(denied("The selected Rio connection changed"));
                }
            } else {
                old.retire();
            }
            #[cfg(target_os = "ios")]
            old.retire();
            if !old.cleanup_complete() {
                return Err(denied(
                    "Previous client is still retiring; wait and Connect / Recover again",
                ));
            }
        }
        // Only an old protected worker can finish authentication and save a
        // competing address. Commit the staged choice after that worker joins.
        if defer_endpoint_commit {
            std::fs::rename(&pending, path).map_err(storage_error)?;
        }
        let fresh = Self::with_inventory(
            selected.label(),
            crate::native_media::available_devices(true),
            crate::native_media::available_devices(false),
        );
        {
            let mut snapshot = fresh.inner.lock();
            #[cfg(any(windows, target_os = "macos"))]
            if let Some((_, preferences)) = frontend {
                Self::apply_device_preferences(&mut snapshot, preferences);
            }
            snapshot.input_ready = false;
            snapshot.output_ready = false;
            snapshot.recovery =
                "Connecting; grant microphone and local network access if requested".into();
            #[cfg(target_os = "ios")]
            if !persist_endpoint {
                snapshot.recovery =
                    "Connecting to protected Rio; allow Local Network access if requested".into();
            }
        }
        let snapshot = Arc::clone(&fresh.inner);
        snapshot.set_target(self.target_id(&selected));
        let spawn_selected = || {
            ClientTransport::spawn_pinned(
                selected,
                snapshot.clone(),
                #[cfg(any(windows, target_os = "macos"))]
                self.prompt_source.clone(),
                #[cfg(target_os = "ios")]
                None,
                #[cfg(any(windows, target_os = "macos"))]
                expected_instance,
                #[cfg(target_os = "ios")]
                foreground,
            )
        };
        #[cfg(any(windows, target_os = "macos"))]
        let successor = match owned_connection {
            Some(connection) => ClientTransport::spawn_owned_general(
                connection,
                snapshot.clone(),
                self.prompt_source.clone(),
            ),
            None => spawn_selected(),
        };
        #[cfg(target_os = "ios")]
        let successor = spawn_selected();
        let successor = successor.map_err(|_| denied("Cannot start the native client worker"))?;
        let previous = owner
            .as_ref()
            .map_or(self.inner.as_ref(), |old| old.snapshot_source());
        self.observation.select(previous, &snapshot);
        let snapshot = successor.snapshot();
        *self.transport.lock() = Some(Arc::new(successor));
        Ok(snapshot)
    }

    #[cfg(any(not(windows), test))]
    pub fn start(&self) -> Result<ClientSnapshot, DesktopCommandError> {
        let mut s = self.inner.lock();
        if s.restart_required {
            return Err(denied("restart Kiki before starting a new operation"));
        }
        if s.operation_active {
            return Ok(s.clone());
        }
        if !s.service_ready
            || !s.authorized
            || !mode_is_bound(&s)
            || !s.input_ready
            || !s.output_ready
        {
            return Err(denied(
                "cannot start: Rio service, authorization and devices must be ready",
            ));
        }
        s.operation_generation += 1;
        s.operation_active = true;
        Ok(s.clone())
    }
    pub fn end(&self) -> ClientSnapshot {
        #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
        if let Some(transport) = self.transport.lock().as_ref() {
            transport.end_now();
        }
        let mut s = self.inner.lock();
        s.operation_active = false;
        s.ptt_pressed = false;
        s.clone()
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn selected_attachment(&self) -> Option<SelectedAttachment> {
        self.transport
            .lock()
            .as_ref()
            .map(|owner| SelectedAttachment {
                owner: owner.clone(),
                epoch: owner.snapshot_source().attachment_epoch(),
            })
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn disconnect_owned_general(&self) -> Result<(), DesktopCommandError> {
        let selected = self.selected_attachment().filter(|selected| {
            selected.owner.snapshot().endpoint == crate::client_transport::OWNED_GENERAL_LABEL
        });
        if let Some(selected) = selected {
            self.disconnect(selected)?;
        }
        Ok(())
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn managed_recovery(&self) -> ManagedRecovery {
        let owner = self.transport.lock();
        let source = owner
            .as_ref()
            .map_or(self.inner.as_ref(), |owner| owner.snapshot_source());
        let endpoint = source.lock().endpoint.clone();
        ManagedRecovery {
            endpoint,
            attachment: owner.as_ref().map(|owner| SelectedAttachment {
                owner: owner.clone(),
                epoch: source.attachment_epoch(),
            }),
            detached_epoch: self.inner.attachment_epoch(),
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn recovery_is_current(&self, recovery: &ManagedRecovery) -> bool {
        self.snapshot().endpoint == recovery.endpoint
            && self.attachment_is_current(recovery.attachment.as_ref())
            && (recovery.attachment.is_some()
                || self.inner.attachment_epoch() == recovery.detached_epoch)
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn attachment_is_current(&self, selected: Option<&SelectedAttachment>) -> bool {
        match (self.transport.lock().as_ref(), selected) {
            (Some(current), Some(selected)) => {
                Arc::ptr_eq(current, &selected.owner)
                    && current.snapshot_source().attachment_epoch() == selected.epoch
            }
            (None, None) => true,
            _ => false,
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn disconnect(
        &self,
        selected: SelectedAttachment,
    ) -> Result<(), DesktopCommandError> {
        let _change = self.connection_change.lock();
        if !self.attachment_is_current(Some(&selected)) {
            return Ok(());
        }
        let owner = selected.owner;
        let previous = owner.snapshot();
        let target = self
            .targets
            .lock()
            .iter()
            .find_map(|(configured, id)| {
                (configured.label() == previous.endpoint).then(|| id.clone())
            })
            .ok_or_else(|| denied("Cannot identify the selected Rio target"))?;
        if !owner.detach_selected(selected.epoch)? {
            return Ok(());
        }
        if !owner.cleanup_complete() {
            return Err(denied("Client is still retiring; retry Disconnect"));
        }

        self.inner.set_target(target);
        {
            let mut snapshot = self.inner.lock();
            snapshot.clone_from(&previous);
            snapshot.revoke_attachment();
            snapshot.recovery =
                "Disconnected from Rio. Select Connect / Recover to reconnect.".into();
        }
        self.inner.advance_detached_epoch();
        self.observation
            .select(owner.snapshot_source(), &self.inner);
        *self.transport.lock() = None;
        Ok(())
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn cleanup_complete(&self) -> bool {
        self.transport
            .lock()
            .as_ref()
            .is_none_or(|transport| transport.cleanup_complete())
    }

    #[cfg(not(target_os = "ios"))]
    pub fn close_for_restart(&self) {
        #[cfg(any(windows, target_os = "macos"))]
        let _change = self.connection_change.lock();
        #[cfg(any(windows, target_os = "macos"))]
        {
            let transport = self.transport.lock().clone();
            if let Some(transport) = transport {
                transport.close_for_restart();
            }
        }
        let mut s = self.inner.lock();
        s.operation_active = false;
        s.ptt_pressed = false;
        s.restart_required = true;
    }
    #[cfg(any(not(windows), test))]
    pub fn ptt(&self, pressed: bool) -> Result<ClientSnapshot, DesktopCommandError> {
        let mut s = self.inner.lock();
        if s.restart_required
            || !s.operation_active
            || !s.service_ready
            || !s.authorized
            || !mode_is_bound(&s)
            || !s.provider_ready
            || !s.input_ready
            || !s.output_ready
        {
            return Err(denied(
                "cannot use PTT without an active operation with Rio, provider and devices ready",
            ));
        }
        s.ptt_pressed = pressed;
        Ok(s.clone())
    }
    pub fn select_device(
        &self,
        kind: &str,
        name: &str,
    ) -> Result<ClientSnapshot, DesktopCommandError> {
        if name.len() > 256 {
            return Err(denied("cannot select device: name is too long"));
        }
        let mut s = self.inner.lock();
        if s.restart_required || s.operation_active {
            return Err(denied("end the operation and restart if a mode change is pending before selecting devices"));
        }
        match kind {
            "input" if s.available_inputs.iter().any(|v| v == name) => {
                s.selected_input = Some(name.into())
            }
            "output" if s.available_outputs.iter().any(|v| v == name) => {
                s.selected_output = Some(name.into())
            }
            _ => return Err(denied("cannot select device: device is unavailable")),
        }
        Ok(s.clone())
    }
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    async fn dispatch(
        transport: &ClientTransport,
        command: impl FnOnce(
            tokio::sync::oneshot::Sender<Result<ClientSnapshot, DesktopCommandError>>,
        ) -> Command,
    ) -> Result<ClientSnapshot, DesktopCommandError> {
        let (send, receive) = tokio::sync::oneshot::channel();
        transport.send(command(send))?;
        receive.await.map_err(|_| denied("client worker stopped"))?
    }
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    pub async fn start_attached(&self) -> Result<ClientSnapshot, DesktopCommandError> {
        let transport = self.transport.lock().clone();
        let Some(transport) = transport else {
            #[cfg(windows)]
            return Err(denied("Native worker unavailable"));
            #[cfg(not(windows))]
            return self.start();
        };
        #[cfg(windows)]
        ensure_verified_voice_route(&transport)?;
        if transport.snapshot().restart_required {
            return Err(denied("restart Kiki before starting a new operation"));
        }
        Self::dispatch(&transport, Command::Start).await
    }
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    async fn restore_general_attached(
        &self,
        attachment: String,
        generation: u32,
    ) -> Result<ClientSnapshot, DesktopCommandError> {
        let transport = self
            .transport
            .lock()
            .clone()
            .ok_or_else(|| denied("Native worker unavailable"))?;
        #[cfg(windows)]
        ensure_verified_voice_route(&transport)?;
        Self::dispatch(&transport, |reply| {
            Command::RestoreGeneral(attachment, generation, reply)
        })
        .await
    }

    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    pub async fn end_attached(&self) -> Result<ClientSnapshot, DesktopCommandError> {
        let Some(transport) = self.transport.lock().clone() else {
            return Ok(self.end());
        };
        transport.mark_end();
        if let Some(ended) = transport.end_finished() {
            return Ok(ended);
        }
        let (send, receive) = tokio::sync::oneshot::channel();
        let result = match transport.send(Command::End(Some(send))) {
            Ok(()) => receive.await.unwrap_or_else(|_| {
                Err(denied(
                    "Native client worker stopped; explicitly Connect / Recover, then Start",
                ))
            }),
            Err(error) => Err(error),
        };
        // Shutdown may finish between the first check and command delivery.
        // Never project completion while a worker still owns native cleanup.
        match result {
            Err(error) => transport.end_finished().map(Ok).unwrap_or(Err(error)),
            Ok(ended) => Ok(ended),
        }
    }
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    pub async fn ptt_attached(&self, pressed: bool) -> Result<ClientSnapshot, DesktopCommandError> {
        let transport = self.transport.lock().clone();
        let Some(transport) = transport else {
            #[cfg(windows)]
            return Err(denied("Native worker unavailable"));
            #[cfg(not(windows))]
            return self.ptt(pressed);
        };
        #[cfg(windows)]
        ensure_verified_voice_route(&transport)?;
        if transport.snapshot().restart_required {
            return Err(denied("restart Kiki before using PTT"));
        }
        Self::dispatch(&transport, |reply| Command::Ptt(pressed, reply)).await
    }
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    pub async fn select_attached(
        &self,
        kind: String,
        name: String,
    ) -> Result<ClientSnapshot, DesktopCommandError> {
        let transport = self.transport.lock().clone();
        let Some(transport) = transport else {
            return self.select_device(&kind, &name);
        };
        if name.len() > 256 || transport.snapshot().restart_required {
            return Err(denied(
                "cannot select device until restart or with a long name",
            ));
        }
        Self::dispatch(&transport, |reply| Command::Select(kind, name, reply)).await
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
    pub async fn start_attached(&self) -> Result<ClientSnapshot, DesktopCommandError> {
        self.start()
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
    pub async fn end_attached(&self) -> Result<ClientSnapshot, DesktopCommandError> {
        Ok(self.end())
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
    pub async fn ptt_attached(&self, pressed: bool) -> Result<ClientSnapshot, DesktopCommandError> {
        self.ptt(pressed)
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
    pub async fn select_attached(
        &self,
        kind: String,
        name: String,
    ) -> Result<ClientSnapshot, DesktopCommandError> {
        self.select_device(&kind, &name)
    }
    #[cfg(all(test, any(windows, target_os = "macos")))]
    pub(crate) fn transport_fixture(endpoint: String) -> Self {
        Self::with_inventory(endpoint, vec![], vec![])
    }

    #[cfg(all(test, windows))]
    pub(crate) fn set_transport_fixture(&self, transport: Arc<ClientTransport>) {
        match transport.snapshot().endpoint.as_str() {
            crate::client_transport::MANAGED_LABEL => {
                self.target_id(&Endpoint::Managed(PathBuf::new()));
            }
            crate::client_transport::OWNED_GENERAL_LABEL => {
                self.target_id(&Endpoint::OwnedGeneral);
            }
            _ => {}
        }
        *self.transport.lock() = Some(transport);
    }

    #[cfg(all(test, windows))]
    pub(crate) fn reconnect_protected_fixture(
        &self,
        endpoint: Endpoint,
        settings_path: &std::path::Path,
    ) -> Result<ClientSnapshot, DesktopCommandError> {
        self.replace_selected(endpoint, settings_path, None, None, None, None)
    }

    #[cfg(all(test, windows))]
    pub(crate) fn recover_fixture(&self, recovery: &ManagedRecovery) -> DesktopCommandError {
        // A file in place of the config directory stops an admitted attempt
        // before it can enumerate devices or start a worker.
        let file = tempfile::NamedTempFile::new().unwrap();
        self.connect_selected(
            crate::client_transport::MANAGED_LABEL,
            &file.path().join("rio-endpoint.txt"),
            Some((
                PathBuf::from("managed fixture"),
                crate::frontend_preferences::InitialPreferences {
                    loaded: false,
                    input: None,
                    output: None,
                },
            )),
            Some(recovery),
            None,
            None,
        )
        .unwrap_err()
    }

    #[cfg(test)]
    pub(crate) fn ready_fixture(endpoint: String, core_ready: bool) -> Self {
        let state = Self::unavailable(endpoint);
        {
            let mut s = state.inner.lock();
            s.service_ready = true;
            s.authorized = true;
            s.provider_ready = true;
            s.input_ready = true;
            s.output_ready = true;
            s.core_ready = core_ready;
            s.conversation_mode = Some(ConversationMode::Dcs);
            s.core_applicable = Some(true);
            s.available_inputs = vec!["fixture mic".into()];
            s.available_outputs = vec!["fixture speaker".into()];
            s.selected_input = Some("fixture mic".into());
            s.selected_output = Some("fixture speaker".into());
            s.transcript = vec![TranscriptEntry {
                id: "1".into(),
                role: TranscriptRole::Rio,
                text: "fixture transcript".into(),
            }];
            s.observed_actions = vec!["fixture observation".into()];
            s.recovery = "In-process test fixture; no live service or media".into();
        }
        state
    }
}

#[cfg(any(not(windows), test))]
fn mode_is_bound(snapshot: &ClientSnapshot) -> bool {
    matches!(
        (snapshot.conversation_mode, snapshot.core_applicable),
        (Some(ConversationMode::Dcs), Some(true))
            | (
                Some(ConversationMode::General | ConversationMode::Training),
                Some(false)
            )
    )
}

fn denied(message: &str) -> DesktopCommandError {
    DesktopCommandError::state(DesktopErrorCode::ClientUnavailable, message)
}

#[cfg(not(target_os = "ios"))]
#[tauri::command]
pub(crate) async fn client_markdown_inspector(
    window: tauri::Webview,
    state: State<'_, ClientState>,
    epoch: String,
    conversation_id: String,
    action: kiki_desktop_contracts::markdown_inspector::MarkdownInspectorAction,
) -> Result<kiki_desktop_contracts::markdown_inspector::MarkdownInspectorView, DesktopCommandError>
{
    if window.label() != "main" {
        return Err(denied("Use the Markdown inspector from the main window"));
    }
    #[cfg(any(windows, target_os = "macos"))]
    return state
        .markdown_inspector(
            &PrivateTaskOwner {
                epoch,
                conversation: conversation_id,
            },
            action,
        )
        .await;
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (state, epoch, conversation_id, action);
        Err(denied("The Markdown inspector requires Windows or macOS"))
    }
}

#[cfg(not(target_os = "ios"))]
pub fn endpoint(root: &std::path::Path) -> std::path::PathBuf {
    root.join("runtime/rio-client/control.sock")
}

#[tauri::command]
pub(crate) async fn client_command_confirmation_default(
    window: tauri::Webview,
    state: State<'_, ClientState>,
    epoch: String,
    operation: ConfirmationOperation,
) -> Result<bool, DesktopCommandError> {
    if window.label() != "main" {
        return Err(denied("Use Conversation settings on the main window"));
    }
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    {
        let transport = state.transport.lock().clone();
        if let Some(transport) = transport {
            let (send, receive) = tokio::sync::oneshot::channel();
            transport.send(Command::ConfirmationSetting(epoch, operation, send))?;
            return receive
                .await
                .map_err(|_| denied("Rio connection stopped"))?;
        }
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
    let _ = (state, epoch);
    match operation {
        ConfirmationOperation::Availability => Ok(false),
        _ => Err(denied("Connect to a paired Rio to change this setting")),
    }
}

#[tauri::command]
pub fn get_client_snapshot(state: State<'_, ClientState>) -> ClientSnapshot {
    state.snapshot()
}
#[tauri::command]
pub async fn subscribe_native_state(
    window: tauri::Webview,
    state: State<'_, ClientState>,
    gate: State<'_, crate::client_state::DocumentGate>,
    document_id: Option<String>,
) -> Result<NativeStateSubscription, DesktopCommandError> {
    state
        .observation
        .subscribe(window, &gate, document_id)
        .await
}

#[tauri::command]
pub async fn read_native_state(
    window: tauri::Webview,
    state: State<'_, ClientState>,
    gate: State<'_, crate::client_state::DocumentGate>,
    document_id: Option<String>,
    subscription_id: String,
) -> Result<NativeStateEnvelope, DesktopCommandError> {
    state
        .observation
        .read(window.label(), &gate, document_id, &subscription_id)
        .await
}

#[tauri::command]
pub async fn unsubscribe_native_state(
    window: tauri::Webview,
    state: State<'_, ClientState>,
    document_id: Option<String>,
    subscription_id: String,
) -> Result<(), DesktopCommandError> {
    state
        .observation
        .unsubscribe(window.label(), document_id, &subscription_id)
        .await
}

#[cfg(any(windows, target_os = "macos", target_os = "ios"))]
#[tauri::command]
pub async fn client_connect(
    endpoint: String,
    foreground_activity: Option<String>,
    app: tauri::AppHandle,
) -> Result<ClientSnapshot, DesktopCommandError> {
    #[cfg(any(windows, target_os = "macos"))]
    let _ = foreground_activity;
    connect_target(
        endpoint,
        app,
        #[cfg(target_os = "ios")]
        foreground_activity,
        #[cfg(any(windows, target_os = "macos"))]
        None,
        #[cfg(any(windows, target_os = "macos"))]
        None,
    )
    .await
}

#[cfg(any(windows, target_os = "macos", target_os = "ios"))]
pub(crate) async fn connect_target(
    endpoint: String,
    app: tauri::AppHandle,
    #[cfg(target_os = "ios")] foreground_activity: Option<String>,
    #[cfg(any(windows, target_os = "macos"))] recovery: Option<ManagedRecovery>,
    #[cfg(any(windows, target_os = "macos"))] expected_instance: Option<String>,
) -> Result<ClientSnapshot, DesktopCommandError> {
    use tauri::Manager;
    #[cfg(target_os = "ios")]
    let foreground = crate::ios_rio_profile::ForegroundActivity::current();
    #[cfg(target_os = "ios")]
    if Endpoint::protected_address(&endpoint).is_some()
        && !foreground
            .zip(foreground_activity)
            .is_some_and(|(activity, token)| activity.token() == token)
    {
        return Err(denied("Return to Kiki and explicitly Connect / Recover"));
    }
    let path = app
        .path()
        .app_config_dir()
        .map_err(|_| denied("Cannot resolve endpoint configuration"))?
        .join("rio-endpoint.txt");
    #[cfg(any(windows, target_os = "macos"))]
    let (selection, preferred) = {
        let preferences = app.state::<crate::frontend_preferences::FrontendPreferences>();
        let selection = preferences.device_selection.clone().lock_owned().await;
        (selection, Some(preferences.connect_preferences()))
    };
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(any(windows, target_os = "macos"))]
        let _selection = selection;
        let connected = app.state::<ClientState>().connect_selected(
            &endpoint,
            &path,
            #[cfg(any(windows, target_os = "macos"))]
            preferred,
            #[cfg(any(windows, target_os = "macos"))]
            recovery.as_ref(),
            #[cfg(any(windows, target_os = "macos"))]
            expected_instance,
            #[cfg(target_os = "ios")]
            foreground,
            #[cfg(any(windows, target_os = "macos"))]
            crate::desktop_rio_profile::folder(&app).ok(),
        );
        #[cfg(any(windows, target_os = "macos"))]
        if connected.is_ok() {
            crate::frontend_rio::schedule_menu_refresh(&app);
        }
        connected
    })
    .await
    .map_err(|_| denied("Endpoint setup failed"))?
}

#[cfg(any(windows, target_os = "macos"))]
pub(crate) async fn connect_owned_general(
    app: tauri::AppHandle,
    recovery: ManagedRecovery,
    connection: kiki_runtime::supervisor::process::OwnedRioConnection,
) -> Result<ClientSnapshot, DesktopCommandError> {
    use tauri::Manager;
    let preferences = app.state::<crate::frontend_preferences::FrontendPreferences>();
    let selection = preferences.device_selection.clone().lock_owned().await;
    let preferred = preferences.connect_preferences();
    tauri::async_runtime::spawn_blocking(move || {
        let _selection = selection;
        let connected = app.state::<ClientState>().replace_selected(
            Endpoint::OwnedGeneral,
            std::path::Path::new(""),
            Some(preferred),
            Some(&recovery),
            None,
            Some(connection),
        );
        if connected.is_ok() {
            crate::frontend_rio::schedule_menu_refresh(&app);
        }
        connected
    })
    .await
    .map_err(|_| denied("General Rio attachment setup failed"))?
}

#[cfg(target_os = "ios")]
#[tauri::command]
pub fn client_foreground_activity(window: tauri::WebviewWindow) -> Option<String> {
    if window.label() != "main" {
        return None;
    }
    crate::ios_rio_profile::ForegroundActivity::current()
        .map(crate::ios_rio_profile::ForegroundActivity::token)
}

#[cfg(target_os = "ios")]
#[tauri::command]
pub async fn client_pair_protected_rio(
    endpoint: String,
    window: tauri::WebviewWindow,
) -> Result<Option<String>, DesktopCommandError> {
    use tauri::Manager;
    if window.label() != "main" {
        return Err(denied("Rio pairing is unavailable to this webview"));
    }
    let address = Endpoint::protected_address(&endpoint)
        .ok_or_else(|| denied("Enter the protected Rio address as tls+v3://HOST:PORT"))?;
    let folder = window
        .path()
        .app_config_dir()
        .map_err(|_| denied("Cannot resolve app configuration"))?;
    if crate::ios_rio_profile::ForegroundActivity::current().is_none() {
        return Ok(None);
    }
    let Some(code) = crate::ios_rio_profile::prompt().await else {
        return Ok(None);
    };
    // The system permission prompt can transiently deactivate the app.
    let Some(foreground) = crate::ios_rio_profile::ForegroundActivity::current() else {
        return Ok(None);
    };
    tauri::async_runtime::spawn_blocking(move || {
        if !foreground.is_current() {
            return Ok(None);
        }
        crate::ios_rio_profile::enroll(&folder, address, &code)
            .map(|()| foreground.is_current().then(|| foreground.token()))
            .map_err(|error| denied(&error.to_string()))
    })
    .await
    .map_err(|_| denied("Rio pairing could not run"))?
}

#[cfg(target_os = "ios")]
#[tauri::command]
pub async fn client_enable_audio(
    attachment_id: String,
    window: tauri::WebviewWindow,
    state: State<'_, ClientState>,
) -> Result<ClientSnapshot, DesktopCommandError> {
    if window.label() != "main" {
        return Err(denied("Rio audio is unavailable to this webview"));
    }
    let transport = state
        .transport
        .lock()
        .clone()
        .ok_or_else(|| denied("client transport unavailable"))?;
    ClientState::dispatch(&transport, |reply| {
        Command::EnableAudio(attachment_id, reply)
    })
    .await
}

#[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
#[tauri::command]
pub async fn client_connect(endpoint: String) -> Result<ClientSnapshot, DesktopCommandError> {
    let _ = endpoint;
    Err(denied(
        "Native client transport is unavailable on this platform",
    ))
}

#[tauri::command]
pub async fn client_owned_effect(
    invocation: tauri::ipc::Request<'_>,
    window: tauri::WebviewWindow,
    state: State<'_, ClientState>,
) -> Result<serde_json::Value, DesktopCommandError> {
    if window.label() != "main" {
        return Err(denied(
            "Native voice controls are unavailable to this webview",
        ));
    }
    let request = parse_owned_effect_request(invocation.body())?;
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    {
        let transport = state.transport.lock().clone();
        dispatch_owned_effect(request, transport).await
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
    {
        let _ = (request, state);
        Err(denied(
            "Native client transport is unavailable on this platform",
        ))
    }
}

#[cfg(any(windows, target_os = "macos", target_os = "ios"))]
pub(crate) async fn dispatch_owned_effect(
    request: NativeOwnedEffectRequest,
    transport: Option<Arc<ClientTransport>>,
) -> Result<serde_json::Value, DesktopCommandError> {
    #[cfg(windows)]
    if let Some(owner) = &transport {
        ensure_verified_voice_route(owner)?;
    }
    match request {
        NativeOwnedEffectRequest::Reserve { effect } => {
            let transport = transport.ok_or_else(|| denied("Native worker unavailable"))?;
            let (send, receive) = tokio::sync::oneshot::channel();
            let kind = match effect {
                NativeOwnedEffectKind::Start => OwnedEffectKind::Start,
                NativeOwnedEffectKind::Press => OwnedEffectKind::Press,
            };
            transport.send(Command::OwnedReserve(kind, send))?;
            let token = receive
                .await
                .map_err(|_| denied("Native worker stopped"))??;
            Ok(serde_json::json!(NativeOwnedEffectReservation { token }))
        }
        NativeOwnedEffectRequest::Begin { token } => {
            validate_effect_token(&token)?;
            let transport = transport.ok_or_else(|| denied("Native worker unavailable"))?;
            let (send, receive) = tokio::sync::oneshot::channel();
            transport.send(Command::OwnedBegin(token, send))?;
            receive
                .await
                .map_err(|_| denied("Native worker stopped"))??;
            Ok(serde_json::Value::Null)
        }
        NativeOwnedEffectRequest::Cleanup { token } => {
            validate_effect_token(&token)?;
            if let Some(transport) = transport {
                let (send, receive) = tokio::sync::oneshot::channel();
                transport.cleanup_owned(&token, send);
                receive
                    .await
                    .map_err(|_| denied("Native worker stopped"))??;
            }
            Ok(serde_json::Value::Null)
        }
    }
}

#[cfg(windows)]
fn ensure_verified_voice_route(transport: &ClientTransport) -> Result<(), DesktopCommandError> {
    if !transport.has_verified_voice_route() {
        return Err(denied(
            "Native voice controls require a verified local or paired Rio attachment",
        ));
    }
    Ok(())
}

fn parse_owned_effect_request(
    body: &tauri::ipc::InvokeBody,
) -> Result<NativeOwnedEffectRequest, DesktopCommandError> {
    use tauri::ipc::InvokeBody;

    let request = match body {
        InvokeBody::Json(args) => args.get("request"),
        InvokeBody::Raw(_) => None,
    };
    request
        .and_then(|value| NativeOwnedEffectRequest::deserialize(value).ok())
        .ok_or_else(|| invalid_effect_request("Invalid owned effect request"))
}

fn invalid_effect_request(message: &str) -> DesktopCommandError {
    DesktopCommandError::validation(DesktopErrorCode::ClientUnavailable, message)
}

#[cfg(any(windows, target_os = "macos", target_os = "ios", test))]
fn validate_effect_token(token: &str) -> Result<(), DesktopCommandError> {
    if token.strip_prefix("native-").is_some_and(|id| {
        !id.is_empty()
            && !id.starts_with('0')
            && id.bytes().all(|byte| byte.is_ascii_digit())
            && id.parse::<u64>().is_ok()
    }) {
        Ok(())
    } else {
        Err(invalid_effect_request("Invalid owned effect token"))
    }
}

#[tauri::command]
pub async fn client_start(
    state: State<'_, ClientState>,
    restore: Option<(String, u32)>,
) -> Result<ClientSnapshot, DesktopCommandError> {
    if let Some((attachment, generation)) = restore {
        #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
        return state.restore_general_attached(attachment, generation).await;
        #[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
        {
            let _ = (attachment, generation);
            return Err(denied("Native General restoration is unavailable"));
        }
    }
    state.start_attached().await
}
#[tauri::command]
pub async fn client_end(
    state: State<'_, ClientState>,
) -> Result<ClientSnapshot, DesktopCommandError> {
    state.end_attached().await
}
#[tauri::command]
pub async fn client_restart_conversation(
    window: tauri::Webview,
    state: State<'_, ClientState>,
    epoch: String,
    conversation_id: String,
) -> Result<ClientSnapshot, DesktopCommandError> {
    if window.label() != "main" {
        return Err(denied("Restart the conversation from the main window"));
    }
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    {
        let transport = state.transport.lock().clone();
        if let Some(transport) = transport {
            let (send, receive) = tokio::sync::oneshot::channel();
            transport.send(Command::RestartConversation(epoch, conversation_id, send))?;
            return receive
                .await
                .map_err(|_| denied("Rio did not confirm the restart"))?;
        }
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
    let _ = (state, epoch, conversation_id);
    Err(denied("Connect to a shared Rio conversation"))
}
#[tauri::command]
pub async fn client_select_voice(
    window: tauri::Webview,
    state: State<'_, ClientState>,
    epoch: String,
    conversation_id: String,
) -> Result<ClientSnapshot, DesktopCommandError> {
    if window.label() != "main" {
        return Err(denied("Select voice from the main window"));
    }
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    {
        let transport = state.transport.lock().clone();
        if let Some(transport) = transport {
            let (send, receive) = tokio::sync::oneshot::channel();
            transport.send(Command::SelectVoice(epoch, conversation_id, send))?;
            return receive
                .await
                .map_err(|_| denied("Rio did not confirm the voice selection"))?;
        }
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
    let _ = (state, epoch, conversation_id);
    Err(denied("Connect to a shared Rio conversation"))
}

#[cfg(not(target_os = "ios"))]
pub type IntegrationActivitySnapshot = (String, String, kiki_desktop_contracts::activity::Snapshot);

#[cfg(not(target_os = "ios"))]
#[tauri::command]
pub fn get_integration_activity(
    window: tauri::Webview,
) -> Result<Option<IntegrationActivitySnapshot>, DesktopCommandError> {
    if window.label() != "main" {
        return Err(denied("Read Rio activity from the main window"));
    }
    #[cfg(any(windows, target_os = "macos"))]
    {
        use tauri::Manager;
        Ok(window
            .try_state::<kiki_runtime::protected_rio_transport::ConversationRestart>()
            .and_then(|control| control.activity()))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    Ok(None)
}

#[tauri::command]
pub async fn client_activity<R: tauri::Runtime>(
    window: tauri::Webview<R>,
    epoch: String,
    conversation_id: String,
    operation: kiki_desktop_contracts::activity::Operation,
) -> Result<kiki_desktop_contracts::activity::Snapshot, DesktopCommandError> {
    if window.label() != "main" {
        return Err(denied("Change Rio activity from the main window"));
    }
    #[cfg(any(windows, target_os = "macos"))]
    {
        use tauri::Manager;
        if let Some(control) =
            window.try_state::<kiki_runtime::protected_rio_transport::ConversationRestart>()
        {
            if let Some(owner) = window.try_state::<ClientState>() {
                if let Some((change, revision)) =
                    requested_training_change(owner.training_owner(), &operation)
                {
                    if !control.activity().is_some_and(
                        |(display_epoch, display_conversation, view)| {
                            display_epoch == epoch
                                && display_conversation == conversation_id
                                && view.activity_revision.to_string() == revision
                        },
                    ) {
                        return Err(denied("The displayed Rio activity changed"));
                    }
                    return owner
                        .change_owned_training(
                            owner.inner.attachment_epoch(),
                            conversation_id,
                            change,
                            revision,
                        )
                        .await;
                }
            }
            return control
                .change_activity(&epoch, &conversation_id, operation)
                .await
                .map_err(|error| denied(&error.to_string()));
        }
    }
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    {
        use tauri::Manager;
        let Some(state) = window.try_state::<ClientState>() else {
            return Err(denied("Connect to a shared Rio conversation"));
        };
        if let Some((change, revision)) =
            requested_training_change(state.training_owner(), &operation)
        {
            return state
                .change_owned_training(epoch, conversation_id, change, revision)
                .await;
        }
        let transport = state.transport.lock().clone();
        if let Some(transport) = transport {
            let (send, receive) = tokio::sync::oneshot::channel();
            transport.send(Command::Activity(epoch, conversation_id, operation, send))?;
            return receive
                .await
                .map_err(|_| denied("Rio did not confirm the activity"))?;
        }
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
    let _ = (epoch, conversation_id, operation);
    Err(denied("Connect to a shared Rio conversation"))
}

#[cfg(not(target_os = "ios"))]
#[tauri::command]
pub async fn client_character(
    window: tauri::Webview,
    epoch: String,
    conversation_id: String,
    request: serde_json::Value,
    state: State<'_, ClientState>,
) -> Result<serde_json::Value, DesktopCommandError> {
    if window.label() != "main" {
        return Err(denied("Use Character from the main window"));
    }
    #[cfg(any(windows, target_os = "macos"))]
    {
        let transport = state
            .transport
            .lock()
            .clone()
            .ok_or_else(|| denied("Connect to Rio"))?;
        let (send, receive) = tokio::sync::oneshot::channel();
        transport.send(Command::Character(epoch, conversation_id, request, send))?;
        receive
            .await
            .map_err(|_| denied("Character session closed"))?
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (epoch, conversation_id, request, state);
        Err(denied("Character unavailable"))
    }
}

#[tauri::command]
pub async fn client_ptt(
    pressed: bool,
    state: State<'_, ClientState>,
) -> Result<ClientSnapshot, DesktopCommandError> {
    state.ptt_attached(pressed).await
}
#[cfg(target_os = "ios")]
#[tauri::command]
pub async fn client_select_device(
    kind: String,
    name: String,
    state: State<'_, ClientState>,
) -> Result<ClientSnapshot, DesktopCommandError> {
    state.select_attached(kind, name).await
}

#[cfg(not(target_os = "ios"))]
#[tauri::command]
pub async fn client_select_device(
    kind: String,
    name: String,
    state: State<'_, ClientState>,
    preferences: State<'_, crate::frontend_preferences::FrontendPreferences>,
) -> Result<ClientSnapshot, DesktopCommandError> {
    let input = match kind.as_str() {
        "input" => true,
        "output" => false,
        _ => return Err(denied("Invalid native device kind")),
    };
    let _selection = preferences.device_selection.lock().await;
    let snapshot = state.select_attached(kind, name).await?;
    let selected = if input {
        &snapshot.selected_input
    } else {
        &snapshot.selected_output
    };
    preferences
        .save_device(input, selected.clone())
        .map_err(|error| DesktopCommandError::state(DesktopErrorCode::DeploymentConfig, error))?;
    Ok(snapshot)
}

#[cfg(not(target_os = "ios"))]
pub(crate) fn command_allowed(command: &str, has_client: bool, role: ApplicationRole) -> bool {
    match command {
        "client_owned_effect" => {
            has_client
                && (cfg!(target_os = "macos")
                    || (cfg!(windows) && role == ApplicationRole::Frontend))
        }
        "client_character" => has_client && role == ApplicationRole::Frontend,
        "client_start"
        | "client_ptt"
        | "client_restart_conversation"
        | "client_select_voice"
        | "client_activity" => has_client && (!cfg!(windows) || role == ApplicationRole::Frontend),
        "get_bootstrap"
        | "save_deployment_mode"
        | "show_window"
        | "hide_window"
        | "log_frontend_error" => true,
        "rio_feedback"
        | "client_markdown_inspector"
        | "get_client_snapshot"
        | "client_command_confirmation_default"
        | "subscribe_native_state"
        | "read_native_state"
        | "unsubscribe_native_state"
        | "get_audio_status"
        | "client_connect"
        | "client_end"
        | "client_select_device"
        | "get_frontend_selection"
        | "save_frontend_view"
        | "observe_frontend_dcs"
        | "read_frontend_dcs"
        | "stop_frontend_dcs"
        | "open_frontend_settings"
        | "close_frontend_settings"
        | "select_local_integration_target"
        | "get_settings_presentation_visibility"
        | "general_settings_target"
        | "general_settings_request"
        | "conversation_prompt_settings"
        | "retire_settings_view" => has_client,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    #[test]
    fn client_state_target_identity_is_reused_when_returning_to_a_destination() {
        let state = ClientState::unavailable(String::new());
        let a = Endpoint::Tcp("127.0.0.1:7202".parse().unwrap());
        let b = Endpoint::Tcp("127.0.0.1:7203".parse().unwrap());
        let first_a = state.target_id(&a);
        assert_ne!(first_a, state.target_id(&b));
        assert_eq!(first_a, state.target_id(&a));
    }

    use super::*;
    #[test]
    fn malformed_owned_effect_invocations_return_structured_validation_errors() {
        use serde_json::json;
        use tauri::ipc::InvokeBody;

        for body in [
            InvokeBody::Json(json!({})),
            InvokeBody::Json(json!({"request": {"action": "begin", "token": 1}})),
            InvokeBody::Json(
                json!({"request": {"action": "reserve", "effect": "press", "extra": true}}),
            ),
            InvokeBody::Raw(vec![1]),
        ] {
            let error = parse_owned_effect_request(&body).unwrap_err();
            assert_eq!(
                serde_json::to_value(error).unwrap(),
                json!({"kind":"validation","code":"client_unavailable","message":"Invalid owned effect request"})
            );
        }
    }

    #[test]
    fn owned_effect_request_shapes_and_tokens_are_exact() {
        assert_eq!(serde_json::to_value(()).unwrap(), serde_json::Value::Null);
        assert!(serde_json::from_value::<NativeOwnedEffectRequest>(
            serde_json::json!({"action":"reserve","effect":"start"})
        )
        .is_ok());
        assert!(serde_json::from_value::<NativeOwnedEffectRequest>(
            serde_json::json!({"action":"reserve","effect":"press","token":"native-1"})
        )
        .is_err());
        assert!(serde_json::from_value::<NativeOwnedEffectRequest>(
            serde_json::json!({"action":"begin","token":1})
        )
        .is_err());
        assert!(serde_json::from_value::<NativeOwnedEffectRequest>(
            serde_json::json!({"action":"cleanup","token":"native-1"})
        )
        .is_ok());
        for invalid in [
            "",
            "native-0",
            "native-01",
            "native-x",
            "native-18446744073709551616",
        ] {
            assert!(validate_effect_token(invalid).is_err());
        }
        assert!(validate_effect_token("native-1").is_ok());
        assert_eq!(
            serde_json::to_value(NativeOwnedEffectReservation {
                token: "native-1".into()
            })
            .unwrap(),
            serde_json::json!({"token":"native-1"})
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires an idle account without a managed Rio"]
    fn local_connect_and_recover_leave_the_former_voice_socket_idle() {
        use crate::client_transport::MANAGED_LABEL;
        use std::os::unix::net::UnixListener;

        let root = tempfile::tempdir().unwrap();
        let legacy = root.path().join("control.sock");
        let listener = UnixListener::bind(&legacy).unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint_file = root.path().join("rio-endpoint.txt");
        for saved in [false, true] {
            let target = if saved {
                std::fs::write(&endpoint_file, legacy.to_str().unwrap()).unwrap();
                std::fs::read_to_string(&endpoint_file).unwrap()
            } else {
                Endpoint::local(legacy.clone()).label()
            };
            let state = ClientState::transport_fixture(target.clone());
            state
                .connect(
                    &target,
                    &endpoint_file,
                    Some((
                        legacy.clone(),
                        crate::frontend_preferences::InitialPreferences {
                            loaded: false,
                            input: None,
                            output: None,
                        },
                    )),
                )
                .unwrap();
            let worker = state.transport.lock().clone().unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let snapshot = worker.snapshot();
                if snapshot.recovery.contains("Run General Rio") {
                    assert_eq!(snapshot.endpoint, MANAGED_LABEL);
                    assert!(!snapshot.service_ready && !snapshot.authorized);
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "{}",
                    snapshot.recovery
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            worker.stop();
            assert_eq!(
                std::fs::read_to_string(&endpoint_file).unwrap(),
                MANAGED_LABEL
            );
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn malformed_endpoint_has_no_worker_device_inventory_or_socket_traffic() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let invalid = format!("tcp://{}/", listener.local_addr().unwrap());
        let state = ClientState::attached_configured(
            "/unused/private.sock".into(),
            Some(std::ffi::OsStr::new(&invalid)),
        );
        assert!(state.transport.lock().is_none());
        let snapshot = state.snapshot();
        assert!(snapshot.available_inputs.is_empty());
        assert!(snapshot.available_outputs.is_empty());
        assert!(snapshot.recovery.contains("KIKI_RIO_CLIENT_ENDPOINT"));
        assert!(state.start().is_err());
        assert_eq!(snapshot.endpoint, "Invalid KIKI_RIO_CLIENT_ENDPOINT");
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    #[test]
    fn connect_validates_before_storage_and_preserves_current_worker_on_failure() {
        let state = ClientState::with_inventory("original".into(), vec![], vec![]);
        let connect = |endpoint: &str, path: &std::path::Path| state.connect(endpoint, path, None);
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("endpoint.txt");
        std::fs::write(&path, "original configuration").unwrap();
        for invalid in [
            "",
            #[cfg(target_os = "ios")]
            "tls+v3://127.0.0.1:0",
            #[cfg(target_os = "ios")]
            "tls+v3://localhost:7202",
            "tcp://localhost:7202",
            "tcp://0.0.0.0:7202",
            "tcp://[::]:7202",
            "tcp://127.0.0.1:0",
            "tcp://127.0.0.1:7202/",
            "tcp://user@127.0.0.1:7202",
            "/tmp/control.sock",
        ] {
            let error = connect(invalid, &path).unwrap_err();
            assert!(!error.message.contains("KIKI_RIO_CLIENT_ENDPOINT"));
            assert!(!error.message.contains("Unix"));
            assert!(error.message.contains("numeric") && error.message.contains("nonzero port"));
            assert_eq!(state.snapshot().endpoint, "original");
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                "original configuration"
            );
            assert!(state.transport.lock().is_none());
        }
        let obstruction = root.path().join("file");
        std::fs::write(&obstruction, "not a directory").unwrap();
        assert!(connect("tcp://127.0.0.1:7202", &obstruction.join("endpoint")).is_err());
        assert!(state.transport.lock().is_none());
        assert_eq!(state.snapshot().endpoint, "original");
        state.inner.lock().restart_required = true;
        assert!(connect("tcp://127.0.0.1:7202", &path).is_err());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "original configuration"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn frontend_with_no_preferences_waits_for_explicit_connection() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("tcp://{}", listener.local_addr().unwrap());
        let state = ClientState::attach_with_devices(
            Endpoint::from(PathBuf::from("unused")),
            Some(std::ffi::OsStr::new(&endpoint)),
            Some(Default::default()),
        );
        assert_eq!(state.snapshot().endpoint, endpoint);
        assert!(state.transport.lock().is_none());
        assert!(!state.snapshot().input_ready);
        assert!(!state.snapshot().output_ready);
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn frontend_applies_both_saved_devices_to_a_replacement_inventory() {
        let state = ClientState::with_inventory(
            "configured".into(),
            vec!["input-a".into(), "input-b".into()],
            vec!["output-a".into(), "output-b".into()],
        );
        let mut snapshot = state.inner.lock();
        ClientState::apply_device_preferences(
            &mut snapshot,
            crate::frontend_preferences::InitialPreferences {
                loaded: true,
                input: Some("input-b".into()),
                output: Some("output-b".into()),
            },
        );
        assert_eq!(snapshot.selected_input.as_deref(), Some("input-b"));
        assert_eq!(snapshot.selected_output.as_deref(), Some("output-b"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn connect_replaces_with_fresh_hello_and_fences_retired_snapshots_without_start() {
        use std::io::{BufRead, BufReader, Write};
        let root = tempfile::tempdir().unwrap();
        let state = ClientState::with_inventory("original".into(), vec![], vec![]);
        let mut peers = Vec::new();
        let mut joins = Vec::new();
        for _ in 0..2 {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let endpoint = format!("tcp://{}", listener.local_addr().unwrap());
            let (send, receive) = std::sync::mpsc::channel();
            let peer = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(4)))
                    .unwrap();
                let mut reader = BufReader::new(socket.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let hello: serde_json::Value = serde_json::from_str(&line).unwrap();
                assert_eq!(hello["type"], "hello");
                assert_eq!(hello["version"], 2);
                let reply = serde_json::json!({"type":"hello_reply", "request_id":hello["request_id"], "version":2, "result":"ok", "mode":"general", "reason":"version_accepted"});
                writeln!(socket, "{reply}").unwrap();
                send.send(()).unwrap();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let value: serde_json::Value = serde_json::from_str(&line).unwrap();
                            assert_ne!(value["type"], "start", "Connect started an operation");
                            if value["type"] == "end" {
                                let reply = serde_json::json!({"type":"reply", "request_id":value["request_id"], "result":"ok", "operation_id":null, "reason":"ended"});
                                let _ = writeln!(socket, "{reply}");
                            }
                        }
                    }
                }
            });
            state
                .connect(&endpoint, &root.path().join("endpoint.txt"), None)
                .unwrap();
            receive
                .recv_timeout(std::time::Duration::from_secs(4))
                .unwrap();
            assert!(!state.snapshot().operation_active);
            assert!(!state.snapshot().ptt_pressed);
            assert_eq!(
                std::fs::read_to_string(root.path().join("endpoint.txt")).unwrap(),
                endpoint
            );
            if let Some(old) = peers.last() {
                let old: &Arc<ClientTransport> = old;
                old.test_set_endpoint("late old worker");
                assert_eq!(state.snapshot().endpoint, endpoint);
            }
            peers.push(state.transport.lock().as_ref().unwrap().clone());
            joins.push(peer);
        }
        state.transport.lock().as_ref().unwrap().retire();
        for peer in joins {
            peer.join().unwrap();
        }
    }

    #[cfg(target_os = "ios")]
    #[test]
    fn legacy_connect_saves_endpoint_after_retiring_protected_worker() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("rio-endpoint.txt");
        let protected = "tls+v3://127.0.0.1:7202";
        let state = ClientState::ready_fixture(protected.into(), false);
        let retired_path = path.clone();
        let old = ClientTransport::retiring_for_test(state.inner.clone(), true, move || {
            // Model the final successful authentication write before the worker exits.
            std::fs::write(retired_path, protected).unwrap();
        });
        *state.transport.lock() = Some(Arc::new(old));

        let legacy = "tcp://127.0.0.1:1";
        let selected = state.connect(legacy, &path, None).unwrap();
        state.transport.lock().as_ref().unwrap().retire();
        assert_eq!(selected.endpoint, legacy);
        assert_eq!(std::fs::read_to_string(path).unwrap(), legacy);
    }

    #[cfg(target_os = "ios")]
    #[test]
    fn legacy_connect_keeps_the_current_worker_when_endpoint_storage_fails() {
        for (old_endpoint, protected, failed_rename) in [
            ("tcp://127.0.0.1:7202", false, false),
            ("tcp://127.0.0.1:7202", false, true),
            ("tls+v3://127.0.0.1:7202", true, false),
        ] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("rio-endpoint.txt");
            let obstruction = if failed_rename {
                path.clone()
            } else {
                path.with_extension("pending")
            };
            std::fs::create_dir(obstruction).unwrap();
            let state = ClientState::ready_fixture(old_endpoint.into(), false);
            let old = Arc::new(ClientTransport::retiring_for_test(
                state.inner.clone(),
                protected,
                || {},
            ));
            *state.transport.lock() = Some(old.clone());

            let result = state.connect("tcp://127.0.0.1:1", &path, None);
            let retired = old.stopped.load(std::sync::atomic::Ordering::Acquire);
            old.retire();
            assert_eq!(
                result.unwrap_err().message,
                "Cannot save endpoint configuration; check application storage"
            );
            assert!(!retired, "storage failure retired {old_endpoint}");
        }
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    #[tokio::test]
    async fn end_after_actual_worker_exit_is_idempotent_and_reaps_before_recovery() {
        let state = ClientState::ready_fixture("retired".into(), false);
        state.inner.lock().operation_active = true;
        state.inner.lock().ptt_pressed = true;
        let transport = Arc::new(ClientTransport::finished_for_test(state.inner.clone()));
        *state.transport.lock() = Some(transport.clone());
        assert!(!transport.cleanup_complete()); // Finished, but still owned/unjoined.
        let (reply, _) = tokio::sync::oneshot::channel();
        let unavailable = transport.send(Command::Start(reply)).unwrap_err();
        assert_eq!(unavailable.code, DesktopErrorCode::ClientUnavailable);
        assert!(
            unavailable.message.contains("worker stopped"),
            "{}",
            unavailable.message
        );
        let cause = transport.snapshot().recovery;
        assert!(!cause.is_empty());
        for attempt in 0..2 {
            let ended = state
                .end_attached()
                .await
                .expect("End on a finished worker must be safe");
            assert!(!ended.operation_active && !ended.ptt_pressed);
            assert!(!ended.service_ready && !ended.input_ready && !ended.output_ready);
            assert_eq!(
                ended.recovery, cause,
                "End attempt {attempt} erased the causal reason"
            );
        }
        assert!(
            transport.cleanup_complete(),
            "finished worker was not reaped for explicit recovery"
        );
    }

    #[test]
    fn explicit_start_does_not_require_provider_readiness() {
        let state = ClientState::ready_fixture("remote".into(), false);
        state.inner.lock().provider_ready = false;
        assert!(state.start().unwrap().operation_active);
        assert!(state.ptt(true).is_err());
    }

    #[test]
    fn general_uses_bound_mode_without_core_and_unknown_mode_denies_controls() {
        let state = ClientState::ready_fixture("remote".into(), false);
        {
            let mut s = state.inner.lock();
            s.conversation_mode = Some(ConversationMode::General);
            s.core_applicable = Some(false);
        }
        let first = state.start().unwrap();
        assert_eq!(first.conversation_mode, Some(ConversationMode::General));
        assert_eq!(first.core_applicable, Some(false));
        assert!(!first.core_ready);
        assert!(!first.ptt_pressed);
        assert!(state.ptt(true).unwrap().ptt_pressed);
        state.end();
        assert!(state.start().unwrap().operation_generation > first.operation_generation);
        state.end();
        for (mode, applicable) in [
            (None, None),
            (Some(ConversationMode::General), Some(true)),
            (Some(ConversationMode::Training), Some(true)),
            (Some(ConversationMode::Dcs), Some(false)),
        ] {
            let mut s = state.inner.lock();
            s.conversation_mode = mode;
            s.core_applicable = applicable;
            drop(s);
            assert!(state.start().is_err());
            assert!(state.ptt(true).is_err());
        }
    }

    #[test]
    fn training_uses_bound_mode_without_core() {
        let state = ClientState::ready_fixture("remote".into(), false);
        {
            let mut snapshot = state.inner.lock();
            snapshot.conversation_mode = Some(ConversationMode::Training);
            snapshot.core_applicable = Some(false);
        }
        let started = state.start().unwrap();
        assert_eq!(started.conversation_mode, Some(ConversationMode::Training));
        assert!(!started.core_ready);
        assert!(state.ptt(true).unwrap().ptt_pressed);
        state.end();
    }

    #[test]
    fn fixture_operation_is_idempotent_and_ptt_is_explicit() {
        let state = ClientState::ready_fixture("remote".into(), false);
        assert!(state.ptt(true).is_err());
        let first = state.start().unwrap();
        assert!(!first.core_ready);
        assert_eq!(first.transcript[0].text, "fixture transcript");
        assert!(!first.ptt_pressed);
        assert_eq!(
            state.start().unwrap().operation_generation,
            first.operation_generation
        );
        assert!(state.ptt(true).unwrap().ptt_pressed);
        state.end();
        state.end();
        assert!(!state.snapshot().operation_active);
        assert!(state.start().unwrap().operation_generation > first.operation_generation);
        #[cfg(not(target_os = "ios"))]
        {
            state.close_for_restart();
            assert!(state.start().is_err());
            assert!(state.ptt(true).is_err());
        }
    }
    #[test]
    fn each_readiness_requirement_independently_denies_start_and_ptt() {
        for missing in ["service", "authorization", "input", "output"] {
            let state = ClientState::ready_fixture("remote".into(), false);
            let clear_readiness = |s: &mut ClientSnapshot| match missing {
                "service" => s.service_ready = false,
                "authorization" => s.authorized = false,
                "provider" => s.provider_ready = false,
                "input" => s.input_ready = false,
                "output" => s.output_ready = false,
                _ => unreachable!(),
            };
            clear_readiness(&mut state.inner.lock());
            assert!(state.start().is_err(), "Start admitted missing {missing}");
            let denied = state.snapshot();
            assert!(!denied.operation_active);
            assert_eq!(denied.operation_generation, 0);

            let state = ClientState::ready_fixture("remote".into(), false);
            let started = state.start().unwrap();
            clear_readiness(&mut state.inner.lock());
            assert!(state.ptt(true).is_err(), "PTT admitted missing {missing}");
            let denied = state.snapshot();
            assert!(!denied.ptt_pressed);
            assert!(denied.operation_active);
            assert_eq!(denied.operation_generation, started.operation_generation);
        }
    }
    #[cfg(not(target_os = "ios"))]
    #[test]
    fn production_is_unavailable_and_runtime_commands_are_denied() {
        let state = ClientState::unavailable("local".into());
        assert!(state.start().is_err());
        for command in [
            "start_core",
            "restart_rio",
            "get_settings",
            "open_settings_session",
            "close_settings_session",
            "settings_action",
            "wait_settings_disconnect",
            "configuration_update",
            "configuration_credential_replace",
            "configuration_credential_remove",
            "set_ptt_binding",
            "set_output_device",
            "set_lane_volume",
            "update_vr_preview",
            "get_core_state",
            "start_audio_capture",
            "simulate_ptt",
            "launch_preview",
            "unknown_command",
        ] {
            assert!(
                !command_allowed(command, true, ApplicationRole::Frontend),
                "{command}"
            );
            assert!(
                !command_allowed(command, false, ApplicationRole::Frontend),
                "{command}"
            );
        }
        for command in [
            "general_settings_target",
            "general_settings_request",
            "rio_feedback",
            "client_markdown_inspector",
            "open_frontend_settings",
            "close_frontend_settings",
            "select_local_integration_target",
            "client_select_device",
            "client_start",
            "client_end",
            "client_ptt",
        ] {
            assert!(
                command_allowed(command, true, ApplicationRole::Frontend),
                "{command}"
            );
        }
        assert!(!command_allowed(
            "client_start",
            false,
            ApplicationRole::Frontend
        ));
    }
    #[test]
    fn production_device_inventory_does_not_authorize_service_or_start() {
        let state = ClientState::with_inventory(
            "local".into(),
            vec!["mic-id".into()],
            vec!["speaker-id".into()],
        );
        let snapshot = state.snapshot();
        assert_eq!(
            snapshot.input_ready,
            !cfg!(target_os = "ios") && !snapshot.available_inputs.is_empty()
        );
        assert_eq!(
            snapshot.output_ready,
            !cfg!(target_os = "ios") && !snapshot.available_outputs.is_empty()
        );
        assert_eq!(
            snapshot.selected_input.as_ref(),
            snapshot.available_inputs.first()
        );
        assert_eq!(
            snapshot.selected_output.as_ref(),
            snapshot.available_outputs.first()
        );
        assert!(!snapshot.service_ready);
        assert_eq!(snapshot.input_ready, !cfg!(target_os = "ios"));
        assert_eq!(snapshot.output_ready, !cfg!(target_os = "ios"));
        assert!(!snapshot.operation_active);
        assert!(state.start().is_err());
    }
}
