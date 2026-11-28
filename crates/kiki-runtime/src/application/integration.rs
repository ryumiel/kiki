//! Product admission, configuration repair, and flight lifetime for Integration.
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

#[cfg(any(target_os = "macos", windows))]
mod administration;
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
        let start = || {
            let application = Arc::new(DesktopApplication::start_integration(
                self.configuration.clone(),
                self.settings.clone(),
                sink,
                bus,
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

#[cfg(all(test, windows))]
pub(crate) mod windows_tests {
    use super::*;
    use kiki_core::paths::AppMode;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn lifecycle_discovery_distinguishes_absence_from_retiring_custody() {
        let temp = crate::configuration::test_fixture::storage_test_directory();
        let root = temp.path().join("Kiki");
        let paths = AppPaths {
            config: root.join("config"),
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
