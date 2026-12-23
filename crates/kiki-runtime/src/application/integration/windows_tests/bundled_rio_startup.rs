use super::*;
use crate::application::{HeadlessRetirement, HeadlessStartup, HeadlessStartupError};
use crate::runtime::rio_v3_attachment::VoicePeer;
use crate::supervisor::process::{IntegrationRioPath, ProcessManager};
use crate::{ProcessError, RuntimeError};
use kiki_desktop_contracts::rio_voice::{RioPreferences, RioProvider};
use serde_json::json;
use std::{io, path::PathBuf, time::Duration};
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(10);

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires an isolated KIKI_DATA_DIR and an explicit Rio launch fixture"]
async fn integration_entry_keeps_v4_for_owned_and_managed_rio() {
    let preference = std::env::var_os("KIKI_RIO_SUPERVISOR");
    assert!(preference.is_none_or(|value| value == "v2"));
    let fixture_root = PathBuf::from(std::env::var_os("KIKI_DATA_DIR").unwrap());
    assert!(fixture_root.join("isolated-rio-startup-fixture").is_file());
    let executable = std::env::current_exe().unwrap();
    let sidecar = ProcessManager::foreground_executable_beside(&executable);
    let scenario = std::env::var("KIKI_TEST_RIO_LAUNCH").unwrap();
    match scenario.as_str() {
        "bundled" => assert!(sidecar.is_file()),
        "missing" | "managed" | "managed-invalid" => assert!(!sidecar.exists()),
        "invalid" => assert_eq!(std::fs::read(sidecar).unwrap(), b"invalid fixture"),
        _ => panic!("unknown Rio launch fixture: {scenario}"),
    }
    // Exit the normal startup path before it can acquire any native devices
    // or start Core's VAICOM and DCS-BIOS services.
    let _occupied = std::net::TcpListener::bind("127.0.0.1:0")
        .expect("reserve the fixture's Core control port");
    let core = _occupied.local_addr().unwrap();
    let (profile, host) = direct_runtime_host_with_ports(Some(core.port()), None).await;
    let (network, _) = validate_resources(&host.configuration).unwrap();
    assert_eq!(network.bind_host, core.ip().to_string());
    assert_eq!(network.ws_port, core.port());
    let managed_listener = if scenario == "managed" {
        Some(tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap())
    } else {
        None
    };
    let managed_endpoint = managed_listener
        .as_ref()
        .map(|listener| listener.local_addr().unwrap());
    let bad_identity = scenario == "managed-invalid";
    let (called, mut observed) = tokio::sync::watch::channel(false);
    let app = host
        .start_with_managed_rio(
            Arc::new(crate::headless::NullUxEventSink),
            Arc::new(crate::event_bus::LoggingEventBus),
            move || {
                called.send_replace(true);
                async move {
                    if let Some(endpoint) = managed_endpoint {
                        let stream = tokio::net::TcpStream::connect(endpoint).await?;
                        return Ok((stream, "synthetic-managed-v4".into()));
                    }
                    Err(if bad_identity {
                        io::ErrorKind::InvalidData
                    } else {
                        io::ErrorKind::NotFound
                    }
                    .into())
                }
            },
        )
        .unwrap();
    timeout(WAIT, observed.wait_for(|called| *called))
        .await
        .unwrap()
        .unwrap();
    let HeadlessStartup::Failed(error) = timeout(WAIT, app.startup()).await.unwrap() else {
        panic!("the reserved Core port must fence startup");
    };
    assert!(matches!(
        error.as_ref(),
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
    let path = selected.integration_rio_path().unwrap();
    assert_eq!(
        timeout(WAIT, app.quit().wait()).await.unwrap(),
        HeadlessRetirement::Complete
    );
    assert!(host.retire().await);

    let manager = ProcessManager::new(profile.path().to_owned(), network).unwrap();
    manager.select_integration_rio_path(path);
    let configuration = ConfigurationOwner::fixture();
    if managed_endpoint.is_some() || bad_identity {
        assert_eq!(path, IntegrationRioPath::Managed);
        let connect = selected.managed.unwrap();
        let connection = connect().await;
        if bad_identity {
            assert_eq!(connection.unwrap_err().kind(), io::ErrorKind::InvalidData);
        } else {
            assert_eq!(connection.unwrap().1, "synthetic-managed-v4");
        }
        for result in [
            manager.start_integration_rio(&configuration),
            manager.restart_integration_rio(&configuration),
        ] {
            let Err(RuntimeError::Process(ProcessError::ProcessSpawn { source })) = result else {
                panic!("managed v4 must refuse supervisor Start/Restart: {result:?}");
            };
            assert_eq!(source.kind(), io::ErrorKind::Unsupported);
        }
        return;
    }

    // Exercise the DCS supervisor branch independently of the fenced Core.
    assert_eq!(path, IntegrationRioPath::Foreground);
    assert!(selected.managed.is_none());
    configuration
        .replace_rio_preferences(
            &serde_json::to_vec(&RioPreferences {
                provider: RioProvider::OpenAi,
                openai_auth_path: Some(profile.path().join("absent-fixture-auth.json")),
            })
            .unwrap(),
        )
        .unwrap();
    manager.set_core_ipc_token("synthetic-core-authorization".into());
    let started = manager.start_integration_rio(&configuration);
    if scenario != "bundled" {
        let Err(RuntimeError::Process(ProcessError::ProcessSpawn { source })) = started else {
            panic!("expected error from the selected Go supervisor route: {started:?}");
        };
        if scenario == "missing" {
            assert_eq!(source.kind(), io::ErrorKind::NotFound);
            assert!(source
                .to_string()
                .contains("build or install the standalone Kiki Rio executable"));
        } else {
            assert!(source
                .to_string()
                .contains("create suspended Rio child in Job"));
        }
        assert!(manager.connect_integration_foreground_rio().await.is_err());
        return;
    }
    started.unwrap();
    let (stream, instance, retirement) =
        timeout(WAIT, manager.connect_integration_foreground_rio())
            .await
            .unwrap()
            .unwrap()
            .into_parts();
    let mut peer = VoicePeer::owned(stream, retirement).await.unwrap();
    timeout(WAIT, async {
        peer.send(&json!({"type":"hello", "request_id":1, "version":4}))
            .await
            .unwrap();
        let hello = peer.read().await.unwrap();
        assert_eq!(hello["type"], "hello_reply");
        assert_eq!(hello["result"], "ok");
        let status = peer.read().await.unwrap();
        assert_eq!(status["type"], "status");
        assert!(status["operation_id"].is_null());
        assert_ne!(status["provider"], "ready");
    })
    .await
    .unwrap();
    manager.restart_integration_rio(&configuration).unwrap();
    assert_eq!(
        peer.send(&json!({"type":"heartbeat", "request_id":2}))
            .await
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotConnected
    );
    let (_, replacement, _) = timeout(WAIT, manager.connect_integration_foreground_rio())
        .await
        .unwrap()
        .unwrap()
        .into_parts();
    assert_ne!(replacement, instance);
    manager.stop_rio().unwrap();
}
