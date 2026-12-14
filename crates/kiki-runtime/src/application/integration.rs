//! Product admission, configuration repair, and flight lifetime for Integration.
pub mod flight_note_store;

use super::{
    identity,
    settings_session::{
        SettingsAction, SettingsAdapters, SettingsOutcome, SettingsSession, SettingsSessionCode,
        SettingsSessionOwner,
    },
    DesktopApplication, HeadlessStartupError,
};
use crate::{
    configuration::{ConfigurationDocument, ConfigurationOwner, ConfigurationResource},
    event_bus::RuntimeEventBus,
    ux_events::UxEventSink,
};
use kiki_core::{config_registry::NetworkConfig, paths::AppPaths};
use std::sync::Arc;
use uuid::Uuid;

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
pub(crate) mod activity;
#[cfg(any(target_os = "macos", windows))]
mod administration;
#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
pub(crate) mod core_relay_write;
#[cfg(any(target_os = "macos", windows))]
mod frontend_observation;
#[cfg(any(target_os = "macos", windows))]
pub(crate) mod observation;
#[cfg(any(target_os = "macos", windows))]
pub use frontend_observation::observe_dcs;
mod frontend_settings;
#[cfg(feature = "gamepad")]
mod gamepad_settings;
pub use frontend_settings::FrontendSettings;

#[cfg(windows)]
#[derive(Clone, Copy)]
pub enum LifecycleControl {
    Hide,
    Quit,
    Status,
}

#[cfg(windows)]
pub type LifecycleDispatcher = Arc<
    dyn Fn(
            LifecycleControl,
        ) -> futures_util::future::BoxFuture<
            'static,
            Result<serde_json::Value, kiki_api::integration_admin::AdminError>,
        > + Send
        + Sync,
>;

/// Attach only to the selected committed identity, with conservative no-instance proof.
#[cfg(windows)]
pub async fn connect_lifecycle(
    paths: &AppPaths,
) -> Result<
    (Uuid, Option<kiki_api::integration_admin::AdminClient>),
    kiki_api::integration_admin::AdminError,
> {
    use kiki_api::integration_admin::{AdminClient, AdminError, Endpoint};
    use kiki_core::configuration_storage::IdentityRoot;
    let identity = identity::committed_identity(paths).map_err(|_| AdminError::Security)?;
    let credential = identity
        .admin_credential()
        .map_err(|_| AdminError::Security)?;
    let endpoint = Endpoint::new(&paths.root)?;
    let target = identity.target_id.to_string();
    let connect = || AdminClient::connect_commands(&endpoint, &target, &credential);
    match connect().await {
        Ok(client) => return Ok((identity.target_id, Some(client))),
        Err(AdminError::Unavailable) => {}
        Err(error) => return Err(error),
    }
    let root = IdentityRoot::inspect(&paths.root)
        .map_err(|_| AdminError::Security)?
        .ok_or(AdminError::Security)?;
    let _probe = root
        .probe_existing_writer()
        .map_err(|_| AdminError::Security)?
        .ok_or(AdminError::Unavailable)?;
    // A primary cannot start under the held exclusion. Recheck actual pipe absence.
    match connect().await {
        Err(AdminError::Unavailable) => Ok((identity.target_id, None)),
        Err(error) => Err(error),
        Ok(_) => Err(AdminError::Unavailable),
    }
}

pub fn local_target(paths: &AppPaths) -> Result<Uuid, identity::IdentityError> {
    Ok(identity::committed_identity(paths)?.target_id)
}

pub enum IntegrationAdmission {
    ActivatedExisting,
    Primary(IntegrationHost),
}

pub struct IntegrationHost {
    configuration: Arc<ConfigurationOwner>,
    settings: Arc<SettingsSessionOwner>,
    #[cfg(feature = "gamepad")]
    gamepad_application: Option<gamepad_settings::GamepadApplication>,
    #[cfg(any(target_os = "macos", windows))]
    administration: administration::Administration,
}

impl IntegrationHost {
    /// Only the existing desktop cleanup owner publishes after its full conjunction.
    /// This neither initiates cleanup nor changes transport/settings retirement order.
    #[cfg(windows)]
    pub fn publish_retirement(&self) -> Result<(), kiki_api::integration_admin::AdminError> {
        self.administration.publish_retirement()
    }

    #[cfg(windows)]
    pub fn set_lifecycle_dispatcher(&self, dispatch: LifecycleDispatcher) {
        self.administration.set_lifecycle_dispatcher(dispatch);
    }
    pub async fn admit(
        paths: &AppPaths,
        show: impl Fn() -> futures_util::future::BoxFuture<'static, bool> + Send + Sync + 'static,
    ) -> Result<IntegrationAdmission, Box<dyn std::error::Error>> {
        #[cfg(all(windows, feature = "audio-hardware"))]
        let adapters = {
            let mut adapters = SettingsAdapters::default();
            adapters.register_integration_audio().map_err(|error| {
                std::io::Error::other(format!(
                    "could not register Integration audio choices: {error:?}"
                ))
            })?;

            adapters
        };
        #[cfg(not(all(windows, feature = "audio-hardware")))]
        let adapters = SettingsAdapters::default();
        #[cfg(windows)]
        let adapters = {
            let mut adapters = adapters;
            adapters.register_vr_preview().map_err(|code| {
                std::io::Error::other(format!("VR preview adapter registration failed: {code:?}"))
            })?;
            adapters
        };
        #[cfg(feature = "gamepad")]
        let (adapters, gamepad_application) = {
            let mut adapters = adapters;
            let application = gamepad_settings::GamepadApplication::default();
            gamepad_settings::register(&mut adapters, application.clone()).map_err(|code| {
                std::io::Error::other(format!(
                    "gamepad settings adapter registration failed: {code:?}"
                ))
            })?;
            (adapters, Some(application))
        };
        Self::admit_inner(
            paths,
            show,
            adapters,
            #[cfg(feature = "gamepad")]
            gamepad_application,
        )
        .await
    }

    pub async fn admit_with_settings_adapters(
        paths: &AppPaths,
        show: impl Fn() -> futures_util::future::BoxFuture<'static, bool> + Send + Sync + 'static,
        adapters: SettingsAdapters,
    ) -> Result<IntegrationAdmission, Box<dyn std::error::Error>> {
        Self::admit_inner(
            paths,
            show,
            adapters,
            #[cfg(feature = "gamepad")]
            None,
        )
        .await
    }

    async fn admit_inner(
        paths: &AppPaths,
        show: impl Fn() -> futures_util::future::BoxFuture<'static, bool> + Send + Sync + 'static,
        adapters: SettingsAdapters,
        #[cfg(feature = "gamepad")] gamepad_application: Option<
            gamepad_settings::GamepadApplication,
        >,
    ) -> Result<IntegrationAdmission, Box<dyn std::error::Error>> {
        #[cfg(any(target_os = "macos", windows))]
        if administration::show_existing(paths).await? {
            return Ok(IntegrationAdmission::ActivatedExisting);
        }

        let (configuration, identity) = ConfigurationOwner::open_integration(paths)?;
        let settings = Arc::new(SettingsSessionOwner::new(adapters));
        #[cfg(any(target_os = "macos", windows))]
        let administration = match administration::Administration::bind(
            paths,
            configuration.clone(),
            settings.clone(),
            identity,
            show,
        ) {
            Ok(administration) => administration,
            Err(kiki_api::integration_admin::AdminError::CleanupUnconfirmed) => {
                // A failed startup exits with an error. Keep the root writer
                // held through process exit when endpoint custody is uncertain.
                quarantine_configuration(configuration);
                return Err(kiki_api::integration_admin::AdminError::CleanupUnconfirmed.into());
            }
            Err(error) => return Err(error.into()),
        };
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = (identity, show);

        Ok(IntegrationAdmission::Primary(Self {
            configuration,
            settings,
            #[cfg(feature = "gamepad")]
            gamepad_application,
            #[cfg(any(target_os = "macos", windows))]
            administration,
        }))
    }

    pub fn start(
        &self,
        sink: Arc<dyn UxEventSink>,
        bus: Arc<dyn RuntimeEventBus>,
    ) -> Result<Arc<DesktopApplication>, kiki_api::integration_admin::AdminError> {
        self.start_inner(
            sink,
            bus,
            #[cfg(all(windows, feature = "audio-hardware"))]
            None,
            #[cfg(all(target_os = "macos", feature = "audio-hardware"))]
            Some(super::DirectInputs {
                attachment_owner: None,
                protected: None,
                foreground: super::ForegroundSelection::Owned,
                endpoint: None,
                managed: None,
                #[cfg(test)]
                controls: None,
            }),
        )
    }

    /// Starts Windows cockpit voice with a connector that verifies each stream
    /// against the local management server before returning it and its instance ID.
    /// Only return NotFound for confirmed service absence. In that case startup
    /// can select the bundled foreground child or the existing legacy route.
    #[cfg(all(windows, feature = "audio-hardware"))]
    pub fn start_with_managed_rio<F, Fut>(
        &self,
        sink: Arc<dyn UxEventSink>,
        bus: Arc<dyn RuntimeEventBus>,
        connect: F,
    ) -> Result<Arc<DesktopApplication>, kiki_api::integration_admin::AdminError>
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = std::io::Result<(tokio::net::TcpStream, String)>>
            + Send
            + 'static,
    {
        let preference = std::env::var_os("KIKI_RIO_SUPERVISOR");
        self.start_inner(
            sink,
            bus,
            Some(super::DirectInputs {
                attachment_owner: None,
                protected: None,
                foreground: super::ForegroundSelection::for_integration(preference.as_deref()),
                endpoint: None,
                managed: Some(Arc::new(move || Box::pin(connect()))),
                #[cfg(test)]
                controls: None,
            }),
        )
    }

    /// Starts Integration with an explicitly selected protected Rio route.
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub fn start_with_protected_rio(
        &self,
        sink: Arc<dyn UxEventSink>,
        bus: Arc<dyn RuntimeEventBus>,
        connect: crate::protected_rio_transport::ProtectedRioConnector,
        restart: crate::protected_rio_transport::ConversationRestart,
    ) -> Result<Arc<DesktopApplication>, kiki_api::integration_admin::AdminError> {
        self.start_inner(
            sink,
            bus,
            Some(super::DirectInputs {
                attachment_owner: None,
                protected: Some((connect, restart)),
                foreground: super::ForegroundSelection::OnManagedAbsence,
                endpoint: None,
                managed: None,
                #[cfg(test)]
                controls: None,
            }),
        )
    }

    /// Start the real Integration lifecycle for the Windows native test child.
    #[doc(hidden)]
    #[cfg(all(windows, feature = "desktop-lifecycle-test"))]
    pub fn start_lifecycle_fixture(
        &self,
        sink: Arc<dyn UxEventSink>,
        bus: Arc<dyn RuntimeEventBus>,
    ) -> Result<Arc<DesktopApplication>, kiki_api::integration_admin::AdminError> {
        self.start_inner_with_configuration(
            sink,
            bus,
            super::StartupConfiguration::DesktopLifecycleFixture,
            #[cfg(feature = "audio-hardware")]
            None,
        )
    }

    fn start_inner(
        &self,
        sink: Arc<dyn UxEventSink>,
        bus: Arc<dyn RuntimeEventBus>,
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        direct_inputs: Option<super::DirectInputs>,
    ) -> Result<Arc<DesktopApplication>, kiki_api::integration_admin::AdminError> {
        self.start_inner_with_configuration(
            sink,
            bus,
            super::StartupConfiguration::GuardedIntegration,
            #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
            direct_inputs,
        )
    }

    fn start_inner_with_configuration(
        &self,
        sink: Arc<dyn UxEventSink>,
        bus: Arc<dyn RuntimeEventBus>,
        startup: super::StartupConfiguration,
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        direct_inputs: Option<super::DirectInputs>,
    ) -> Result<Arc<DesktopApplication>, kiki_api::integration_admin::AdminError> {
        let start = || {
            let application = Arc::new(DesktopApplication::start_integration(
                self.configuration.clone(),
                self.settings.clone(),
                sink,
                bus,
                startup,
                #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
                direct_inputs,
            ));
            self.settings.bind_application(&application);
            #[cfg(feature = "gamepad")]
            if let Some(slot) = &self.gamepad_application {
                let _ = slot.set(Arc::downgrade(&application));
            }
            application
        };
        #[cfg(any(target_os = "macos", windows))]
        {
            self.administration.start_application(start)
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            Ok(start())
        }
    }

    pub fn allows_settings(&self) -> bool {
        #[cfg(any(target_os = "macos", windows))]
        {
            self.administration.allows_settings()
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            true
        }
    }

    pub fn open_settings_view(
        &self,
        view_generation: u32,
    ) -> Result<SettingsSession, SettingsSessionCode> {
        self.settings
            .open_local(view_generation)
            .map(crate::application::settings_session::production_session)
    }

    pub fn settings_active(&self, session: Uuid) -> bool {
        self.allows_settings() && self.settings.local_active(session)
    }

