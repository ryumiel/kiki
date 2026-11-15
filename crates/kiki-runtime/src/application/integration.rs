//! Product admission, configuration repair, and flight lifetime for Integration.
use super::{identity, DesktopApplication, HeadlessStartupError};
use crate::{
    configuration::{ConfigurationDocument, ConfigurationOwner, ConfigurationResource},
    event_bus::RuntimeEventBus,
    ux_events::UxEventSink,
};
use kiki_core::{config_registry::NetworkConfig, paths::AppPaths};
use std::sync::Arc;
use uuid::Uuid;

#[cfg(target_os = "macos")]
mod administration;

pub fn local_target(paths: &AppPaths) -> Result<Uuid, identity::IdentityError> {
    Ok(identity::committed_identity(paths)?.target_id)
}

pub enum IntegrationAdmission {
    ActivatedExisting,
    Primary(IntegrationHost),
}

pub struct IntegrationHost {
    configuration: Arc<ConfigurationOwner>,
    #[cfg(target_os = "macos")]
    administration: administration::Administration,
}

impl IntegrationHost {
    pub async fn admit(
        paths: &AppPaths,
        show: impl Fn() -> futures_util::future::BoxFuture<'static, bool> + Send + Sync + 'static,
    ) -> Result<IntegrationAdmission, Box<dyn std::error::Error>> {
        #[cfg(target_os = "macos")]
        if administration::show_existing(paths).await? {
            return Ok(IntegrationAdmission::ActivatedExisting);
        }

        let (configuration, identity) = ConfigurationOwner::open_integration(paths)?;
        #[cfg(target_os = "macos")]
        let administration = match administration::Administration::bind(
            paths,
            configuration.clone(),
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
        #[cfg(not(target_os = "macos"))]
        let _ = (identity, show);

        Ok(IntegrationAdmission::Primary(Self {
            configuration,
            #[cfg(target_os = "macos")]
            administration,
        }))
    }

    pub fn start(
        &self,
        network: NetworkConfig,
        sink: Arc<dyn UxEventSink>,
        bus: Arc<dyn RuntimeEventBus>,
    ) -> Result<Arc<DesktopApplication>, kiki_api::integration_admin::AdminError> {
        let start = || {
            Arc::new(DesktopApplication::start_integration(
                self.configuration.clone(),
                network,
                sink,
                bus,
            ))
        };
        #[cfg(target_os = "macos")]
        {
            self.administration.start_application(start)
        }
        #[cfg(not(target_os = "macos"))]
        {
            Ok(start())
        }
    }

    pub fn allows_settings(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.administration.allows_settings()
        }
        #[cfg(not(target_os = "macos"))]
        {
            true
        }
    }

    /// Fence administration immediately and confirm owned task/socket retirement.
    pub async fn retire(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.administration.retire().await
        }
        #[cfg(not(target_os = "macos"))]
        {
            true
        }
    }
}

#[cfg(target_os = "macos")]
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

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use crate::{
        application::{HeadlessRetirement, HeadlessStartup},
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
        let root = directory.path().to_owned();
        let paths = AppPaths {
            config: root.join("config"),
            logs: root.join("logs"),
            dcs_backups: root.join("dcs-backups"),
            dcs_patcher: root.join("dcs-patcher"),
            runtime: root.join("runtime"),
            sessions: root.join("sessions"),
            mode: AppMode::Custom(root.clone()),
            root,
        };
        (directory, paths)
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
                NetworkConfig::default(),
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
        let mut document = repair["document"].clone();
        let repaired = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        document["core.http-port"] = json!(repaired.local_addr().unwrap().port().to_string());
        let updated = client
            .request(
                "settings_update",
                json!({
                    "resource": "runtime_environment",
                    "expected_revision": repair["revision"],
                    "document": document,
                }),
            )
            .await
            .unwrap();
        assert_eq!(updated["results"][0]["status"], "committed");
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
        use crate::application::{supervise, Acquired, Application};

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
        let application = Arc::new(DesktopApplication(Application {
            current: parking_lot::Mutex::new(previous.clone()),
            generation: tokio::sync::watch::channel(false).0,
            executor: tokio::runtime::Handle::current(),
            configuration: host.configuration.clone(),
            network: NetworkConfig::default(),
            desktop: None,
            integration: true,
            rio_custody: Arc::new(std::sync::OnceLock::new()),
        }));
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
        let read = client
            .request("settings_read", json!({"resource":"runtime_settings"}))
            .await
            .unwrap();
        let mut document = read["document"].clone();
        document["audio"]["rio_volume"] = json!(0.7);
        document["dcs"]["auto_detect"] = json!(false);
        let update = json!({"resource":"runtime_settings", "expected_revision":read["revision"], "document":document});
        let commit = client
            .request("settings_update", update.clone())
            .await
            .unwrap();
        assert_eq!(commit["results"][0]["status"], "committed");
        let stale = client.request("settings_update", update).await.unwrap();
        assert_eq!(stale["results"][0]["error"], "stale_revision");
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
        assert_eq!(application["revision"], commit["results"][0]["revision"]);
        let fields = application["fields"].as_array().unwrap();
        for expected in ["apply_failed", "restart_required"] {
            assert!(fields.iter().any(|field| field["application"] == expected));
        }
        assert_eq!(application.get("document"), None::<&Value>);
        assert!(host.retire().await);
    }
}