    pub fn local_conversation_prompts(
        &self,
        session: Uuid,
        update: Option<kiki_core::conversation_prompts::ConversationPrompts>,
    ) -> Result<kiki_core::conversation_prompts::ConversationPrompts, &'static str> {
        if !self.allows_settings() || !self.settings.local_active(session) {
            return Err("Integration Settings is unavailable");
        }
        self.configuration.conversation_prompts(update)
    }

    pub async fn settings_request(
        &self,
        session: Uuid,
        action: SettingsAction,
    ) -> Result<SettingsOutcome, crate::configuration::ConfigurationError> {
        self.settings
            .local_request(session, &self.configuration, action)
            .await
    }

    pub fn retire_settings_view(&self, view_generation: Option<u32>) {
        self.settings.retire_local(view_generation);
    }

    pub fn close_settings_session(&self, session: Uuid) {
        self.settings.close_local(session);
    }

    /// Fence administration immediately and confirm owned task/socket retirement.
    #[cfg(windows)]
    pub fn retire(&self) -> impl std::future::Future<Output = bool> + '_ {
        self.settings.stop();
        #[cfg(any(target_os = "macos", windows))]
        let administration = self.administration.retire();
        async move {
            #[cfg(any(target_os = "macos", windows))]
            {
                let (transport, settings) =
                    tokio::join!(administration, self.settings.confirm_retirement());
                transport && settings
            }
            #[cfg(not(any(target_os = "macos", windows)))]
            {
                self.settings.confirm_retirement().await
            }
        }
    }
    #[cfg(not(windows))]
    pub async fn retire(&self) -> bool {
        self.settings.stop();
        #[cfg(target_os = "macos")]
        {
            let (transport, settings) = tokio::join!(
                self.administration.retire(),
                self.settings.confirm_retirement()
            );
            transport && settings
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.settings.confirm_retirement().await
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
fn quarantine_configuration(configuration: Arc<ConfigurationOwner>) {
    static QUARANTINE: std::sync::OnceLock<parking_lot::Mutex<Vec<Arc<ConfigurationOwner>>>> =
        std::sync::OnceLock::new();
    QUARANTINE
        .get_or_init(Default::default)
        .lock()
        .push(configuration);
}

pub(super) fn validate_resources(
    configuration: &ConfigurationOwner,
) -> Result<(NetworkConfig, String), HeadlessStartupError> {
    let migration = configuration.prepare_migration();
    let mut network = None;
    for entry in migration.resources {
        #[cfg(windows)]
        if entry.status == "migrated" && entry.durability_confirmed == Some(false) {
            return Err(HeadlessStartupError::Configuration(
                "durability_unconfirmed".into(),
            ));
        }
        let result = configuration.read(entry.resource.clone());
        if matches!(
            entry.resource,
            ConfigurationResource::AircraftBindings { .. }
        ) && entry.code.as_deref() == Some("invalid_resource")
            && result
                .as_ref()
                .is_err_and(|error| error.code == "invalid_request")
        {
            // A malformed aircraft profile stays visible and leaves its PTT unbound.
            continue;
        }
        let snapshot = result.map_err(|error| HeadlessStartupError::Configuration(error.code))?;
        if let ConfigurationDocument::RuntimeEnvironment(values) = snapshot.document {
            network = Some((
                NetworkConfig::from_admitted_environment(&values),
                kiki_core::config_registry::admitted_vosk_model_path(&values),
            ));
        }
        if entry.status == "blocked" {
            return Err(HeadlessStartupError::Configuration(
                entry.code.unwrap_or_else(|| "unavailable".into()),
            ));
        }
    }
    network.ok_or_else(|| HeadlessStartupError::Configuration("unavailable".into()))
}

#[cfg(all(test, windows, feature = "audio-hardware"))]
mod voice_lifecycle_tests;

#[cfg(all(test, windows))]
pub(crate) mod windows_tests {
    use super::*;
    use kiki_core::paths::AppMode;

    #[cfg(feature = "audio-hardware")]
    mod bundled_rio_startup;

    #[cfg(feature = "audio-hardware")]
    pub(super) async fn direct_runtime_host() -> (tempfile::TempDir, IntegrationHost) {
        direct_runtime_host_with_ports(None, None).await
    }

    #[cfg(feature = "audio-hardware")]
    async fn direct_runtime_host_with_ports(
        blocked_core_port: Option<u16>,
        configured_http_port: Option<u16>,
    ) -> (tempfile::TempDir, IntegrationHost) {
        let temp = crate::configuration::test_fixture::storage_test_directory();
        let root = temp.path().join("Kiki");
        let paths = AppPaths {
            config: root.join("config"),
            frontend_settings_root: root.join("frontend"),
            logs: root.join("logs"),
            dcs_backups: root.join("dcs-backups"),
            dcs_patcher: root.join("dcs-patcher"),
            runtime: root.join("runtime"),
            sessions: root.join("sessions"),
            mode: AppMode::Custom(root.clone()),
            root: root.clone(),
        };
        fixture::dir(&root);
        fixture::dir(&paths.config);
        let mut env = String::new();
        if let Some(port) = blocked_core_port {
            env.push_str(&format!("CORE_WS_PORT={port}\n"));
        }
        if let Some(port) = configured_http_port {
            env.push_str(&format!("CORE_HTTP_PORT={port}\n"));
        }
        if !env.is_empty() {
            fixture::write(&paths.env_file(), env.as_bytes());
        }
        identity::run_stopped_identity_action(&paths, identity::IdentityAction::InitializeLegacy)
            .unwrap();
        let IntegrationAdmission::Primary(host) =
            IntegrationHost::admit(&paths, || Box::pin(async { false }))
                .await
                .unwrap()
        else {
            panic!("primary expected");
        };
        if blocked_core_port.is_none() {
            host.configuration
                .fixture_ephemeral_core
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        (temp, host)
    }

    #[cfg(feature = "audio-hardware")]
    pub(super) fn bind_direct_tx4(handler: &crate::ptt::PttHandler) -> crate::ptt::JoystickButton {
        use crate::ptt::{JoystickButton, PttBinding, PttTxSlot};
        let button = JoystickButton {
            device_uuid: Some("direct-tx4".into()),
            device_name: "Direct TX4".into(),
            button_code: 14,
        };
        handler.set_binding(
            PttTxSlot::TX4,
            Some(PttBinding {
                button: button.clone(),
                display_name: "Direct TX4".into(),
            }),
        );
        button
    }

    #[cfg(feature = "audio-hardware")]
    async fn queue_legacy_fallback(controls: &crate::ptt::event_loop::DirectTestControls) {
        let fallback = controls.fallback_requests.lock().take().unwrap();
        fallback
            .send(kiki_speech::FallbackRequest {
                audio_samples: vec![123; 480],
                context: kiki_speech::FallbackContext {
                    session_id: "direct-selected-local-miss".into(),
                    recipient_class: kiki_speech::RecipientClass::Carrier,
                },
            })
            .await
            .unwrap();
    }

    #[cfg(feature = "audio-hardware")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn guarded_integration_direct_tx4_round_trips_through_keyless_rio() {
        use crate::application::{DirectInputs, HeadlessRetirement, HeadlessStartup};
        use crate::ptt::event_loop::{
            start_keyless_peer, DirectTestCommand, DirectTestControls, IntentReturningBackend,
            LocalCancelTestControls,
        };
        use std::time::Duration;
        use tokio::sync::{mpsc, Mutex};
        use tokio::time::timeout;

        const WAIT: Duration = Duration::from_secs(12);
        let Some(mut rio) = start_keyless_peer() else {
            return;
        };
        let endpoint = rio.endpoint();
        let (_temp, host) = direct_runtime_host().await;
        let (commands, command_rx) = mpsc::channel(2);
        let (observed, mut observations) = mpsc::unbounded_channel();
        let (_allow_media, media_permission) = tokio::sync::watch::channel(true);
        let app = host
            .start_inner(
                Arc::new(crate::headless::NullUxEventSink),
                Arc::new(crate::event_bus::LoggingEventBus),
                Some(DirectInputs {
                    attachment_owner: None,
                    protected: None,
                    foreground: crate::application::ForegroundSelection::Existing,
                    managed: None,
                    endpoint: Some(endpoint),
                    controls: Some(Arc::new(DirectTestControls {
                        commands: Arc::new(Mutex::new(command_rx)),
                        playback_sink: None,
                        observed,
                        allow_edges: media_permission.clone(),
                        allow_packets: media_permission.clone(),
                        allow_admission: media_permission.clone(),
                        allow_media: media_permission,
                        fallback_requests: parking_lot::Mutex::new(None),
                        fallback_url: format!("ws://{endpoint}/"),
                        bridge_url: None,
                        local_cancel: Some(Arc::new(LocalCancelTestControls {
                            backend: parking_lot::Mutex::new(Some(Box::new(
                                IntentReturningBackend::new(
                                    kiki_speech::RecognitionOutcome::Intent {
                                        id: "start conversation".into(),
                                        confidence: 1.0,
                                        raw_text: "start conversation".into(),
                                    },
                                ),
                            ))),
                            session_timeout: WAIT,
                            allow_timeout_watcher: tokio::sync::watch::channel(true).1,
                            before_edge: parking_lot::Mutex::new(None),
                            before_partial: parking_lot::Mutex::new(None),
                            cutoff_outcome: parking_lot::Mutex::new(None),
                        })),
                    })),
                }),
            )
            .unwrap();
        let startup = timeout(WAIT, app.startup()).await.unwrap();
        assert!(matches!(startup, HeadlessStartup::Ready), "{startup:?}");
        let wiring = app.wiring().unwrap();
        let mut samples = wiring
            .audio_capture
            .start_with_direct_test_callback()
            .unwrap();
        let handler = &wiring.ptt_handler;
        let button = bind_direct_tx4(handler);
        rio.wait_until_ready(&mut observations, WAIT)
            .await
            .unwrap_or_else(|failure| panic!("{failure}"));
        handler.on_joystick_button_down(&button).unwrap();
        samples(&[0.25; 4_800]);
        handler.on_joystick_button_up(&button);
        samples(&[]);
        let operation = timeout(WAIT, async {
            loop {
                let message = observations.recv().await.unwrap();
                if message["type"] == "status" {
                    if let Some(operation) = message["operation_id"].as_str() {
                        break operation.to_owned();
                    }
                }
            }
        })
        .await
        .expect("keyless Rio did not open the operation after Start");
        handler.on_joystick_button_down(&button).unwrap();
        samples(&[0.25; 960]);
        handler.on_joystick_button_up(&button);
        samples(&[]);
        timeout(WAIT, async {
            loop {
                let message = observations.recv().await.unwrap();
                if message["type"] == "output_audio" {
                    assert_eq!(message["operation_id"], operation);
                    break;
                }
            }
        })
        .await
        .expect("keyless Rio did not respond to committed TX4 PCM");
        commands.send(DirectTestCommand::End).await.unwrap();
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["reason"] != "operation_ended" {}
        })
        .await
        .expect("keyless Rio did not acknowledge End");
        assert_eq!(app.quit().wait().await, HeadlessRetirement::Complete);
        assert!(host.retire().await);
    }

    #[cfg(feature = "audio-hardware")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn guarded_integration_invalid_direct_target_keeps_capture_local() {
        use crate::application::{DirectInputs, HeadlessRetirement, HeadlessStartup};
        use crate::ptt::event_loop::DirectTestControls;
        use std::sync::atomic::Ordering;
        use std::time::Duration;
        use tokio::time::{sleep, timeout};

        let (_temp, host) = direct_runtime_host().await;
        let legacy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let legacy_fallback = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (_commands, command_rx) = tokio::sync::mpsc::channel(1);
        let (observed, mut observations) = tokio::sync::mpsc::unbounded_channel();
        let (_allow, allow_media) = tokio::sync::watch::channel(true);
        let (allow_edges, edge_permission) = tokio::sync::watch::channel(true);
        let controls = Arc::new(DirectTestControls {
            commands: Arc::new(tokio::sync::Mutex::new(command_rx)),
            playback_sink: None,
            observed,
            allow_edges: edge_permission,
            allow_packets: allow_media.clone(),
            allow_admission: allow_media.clone(),
            allow_media,
            fallback_requests: parking_lot::Mutex::new(None),
            fallback_url: format!("ws://{}/", legacy_fallback.local_addr().unwrap()),
            bridge_url: Some(format!("ws://{}/", legacy.local_addr().unwrap())),
            local_cancel: None,
        });
        let app = host
            .start_inner(
                Arc::new(crate::headless::NullUxEventSink),
                Arc::new(crate::event_bus::LoggingEventBus),
                Some(DirectInputs {
                    attachment_owner: None,
                    protected: None,
                    foreground: crate::application::ForegroundSelection::Existing,
                    managed: None,
                    endpoint: Some("127.0.0.1:0".parse().unwrap()),
                    controls: Some(controls.clone()),
                }),
            )
            .unwrap();
        let startup = timeout(Duration::from_secs(12), app.startup())
            .await
            .unwrap();
        assert!(matches!(startup, HeadlessStartup::Ready), "{startup:?}");
        let wiring = app.wiring().unwrap();
        let mut samples = wiring
            .audio_capture
            .start_with_direct_test_callback()
            .unwrap();
        let capturing = wiring.audio_capture.ptt_active_flag();
        let handler = &wiring.ptt_handler;
        let button = bind_direct_tx4(handler);
        handler.on_joystick_button_down(&button).unwrap();
        timeout(Duration::from_secs(2), async {
            while !capturing.load(Ordering::Acquire) {
                sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("local capture did not start");
        samples(&[0.25; 480]);
        allow_edges.send_replace(false);
        timeout(Duration::from_secs(2), async {
            while observations.recv().await.unwrap()["test_edges_paused"] != true {}
        })
        .await
        .unwrap();
        handler.release_all();
        samples(&[]);
        timeout(Duration::from_secs(2), async {
            while capturing.load(Ordering::Acquire) {
                sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("local retirement waited for unavailable release edge");
        allow_edges.send_replace(true);
        handler.on_joystick_button_down(&button).unwrap();
        timeout(Duration::from_secs(2), async {
            while !capturing.load(Ordering::Acquire) {
                sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("next local capture did not start");
        handler.on_joystick_button_up(&button);
        samples(&[]);
        queue_legacy_fallback(&controls).await;
        timeout(Duration::from_secs(2), async {
            while observations.recv().await.unwrap()["test_fallback_discarded"] != true {}
        })
        .await
        .unwrap();
        let (bridge, fallback) = tokio::join!(
            timeout(Duration::from_millis(100), legacy.accept()),
            timeout(Duration::from_millis(100), legacy_fallback.accept()),
        );
        assert!(bridge.is_err() && fallback.is_err());
        assert_eq!(app.quit().wait().await, HeadlessRetirement::Complete);
        assert!(host.retire().await);
    }

    #[cfg(feature = "audio-hardware")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn guarded_integration_cancels_matching_radio_in_both_orders() {
        use crate::application::{DirectInputs, HeadlessRetirement, HeadlessStartup};
        use crate::ptt::event_loop::{
            setup_jester_world, DirectTestControls, IntentReturningBackend,
            LocalCancelTestControls, PartialBarrier,
        };
        use crate::ptt::feedback_event::PttFeedbackEvent;
        use crate::ptt::{JoystickButton, PttBinding, PttTxSlot};
        use crate::runtime::rio_v3_attachment::{decode_pcm, Framed};
        use crate::ux_events::CollectingEventSink;
        use kiki_core::contracts::OverlayPayload;
        use kiki_speech::RecognitionOutcome;
        use serde_json::{json, Value};
        use std::time::Duration;
        use tokio::net::TcpListener;
        use tokio::sync::{mpsc, oneshot, watch};
        use tokio::time::{sleep, timeout};

        const WAIT: Duration = Duration::from_secs(12);
        const QUIET: Duration = Duration::from_millis(100);
        const DEADLINE: Duration = Duration::from_millis(750);
        const PARTIAL: &str = "prepared local partial";
        const OPERATION: &str = "0123456789abcdef0123456789abcdef";
        static PCM: [f32; 4_800] = [0.25; 4_800];
        async fn until(mut condition: impl FnMut() -> bool) {
            timeout(WAIT, async {
                while !condition() {
                    sleep(Duration::from_millis(1)).await;
                }
            })
            .await
            .unwrap();
        }
        fn events(sink: &CollectingEventSink, kind: &str) -> Vec<Value> {
            sink.events()
                .into_iter()
                .filter_map(|(_, payload)| (payload["kind"] == kind).then_some(payload))
                .collect()
        }
        async fn next(peer: &mut Framed) -> Value {
            timeout(WAIT, peer.read()).await.unwrap().unwrap()
        }

        let (_temp, host) = direct_runtime_host().await;
        let selected = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bridge = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fallback = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (_commands, command_rx) = mpsc::channel(1);
        let (observed, mut observations) = mpsc::unbounded_channel();
        let (_allow, allowed) = watch::channel(true);
        let (_watcher, watcher_allowed) = watch::channel(false);
        let (heard, mut heard_rx) = mpsc::unbounded_channel();
        let backend = IntentReturningBackend::new(RecognitionOutcome::Intent {
            id: "JESTER.RADAR_TWS".into(),
            confidence: 1.0,
            raw_text: "track while scan".into(),
        })
        .with_partial(PARTIAL)
        .observe_audio(heard);
        let backend_outcome = backend.outcome_handle();
        let (checking_edge, before_edge) = oneshot::channel();
        let (deliver_edge, wait_for_edge) = oneshot::channel();
        let (producer, cutoff_outcome) = oneshot::channel();
        let (partial_ready, prepared_partial) = oneshot::channel();
        let (partial_resume, resume_partial) = oneshot::channel();
        let (partial_handled, handled_partial) = oneshot::channel();
        let fixture = Arc::new(LocalCancelTestControls {
            backend: parking_lot::Mutex::new(Some(Box::new(backend))),
            session_timeout: DEADLINE,
            allow_timeout_watcher: watcher_allowed,
            before_edge: parking_lot::Mutex::new(Some((checking_edge, wait_for_edge))),
            before_partial: parking_lot::Mutex::new(Some(PartialBarrier {
                entered: partial_ready,
                resume: resume_partial,
                handled: partial_handled,
            })),
            cutoff_outcome: parking_lot::Mutex::new(Some(cutoff_outcome)),
        });
        let controls = Arc::new(DirectTestControls {
            commands: Arc::new(tokio::sync::Mutex::new(command_rx)),
            playback_sink: None,
            observed,
            allow_media: allowed.clone(),
            allow_edges: allowed.clone(),
            allow_packets: allowed.clone(),
            allow_admission: allowed,
            fallback_requests: parking_lot::Mutex::new(None),
            fallback_url: format!("ws://{}/", fallback.local_addr().unwrap()),
            bridge_url: Some(format!("ws://{}/", bridge.local_addr().unwrap())),
            local_cancel: Some(fixture.clone()),
        });
        let sink = Arc::new(CollectingEventSink::new());
        let app = host
            .start_inner(
                sink.clone(),
                Arc::new(crate::event_bus::LoggingEventBus),
                Some(DirectInputs {
                    attachment_owner: None,
                    protected: None,
                    foreground: crate::application::ForegroundSelection::Existing,
                    managed: None,
                    endpoint: Some(selected.local_addr().unwrap()),
                    controls: Some(controls),
                }),
            )
            .unwrap();
        assert!(matches!(
            timeout(WAIT, app.startup()).await.unwrap(),
            HeadlessStartup::Ready
        ));
        let (socket, _) = timeout(WAIT, selected.accept()).await.unwrap().unwrap();
        let mut peer = Framed::from_stream(socket);
        let hello = next(&mut peer).await;
        assert_eq!(hello["type"], "hello");
        peer.send(
            &json!({"type":"hello_reply","request_id":hello["request_id"],"version":3,
            "result":"ok","mode":"general","reason":"version_accepted"}),
        )
        .await
        .unwrap();
        assert_eq!(next(&mut peer).await["type"], "media_ready");
        peer.send(
            &json!({"type":"status","provider":"ready","core":"not_applicable",
            "operation_id":null,"input_active":false,"output_active":false,
            "reason":"connected","mode":"general"}),
        )
        .await
        .unwrap();
        peer.send(
            &json!({"type":"reply","request_id":2,"result":"ok","operation_id":null,
            "reason":"media_updated"}),
        )
        .await
        .unwrap();

        peer.send(&json!({"type":"status","provider":"ready","core":"not_applicable",
            "operation_id":"0123456789abcdef0123456789abcdef","next_utterance_id":1,
            "input_active":false,"output_active":false,"reason":"local_cancel_test","mode":"general"}))
            .await.unwrap();
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["reason"] != "local_cancel_test" {}
        })
        .await
        .unwrap();
        let wiring = app.wiring().unwrap();
        setup_jester_world(&wiring.world_model).await;
        let mut samples = wiring
            .audio_capture
            .start_with_direct_test_callback()
            .unwrap();
        let handler = &wiring.ptt_handler;
        let mut overlay = wiring.overlay_tx.subscribe();
        let mut feedback = wiring.feedback_tx.subscribe();
        let mut terminal = wiring.speech_handle.subscribe_session_terminal_events();
        let button = JoystickButton {
            device_name: "radio-test".into(),
            button_code: 1,
            device_uuid: None,
        };
        handler.set_binding(
            PttTxSlot::TX1,
            Some(PttBinding {
                button: button.clone(),
                display_name: "radio-test".into(),
            }),
        );

        handler.on_joystick_button_down(&button).unwrap();
        let first_epoch = handler.latest_direct_epoch();
        timeout(WAIT, before_edge).await.unwrap().unwrap();
        assert!(wiring.speech_handle.is_session_active());
        let first = events(&sink, "ptt_session_begin")[0]["session_id"].clone();
        samples(&PCM);
        let ordinary_pcm = timeout(WAIT, heard_rx.recv()).await.unwrap().unwrap();
        assert_eq!(
            timeout(WAIT, prepared_partial).await.unwrap().unwrap(),
            PARTIAL
        );
        handler.release_all();
        partial_resume.send(()).unwrap();
        assert!(!timeout(WAIT, handled_partial).await.unwrap().unwrap());
        assert!(events(&sink, "recognition_partial").is_empty());
        while let Ok(event) = overlay.try_recv() {
            assert!(
                !matches!(event, OverlayPayload::Subtitle { text, .. } if text.contains(PARTIAL))
            );
        }
        while let Ok(event) = feedback.try_recv() {
            assert!(
                !matches!(event, PttFeedbackEvent::RecognitionPartial { text, .. } if text == PARTIAL)
            );
        }
        deliver_edge.send(()).unwrap();
        until(|| !wiring.speech_handle.is_session_active()).await;
        sleep(DEADLINE + QUIET).await;
        assert!(
            events(&sink, "ptt_session_end").is_empty(),
            "producer ACK is still held"
        );
        assert!(
            terminal.borrow().is_none(),
            "cancel-first left its deadline armed"
        );
        assert!(events(&sink, "recognition_partial").is_empty());
        assert!(events(&sink, "recognition_final").is_empty());
        assert!(events(&sink, "tool_dispatched").is_empty());
        producer.send(true).unwrap();
        until(|| events(&sink, "ptt_session_end").len() == 1).await;
        let first_end = events(&sink, "ptt_session_end").remove(0);
        assert_eq!(first_end["session_id"], first);
        assert_eq!(first_end["timed_out"], false);
        handler.on_joystick_button_up(&button);
        while heard_rx.try_recv().is_ok() {}

        handler.on_joystick_button_down(&button).unwrap();
        until(|| wiring.speech_handle.is_session_active()).await;
        wiring
            .audio_capture
            .inject_tagged_pcm_for_test(first_epoch, -0.75);
        samples(&PCM);
        assert_eq!(
            timeout(WAIT, heard_rx.recv()).await.unwrap().unwrap(),
            ordinary_pcm
        );
        while let Ok(chunk) = heard_rx.try_recv() {
            assert!(chunk.iter().all(|sample| *sample >= -2_000));
        }
        timeout(WAIT, async {
            while !matches!(feedback.recv().await.unwrap(),
                PttFeedbackEvent::RecognitionPartial { text, .. } if text == PARTIAL)
            {}
        })
        .await
        .unwrap();
        timeout(WAIT, async {
            while !matches!(overlay.recv().await.unwrap(),
                OverlayPayload::Subtitle { text, .. } if text.contains(PARTIAL))
            {}
        })
        .await
        .unwrap();
        assert!(!events(&sink, "recognition_partial").is_empty());
        handler.on_joystick_button_up(&button);
        samples(&[]);
        until(|| events(&sink, "ptt_session_end").len() == 2).await;
        assert_eq!(events(&sink, "recognition_final").len(), 1);
        assert_eq!(events(&sink, "tool_dispatched").len(), 1);

        while let Ok(message) = observations.try_recv() {
            assert_ne!(message["test_fallback_discarded"], true);
        }
        *backend_outcome.lock().unwrap() = RecognitionOutcome::Unknown {
            raw_text: "unknown".into(),
        };
        handler.on_joystick_button_down(&button).unwrap();
        until(|| events(&sink, "ptt_session_begin").len() == 3).await;
        samples(&PCM);
        let expired = events(&sink, "ptt_session_begin")[2]["session_id"].clone();
        timeout(
            WAIT,
            terminal.wait_for(|event| {
                event
                    .as_ref()
                    .is_some_and(|event| json!(event.session_id) == expired)
            }),
        )
        .await
        .unwrap()
        .unwrap();
        let _ = wiring.speech_handle.health_check().await;
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["test_fallback_discarded"] != true {}
        })
        .await
        .unwrap();
        assert!(events(&sink, "ptt_session_end").len() == 2);
        handler.release_all();
        until(|| events(&sink, "ptt_session_end").len() == 3).await;
        let timeout_end = events(&sink, "ptt_session_end").remove(2);
        assert_eq!(timeout_end["session_id"], expired);
        assert_eq!(timeout_end["timed_out"], true);
        handler.on_joystick_button_up(&button);
        assert_eq!(events(&sink, "recognition_final").len(), 1);
        assert_eq!(events(&sink, "tool_dispatched").len(), 1);

        let (producer_failed, failed_outcome) = oneshot::channel();
        *fixture.cutoff_outcome.lock() = Some(failed_outcome);
        handler.on_joystick_button_down(&button).unwrap();
        until(|| wiring.speech_handle.is_session_active()).await;
        samples(&PCM);
        handler.release_all();
        producer_failed.send(false).unwrap();
        until(|| events(&sink, "ptt_session_end").len() == 4).await;
        handler.on_joystick_button_down(&button).unwrap();
        handler.on_joystick_button_up(&button);
        let (bridge_result, fallback_result, rio_result) = tokio::join!(
            timeout(QUIET, bridge.accept()),
            timeout(QUIET, fallback.accept()),
            timeout(QUIET, peer.read()),
        );
        assert!(bridge_result.is_err() && fallback_result.is_err() && rio_result.is_err());

        let tx4 = bind_direct_tx4(handler);
        peer.send(
            &json!({"type":"status","provider":"ready","core":"not_applicable",
            "operation_id":null,"input_active":false,"output_active":false,
            "reason":"cutoff_test_idle","mode":"general"}),
        )
        .await
        .unwrap();
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["reason"] != "cutoff_test_idle" {}
        })
        .await
        .unwrap();
        handler.on_joystick_button_down(&tx4).unwrap();
        let idle = handler.latest_direct_epoch();
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["test_edge_epoch"] != idle {}
        })
        .await
        .unwrap();
        assert!(
            !wiring.audio_capture.is_active(),
            "idle TX4 must not open local capture after a failed cutoff"
        );
        assert!(!wiring.speech_handle.is_session_active());
        assert_eq!(events(&sink, "ptt_session_begin").len(), 4);
        handler.on_joystick_button_up(&tx4);

        peer.send(&json!({"type":"status","provider":"ready","core":"not_applicable",
            "operation_id":OPERATION,"next_utterance_id":1,"input_active":false,"output_active":false,
            "reason":"cutoff_test_direct","mode":"general"})).await.unwrap();
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["reason"] != "cutoff_test_direct" {}
        })
        .await
        .unwrap();
        handler.on_joystick_button_down(&tx4).unwrap();
        let request = next(&mut peer).await;
        assert_eq!(request["type"], "utterance_start");
        peer.send(
            &json!({"type":"reply","request_id":request["request_id"],"result":"ok",
            "operation_id":OPERATION,"reason":"input_admitted"}),
        )
        .await
        .unwrap();
        samples(&[0.25; 480]);
        handler.on_joystick_button_up(&tx4);
        samples(&[]);
        let audio = next(&mut peer).await;
        assert_eq!(audio["type"], "input_audio");
        assert_eq!(
            decode_pcm(audio["pcm_base64"].as_str().unwrap()).unwrap(),
            vec![8191; 480]
        );
        let end = next(&mut peer).await;
        assert_eq!(end["type"], "utterance_end");
        assert_eq!(end["final_samples"], 480);
        drop(peer);
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["test_disconnected"] != true {}
        })
        .await
        .unwrap();
        handler.on_joystick_button_down(&tx4).unwrap();
        let disconnected = handler.latest_direct_epoch();
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["test_edge_epoch"] != disconnected {}
        })
        .await
        .unwrap();
        assert!(
            !wiring.audio_capture.is_active(),
            "disconnected TX4 must not open local capture after a failed cutoff"
        );
        handler.on_joystick_button_up(&tx4);
        assert!(!wiring.speech_handle.is_session_active());
        assert_eq!(events(&sink, "ptt_session_begin").len(), 4);
        assert_eq!(events(&sink, "ptt_session_end").len(), 4);
        assert_eq!(events(&sink, "recognition_final").len(), 1);
        assert_eq!(events(&sink, "tool_dispatched").len(), 1);
        while let Ok(message) = observations.try_recv() {
            assert_ne!(message["test_fallback_discarded"], true);
        }
        assert_eq!(app.quit().wait().await, HeadlessRetirement::Complete);
        assert!(host.retire().await);
    }

    #[cfg(feature = "audio-hardware")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn guarded_integration_routes_local_start_and_radio_on_the_selected_peer() {
        use crate::application::{DirectInputs, HeadlessRetirement, HeadlessStartup};
        use crate::ptt::event_loop::{
            jester_radio_snapshot, setup_jester_radios, setup_jester_world, DirectTestControls,
            IntentReturningBackend, LocalCancelTestControls,
        };
        use crate::ptt::{JoystickButton, PttBinding, PttTxSlot};
        use crate::runtime::rio_v3_attachment::{decode_pcm, Framed};
        use crate::ux_events::CollectingEventSink;
        use kiki_speech::RecognitionOutcome;
        use serde_json::{json, Value};
        use std::time::Duration;
        use tokio::net::TcpListener;
        use tokio::sync::{mpsc, oneshot, watch};
        use tokio::time::{sleep, timeout};

        const WAIT: Duration = Duration::from_secs(12);
        const QUIET: Duration = Duration::from_millis(100);
        const RECOGNITION_TIMEOUT: Duration = Duration::from_millis(750);
        const OPERATION: &str = "0123456789abcdef0123456789abcdef";

        async fn observe(
            observations: &mut mpsc::UnboundedReceiver<Value>,
            predicate: impl Fn(&Value) -> bool,
        ) -> Value {
            timeout(WAIT, async {
                loop {
                    let message = observations.recv().await.unwrap();
                    if predicate(&message) {
                        return message;
                    }
                }
            })
            .await
            .unwrap()
        }

        async fn next(peer: &mut Framed) -> Value {
            timeout(WAIT, peer.read()).await.unwrap().unwrap()
        }

        async fn direct_result(peer: &mut Framed, id: u32, expected: &[i16]) {
            let mut pcm = Vec::new();
            loop {
                let frame = next(peer).await;
                assert_eq!(frame["utterance_id"], id);
                match frame["type"].as_str() {
                    Some("input_audio") => {
                        assert_eq!(frame["start_sample"], pcm.len());
                        pcm.extend(decode_pcm(frame["pcm_base64"].as_str().unwrap()).unwrap());
                    }
                    Some("utterance_end") => {
                        assert_eq!(frame["final_samples"], expected.len());
                        assert_eq!(pcm, expected);
                        return;
                    }
                    _ => panic!("unexpected media frame: {frame:?}"),
                }
            }
        }

        let (_temp, host) = direct_runtime_host().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let legacy_bridge = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let legacy_fallback = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = listener.local_addr().unwrap();
        let (_commands, commands) = mpsc::channel(1);
        let (observed, mut observations) = mpsc::unbounded_channel();
        let (_allow, allowed) = watch::channel(true);
        let (allow_packets, packets_allowed) = watch::channel(true);
        let (watcher_gate, watcher_allowed) = watch::channel(false);
        let (allow_edges, edges_allowed) = watch::channel(true);
        let (heard, mut heard_rx) = mpsc::unbounded_channel();
        let unknown = RecognitionOutcome::Unknown {
            raw_text: "[unk]".into(),
        };
        let backend = IntentReturningBackend::new(unknown.clone()).observe_audio(heard);
        let outcome = backend.outcome_handle();
        let end_gate = backend.end_gate();
        let sink = Arc::new(CollectingEventSink::new());
        let app = host
            .start_inner(
                sink.clone(),
                Arc::new(crate::event_bus::LoggingEventBus),
                Some(DirectInputs {
                    attachment_owner: None,
                    protected: None,
                    foreground: crate::application::ForegroundSelection::Existing,
                    managed: None,
                    endpoint: Some(endpoint),
                    controls: Some(Arc::new(DirectTestControls {
                        commands: Arc::new(tokio::sync::Mutex::new(commands)),
                        playback_sink: None,
                        observed,
                        allow_edges: edges_allowed,
                        allow_packets: packets_allowed,
                        allow_admission: allowed.clone(),
                        allow_media: allowed.clone(),
                        fallback_requests: parking_lot::Mutex::new(None),
                        fallback_url: format!("ws://{}/", legacy_fallback.local_addr().unwrap()),
                        bridge_url: Some(format!("ws://{}/", legacy_bridge.local_addr().unwrap())),
                        local_cancel: Some(Arc::new(LocalCancelTestControls {
                            backend: parking_lot::Mutex::new(Some(Box::new(backend))),
                            session_timeout: RECOGNITION_TIMEOUT,
                            allow_timeout_watcher: watcher_allowed,
                            before_edge: parking_lot::Mutex::new(None),
                            before_partial: parking_lot::Mutex::new(None),
                            cutoff_outcome: parking_lot::Mutex::new(None),
                        })),
                    })),
                }),
            )
            .unwrap();
        assert!(matches!(
            timeout(WAIT, app.startup()).await.unwrap(),
            HeadlessStartup::Ready
        ));
        let (socket, _) = timeout(WAIT, listener.accept()).await.unwrap().unwrap();
        let mut peer = Framed::from_stream(socket);
        let hello = next(&mut peer).await;
        peer.send(
            &json!({"type":"hello_reply","request_id":hello["request_id"],
            "version":3,"result":"ok","mode":"general","reason":"version_accepted"}),
        )
        .await
        .unwrap();
        assert_eq!(next(&mut peer).await["type"], "media_ready");
        peer.send(&json!({"type":"reply","request_id":2,"result":"ok",
            "operation_id":null,"reason":"media_updated"}))
            .await
            .unwrap();
        peer.send(
            &json!({"type":"status","provider":"ready","core":"not_applicable",
            "operation_id":null,"input_active":false,"output_active":false,
            "reason":"local_routing_idle","mode":"general"}),
        )
        .await
        .unwrap();
        observe(&mut observations, |message| {
            message["reason"] == "local_routing_idle"
        })
        .await;
        let wiring = app.wiring().unwrap();
        setup_jester_radios(&wiring.world_model, 2).await;
        let mut samples = wiring
            .audio_capture
            .start_with_direct_test_callback()
            .unwrap();
        let handler = &wiring.ptt_handler;
        let tx4 = bind_direct_tx4(handler);
        let tx1 = JoystickButton {
            device_name: "local-routing-radio".into(),
            button_code: 2,
            device_uuid: None,
        };
        handler.set_binding(
            PttTxSlot::TX1,
            Some(PttBinding {
                button: tx1.clone(),
                display_name: tx1.device_name.clone(),
            }),
        );
        let tx2 = JoystickButton {
            device_name: "local-routing-radio".into(),
            button_code: 3,
            device_uuid: None,
        };
        handler.set_binding(
            PttTxSlot::TX2,
            Some(PttBinding {
                button: tx2.clone(),
                display_name: tx2.device_name.clone(),
            }),
        );
        let local_command = RecognitionOutcome::Intent {
            id: "JESTER.RADAR_TWS".into(),
            confidence: 1.0,
            raw_text: "track while scan".into(),
        };
        *outcome.lock().unwrap() = local_command.clone();
        let telemetry_write = wiring.world_model.write().await;
        handler.on_joystick_button_down(&tx1).unwrap();
        let before_start = handler.latest_direct_epoch();
        observe(&mut observations, |message| {
            message["test_edge_epoch"] == before_start
        })
        .await;
        assert!(sink
            .events()
            .iter()
            .any(|(_, value)| value["kind"] == "ptt_session_begin"));
        samples(&[0.25; 4_800]);
        timeout(WAIT, heard_rx.recv()).await.unwrap().unwrap();
        drop(telemetry_write);
        handler.on_joystick_button_up(&tx1);
        samples(&[]);
        timeout(WAIT, async {
            while !sink
                .events()
                .iter()
                .any(|(_, value)| value["kind"] == "tool_dispatched")
            {
                sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        assert!(timeout(QUIET, peer.read()).await.is_err());

        for (pcm, value, accepted) in [
            (
                0.0,
                RecognitionOutcome::Intent {
                    id: "start conversation".into(),
                    confidence: 1.0,
                    raw_text: "start conversation".into(),
                },
                false,
            ),
            (0.25, unknown.clone(), false),
            (
                0.25,
                RecognitionOutcome::Intent {
                    id: "start conversation".into(),
                    confidence: 0.1,
                    raw_text: "start conversation".into(),
                },
                false,
            ),
            (
                0.25,
                RecognitionOutcome::Intent {
                    id: "start conversation".into(),
                    confidence: 1.0,
                    raw_text: "start conversation".into(),
                },
                true,
            ),
        ] {
            *outcome.lock().unwrap() = value;
            handler.on_joystick_button_down(&tx4).unwrap();
            let epoch = handler.latest_direct_epoch();
            observe(&mut observations, |message| {
                message["test_edge_epoch"] == epoch
            })
            .await;
            samples(&[pcm; 4_800]);
            handler.on_joystick_button_up(&tx4);
            samples(&[]);
            let result = observe(&mut observations, |message| {
                message["test_local_start_epoch"] == epoch
            })
            .await;
            assert_eq!(result["test_local_start_matched"], accepted);
            if !accepted {
                assert!(timeout(QUIET, peer.read()).await.is_err());
            }
        }
        let start = next(&mut peer).await;
        assert_eq!(start["type"], "start");
        assert!(
            timeout(QUIET, peer.read()).await.is_err(),
            "idle PCM or a duplicate Start escaped"
        );
        allow_packets.send_replace(false);
        observe(&mut observations, |message| {
            message["test_packets_paused"] == true
        })
        .await;
        handler.on_joystick_button_down(&tx4).unwrap();
        let old_idle = handler.latest_direct_epoch();
        observe(&mut observations, |message| {
            message["test_edge_epoch"] == old_idle
        })
        .await;
        samples(&[-0.5; 960]);
        handler.on_joystick_button_up(&tx4);
        samples(&[]);
        peer.send(
            &json!({"type":"reply","request_id":start["request_id"],"result":"ok",
            "operation_id":OPERATION,"reason":"operation_started"}),
        )
        .await
        .unwrap();
        peer.send(
            &json!({"type":"status","provider":"ready","core":"not_applicable",
            "operation_id":OPERATION,"next_utterance_id":1,"input_active":false,
            "output_active":false,"reason":"local_routing_active","mode":"general"}),
        )
        .await
        .unwrap();
        observe(&mut observations, |message| {
            message["reason"] == "local_routing_active"
        })
        .await;
        allow_packets.send_replace(true);

        while heard_rx.try_recv().is_ok() {}
        *outcome.lock().unwrap() = local_command.clone();
        let (entered, release_entered) = oneshot::channel();
        let (resume, release_resume) = oneshot::channel();
        *end_gate.lock() = Some((entered, release_resume));
        allow_edges.send_replace(false);
        observe(&mut observations, |message| {
            message["test_edges_paused"] == true
        })
        .await;
        handler.on_joystick_button_down(&tx1).unwrap();
        let radio_epoch = handler.latest_direct_epoch();
        samples(&[0.125; 960]);
        allow_edges.send_replace(true);
        observe(&mut observations, |message| {
            message["test_edge_epoch"] == radio_epoch
        })
        .await;
        samples(&[0.25; 4_800]);
        let first_local = timeout(WAIT, heard_rx.recv()).await.unwrap().unwrap();
        assert!(first_local.iter().any(|sample| *sample > 3_000));
        assert!(first_local.iter().all(|sample| *sample < 6_000));
        handler.on_joystick_button_up(&tx1);
        samples(&[]);
        timeout(WAIT, release_entered).await.unwrap().unwrap();
        handler.on_joystick_button_down(&tx4).unwrap();
        wiring
            .audio_capture
            .inject_tagged_pcm_for_test(u64::MAX, -0.75);
        samples(&[0.625; 960]);
        handler.on_joystick_button_up(&tx4);
        samples(&[]);
        let direct = next(&mut peer).await;
        assert_eq!(direct["type"], "utterance_start");
        assert_eq!(direct["context"]["ptt_channel"]["channel"], "TX4");
        assert!(timeout(QUIET, peer.read()).await.is_err());
        peer.send(
            &json!({"type":"reply","request_id":direct["request_id"],"result":"ok",
            "operation_id":OPERATION,"reason":"input_admitted"}),
        )
        .await
        .unwrap();
        direct_result(&mut peer, 1, &[20479; 960]).await;
        let pcm = std::iter::from_fn(|| heard_rx.try_recv().ok())
            .flatten()
            .fold(first_local, |mut samples, sample| {
                samples.push(sample);
                samples
            });
        let mut resampler = kiki_speech::resampler::ResamplerState::new();
        let expected: Vec<_> = [[4095; 480], [4095; 480]]
            .into_iter()
            .chain(std::iter::repeat_n([8191; 480], 10))
            .flat_map(|chunk| {
                kiki_speech::resampler::resample_24k_to_16k_stateful(&mut resampler, &chunk)
            })
            .collect();
        assert_eq!(
            pcm, expected,
            "only complete, ordered TX1 PCM belongs to its recognizer"
        );

        let radio_snapshot = wiring.world_model.read().await;
        assert!(
            crate::ptt::event_loop::resolve_press_context_from_model(
                PttTxSlot::TX2,
                Some(&radio_snapshot),
            )
            .has_listener
        );
        handler.on_joystick_button_down(&tx2).unwrap();
        drop(radio_snapshot);
        let tx2_epoch = handler.latest_direct_epoch();
        observe(&mut observations, |message| {
            message["test_edge_epoch"] == tx2_epoch && message["test_edge_released"] == false
        })
        .await;
        samples(&[0.375; 960]);
        handler.on_joystick_button_up(&tx2);
        samples(&[]);
        observe(&mut observations, |message| {
            message["test_finished_epoch"] == tx2_epoch
        })
        .await;
        resume.send(()).unwrap();
        let tx2_audio = timeout(WAIT, heard_rx.recv()).await.unwrap().unwrap();
        assert!(tx2_audio.iter().any(|sample| *sample > 10_000));
        timeout(WAIT, async {
            while sink
                .events()
                .iter()
                .filter(|(_, value)| value["kind"] == "tool_dispatched")
                .count()
                < 3
            {
                sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        assert!(timeout(QUIET, peer.read()).await.is_err());

        // A queued, previously valid press cannot survive withdrawal, and a
        // fresh press after withdrawal is unknown rather than a tuned radio.
        allow_edges.send_replace(false);
        observe(&mut observations, |message| {
            message["test_edges_paused"] == true
        })
        .await;
        handler.on_joystick_button_down(&tx1).unwrap();
        let withdrawn = handler.latest_direct_epoch();
        wiring.world_model.write().await.withdraw_context(false);
        allow_edges.send_replace(true);
        observe(&mut observations, |message| {
            message["test_edge_epoch"] == withdrawn
        })
        .await;
        handler.on_joystick_button_up(&tx1);
        observe(&mut observations, |message| {
            message["test_edge_epoch"] == withdrawn && message["test_edge_released"] == true
        })
        .await;
        let no_listener_feedback = || {
            sink.events()
                .into_iter()
                .filter(|(_, value)| value["message"] == "No listener on this frequency")
                .count()
        };
        let previous_feedback = no_listener_feedback();
        handler.on_joystick_button_down(&tx1).unwrap();
        let unknown_epoch = handler.latest_direct_epoch();
        observe(&mut observations, |message| {
            message["test_edge_epoch"] == unknown_epoch
        })
        .await;
        assert_eq!(no_listener_feedback(), previous_feedback);
        handler.on_joystick_button_up(&tx1);
        observe(&mut observations, |message| {
            message["test_edge_epoch"] == unknown_epoch && message["test_edge_released"] == true
        })
        .await;

        let mut no_listener = jester_radio_snapshot(2);
        no_listener.recipients.clear();
        wiring
            .world_model
            .write()
            .await
            .update_from_vaicom(&no_listener);
        handler.on_joystick_button_down(&tx1).unwrap();
        let no_listener_epoch = handler.latest_direct_epoch();
        observe(&mut observations, |message| {
            message["test_edge_epoch"] == no_listener_epoch
        })
        .await;
        assert_eq!(no_listener_feedback(), previous_feedback + 1);
        handler.on_joystick_button_up(&tx1);
        observe(&mut observations, |message| {
            message["test_edge_epoch"] == no_listener_epoch && message["test_edge_released"] == true
        })
        .await;

        // At physical down there is no listener. Tuning one before dispatch
        // cannot make those samples eligible for recognition or fallback.
        allow_edges.send_replace(false);
        observe(&mut observations, |message| {
            message["test_edges_paused"] == true
        })
        .await;
        handler.on_joystick_button_down(&tx1).unwrap();
        let retuned_epoch = handler.latest_direct_epoch();
        setup_jester_world(&wiring.world_model).await;
        *outcome.lock().unwrap() = unknown.clone();
        samples(&[0.25; 4_800]);
        allow_edges.send_replace(true);
        observe(&mut observations, |message| {
            message["test_edge_epoch"] == retuned_epoch && message["test_edge_released"] == false
        })
        .await;
        assert_eq!(
            wiring
                .world_model
                .read()
                .await
                .validation_context()
                .active_tx,
            kiki_api::world_model::ActiveTx::None
        );
        handler.on_joystick_button_up(&tx1);
        samples(&[]);
        observe(&mut observations, |message| {
            message["test_edge_epoch"] == retuned_epoch && message["test_edge_released"] == true
        })
        .await;
        timeout(WAIT, async {
            while wiring
                .world_model
                .read()
                .await
                .validation_context()
                .active_tx
                != kiki_api::world_model::ActiveTx::None
            {
                sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        assert!(timeout(QUIET, peer.read()).await.is_err());
        assert_eq!(
            sink.events()
                .iter()
                .filter(|(_, value)| value["kind"] == "ptt_session_begin")
                .count(),
            3
        );
        while heard_rx.try_recv().is_ok() {}

        *outcome.lock().unwrap() = RecognitionOutcome::Error("scripted backend failure".into());
        let radio_snapshot = wiring.world_model.read().await;
        let press_context = crate::ptt::event_loop::resolve_press_context_from_model(
            PttTxSlot::TX1,
            Some(&radio_snapshot),
        );
        assert!(press_context.has_listener);
        handler.on_joystick_button_down(&tx1).unwrap();
        drop(radio_snapshot);
        let error_epoch = handler.latest_direct_epoch();
        observe(&mut observations, |message| {
            message["test_edge_epoch"] == error_epoch
        })
        .await;
        let sessions: Vec<_> = sink
            .events()
            .into_iter()
            .filter_map(|(_, value)| {
                (value["kind"] == "ptt_session_begin").then(|| value["session_id"].clone())
            })
            .collect();
        assert_eq!(
            sessions.len(),
            4,
            "the scripted Error requires a new radio session"
        );
        let error_session = &sessions[3];
        assert!(!sessions[..3].contains(error_session));
        samples(&[0.3125; 4_800]);
        let observed = timeout(WAIT, heard_rx.recv()).await.unwrap().unwrap();
        let expected = kiki_speech::resampler::resample_24k_to_16k_stateful(
            &mut kiki_speech::resampler::ResamplerState::new(),
            &[10_239; 480],
        );
        assert_eq!(observed, expected);
        handler.on_joystick_button_up(&tx1);
        samples(&[]);
        timeout(WAIT, async {
            while sink.events().iter().all(|(_, value)| {
                !(value["kind"] == "ptt_session_end"
                    && value["session_id"] == *error_session
                    && value["timed_out"] == false)
            }) {
                sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        assert!(
            timeout(QUIET, peer.read()).await.is_err(),
            "recognizer error sent fallback"
        );
        while heard_rx.try_recv().is_ok() {}

        for (id, busy) in [(2, false), (3, true)] {
            let slow_release = if busy {
                None
            } else {
                let (entered, entered_rx) = oneshot::channel();
                let (resume, resume_rx) = oneshot::channel();
                *end_gate.lock() = Some((entered, resume_rx));
                Some((entered_rx, resume))
            };
            *outcome.lock().unwrap() = unknown.clone();
            handler.on_joystick_button_down(&tx1).unwrap();
            let epoch = handler.latest_direct_epoch();
            observe(&mut observations, |message| {
                message["test_edge_epoch"] == epoch
            })
            .await;
            samples(&[0.125; 2_400]);
            samples(&[0.25; 2_400]);
            timeout(WAIT, async {
                while heard_rx.recv().await.unwrap().is_empty() {}
            })
            .await
            .unwrap();
            handler.on_joystick_button_up(&tx1);
            samples(&[]);
            if let Some((entered, resume)) = slow_release {
                timeout(WAIT, entered).await.unwrap().unwrap();
                sleep(Duration::from_millis(1_100)).await;
                resume.send(()).unwrap();
            }
            let fallback = next(&mut peer).await;
            assert_eq!(fallback["type"], "utterance_start");
            assert_eq!(fallback["utterance_id"], id);
            assert_eq!(fallback["context"]["recipient_class"], "Jester");
            assert!(
                timeout(QUIET, peer.read()).await.is_err(),
                "fallback sent before grant"
            );
            let (result, reason) = if busy {
                ("busy", "fallback_busy")
            } else {
                ("ok", "input_admitted")
            };
            peer.send(
                &json!({"type":"reply","request_id":fallback["request_id"],"result":result,
                "operation_id":OPERATION,"reason":reason}),
            )
            .await
            .unwrap();
            if !busy {
                let mut expected = vec![4095; 2_400];
                expected.extend([8191; 2_400]);
                direct_result(&mut peer, id, &expected).await;
            }
            assert!(
                timeout(QUIET, peer.read()).await.is_err(),
                "fallback retried or duplicated"
            );
        }

        // The producer can complete after normal up and after the actor's
        // deadline. The matching timeout is authoritative even with its UI
        // watcher deliberately held.
        while heard_rx.try_recv().is_ok() {}
        let mut terminals = wiring.speech_handle.subscribe_session_terminal_events();
        let prior_sessions = sink
            .events()
            .iter()
            .filter(|(_, value)| value["kind"] == "ptt_session_begin")
            .count();
        let radio_snapshot = wiring.world_model.read().await;
        assert!(radio_snapshot
            .comms
            .as_ref()
            .is_some_and(|comms| !comms.recipients.is_empty()));
        handler.on_joystick_button_down(&tx1).unwrap();
        drop(radio_snapshot);
        let pending_finish = handler.latest_direct_epoch();
        observe(&mut observations, |message| {
            message["test_edge_epoch"] == pending_finish && message["test_edge_released"] == false
        })
        .await;
        assert_eq!(
            sink.events()
                .iter()
                .filter(|(_, value)| value["kind"] == "ptt_session_begin")
                .count(),
            prior_sessions + 1,
            "timeout evidence must use the newly accepted radio session"
        );
        let session = sink
            .events()
            .iter()
            .rev()
            .find(|(_, value)| value["kind"] == "ptt_session_begin")
            .unwrap()
            .1["session_id"]
            .clone();
        samples(&[0.25; 4_800]);
        timeout(WAIT, heard_rx.recv()).await.unwrap().unwrap();
        handler.on_joystick_button_up(&tx1);
        observe(&mut observations, |message| {
            message["test_edge_epoch"] == pending_finish && message["test_edge_released"] == true
        })
        .await;
        assert!(
            !terminals
                .borrow()
                .as_ref()
                .is_some_and(|event| json!(event.session_id) == session),
            "the actor deadline must still be pending after normal up"
        );
        timeout(
            WAIT,
            terminals.wait_for(|event| {
                event
                    .as_ref()
                    .is_some_and(|event| json!(event.session_id) == session)
            }),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(
            !sink
                .events()
                .iter()
                .any(|(_, value)| value["kind"] == "ptt_session_end"
                    && value["session_id"] == session)
        );
        samples(&[]);
        let ended = timeout(WAIT, async {
            loop {
                if let Some((_, end)) = sink.events().into_iter().find(|(_, value)| {
                    value["kind"] == "ptt_session_end" && value["session_id"] == session
                }) {
                    break end;
                }
                sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(ended["timed_out"], true);
        assert!(
            ended["release_to_completion_ms"].is_u64(),
            "ordinary Finished release must win over forced producer cutoff"
        );
        assert!(!*watcher_gate.borrow());
        assert!(timeout(QUIET, peer.read()).await.is_err());
        assert_eq!(
            sink.events()
                .iter()
                .filter(|(_, value)| value["kind"] == "ptt_session_end"
                    && value["session_id"] == session)
                .count(),
            1
        );

        let (bridge, fallback) = tokio::join!(
            timeout(QUIET, legacy_bridge.accept()),
            timeout(QUIET, legacy_fallback.accept())
        );
        assert!(bridge.is_err() && fallback.is_err());
        assert_eq!(app.quit().wait().await, HeadlessRetirement::Complete);
        assert!(host.retire().await);
    }

    #[cfg(feature = "audio-hardware")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn guarded_integration_omitted_direct_target_uses_legacy_bridge() {
        use crate::application::{DirectInputs, HeadlessRetirement, HeadlessStartup};
        use crate::ptt::event_loop::DirectTestControls;
        use futures_util::StreamExt;
        use std::time::Duration;
        use tokio::time::timeout;
        use tokio_tungstenite::tungstenite::Message;

        const WAIT: Duration = Duration::from_secs(12);
        // A parallel fixture may own the configured number before startup.
        // The actual listener must select and retain its own loopback port.
        let occupied_http = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let occupied_addr = occupied_http.local_addr().unwrap();
        assert!(tokio::net::TcpListener::bind(occupied_addr).await.is_err());
        let http_port = occupied_addr.port();
        let (_temp, host) = direct_runtime_host_with_ports(None, Some(http_port)).await;
        assert_eq!(
            validate_resources(&host.configuration).unwrap().0.http_port,
            http_port
        );
        let legacy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let legacy_url = format!("ws://{}/", legacy.local_addr().unwrap());
        let (_commands, command_rx) = tokio::sync::mpsc::channel(1);
        let (observed, _observations) = tokio::sync::mpsc::unbounded_channel();
        let (_allow, allow_media) = tokio::sync::watch::channel(true);
        let app = host
            .start_inner(
                Arc::new(crate::headless::NullUxEventSink),
                Arc::new(crate::event_bus::LoggingEventBus),
                Some(DirectInputs {
                    attachment_owner: None,
                    protected: None,
                    foreground: crate::application::ForegroundSelection::Existing,
                    endpoint: None,
                    managed: None,
                    controls: Some(Arc::new(DirectTestControls {
                        commands: Arc::new(tokio::sync::Mutex::new(command_rx)),
                        playback_sink: None,
                        observed,
                        allow_edges: allow_media.clone(),
                        allow_packets: allow_media.clone(),
                        allow_admission: allow_media.clone(),
                        allow_media,
                        fallback_requests: parking_lot::Mutex::new(None),
                        fallback_url: legacy_url.clone(),
                        bridge_url: Some(legacy_url),
                        local_cancel: None,
                    })),
                }),
            )
            .unwrap();
        let startup = timeout(WAIT, app.startup()).await.unwrap();
        assert!(matches!(startup, HeadlessStartup::Ready), "{startup:?}");
        let (socket, _) = timeout(WAIT, legacy.accept()).await.unwrap().unwrap();
        let mut peer = timeout(WAIT, tokio_tungstenite::accept_async(socket))
            .await
            .unwrap()
            .unwrap();
        let wiring = app.wiring().unwrap();
        let _samples = wiring
            .audio_capture
            .start_with_direct_test_callback()
            .unwrap();
        timeout(WAIT, async {
            while !wiring.bridge_client.lock().await.is_connected_and_alive() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        let handler = &wiring.ptt_handler;
        let button = bind_direct_tx4(handler);
        handler.on_joystick_button_down(&button).unwrap();
        let start = timeout(WAIT, peer.next()).await.unwrap().unwrap().unwrap();
        let Message::Text(start) = start else {
            panic!("expected legacy PTT control");
        };
        let start: serde_json::Value = serde_json::from_str(start.as_ref()).unwrap();
        assert_eq!(start["type"], "ptt_start");
        assert_eq!(start["ptt_channel"]["channel"], "TX4");
        let preroll = timeout(WAIT, peer.next()).await.unwrap().unwrap().unwrap();
        assert!(matches!(preroll, Message::Binary(_)));
        handler.on_joystick_button_up(&button);
        assert_eq!(app.quit().wait().await, HeadlessRetirement::Complete);
        assert!(host.retire().await);
    }

    #[cfg(feature = "audio-hardware")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn guarded_integration_runs_direct_tx4_with_delayed_grant_and_repress() {
        use crate::application::{DirectInputs, HeadlessRetirement, HeadlessStartup};
        use crate::ptt::event_loop::{DirectTestCommand, DirectTestControls};
        use crate::ptt::{JoystickButton, PttBinding, PttTxSlot};
        use crate::runtime::rio_v3_attachment::{decode_pcm, Framed};
        use serde_json::json;
        use std::time::Duration;
        use tokio::sync::{mpsc, Mutex};
        use tokio::time::timeout;

        const WAIT: Duration = Duration::from_secs(12);
        const QUIET: Duration = Duration::from_millis(100);
        const OPERATION: &str = "0123456789abcdef0123456789abcdef";
        let (_temp, host) = direct_runtime_host().await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let legacy_bridge = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let legacy_fallback = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (commands, command_rx) = mpsc::channel(2);
        let (observed, mut observations) = mpsc::unbounded_channel();
        let (allow_media, media_permission) = tokio::sync::watch::channel(true);
        let (allow_packets, packet_permission) = tokio::sync::watch::channel(true);
        let (allow_admission, admission_permission) = tokio::sync::watch::channel(true);
        let controls = Arc::new(DirectTestControls {
            commands: Arc::new(Mutex::new(command_rx)),
            playback_sink: None,
            observed,
            allow_edges: tokio::sync::watch::channel(true).1,
            allow_packets: packet_permission,
            allow_admission: admission_permission,
            allow_media: media_permission,
            fallback_requests: parking_lot::Mutex::new(None),
            fallback_url: format!("ws://{}/", legacy_fallback.local_addr().unwrap()),
            bridge_url: Some(format!("ws://{}/", legacy_bridge.local_addr().unwrap())),
            local_cancel: None,
        });
        let app = host
            .start_inner(
                Arc::new(crate::headless::NullUxEventSink),
                Arc::new(crate::event_bus::LoggingEventBus),
                Some(DirectInputs {
                    attachment_owner: None,
                    protected: None,
                    foreground: crate::application::ForegroundSelection::Existing,
                    managed: None,
                    endpoint: Some(listener.local_addr().unwrap()),
                    controls: Some(controls.clone()),
                }),
            )
            .unwrap();
        let startup = timeout(WAIT, app.startup()).await.unwrap();
        assert!(matches!(startup, HeadlessStartup::Ready), "{startup:?}");
        let (socket, _) = timeout(WAIT, listener.accept()).await.unwrap().unwrap();
        let mut peer = Framed::from_stream(socket);
        async fn next(peer: &mut Framed) -> serde_json::Value {
            timeout(WAIT, peer.read()).await.unwrap().unwrap()
        }
        let hello = next(&mut peer).await;
        assert_eq!(hello["type"], "hello");
        peer.send(
            &json!({"type":"hello_reply","request_id":hello["request_id"],"version":3,
            "result":"ok","mode":"general","reason":"version_accepted"}),
        )
        .await
        .unwrap();

        let media_ready = next(&mut peer).await;
        assert_eq!(
            media_ready,
            json!({"type":"media_ready","request_id":2,"ready":true})
        );
        peer.send(
            &json!({"type":"status","provider":"ready","core":"not_applicable",
            "operation_id":null,"input_active":false,"output_active":false,
            "reason":"connected","mode":"general"}),
        )
        .await
        .unwrap();
        peer.send(&json!({"type":"reply","request_id":2,"result":"ok",
            "operation_id":null,"reason":"media_updated"}))
            .await
            .unwrap();

        let wiring = app.wiring().unwrap();
        let (mut samples, mut device_error) = wiring
            .audio_capture
            .start_with_direct_test_callbacks()
            .unwrap();
        let handler = &wiring.ptt_handler;
        let button = bind_direct_tx4(handler);
        handler.on_joystick_button_down(&button).unwrap();
        samples(&[0.625; 480]);
        handler.on_joystick_button_up(&button);
        samples(&[]);
        let idle = handler.latest_direct_epoch();
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["test_finished_epoch"] != idle {}
        })
        .await
        .unwrap();
        assert!(
            timeout(QUIET, peer.read()).await.is_err(),
            "idle TX4 sent a v3 frame before Start"
        );
        commands.send(DirectTestCommand::Start).await.unwrap();
        let start = next(&mut peer).await;
        assert_eq!(start["type"], "start");
        peer.send(&json!({"type":"reply","request_id":start["request_id"],
            "result":"ok","operation_id":OPERATION,"reason":"started"}))
            .await
            .unwrap();
        peer.send(
            &json!({"type":"status","provider":"ready","core":"not_applicable",
            "operation_id":OPERATION,"next_utterance_id":1,"input_active":false,
            "output_active":false,"reason":"connected","mode":"general"}),
        )
        .await
        .unwrap();
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["type"] != "status" {}
        })
        .await
        .unwrap();

        handler.on_joystick_button_down(&button).unwrap();
        let admit = next(&mut peer).await;
        assert_eq!(admit["type"], "utterance_start");
        assert_eq!(admit["operation_id"], OPERATION);
        assert_eq!(admit["context"]["ptt_channel"]["channel"], "TX4");
        samples(&[0.25; 480]);
        handler.on_joystick_button_up(&button);
        handler.on_joystick_button_down(&button).unwrap();
        samples(&[-0.5; 483]);
        handler.on_joystick_button_up(&button);
        samples(&[]);
        let second = handler.latest_direct_epoch();
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["test_finished_epoch"] != second {}
        })
        .await
        .unwrap();
        let wrong_control = JoystickButton {
            device_uuid: Some("different-physical-device".into()),
            ..button.clone()
        };
        handler.set_binding(
            PttTxSlot::TX4,
            Some(PttBinding {
                button: wrong_control.clone(),
                display_name: "Other TX4".into(),
            }),
        );
        handler.on_joystick_button_down(&wrong_control).unwrap();
        samples(&[0.875; 480]);
        handler.on_joystick_button_up(&wrong_control);
        samples(&[]);
        let wrong = handler.latest_direct_epoch();
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["test_finished_epoch"] != wrong {}
        })
        .await
        .unwrap();
        handler.set_binding(
            PttTxSlot::TX4,
            Some(PttBinding {
                button: button.clone(),
                display_name: "Direct TX4".into(),
            }),
        );
        assert!(
            timeout(QUIET, peer.read()).await.is_err(),
            "pre-grant frame"
        );
        peer.send(&json!({"type":"reply","request_id":admit["request_id"],
            "result":"ok","operation_id":"fedcba9876543210fedcba9876543210","reason":"wrong_operation"}))
            .await
            .unwrap();
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["reason"] != "wrong_operation" {}
        })
        .await
        .unwrap();
        assert!(
            timeout(QUIET, peer.read()).await.is_err(),
            "mismatched operation admitted PCM"
        );
        peer.send(&json!({"type":"reply","request_id":admit["request_id"],
            "result":"ok","operation_id":OPERATION,"reason":"utterance_started"}))
            .await
            .unwrap();

        let mut actual = Vec::new();
        loop {
            let frame = next(&mut peer).await;
            assert_eq!(frame["operation_id"], OPERATION);
            assert_eq!(frame["utterance_id"], admit["utterance_id"]);
            if frame["type"] == "utterance_end" {
                assert_eq!(frame["final_samples"], 963);
                break;
            }
            assert_eq!(frame["type"], "input_audio");
            assert_eq!(frame["start_sample"], actual.len());
            actual.extend(decode_pcm(frame["pcm_base64"].as_str().unwrap()).unwrap());
        }
        assert_eq!(actual.len(), 963);
        assert!(actual[..480].iter().all(|sample| *sample == 8_191));
        assert!(actual[480..].iter().all(|sample| *sample == -16_383));
        assert!(
            timeout(QUIET, peer.read()).await.is_err(),
            "duplicate frame"
        );

        // Hold the first producer terminal across a matching physical re-press
        // and the server grant. Both captures must still use one utterance.
        allow_admission.send_replace(false);
        handler.on_joystick_button_down(&button).unwrap();
        let request = timeout(WAIT, async {
            loop {
                if let Some(request) =
                    observations.recv().await.unwrap()["test_admission_request"].as_u64()
                {
                    break request;
                }
            }
        })
        .await
        .unwrap();
        samples(&[0.25; 480]);
        handler.on_joystick_button_up(&button);
        handler.on_joystick_button_down(&button).unwrap();
        let following = handler.latest_direct_epoch();
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["test_edge_epoch"] != following {}
        })
        .await
        .unwrap();
        peer.send(&json!({"type":"reply","request_id":request,"result":"ok",
            "operation_id":OPERATION,"reason":"unsent_grant"}))
            .await
            .unwrap();
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["reason"] != "unsent_grant" {}
        })
        .await
        .unwrap();
        allow_admission.send_replace(true);
        let late_terminal = next(&mut peer).await;
        assert_eq!(late_terminal["type"], "utterance_start");
        assert_eq!(late_terminal["request_id"], request);
        assert!(timeout(QUIET, peer.read()).await.is_err());
        peer.send(
            &json!({"type":"reply","request_id":late_terminal["request_id"],
            "result":"ok","operation_id":OPERATION,"reason":"grant_before_terminal"}),
        )
        .await
        .unwrap();
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["reason"] != "grant_before_terminal" {}
        })
        .await
        .unwrap();
        assert!(timeout(QUIET, peer.read()).await.is_err());
        samples(&[-0.5; 480]);
        handler.on_joystick_button_up(&button);
        samples(&[]);
        for (offset, expected) in [(0, 8_191), (480, -16_383)] {
            let pcm = next(&mut peer).await;
            assert_eq!(pcm["type"], "input_audio");
            assert_eq!(pcm["utterance_id"], late_terminal["utterance_id"]);
            assert_eq!(pcm["start_sample"], offset);
            assert_eq!(
                decode_pcm(pcm["pcm_base64"].as_str().unwrap()).unwrap(),
                vec![expected; 480]
            );
        }
        let final_frame = next(&mut peer).await;
        assert_eq!(final_frame["type"], "utterance_end");
        assert_eq!(final_frame["utterance_id"], late_terminal["utterance_id"]);
        assert_eq!(final_frame["final_samples"], 960);

        handler.on_joystick_button_down(&button).unwrap();
        let unmatched = next(&mut peer).await;
        assert_eq!(unmatched["type"], "utterance_start");
        samples(&[0.25; 480]);
        handler.on_joystick_button_up(&button);
        handler.set_binding(
            PttTxSlot::TX4,
            Some(PttBinding {
                button: wrong_control.clone(),
                display_name: "Other TX4".into(),
            }),
        );
        handler.on_joystick_button_down(&wrong_control).unwrap();
        let unmatched_epoch = handler.latest_direct_epoch();
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["test_edge_epoch"] != unmatched_epoch {}
        })
        .await
        .unwrap();
        peer.send(&json!({"type":"reply","request_id":unmatched["request_id"],
            "result":"ok","operation_id":OPERATION,"reason":"different_control_grant"}))
            .await
            .unwrap();
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["reason"] != "different_control_grant" {}
        })
        .await
        .unwrap();
        samples(&[0.875; 480]);
        handler.on_joystick_button_up(&wrong_control);
        samples(&[]);
        let audio = next(&mut peer).await;
        assert_eq!(audio["utterance_id"], unmatched["utterance_id"]);
        assert_eq!(
            decode_pcm(audio["pcm_base64"].as_str().unwrap()).unwrap(),
            vec![8_191; 480]
        );
        let final_frame = next(&mut peer).await;
        assert_eq!(final_frame["type"], "utterance_end");
        assert_eq!(final_frame["final_samples"], 480);
        assert!(
            timeout(QUIET, peer.read()).await.is_err(),
            "different control was deferred"
        );
        handler.set_binding(
            PttTxSlot::TX4,
            Some(PttBinding {
                button: button.clone(),
                display_name: "Direct TX4".into(),
            }),
        );

        // The old request stays in Attachment until its grant can be aborted.
        // The following valid physical press must survive that interval.
        handler.on_joystick_button_down(&button).unwrap();
        let timed_out = next(&mut peer).await;
        let timed_out_epoch = handler.latest_direct_epoch();
        handler.on_joystick_button_up(&button);
        handler.on_joystick_button_down(&button).unwrap();
        let following_epoch = handler.latest_direct_epoch();
        samples(&[0.125; 480]);
        samples(&[0.25; 480]);
        handler.on_joystick_button_up(&button);
        samples(&[]);
        timeout(WAIT, async {
            loop {
                let event = observations.recv().await.unwrap();
                assert_ne!(
                    event["test_retired_epoch"], timed_out_epoch,
                    "B PCM must arrive before A times out"
                );
                if event["test_finished_epoch"] == following_epoch {
                    break;
                }
            }
        })
        .await
        .unwrap();
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["test_retired_epoch"] != timed_out_epoch {}
        })
        .await
        .unwrap();
        peer.send(&json!({"type":"reply","request_id":timed_out["request_id"],
            "result":"ok","operation_id":OPERATION,"reason":"grant_after_timeout"}))
            .await
            .unwrap();
        let abort = next(&mut peer).await;
        assert_eq!(abort["type"], "input_abort");
        assert_eq!(abort["utterance_id"], timed_out["utterance_id"]);
        let handoff = next(&mut peer).await;
        assert_eq!(handoff["type"], "utterance_start");
        peer.send(&json!({"type":"reply","request_id":handoff["request_id"],
            "result":"ok","operation_id":OPERATION,"reason":"following_granted"}))
            .await
            .unwrap();
        let mut samples_on_wire = Vec::new();
        while samples_on_wire.len() < 960 {
            let audio = next(&mut peer).await;
            assert_eq!(audio["type"], "input_audio");
            assert_eq!(audio["utterance_id"], handoff["utterance_id"]);
            assert_eq!(audio["start_sample"], samples_on_wire.len());
            samples_on_wire.extend(decode_pcm(audio["pcm_base64"].as_str().unwrap()).unwrap());
        }
        let mut expected = vec![4_095; 480];
        expected.extend([8_191; 480]);
        assert_eq!(samples_on_wire, expected);
        let final_frame = next(&mut peer).await;
        assert_eq!(final_frame["type"], "utterance_end");
        assert_eq!(final_frame["utterance_id"], handoff["utterance_id"]);
        assert_eq!(final_frame["final_samples"], 960);

        // A deferred but still valid B owns the one slot. When B is forced
        // out, C may use it without exposing any of B's buffered packets.
        for retire_b in [false, true] {
            handler.on_joystick_button_down(&button).unwrap();
            let prior = next(&mut peer).await;
            let prior_epoch = handler.latest_direct_epoch();
            handler.on_joystick_button_up(&button);

            handler.on_joystick_button_down(&button).unwrap();
            let b = handler.latest_direct_epoch();
            samples(&[0.25; 480]);
            if retire_b {
                handler.release_all();
            } else {
                handler.on_joystick_button_up(&button);
            }
            samples(&[]);
            handler.on_joystick_button_down(&button).unwrap();
            let c = handler.latest_direct_epoch();
            samples(&[0.5; 480]);
            handler.on_joystick_button_up(&button);
            samples(&[]);

            timeout(WAIT, async {
                while observations.recv().await.unwrap()["test_retired_epoch"] != prior_epoch {}
            })
            .await
            .unwrap();
            peer.send(
                &json!({"type":"reply","request_id":prior["request_id"],"result":"ok",
                "operation_id":OPERATION,"reason":"grant_after_timeout"}),
            )
            .await
            .unwrap();
            let abort = next(&mut peer).await;
            assert_eq!(abort["type"], "input_abort");
            assert_eq!(abort["utterance_id"], prior["utterance_id"]);
            let next_press = next(&mut peer).await;
            assert_eq!(next_press["type"], "utterance_start");
            peer.send(
                &json!({"type":"reply","request_id":next_press["request_id"],"result":"ok",
                "operation_id":OPERATION,"reason":"following_granted"}),
            )
            .await
            .unwrap();
            let audio = next(&mut peer).await;
            assert_eq!(audio["type"], "input_audio");
            assert_eq!(audio["utterance_id"], next_press["utterance_id"]);
            let (chosen, expected) = if retire_b { (c, 16_383) } else { (b, 8_191) };
            assert_eq!(
                decode_pcm(audio["pcm_base64"].as_str().unwrap()).unwrap(),
                vec![expected; 480],
                "deferred physical epoch {chosen}"
            );
            let end = next(&mut peer).await;
            assert_eq!(end["type"], "utterance_end");
            assert_eq!(end["utterance_id"], next_press["utterance_id"]);
            assert_eq!(end["final_samples"], 480);
            assert!(timeout(QUIET, peer.read()).await.is_err());
        }

        handler.on_joystick_button_down(&button).unwrap();
        let prior = next(&mut peer).await;
        let prior_epoch = handler.latest_direct_epoch();
        handler.on_joystick_button_up(&button);
        handler.on_joystick_button_down(&button).unwrap();
        samples(&[0.75; 480]);
        handler.release_all();
        samples(&[]);
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["test_retired_epoch"] != prior_epoch {}
        })
        .await
        .unwrap();
        peer.send(
            &json!({"type":"reply","request_id":prior["request_id"],"result":"ok",
            "operation_id":OPERATION,"reason":"grant_after_timeout_without_successor"}),
        )
        .await
        .unwrap();
        let abort = next(&mut peer).await;
        assert_eq!(abort["type"], "input_abort");
        assert_eq!(abort["utterance_id"], prior["utterance_id"]);
        assert!(timeout(QUIET, peer.read()).await.is_err());

        handler.on_joystick_button_down(&button).unwrap();
        let fresh = next(&mut peer).await;
        peer.send(
            &json!({"type":"reply","request_id":fresh["request_id"],"result":"ok",
            "operation_id":OPERATION,"reason":"fresh_after_timeout"}),
        )
        .await
        .unwrap();
        samples(&[0.125; 480]);
        handler.on_joystick_button_up(&button);
        samples(&[]);
        let audio = next(&mut peer).await;
        assert_eq!(audio["type"], "input_audio");
        assert_eq!(audio["utterance_id"], fresh["utterance_id"]);
        assert_eq!(audio["start_sample"], 0);
        assert_eq!(
            decode_pcm(audio["pcm_base64"].as_str().unwrap()).unwrap(),
            [4095; 480]
        );
        let end = next(&mut peer).await;
        assert_eq!(end["type"], "utterance_end");
        assert_eq!(end["utterance_id"], fresh["utterance_id"]);
        assert_eq!(end["final_samples"], 480);

        allow_media.send_replace(false);
        handler.on_joystick_button_down(&button).unwrap();
        let blocked = next(&mut peer).await;
        assert_eq!(blocked["type"], "utterance_start");
        samples(&[0.75; 480]);
        peer.send(&json!({"type":"reply","request_id":blocked["request_id"],
            "result":"ok","operation_id":OPERATION,"reason":"utterance_started"}))
            .await
            .unwrap();
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["test_media_waiting"]
                != blocked["utterance_id"]
            {}
        })
        .await
        .unwrap();
        handler.release_all();
        samples(&[]);
        allow_media.send_replace(true);
        let aborted = next(&mut peer).await;
        assert_eq!(aborted["type"], "input_abort");
        assert_eq!(aborted["utterance_id"], blocked["utterance_id"]);
        assert!(
            timeout(QUIET, peer.read()).await.is_err(),
            "retired media frame"
        );

        allow_media.send_replace(false);
        handler.on_joystick_button_down(&button).unwrap();
        let native_lost = next(&mut peer).await;
        samples(&[0.75; 480]);
        peer.send(
            &json!({"type":"reply","request_id":native_lost["request_id"],
            "result":"ok","operation_id":OPERATION,"reason":"native_loss_grant"}),
        )
        .await
        .unwrap();
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["test_media_waiting"]
                != native_lost["utterance_id"]
            {}
        })
        .await
        .unwrap();
        device_error(cpal::StreamError::DeviceNotAvailable);
        allow_media.send_replace(true);
        let aborted = next(&mut peer).await;
        assert_eq!(aborted["type"], "input_abort");
        assert_eq!(aborted["utterance_id"], native_lost["utterance_id"]);
        assert!(
            timeout(QUIET, peer.read()).await.is_err(),
            "media submitted after producer loss"
        );
        handler.on_joystick_button_up(&button);
        samples = wiring
            .audio_capture
            .start_with_direct_test_callback()
            .unwrap();

        handler.on_joystick_button_down(&button).unwrap();
        let submitted = next(&mut peer).await;
        assert_eq!(submitted["type"], "utterance_start");
        peer.send(&json!({"type":"reply","request_id":submitted["request_id"],
            "result":"ok","operation_id":OPERATION,"reason":"utterance_started"}))
            .await
            .unwrap();
        samples(&[0.125; 480]);
        let audio = next(&mut peer).await;
        assert_eq!(audio["type"], "input_audio");
        assert_eq!(audio["utterance_id"], submitted["utterance_id"]);
        assert_eq!(audio["start_sample"], 0);
        assert!(wiring.audio_capture.stop_confirmed());
        let aborted = next(&mut peer).await;
        assert_eq!(aborted["type"], "input_abort");
        assert_eq!(aborted["utterance_id"], submitted["utterance_id"]);
        assert!(
            timeout(QUIET, peer.read()).await.is_err(),
            "retired continuation"
        );

        handler.on_joystick_button_up(&button);
        allow_packets.send_replace(false);
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["test_packets_paused"] != true {}
        })
        .await
        .unwrap();
        samples = wiring
            .audio_capture
            .start_with_direct_test_callback()
            .unwrap();
        handler.on_joystick_button_down(&button).unwrap();
        let restarted = next(&mut peer).await;
        assert_eq!(restarted["type"], "utterance_start");
        allow_packets.send_replace(true);
        peer.send(&json!({"type":"reply","request_id":restarted["request_id"],
            "result":"ok","operation_id":OPERATION,"reason":"replacement_format_after_press"}))
            .await
            .unwrap();
        samples(&[0.25; 480]);
        handler.on_joystick_button_up(&button);
        samples(&[]);
        let audio = next(&mut peer).await;
        assert_eq!(audio["utterance_id"], restarted["utterance_id"]);
        assert_eq!(
            decode_pcm(audio["pcm_base64"].as_str().unwrap()).unwrap(),
            vec![8_191; 480]
        );
        let final_frame = next(&mut peer).await;
        assert_eq!(final_frame["type"], "utterance_end");
        assert_eq!(final_frame["final_samples"], 480);

        allow_media.send_replace(false);
        handler.on_joystick_button_down(&button).unwrap();
        let detached = next(&mut peer).await;
        assert_eq!(detached["type"], "utterance_start");
        samples(&[0.625; 480]);
        peer.send(&json!({"type":"reply","request_id":detached["request_id"],
            "result":"ok","operation_id":OPERATION,"reason":"loss_after_grant"}))
            .await
            .unwrap();
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["test_media_waiting"]
                != detached["utterance_id"]
            {}
        })
        .await
        .unwrap();
        drop(peer);
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["test_disconnected"] != true {}
        })
        .await
        .unwrap();
        allow_media.send_replace(true);
        handler.on_joystick_button_up(&button);
        samples(&[]);
        handler.on_joystick_button_down(&button).unwrap();
        let capturing = wiring.audio_capture.ptt_active_flag();
        timeout(WAIT, async {
            while !capturing.load(std::sync::atomic::Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("local capture did not start after an active v3 loss");
        samples(&[0.2; 480]);
        handler.on_joystick_button_up(&button);
        samples(&[]);
        queue_legacy_fallback(&controls).await;
        timeout(WAIT, async {
            while observations.recv().await.unwrap()["test_fallback_discarded"] != true {}
        })
        .await
        .unwrap();
        let (bridge, fallback) = tokio::join!(
            timeout(QUIET, legacy_bridge.accept()),
            timeout(QUIET, legacy_fallback.accept()),
        );
        assert!(
            bridge.is_err(),
            "selected input opened the legacy Bridge socket"
        );
        assert!(
            fallback.is_err(),
            "selected input opened the legacy fallback socket"
        );
        assert_eq!(app.quit().wait().await, HeadlessRetirement::Complete);
        assert!(host.retire().await);
    }

    #[tokio::test]
    async fn output_placement_child() {
        let Some(label) = std::env::var_os("KIKI_OUTPUT_PLACEMENT_TEST") else {
            return;
        };
        use crate::configuration::ConfigurationUpdate;
        use kiki_core::{
            configuration_storage::ExclusiveConfigurationRoot, frontend_preferences::decode,
            logging::EventLogger, paths::SettingsApp,
        };

        let initialize = std::env::var_os("KIKI_OUTPUT_PLACEMENT_INITIAL").is_some();
        let paths = AppPaths::resolve().unwrap();
        let target_present = identity::inspect_identity(&paths)
            .unwrap()
            .observed_target
            .is_some();
        assert_ne!(
            target_present, initialize,
            "identity must persist across reopens"
        );
        if initialize {
            identity::run_stopped_identity_action(
                &paths,
                identity::IdentityAction::InitializeLegacy,
            )
            .unwrap();
        }
        kiki_core::logging::init_logging();
        log::info!("integration output placement probe");
        let logger = EventLogger::new(Some(paths.sessions.clone()));
        logger.record_error("fixture session event");

        let frontend_root = paths
            .protected_settings_root(SettingsApp::Frontend)
            .unwrap();
        let storage = ExclusiveConfigurationRoot::frontend_preferences(frontend_root).unwrap();
        let mut preferences = decode(storage.read().unwrap().as_deref()).unwrap();
        let label = label.into_string().unwrap();
        if initialize {
            assert!(preferences.input_device.is_none());
            preferences.input_device = Some(label.clone());
            storage
                .replace(&serde_json::to_vec(&preferences).unwrap())
                .unwrap();
        } else {
            assert_eq!(preferences.input_device.as_deref(), Some(label.as_str()));
        }

        let IntegrationAdmission::Primary(host) =
            IntegrationHost::admit(&paths, || Box::pin(async { false }))
                .await
                .unwrap()
        else {
            panic!("expected primary");
        };
        let snapshot = host
            .configuration
            .read(ConfigurationResource::RuntimeEnvironment)
            .unwrap();
        let ConfigurationDocument::RuntimeEnvironment(mut values) = snapshot.document else {
            panic!("expected Integration environment settings");
        };
        let key = "core.http-port";
        let expected_port = if label == "installed" {
            "17321"
        } else {
            "17322"
        };
        if initialize {
            assert!(!paths.env_file().exists());
            values.insert(key.into(), Some(expected_port.into()));
            let commit = host.configuration.update(ConfigurationUpdate {
                resource: snapshot.resource,
                expected_revision: snapshot.revision,
                document: ConfigurationDocument::RuntimeEnvironment(values),
            });
            assert_eq!(commit.status, "committed");
        } else {
            assert!(paths.env_file().is_file());
            assert_eq!(
                values.get(key).and_then(|value| value.as_deref()),
                Some(expected_port)
            );
        }
        let (target, client) = connect_lifecycle(&paths).await.unwrap();
        client.unwrap().close().await.unwrap();
        println!("output-placement-target={target}");
        assert!(host.retire().await);
    }

    #[test]
    fn integration_keeps_live_admin_identity_when_output_paths_move() {
        use std::{fs, path::Path};

        let profile = crate::configuration::test_fixture::storage_test_directory();
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let output = tempfile::tempdir_in(&workspace).unwrap();
        let development_exe = std::env::current_exe().unwrap();
        let installed_exe = output.path().join("installed.exe");
        if fs::hard_link(&development_exe, &installed_exe).is_err() {
            fs::copy(&development_exe, &installed_exe).unwrap();
        }
        let run =
            |exe: &Path, label: &str, log_name: &str, session_name: &str, initialize: bool| {
                let logs = output.path().join(log_name);
                let sessions = output.path().join(session_name);
                let file_count = |dir: &Path| fs::read_dir(dir).map_or(0, |files| files.count());
                let previous_logs = file_count(&logs);
                let previous_sessions = file_count(&sessions);
                let mut command = std::process::Command::new(exe);
                command.env_clear();
                for name in ["SystemRoot", "SystemDrive", "WINDIR", "PATH"] {
                    if let Some(value) = std::env::var_os(name) {
                        command.env(name, value);
                    }
                }
                command
                    .current_dir(&workspace)
                    .args([
                        "--exact",
                        "application::integration::windows_tests::output_placement_child",
                        "--nocapture",
                    ])
                    .env("KIKI_OUTPUT_PLACEMENT_TEST", label)
                    .env("KIKI_LOG_DIR", &logs)
                    .env("KIKI_SESSION_DIR", &sessions)
                    .env("APPDATA", profile.path())
                    .env("LOCALAPPDATA", profile.path())
                    .env("USERPROFILE", profile.path())
                    .env("TEMP", output.path())
                    .env("TMP", output.path());
                if initialize {
                    command.env("KIKI_OUTPUT_PLACEMENT_INITIAL", "1");
                }
                if label == "development" {
                    command.env("KIKI_DEV", "1");
                }
                let result = command.output().unwrap();
                let stdout = String::from_utf8_lossy(&result.stdout);
                assert!(
                    result.status.success(),
                    "{label} ({log_name}, {session_name}): {stdout}\n{}",
                    String::from_utf8_lossy(&result.stderr)
                );
                assert_eq!(file_count(&logs), previous_logs + 1);
                assert_eq!(file_count(&sessions), previous_sessions + 1);
                stdout
                    .lines()
                    .find_map(|line| line.strip_prefix("output-placement-target="))
                    .unwrap()
                    .to_owned()
            };

        let installed = run(&installed_exe, "installed", "log-a", "session-a", true);
        let development = run(
            &development_exe,
            "development",
            "dev-log",
            "dev-session",
            true,
        );
        assert_ne!(installed, development);
        assert_eq!(
            installed,
            run(&installed_exe, "installed", "log-b", "session-a", false)
        );
        assert_eq!(
            installed,
            run(&installed_exe, "installed", "log-b", "session-b", false)
        );
        assert!(profile
            .path()
            .join("Kiki/config/integration-target.json")
            .is_file());
        let root = profile.path().join("Kiki");
        assert!(!root.join("logs").exists());
        assert!(!root.join("sessions").exists());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn lifecycle_discovery_distinguishes_absence_from_retiring_custody() {
        let temp = crate::configuration::test_fixture::storage_test_directory();
        let root = temp.path().join("Kiki");
        let paths = AppPaths {
            config: root.join("config"),
            frontend_settings_root: root.join("frontend"),
            logs: root.join("logs"),
            dcs_backups: root.join("dcs-backups"),
            dcs_patcher: root.join("dcs-patcher"),
            runtime: root.join("runtime"),
            sessions: root.join("sessions"),
            mode: AppMode::Custom(root.clone()),
            root: root.clone(),
        };
        assert!(connect_lifecycle(&paths).await.is_err());
        assert!(
            !root.exists(),
            "discovery must not initialize missing storage"
        );
        identity::run_stopped_identity_action(&paths, identity::IdentityAction::InitializeLegacy)
            .unwrap();
        assert!(connect_lifecycle(&paths).await.unwrap().1.is_none());
        let IntegrationAdmission::Primary(host) =
            IntegrationHost::admit(&paths, || Box::pin(async { false }))
                .await
                .unwrap()
        else {
            panic!("primary expected")
        };
        host.set_lifecycle_dispatcher(Arc::new(|action|Box::pin(async move {
            match action {
                LifecycleControl::Status => Ok(serde_json::json!({"presentation_state":"hidden","retirement_state":"not_requested"})),
                _ => Ok(serde_json::json!({})),
            }
        })));
        let (_, client) = connect_lifecycle(&paths).await.unwrap();
        let client = client.unwrap();
        let status = client
            .request("lifecycle_status", serde_json::json!({}))
            .await
            .unwrap();
        assert_eq!(status["runtime_state"], "not_started");
        assert_eq!(status["presentation_state"], "hidden");
        assert_eq!(status["process_id"], std::process::id());
        for _ in 0..2 {
            assert!(client.request("hide", serde_json::json!({})).await.is_ok());
        }
        client.close().await.unwrap();
        assert!(host.retire().await);
        assert!(
            connect_lifecycle(&paths).await.is_err(),
            "endpoint absence with retained root is unavailable"
        );
        drop(host);
        assert!(connect_lifecycle(&paths).await.unwrap().1.is_none());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn frontend_admin_cannot_change_the_persisted_or_active_cockpit_binding() {
        use crate::{
            configuration::{ConfigurationApplication, ConfigurationUpdate, FieldApplication},
            ptt::{ptt_config_to_bindings, PttHandler, PttTxSlot},
            settings::PttBindingConfig,
        };
        use kiki_api::integration_admin::{AdminError, ObservationStatus};
        use serde_json::json;

        let temp = crate::configuration::test_fixture::storage_test_directory();
        let root = temp.path().join("Kiki");
        let paths = AppPaths {
            config: root.join("config"),
            frontend_settings_root: root.join("frontend"),
            logs: root.join("logs"),
            dcs_backups: root.join("backups"),
            dcs_patcher: root.join("patcher"),
            runtime: root.join("runtime"),
            sessions: root.join("sessions"),
            mode: AppMode::Custom(root.clone()),
            root,
        };
        identity::run_stopped_identity_action(&paths, identity::IdentityAction::InitializeLegacy)
            .unwrap();
        let IntegrationAdmission::Primary(host) =
            IntegrationHost::admit(&paths, || Box::pin(async { true }))
                .await
                .unwrap()
        else {
            panic!("primary expected")
        };
        let ptt = Arc::new(PttHandler::new());
        let active = ptt.clone();
        host.configuration
            .set_application_handler(Arc::new(move |_, document, keys| {
                let ConfigurationDocument::AircraftBindings(bindings) = document else {
                    panic!("expected aircraft bindings");
                };
                assert!(active.try_apply_bindings(ptt_config_to_bindings(bindings)));
                keys.iter()
                    .map(|key| FieldApplication {
                        key: key.clone(),
                        application: ConfigurationApplication::Applied,
                        applied_revision: None,
                    })
                    .collect()
            }));
        let aircraft = ConfigurationResource::AircraftBindings {
            resource_key: "F-14".into(),
        };
        let binding = |button_code| {
            std::collections::HashMap::from([(
                PttTxSlot::TX1,
                PttBindingConfig {
                    device_uuid: None,
                    device_name: "Fixture HOTAS".into(),
                    button_code,
                    display_name: "Fixture trigger".into(),
                },
            )])
        };
        let advance = |button, revision| SettingsAction::Update {
            update: ConfigurationUpdate {
                resource: aircraft.clone(),
                expected_revision: revision,
                document: ConfigurationDocument::AircraftBindings(binding(button)),
            },
        };
        let view = host.open_settings_view(1).unwrap();
        let session = Uuid::parse_str(&view.session_id).unwrap();
        let initial = host.configuration.read(aircraft.clone()).unwrap();
        let SettingsOutcome::Commit(seed) = host
            .settings_request(session, advance(1, initial.revision))
            .await
            .unwrap()
        else {
            panic!("missing seed commit");
        };
        assert_eq!(seed.application, ConfigurationApplication::Applied);
        let revision = seed.revision.unwrap();
        let persisted = paths.root.join("aircraft/F-14/ptt-bindings.json");
        let original_bytes = std::fs::read(&persisted).unwrap();
        assert_eq!(
            ptt.get_binding(PttTxSlot::TX1).unwrap().button.button_code,
            1
        );

        let frontend =
            administration::connect_settings(&paths, Some(local_target(&paths).unwrap()))
                .await
                .unwrap();
        let subscription = frontend.ready_identity().await.unwrap().subscription_id;
        tokio::time::timeout(
            std::time::Duration::from_secs(3),
            frontend
                .observation()
                .wait_for(|observation| observation.status == ObservationStatus::Current),
        )
        .await
        .unwrap()
        .unwrap();
        let read = frontend
            .request(
                "settings_read",
                json!({"resource":"aircraft_bindings","resource_key":"F-14"}),
            )
            .await
            .unwrap();
        assert_eq!(read["revision"], json!(revision));
        assert!(frontend.request("show", json!({})).await.is_ok());

        for (operation, payload) in [
            (
                "settings_update",
                json!({
                    "resource":"aircraft_bindings", "resource_key":"F-14", "expected_revision":revision,
                    "document":binding(2),
                }),
            ),
            (
                "credential_replace",
                json!({
                    "key":"xai.api-key", "expected_revision":"fixture-revision", "value":"fixture-value",
                }),
            ),
            (
                "credential_remove",
                json!({"key":"xai.api-key","expected_revision":"fixture-revision"}),
            ),
            (
                "lease_acquire",
                json!({
                    "subscription_id":subscription, "acquire_request_id":"fixture-acquire",
                    "kind":"vr_headset_demo", "parameters":{"draft_id":"fixture-draft","settings":{}},
                }),
            ),
            (
                "lease_renew",
                json!({"subscription_id":subscription,"lease_id":"fixture-lease"}),
            ),
            (
                "lease_release",
                json!({"subscription_id":subscription,"lease_id":"fixture-lease"}),
            ),
        ] {
            let result = frontend.request(operation, payload).await;
            assert!(
                matches!(result, Err(AdminError::Rejected(ref code)) if code == "unsupported"),
                "{operation}: {result:?}"
            );
        }
        assert_eq!(std::fs::read(&persisted).unwrap(), original_bytes);
        assert_eq!(
            ptt.get_binding(PttTxSlot::TX1).unwrap().button.button_code,
            1
        );
        frontend.close().await.unwrap();

        let SettingsOutcome::Commit(commit) = host
            .settings_request(session, advance(2, revision))
            .await
            .unwrap()
        else {
            panic!("missing local commit");
        };
        assert_eq!(commit.application, ConfigurationApplication::Applied);
        assert_ne!(std::fs::read(&persisted).unwrap(), original_bytes);
        let saved = host.configuration.read(aircraft).unwrap();
        let ConfigurationDocument::AircraftBindings(bindings) = saved.document else {
            panic!("expected persisted aircraft bindings");
        };
        assert_eq!(bindings[&PttTxSlot::TX1].button_code, 2);
        assert_eq!(
            ptt.get_binding(PttTxSlot::TX1).unwrap().button.button_code,
            2
        );
        assert!(host.retire().await);
    }

    // Create legacy fixtures with the same owner required of guarded objects.
    pub(crate) mod fixture {
        use std::{
            ffi::c_void,
            fs::File,
            io::Write,
            os::windows::{
                ffi::OsStrExt,
                io::{FromRawHandle, OwnedHandle},
            },
            path::Path,
            ptr,
        };
        type Handle = *mut c_void;
        #[repr(C)]
        struct Attributes {
            length: u32,
            descriptor: Handle,
            inherit: i32,
        }
        #[link(name = "advapi32")]
        unsafe extern "system" {
            fn OpenProcessToken(process: Handle, access: u32, token: *mut Handle) -> i32;
            fn GetTokenInformation(
                token: Handle,
                class: u32,
                output: Handle,
                length: u32,
                needed: *mut u32,
            ) -> i32;
            fn InitializeSecurityDescriptor(sd: Handle, revision: u32) -> i32;
            fn SetSecurityDescriptorOwner(sd: Handle, owner: Handle, defaulted: i32) -> i32;
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcess() -> Handle;
            fn CreateDirectoryW(path: *const u16, attributes: *mut Attributes) -> i32;
            fn CreateFileW(
                path: *const u16,
                access: u32,
                share: u32,
                attributes: Handle,
                disposition: u32,
                flags: u32,
                template: Handle,
            ) -> Handle;
        }
        fn create(path: &Path, bytes: Option<&[u8]>) {
            use std::os::windows::io::AsRawHandle;
            let mut token = ptr::null_mut();
            // SAFETY: all native output buffers are kept alive throughout creation.
            unsafe {
                assert_ne!(OpenProcessToken(GetCurrentProcess(), 8, &mut token), 0);
                let token = OwnedHandle::from_raw_handle(token);
                let mut size = 0;
                GetTokenInformation(token.as_raw_handle(), 1, ptr::null_mut(), 0, &mut size);
                assert!(size > 0);
                let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
                assert_ne!(
                    GetTokenInformation(
                        token.as_raw_handle(),
                        1,
                        buffer.as_mut_ptr().cast(),
                        size,
                        &mut size
                    ),
                    0
                );
                let sid = ptr::read(buffer.as_ptr().cast::<Handle>());
                let mut sd = [0usize; 5];
                let descriptor = sd.as_mut_ptr().cast();
                assert_ne!(InitializeSecurityDescriptor(descriptor, 1), 0);
                assert_ne!(SetSecurityDescriptorOwner(descriptor, sid, 0), 0);
                let mut attr = Attributes {
                    length: std::mem::size_of::<Attributes>() as u32,
                    descriptor,
                    inherit: 0,
                };
                let name: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
                if let Some(bytes) = bytes {
                    let raw = CreateFileW(
                        name.as_ptr(),
                        0x4000_0000,
                        7,
                        (&mut attr as *mut Attributes).cast(),
                        1,
                        0,
                        ptr::null_mut(),
                    );
                    assert_ne!(raw as isize, -1, "{:?}", std::io::Error::last_os_error());
                    File::from_raw_handle(raw).write_all(bytes).unwrap();
                } else {
                    assert_ne!(
                        CreateDirectoryW(name.as_ptr(), &mut attr),
                        0,
                        "{:?}",
                        std::io::Error::last_os_error()
                    );
                }
            }
        }
        pub(crate) fn dir(path: &Path) {
            create(path, None);
        }
        pub(crate) fn write(path: &Path, bytes: &[u8]) {
            create(path, Some(bytes));
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unconfirmed_migration_with_failed_readback_refuses_startup() {
        use crate::application::{HeadlessRetirement, HeadlessStartup};
        for inspect_report in [true, false] {
            let temp = crate::configuration::test_fixture::storage_test_directory();
            let root = temp.path().join("Kiki");
            let paths = AppPaths {
                config: root.join("config"),
                frontend_settings_root: root.join("frontend"),
                logs: root.join("logs"),
                dcs_backups: root.join("dcs-backups"),
                dcs_patcher: root.join("dcs-patcher"),
                runtime: root.join("runtime"),
                sessions: root.join("sessions"),
                mode: AppMode::Custom(root.clone()),
                root: root.clone(),
            };
            fixture::dir(&root);
            fixture::dir(&paths.config);
            let original = br#"{ "version":2,"audio":{"input_volume":0.6,"output_volume":0.8,"agent_volume":0.7},"ptt":{"enabled":true,"bindings":{"Radio1":{"device_name":"stick","button_code":4,"display_name":"trigger"}}},"dcs":{"auto_detect":false},"services":{"auto_start":false,"start_on_boot":true} }"#;
            fixture::write(&paths.config.join("settings.json"), original);
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let control = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            fixture::write(
                &paths.env_file(),
                format!(
                    "CORE_HTTP_PORT={}\nCORE_WS_PORT={}\n",
                    listener.local_addr().unwrap().port(),
                    control.local_addr().unwrap().port()
                )
                .as_bytes(),
            );
            drop(control);
            identity::run_stopped_identity_action(
                &paths,
                identity::IdentityAction::InitializeLegacy,
            )
            .unwrap();
            let IntegrationAdmission::Primary(host) =
                IntegrationHost::admit(&paths, || Box::pin(async { false }))
                    .await
                    .unwrap()
            else {
                panic!("expected primary")
            };
            host.configuration
                .fail_migration_confirmation_and_readback_for_test();
            let mut reported_generation = None;
            if inspect_report {
                let report = host.configuration.prepare_migration();
                assert_eq!(report.resources[0].status, "migrated");
                assert_eq!(report.resources[0].durability_confirmed, Some(false));
                assert_eq!(report.resources[0].code.as_deref(), Some("readback_failed"));
                reported_generation = report.resources[0].generation.clone();
                assert!(reported_generation.is_some());
            } else {
                let application = host
                    .start(
                        Arc::new(crate::headless::NullUxEventSink),
                        Arc::new(crate::event_bus::LoggingEventBus),
                    )
                    .unwrap();
                let startup = application.startup().await;
                assert!(
                    matches!(startup, HeadlessStartup::Failed(error) if matches!(error.as_ref(), HeadlessStartupError::Configuration(code) if code == "durability_unconfirmed"))
                );
                assert!(!application.ready());
                assert_eq!(
                    application.quit().wait().await,
                    HeadlessRetirement::Complete
                );
                drop(application);
            }
            let installed = std::fs::read(paths.config.join("settings.json")).unwrap();
            assert_ne!(installed, original);
            let generation = serde_json::from_slice::<serde_json::Value>(&installed).unwrap()
                ["_kiki_configuration"]["generation"]
                .clone();
            if let Some(reported) = reported_generation {
                assert_eq!(generation.as_str(), Some(reported.as_str()));
            }
            assert!(host
                .configuration
                .read(ConfigurationResource::RuntimeSettings)
                .is_ok());
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(
                    &std::fs::read(paths.config.join("settings.json")).unwrap()
                )
                .unwrap()["_kiki_configuration"]["generation"],
                generation
            );
            assert!(host.retire().await);
            drop(host);
            let (owner, _) = ConfigurationOwner::open_integration(&paths).unwrap();
            let report = owner.prepare_migration();
            assert_eq!(report.resources[0].status, "unchanged");
            assert!(validate_resources(&owner).is_ok());
            assert!(owner.read(ConfigurationResource::RuntimeSettings).is_ok());
            let after = std::fs::read(paths.config.join("settings.json")).unwrap();
            assert_eq!(after, installed);
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&after).unwrap()["_kiki_configuration"]
                    ["generation"],
                generation
            );
            drop(owner);
            let IntegrationAdmission::Primary(retry_host) =
                IntegrationHost::admit(&paths, || Box::pin(async { false }))
                    .await
                    .unwrap()
            else {
                panic!("expected primary")
            };
            let retry_application = retry_host
                .start(
                    Arc::new(crate::headless::NullUxEventSink),
                    Arc::new(crate::event_bus::LoggingEventBus),
                )
                .unwrap();
            let retry_startup = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                retry_application.startup(),
            )
            .await
            .unwrap();
            assert!(
                matches!(&retry_startup, HeadlessStartup::Failed(error) if matches!(error.as_ref(), HeadlessStartupError::Bind { endpoint: "HTTP", .. })),
                "expected a retry to reach the reserved HTTP listener; got {retry_startup:?}"
            );
            assert!(!retry_application.ready());
            assert_eq!(
                retry_application.quit().wait().await,
                HeadlessRetirement::Complete
            );
            drop(retry_application);
            assert!(retry_host.retire().await);
            assert_eq!(
                std::fs::read(paths.config.join("settings.json")).unwrap(),
                installed
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn hard_linked_current_authority_cannot_start_or_prepare() {
        let temp = crate::configuration::test_fixture::storage_test_directory();
        let root = temp.path().join("Kiki");
        let paths = AppPaths {
            config: root.join("config"),
            frontend_settings_root: root.join("frontend"),
            logs: root.join("logs"),
            dcs_backups: root.join("dcs-backups"),
            dcs_patcher: root.join("dcs-patcher"),
            runtime: root.join("runtime"),
            sessions: root.join("sessions"),
            mode: AppMode::Custom(root.clone()),
            root: root.clone(),
        };
        fixture::dir(&root);
        fixture::dir(&paths.config);
        let settings = serde_json::to_vec(&crate::settings::Settings {
            version: 3,
            ..Default::default()
        })
        .unwrap();
        let path = paths.settings_file();
        fixture::write(&path, &settings);
        identity::run_stopped_identity_action(&paths, identity::IdentityAction::InitializeLegacy)
            .unwrap();
        let IntegrationAdmission::Primary(host) =
            IntegrationHost::admit(&paths, || Box::pin(async { false }))
                .await
                .unwrap()
        else {
            panic!("expected primary")
        };
        assert!(host
            .configuration
            .read(ConfigurationResource::RuntimeSettings)
            .is_ok());
        std::fs::hard_link(&path, paths.config.join("extra.json")).unwrap();
        assert_eq!(
            host.configuration.prepare_migration().resources[0].status,
            "blocked"
        );
        assert!(host
            .configuration
            .read(ConfigurationResource::RuntimeSettings)
            .is_err());
        let application = host
            .start(
                Arc::new(crate::headless::NullUxEventSink),
                Arc::new(crate::event_bus::LoggingEventBus),
            )
            .unwrap();
        assert!(
            matches!(application.startup().await, crate::application::HeadlessStartup::Failed(error) if matches!(error.as_ref(), HeadlessStartupError::Configuration(_)))
        );
        assert!(!application.ready());
        assert_eq!(
            application.quit().wait().await,
            crate::application::HeadlessRetirement::Complete
        );
        assert!(host.retire().await);
        assert_eq!(std::fs::read(path).unwrap(), settings);
        assert!(!paths.config.join("settings.legacy-recovery.json").exists());
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use crate::{
        application::{
            settings_session::{SettingsSelection, TemporarySettingsParameters},
            HeadlessRetirement, HeadlessStartup,
        },
        configuration::{ConfigurationApplication, FieldApplication},
    };
    use kiki_api::integration_admin::{AdminClient, Endpoint, ObservationStatus};
    use kiki_core::paths::AppMode;
    use serde_json::{json, Value};
    use std::{fs, os::unix::fs::DirBuilderExt, time::Duration};

    pub(super) fn fixture() -> (tempfile::TempDir, AppPaths) {
        let home = std::env::var_os("HOME").expect("native home");
        let directory = tempfile::Builder::new()
            .prefix(".k549")
            .rand_bytes(5)
            .tempdir_in(home)
            .unwrap();
        let paths = paths_at(directory.path().to_owned());
        (directory, paths)
    }

    fn paths_at(root: std::path::PathBuf) -> AppPaths {
        AppPaths {
            config: root.join("config"),
            frontend_settings_root: root.join("frontend"),
            logs: root.join("logs"),
            dcs_backups: root.join("dcs-backups"),
            dcs_patcher: root.join("dcs-patcher"),
            runtime: root.join("runtime"),
            sessions: root.join("sessions"),
            mode: AppMode::Custom(root.clone()),
            root,
        }
    }

    async fn admit(paths: &AppPaths) -> IntegrationHost {
        let IntegrationAdmission::Primary(host) =
            IntegrationHost::admit(paths, || Box::pin(async { true }))
                .await
                .unwrap()
        else {
            panic!("expected a primary")
        };
        host
    }

    #[cfg(feature = "audio-hardware")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires the matching Go CLI and an isolated KIKI_DATA_DIR"]
    async fn macos_integration_start_and_restart_stay_on_owned_v3() {
        use crate::runtime::rio_v3_attachment::Framed;
        use crate::supervisor::process::ProcessManager;
        use crate::{ProcessError, RuntimeError};
        use kiki_desktop_contracts::rio_voice::{RioPreferences, RioProvider};
        use tokio::time::timeout;

        const WAIT: Duration = Duration::from_secs(10);
        let executable = std::env::var_os("KIKI_TEST_OWNED_RIO_EXE").unwrap();
        let data_root = std::path::PathBuf::from(std::env::var_os("KIKI_DATA_DIR").unwrap());
        assert!(data_root.join("isolated-rio-startup-fixture").is_file());
        assert!(
            !ProcessManager::foreground_executable_beside(&std::env::current_exe().unwrap())
                .exists()
        );
        let (fixture, paths) = fixture();
        let host = admit(&paths).await;
        let core = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        fs::write(
            paths.env_file(),
            format!("CORE_WS_PORT={}\n", core.local_addr().unwrap().port()),
        )
        .unwrap();
        let (network, _) = validate_resources(&host.configuration).unwrap();
        assert_eq!(network.bind_host, "127.0.0.1");
        assert_eq!(network.ws_port, core.local_addr().unwrap().port());
        let app = host
            .start(
                Arc::new(crate::headless::NullUxEventSink),
                Arc::new(crate::event_bus::LoggingEventBus),
            )
            .unwrap();
        let HeadlessStartup::Failed(error) = timeout(WAIT, app.startup()).await.unwrap() else {
            panic!("the synthetic Core port must fence real runtime startup");
        };
        assert!(matches!(
            &*error,
            HeadlessStartupError::Bind {
                endpoint: "Core control",
                ..
            }
        ));
        let inputs = app
            .0
            .desktop
            .as_ref()
            .unwrap()
            .direct_inputs
            .clone()
            .unwrap();
        let selected = inputs.select_for_generation().await.unwrap();
        assert!(selected.selected());
        assert!(selected.managed.is_none());
        assert!(selected.uses_owned_foreground());

        let workspace = fixture.path().join("workspace");
        let manager = ProcessManager::new(workspace.clone(), network).unwrap();
        manager.set_core_ipc_token("synthetic-core-authorization".into());
        host.configuration
            .replace_rio_preferences(
                &serde_json::to_vec(&RioPreferences {
                    provider: RioProvider::OpenAi,
                    openai_auth_path: Some(fixture.path().join("absent-auth.json")),
                })
                .unwrap(),
            )
            .unwrap();
        for failure in [
            manager.start_integration_rio(&host.configuration),
            manager.restart_integration_rio(&host.configuration),
        ] {
            let Err(RuntimeError::Process(ProcessError::ProcessSpawn { source })) = failure else {
                panic!("expected the Go executable to be required: {failure:?}");
            };
            assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
            assert!(source
                .to_string()
                .contains("standalone Kiki Rio executable"));
        }
        let sidecar = workspace.join("kiki-rio").join("kiki-rio");
        fs::create_dir_all(sidecar.parent().unwrap()).unwrap();
        fs::copy(executable, sidecar).unwrap();

        manager.start_integration_rio(&host.configuration).unwrap();
        let (stream, instance, retirement) =
            timeout(WAIT, manager.connect_integration_foreground_rio())
                .await
                .unwrap()
                .unwrap()
                .into_parts();
        let mut peer = Framed::from_owned_stream(stream, retirement);
        timeout(WAIT, async {
            peer.send(&json!({"type":"hello","request_id":1,"version":3}))
                .await
                .unwrap();
            let hello = peer.read().await.unwrap();
            assert_eq!(hello["type"], "hello_reply");
            assert_eq!(hello["result"], "ok");
            assert_eq!(peer.read().await.unwrap()["type"], "status");
        })
        .await
        .unwrap();
        manager
            .restart_integration_rio(&host.configuration)
            .unwrap();
        assert_eq!(
            peer.read().await.unwrap_err().kind(),
            std::io::ErrorKind::NotConnected
        );
        let (_, replacement, _) = timeout(WAIT, manager.connect_integration_foreground_rio())
            .await
            .unwrap()
            .unwrap()
            .into_parts();
        assert_ne!(replacement, instance);
        manager.stop_rio().unwrap();
        assert_eq!(
            timeout(WAIT, app.quit().wait()).await.unwrap(),
            HeadlessRetirement::Complete
        );
        assert!(host.retire().await);
    }

    #[tokio::test]
    async fn joined_settings_peer() {
        let Some(root) = std::env::var_os("KIKI_SETTINGS_JOINED_TEST_ROOT") else {
            return;
        };
        let paths = paths_at(root.into());
        assert!(paths
            .root
            .parent()
            .unwrap()
            .join("joined-fixture")
            .is_file());
        let host = admit(&paths).await;
        host.configuration
            .set_application_handler(Arc::new(|_, _, fields| {
                fields
                    .iter()
                    .map(|key| FieldApplication {
                        applied_revision: None,
                        key: key.clone(),
                        application: if key == "audio.rio_volume" {
                            ConfigurationApplication::ApplyFailed
                        } else {
                            ConfigurationApplication::RestartRequired
                        },
                    })
                    .collect()
            }));
        fs::write(paths.root.join("joined-ready"), []).unwrap();
        tokio::task::spawn_blocking(|| std::io::Read::read_exact(&mut std::io::stdin(), &mut [0]))
            .await
            .unwrap()
            .unwrap();
        assert!(host.retire().await);
    }

    #[tokio::test]
    async fn legacy_frontend_can_read_but_cannot_change_settings_on_a_joined_product_peer() {
        use crate::configuration::ConfigurationUpdate;
        use std::process::Stdio;
        use tokio::io::AsyncWriteExt;

        let (directory, _) = fixture();
        fs::write(directory.path().join("joined-fixture"), []).unwrap();
        let root = directory.path().join("run");
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let paths = paths_at(root);
        let mut child = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "application::integration::tests::joined_settings_peer",
            ])
            .env("KIKI_SETTINGS_JOINED_TEST_ROOT", &paths.root)
            .stdin(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        assert_ne!(child.id(), Some(std::process::id()));
        tokio::time::timeout(Duration::from_secs(5), async {
            while !paths.root.join("joined-ready").exists() {
                assert!(
                    child.try_wait().unwrap().is_none(),
                    "Integration peer exited early"
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let frontend = FrontendSettings::default();
        let target = local_target(&paths).unwrap();
        assert!(frontend
            .open_frontend_settings(&paths, None, 1)
            .await
            .is_err());
        assert!(frontend
            .open_frontend_settings(&paths, Some(Uuid::new_v4()), 2)
            .await
            .is_err());
        let view = frontend
            .open_frontend_settings(&paths, Some(target), 3)
            .await
            .unwrap();
        let session = Uuid::parse_str(&view.session_id).unwrap();
        let aircraft = ConfigurationResource::AircraftBindings {
            resource_key: "F-14".into(),
        };
        let read_aircraft = || {
            frontend.request(
                session,
                SettingsAction::Read {
                    resource: aircraft.clone(),
                },
            )
        };
        let SettingsOutcome::Read(absent) = read_aircraft().await.unwrap() else {
            panic!("expected aircraft defaults");
        };
        assert_eq!(absent.defaults, None);
        let ConfigurationDocument::AircraftBindings(mut bindings) = absent.document else {
            panic!("expected aircraft bindings");
        };
        bindings.insert(
            crate::ptt::PttTxSlot::TX1,
            crate::settings::PttBindingConfig {
                device_uuid: None,
                device_name: "Fixture HOTAS".into(),
                button_code: 1,
                display_name: "Fixture trigger".into(),
            },
        );
        let denied = frontend
            .request(
                session,
                SettingsAction::Update {
                    update: ConfigurationUpdate {
                        resource: aircraft.clone(),
                        expected_revision: absent.revision.clone(),
                        document: ConfigurationDocument::AircraftBindings(bindings),
                    },
                },
            )
            .await;
        assert!(matches!(denied, Err(error) if error.code == "unsupported"));
        let SettingsOutcome::Read(persisted) = read_aircraft().await.unwrap() else {
            panic!("expected unchanged aircraft bindings");
        };
        assert_eq!(persisted.revision, absent.revision);
        let resource = ConfigurationResource::RuntimeSettings;
        let observer = attach(&paths, None).await.unwrap();

        let unsupported = frontend
            .request(
                session,
                SettingsAction::Acquire {
                    parameters: TemporarySettingsParameters::CaptureTest {
                        input: SettingsSelection {
                            id: "probe-input".into(),
                            generation: "probe-generation".into(),
                        },
                    },
                    acquire_request_id: "probe-acquire".into(),
                },
            )
            .await
            .err()
            .unwrap();
        assert_eq!(unsupported.code, "unsupported");
        frontend.retire_settings_view(Some(3));
        assert!(frontend
            .request(
                session,
                SettingsAction::Read {
                    resource: resource.clone()
                }
            )
            .await
            .is_err());
        assert!(observer
            .request("settings_read", json!({"resource":"runtime_settings"}))
            .await
            .is_ok());

        let reopened = frontend
            .open_frontend_settings(&paths, Some(target), 4)
            .await
            .unwrap();
        assert_ne!(reopened.session_id, view.session_id);
        frontend.close_settings_session(session);
        assert!(frontend
            .request(
                Uuid::parse_str(&reopened.session_id).unwrap(),
                SettingsAction::Read { resource }
            )
            .await
            .is_ok());
        child.stdin.take().unwrap().write_all(&[0]).await.unwrap();
        assert!(tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success());
        frontend.fence_quit();
        assert!(frontend.wait_for_local_retirement().await);
        assert!(frontend
            .open_frontend_settings(&paths, Some(target), 5)
            .await
            .is_err());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn integration_bootstrap_initializes_after_frontend_preferences() {
        for (retain_preferences, retain_lock) in [(true, true), (true, false), (false, true)] {
            let (_directory, paths) = fixture();
            let storage =
                kiki_core::configuration_storage::ExclusiveConfigurationRoot::frontend_preferences(
                    &paths.root,
                )
                .unwrap();
            let document =
                serde_json::to_vec(&kiki_core::frontend_preferences::Preferences::default())
                    .unwrap();
            if retain_preferences {
                storage.replace(&document).unwrap();
            }
            drop(storage);
            let lock = paths.config.join(".frontend-preferences.lock");
            if !retain_lock {
                fs::remove_file(&lock).unwrap();
            }
            let paths_for_race = paths.clone();
            let overlapping = tokio::spawn(async move {
                IntegrationHost::admit(&paths_for_race, || Box::pin(async { true }))
                    .await
                    .ok()
            });
            let also = IntegrationHost::admit(&paths, || Box::pin(async { true }))
                .await
                .ok();
            let leaders: Vec<_> = [also, overlapping.await.unwrap()]
                .into_iter()
                .filter_map(|launch| match launch {
                    Some(IntegrationAdmission::Primary(host)) => Some(host),
                    _ => None,
                })
                .collect();
            assert_eq!(leaders.len(), 1);
            assert_eq!(lock.exists(), retain_lock);
            assert_eq!(
                kiki_core::configuration_storage::ExclusiveConfigurationRoot::read_frontend_preferences(&paths.root).unwrap(),
                retain_preferences.then_some(document),
            );
            assert!(leaders[0].retire().await);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn product_dcs_observation_is_passive_while_runtime_is_unavailable() {
        use serde_json::json;
        use std::time::Duration;
        use tokio::{sync::watch, time::timeout};

        let (_fixture, paths) = fixture();
        let host = admit(&paths).await;
        let target = local_target(&paths).unwrap();
        let token = Uuid::new_v4();
        let (selection, selected) = watch::channel(Some(token));
        timeout(
            Duration::from_secs(5),
            observe_dcs(&paths, target, selected, token, |message| {
                if message["status"] == "current" {
                    assert_eq!(message["state"]["runtime_ready"], false);
                    assert!(message["runtime"].is_null());
                    selection.send_replace(None);
                }
                true
            }),
        )
        .await
        .unwrap()
        .unwrap();
        let client = attach(&paths, Some(target)).await.unwrap();
        let history = client
            .request(
                "history",
                json!({"source":"radio","cursor":null,"limit":40}),
            )
            .await
            .unwrap();
        assert_eq!(history["history"]["availability"], "unavailable");
        assert_eq!(client.attachment()["runtime_ready"], false);
        client.close().await.unwrap();
        assert!(host.retire().await);
    }

    async fn attach(
        paths: &AppPaths,
        target: Option<Uuid>,
    ) -> Result<AdminClient, kiki_api::integration_admin::AdminError> {
        let endpoint = paths.integration_admin_endpoint();
        let endpoint = Endpoint::new(endpoint.parent().unwrap()).unwrap();
        let identity = identity::committed_identity(paths).unwrap();
        AdminClient::connect(
            &endpoint,
            &target.unwrap_or(identity.target_id).to_string(),
            &identity.admin_credential().unwrap(),
            vec!["configuration_application".into(), "operations".into()],
        )
        .await
    }

    #[tokio::test]
    async fn development_management_authenticates_under_a_long_home() {
        let Some(home) = std::env::var_os("KIKI_DARWIN_MANAGEMENT_FIXTURE_HOME") else {
            return;
        };
        let home = std::path::PathBuf::from(home);
        assert_eq!(std::env::var_os("HOME").as_deref(), Some(home.as_os_str()));
        assert!(home.join("management-fixture").is_file());
        assert!(std::env::var_os("KIKI_DATA_DIR").is_none());
        assert!(std::env::var_os("XDG_DATA_HOME").is_none());
        assert_eq!(std::env::var("KIKI_DEV").as_deref(), Ok("1"));

        let paths = AppPaths::resolve().unwrap();
        assert_eq!(paths.mode, AppMode::Dev);
        assert_eq!(paths.root.parent(), Some(home.as_path()));
        assert!(!paths.root.exists());
        let endpoint = paths.integration_admin_endpoint();
        assert!(
            home.join(".local/share/kiki-dev/0123456789abcdef")
                .join("runtime/integration-admin/integration.sock")
                .as_os_str()
                .len()
                >= 104
        );

        let host = admit(&paths).await;
        assert!(endpoint.exists());
        let client = attach(&paths, None).await.unwrap();
        client.close().await.unwrap();
        assert!(host.retire().await);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn integration_bootstrap_withholds_flight_after_committed_migration_readback_failure() {
        let (_directory, paths) = fixture();
        let host = admit(&paths).await;
        let path = paths.settings_file();
        let displaced = paths.config.join("settings-committed.json");
        let legacy = br#"{"version":2,"audio":{"input_volume":0.6,"output_volume":0.8,"agent_volume":0.7},"ptt":{"enabled":true,"bindings":{"Radio1":{"device_name":"stick","button_code":4,"display_name":"trigger"}}},"dcs":{"auto_detect":false},"services":{"auto_start":false,"start_on_boot":true}}"#;
        fs::write(&path, legacy).unwrap();
        let hook_path = path.clone();
        let hook_displaced = displaced.clone();
        host.configuration
            .after_migration_replace_for_test(move || {
                fs::rename(&hook_path, &hook_displaced).unwrap();
                fs::DirBuilder::new()
                    .mode(0o700)
                    .create(&hook_path)
                    .unwrap();
            });
        // Hold the actual configured port. Any listener acquisition before
        // configuration admission would report a bind error instead.
        let initial = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let initial_port = initial.local_addr().unwrap().port();
        let control_reservation = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let control_port = control_reservation.local_addr().unwrap().port();
        fs::write(
            paths.env_file(),
            format!("CORE_HTTP_PORT={initial_port}\nCORE_WS_PORT={control_port}\n"),
        )
        .unwrap();
        drop(control_reservation);
        let application = host
            .start(
                Arc::new(crate::headless::NullUxEventSink),
                Arc::new(crate::event_bus::LoggingEventBus),
            )
            .unwrap();
        let startup = application.startup().await;
        assert!(
            matches!(&startup, HeadlessStartup::Failed(error)
            if matches!(**error, HeadlessStartupError::Configuration(ref code) if code == "unavailable")),
            "{startup:?}"
        );
        assert!(!application.ready());
        let bytes = fs::read(&displaced).unwrap();
        assert_ne!(bytes, legacy);
        assert_eq!(
            fs::read(paths.config.join("settings.legacy-recovery.json")).unwrap(),
            legacy
        );

        let client = attach(&paths, None).await.unwrap();
        assert_eq!(client.attachment()["runtime_ready"], false);
        assert!(client
            .request("settings_read", json!({"resource":"runtime_settings"}))
            .await
            .is_err());
        let repair = client
            .request("settings_read", json!({"resource":"runtime_environment"}))
            .await
            .unwrap();
        assert_eq!(repair["resource"], "runtime_environment");
        let snapshot = host
            .configuration
            .read(ConfigurationResource::RuntimeEnvironment)
            .unwrap();
        let ConfigurationDocument::RuntimeEnvironment(mut environment) = snapshot.document else {
            panic!("expected runtime environment");
        };
        let repaired = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        environment.insert(
            "core.http-port".into(),
            Some(repaired.local_addr().unwrap().port().to_string()),
        );
        let updated = host
            .configuration
            .update(crate::configuration::ConfigurationUpdate {
                resource: snapshot.resource,
                expected_revision: snapshot.revision,
                document: ConfigurationDocument::RuntimeEnvironment(environment),
            });
        assert_eq!(updated.status, "committed");
        assert!(!application.ready());
        fs::remove_dir(&path).unwrap();
        fs::rename(displaced, path).unwrap();
        let restored = client
            .request("settings_read", json!({"resource":"runtime_settings"}))
            .await
            .unwrap();
        assert_eq!(restored["document"]["dcs"]["auto_detect"], false);
        let mut state = application.0.current.lock().state.subscribe();
        tokio::time::timeout(
            Duration::from_secs(5),
            state.wait_for(|state| state.retirement == Some(HeadlessRetirement::Complete)),
        )
        .await
        .unwrap()
        .unwrap();
        drop(initial);
        application.restart_runtime().await.unwrap();
        let restarted = application.startup().await;
        assert!(
            matches!(&restarted, HeadlessStartup::Failed(error)
                if matches!(error.as_ref(), HeadlessStartupError::Bind { endpoint: "HTTP", source }
                    if source.kind() == std::io::ErrorKind::AddrInUse)),
            "{restarted:?}"
        );
        drop(repaired);

        assert_eq!(
            application.quit().wait().await,
            HeadlessRetirement::Complete
        );
        assert!(host.retire().await);
        assert!(!paths.integration_admin_endpoint().exists());
    }

    #[tokio::test]
    async fn integration_restart_waits_for_active_flight_retirement() {
        use crate::application::{supervise, Acquired, Application, StartupConfiguration};

        let (_directory, paths) = fixture();
        let host = admit(&paths).await;
        let http = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let control = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        fs::write(
            paths.env_file(),
            format!(
                "CORE_HTTP_PORT={}\nCORE_WS_PORT={}\n",
                http.local_addr().unwrap().port(),
                control.local_addr().unwrap().port(),
            ),
        )
        .unwrap();
        drop(control);
        let (retiring, retiring_receipt) = tokio::sync::oneshot::channel();
        let (finish_retirement, finish_receipt) = tokio::sync::oneshot::channel();
        let flight = tokio::spawn(std::future::pending::<()>());
        let previous = supervise(
            |_| async move {
                Acquired {
                    critical: Some([flight.abort_handle(), flight.abort_handle()]),
                    resources: flight,
                    wiring: None,
                    result: Ok(()),
                }
            },
            |flight, _| async move {
                retiring.send(()).unwrap();
                finish_receipt.await.unwrap();
                flight.abort();
                flight.await.unwrap_err().is_cancelled()
            },
        );
        let application = Arc::new(DesktopApplication(
            Application {
                current: parking_lot::Mutex::new(previous.clone()),
                generation: tokio::sync::watch::channel(false).0,
                executor: tokio::runtime::Handle::current(),
                configuration: host.configuration.clone(),
                startup: StartupConfiguration::GuardedIntegration,
                desktop: None,
                rio_custody: Arc::new(std::sync::OnceLock::new()),
            },
            Some(host.settings.clone()),
        ));
        assert!(matches!(
            application.startup().await,
            HeadlessStartup::Ready
        ));
        let restart = tokio::spawn({
            let application = application.clone();
            async move { application.restart_runtime().await }
        });
        tokio::time::timeout(Duration::from_secs(3), retiring_receipt)
            .await
            .unwrap()
            .unwrap();
        assert!(!application.ready());
        assert!(Arc::ptr_eq(&previous, &application.0.current.lock()));
        assert!(!restart.is_finished());
        finish_retirement.send(()).unwrap();
        restart.await.unwrap().unwrap();
        assert!(!Arc::ptr_eq(&previous, &application.0.current.lock()));
        assert!(matches!(
            application.startup().await,
            HeadlessStartup::Failed(error)
                if matches!(error.as_ref(), HeadlessStartupError::Bind { endpoint: "HTTP", .. })
        ));

        let client = attach(&paths, None).await.unwrap();
        assert!(client
            .request("settings_read", json!({"resource":"runtime_environment"}))
            .await
            .is_ok());
        assert_eq!(
            application.quit().wait().await,
            HeadlessRetirement::Complete
        );
        assert!(host.retire().await);
    }

    #[tokio::test]
    async fn integration_bootstrap_seeds_and_forwards_application_state_to_authenticated_client() {
        let (_directory, paths) = fixture();
        let host = admit(&paths).await;
        assert!(matches!(
            IntegrationHost::admit(&paths, || Box::pin(async { false })).await,
            Ok(IntegrationAdmission::ActivatedExisting)
        ));
        assert!(attach(&paths, Some(Uuid::new_v4())).await.is_err());

        let client = attach(&paths, None).await.unwrap();
        let mut observations = client.observation();
        let initial = tokio::time::timeout(
            Duration::from_secs(3),
            observations.wait_for(|state| state.status == ObservationStatus::Current),
        )
        .await
        .unwrap()
        .unwrap()
        .clone();
        assert_eq!(
            initial.projections["configuration_application"].state["applications"],
            json!([])
        );
        assert!(initial.projections.contains_key("operations"));
        host.configuration
            .set_application_handler(Arc::new(|_, _, keys| {
                keys.iter()
                    .map(|key| FieldApplication {
                        applied_revision: None,
                        key: key.clone(),
                        application: if key == "audio.rio_volume" {
                            ConfigurationApplication::ApplyFailed
                        } else {
                            ConfigurationApplication::RestartRequired
                        },
                    })
                    .collect()
            }));
        let snapshot = host
            .configuration
            .read(ConfigurationResource::RuntimeSettings)
            .unwrap();
        let ConfigurationDocument::RuntimeSettings(mut settings) = snapshot.document else {
            panic!("expected runtime settings");
        };
        settings.audio.rio_volume = 0.7;
        settings.dcs.auto_detect = false;
        let commit = host
            .configuration
            .update(crate::configuration::ConfigurationUpdate {
                resource: snapshot.resource,
                expected_revision: snapshot.revision,
                document: ConfigurationDocument::RuntimeSettings(settings),
            });
        assert_eq!(commit.status, "committed");
        let current = tokio::time::timeout(
            Duration::from_secs(3),
            observations.wait_for(|state| {
                state
                    .projections
                    .get("configuration_application")
                    .is_some_and(|projection| projection.revision > 0)
            }),
        )
        .await
        .unwrap()
        .unwrap()
        .clone();
        let application =
            &current.projections["configuration_application"].state["applications"][0];
        assert_eq!(application["revision"], json!(commit.revision));
        let fields = application["fields"].as_array().unwrap();
        for expected in ["apply_failed", "restart_required"] {
            assert!(fields.iter().any(|field| field["application"] == expected));
        }
        assert_eq!(application.get("document"), None::<&Value>);
        assert!(host.retire().await);
    }
}
