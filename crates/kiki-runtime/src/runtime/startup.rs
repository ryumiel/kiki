use std::sync::{atomic::AtomicBool, Arc};

use kiki_api::world_model::WorldModel;
use kiki_api::{run_http_server, ApiRuntime, StreamBroadcaster};
use kiki_core::contracts::OverlayPayload;
use kiki_dcs::dcs_bios::DcsControlCatalog;
use kiki_dcs::dcs_lua::DcsCommand;
use kiki_dcs::vaicom::VaicomClient;
use log::{info, warn};
use tokio::sync::{broadcast, mpsc, RwLock};
use tokio::task::JoinHandle;

use super::lua_task::run_dcs_lua_client;
use super::monitor_tasks::run_stream_status_monitor;
use super::udp_task::run_udp_listener;
use super::vaicom_task::{run_vaicom_manager, VaicomManagerContext};
use super::ws_task::run_ws_server;
use super::{
    ws_audio_task, ws_task, CoreRuntime, CoreRuntimeConfig, CriticalListeners, RadioMessage,
    RequiredTasks, RuntimeHandles, StartupListeners, TranscriptEvent,
};
use crate::application::HeadlessAdmission;

// Preserve the original target for existing runtime log filters.
const LOG_TARGET: &str = "kiki_runtime::runtime";

impl CoreRuntime {
    pub async fn start_with_runtime(
        config: CoreRuntimeConfig,
        shutdown_rx: broadcast::Receiver<()>,
    ) -> RuntimeHandles {
        Self::start_with_listeners(config, shutdown_rx, None)
            .await
            .0
    }

    pub(crate) async fn start_with_listeners(
        config: CoreRuntimeConfig,
        shutdown_rx: broadcast::Receiver<()>,
        listeners: Option<CriticalListeners>,
    ) -> (RuntimeHandles, [tokio::task::AbortHandle; 2]) {
        let startup = listeners.map_or(StartupListeners::Unbound, StartupListeners::Managed);
        let (mut handles, RequiredTasks { control, http }) =
            Self::start_core(config, shutdown_rx, startup, &mut Vec::new()).await;
        let critical = [control.abort_handle(), http.abort_handle()];
        handles.task_handles.extend([control, http]);
        (handles, critical)
    }

    pub(super) async fn start_core(
        config: CoreRuntimeConfig,
        shutdown_rx: broadcast::Receiver<()>,
        startup: StartupListeners,
        handles: &mut Vec<JoinHandle<()>>,
    ) -> (RuntimeHandles, RequiredTasks) {
        let listeners = match &startup {
            StartupListeners::Managed(listeners) => Some(listeners),
            _ => None,
        };
        let ipc_token_dir = config.data_dir.clone();
        #[cfg(all(windows, any(test, feature = "desktop-lifecycle-test")))]
        let guarded_fixture_token_dir =
            listeners.and_then(|listeners| listeners.fixture_ipc_token_dir.as_ref());
        #[cfg(all(windows, any(test, feature = "desktop-lifecycle-test")))]
        let ipc_token_dir = guarded_fixture_token_dir.cloned().or(ipc_token_dir);

        // Generate IPC auth token before spawning any server tasks.
        // Only enforce auth when the token can actually be distributed.
        let ipc_token: Option<Arc<str>> = if std::env::var(kiki_core::ipc_token::ENV_VAR_NAME)
            .ok()
            .filter(|v| !v.trim().is_empty())
            .is_some()
        {
            // Explicit env var override — always enforce auth.
            // Also write the token file when data_dir is available so that
            // file-based IPC clients can obtain the same token.
            let token = kiki_core::ipc_token::resolve_token();
            if let Some(token_dir) = &ipc_token_dir {
                if let Err(e) = kiki_core::ipc_token::write_token_file(&token, token_dir) {
                    warn!(target: LOG_TARGET,
                        "Failed to write IPC token file for env-provided token: {}. Auth remains enabled via KIKI_IPC_TOKEN.",
                        e
                    );
                }
            }
            Some(Arc::from(token.as_str()))
        } else if let Some(token_dir) = &ipc_token_dir {
            // Generate and write token file.
            // Only enforce auth if the file write succeeded; otherwise clients
            // cannot obtain the token and would be permanently locked out.
            let token = kiki_core::ipc_token::resolve_token();
            match kiki_core::ipc_token::write_token_file(&token, token_dir) {
                Ok(_) => Some(Arc::from(token.as_str())),
                Err(e) => {
                    warn!(target: LOG_TARGET, "Failed to write IPC token file: {}. IPC auth disabled.", e);
                    None
                }
            }
        } else {
            // No data_dir and no env var — cannot distribute token, skip auth
            warn!(target: LOG_TARGET, "IPC auth disabled: no data_dir configured and KIKI_IPC_TOKEN not set");
            None
        };

        if ipc_token.is_none() {
            let bind_addr = &config.network.bind_host;
            // `parse_bind_host` already guarantees an IPv4 literal by the time
            // we observe the snapshot, so this parse cannot fail. On the
            // impossible Err path we conservatively treat the address as
            // non-loopback and still warn the operator.
            let is_loopback = bind_addr
                .parse::<std::net::Ipv4Addr>()
                .map(|ip| ip.is_loopback())
                .unwrap_or(false);
            if !is_loopback {
                warn!(target: LOG_TARGET,
                    "IPC auth is disabled but CORE_BIND_ADDR={} — server is network-accessible without authentication",
                    bind_addr
                );
            }
        }

        let (command_tx, command_rx) = mpsc::channel::<DcsCommand>(32);
        let (radio_message_tx, mut radio_message_rx) = mpsc::channel::<RadioMessage>(32);
        let (overlay_tx, _) = broadcast::channel::<OverlayPayload>(64);
        let runtime = Arc::new(RwLock::new(CoreRuntime::new(
            command_tx,
            config.vaicom_mode,
            overlay_tx.clone(),
            config.session_dir,
            config.dcs_bios_dir.as_deref(),
            config.data_dir.as_deref(),
        )));
        if let Some(listeners) = listeners {
            runtime.write().await.headless_admission = Some(listeners.admission.clone());
        }
        if let (Some(json_dir), Some(dcs_root)) = (&config.dcs_bios_dir, &config.dcs_install_dir) {
            if let Some(bios_root) = json_dir.parent().and_then(std::path::Path::parent) {
                runtime
                    .write()
                    .await
                    .ingest
                    .configure_reconstruction(bios_root, dcs_root);
            }
        }
        let world_model = WorldModel::default();
        let runtime_instance_id = world_model.context.lifecycle.core_instance_id.clone();
        let world_model = Arc::new(RwLock::new(world_model));
        runtime.write().await.context_fence =
            Some(world_model.read().await.context.dispatch_fence.clone());
        world_model.write().await.snapshot_v2.gauges =
            runtime.read().await.ingest.reconstructed_gauges();
        let bios_controls = runtime.read().await.ingest.controls().clone();
        let stream_broadcaster = StreamBroadcaster::new(Box::new(DcsControlCatalog::for_aircraft(
            "F-14B",
            bios_controls,
        )));
        world_model
            .write()
            .await
            .set_context_catalog(stream_broadcaster.cockpit_metadata());
        let (transcript_tx, _) = broadcast::channel::<TranscriptEvent>(64);
        let (rio_status_tx, _) = broadcast::channel::<String>(16);
        let rio_connected = Arc::new(AtomicBool::new(false));
        let rio_audio_connected = Arc::new(AtomicBool::new(false));
        let audio_ws_bound = Arc::new(AtomicBool::new(false));
        // Spawn radio message processing task
        let radio_output = overlay_tx.clone();
        let mut radio_shutdown = shutdown_rx.resubscribe();
        handles.push(tokio::spawn(async move {
            while let Some(msg) = tokio::select! {
                biased;
                _ = radio_shutdown.recv() => None,
                msg = radio_message_rx.recv() => msg,
            } {
                crate::live_feedback::radio(&radio_output, &msg);
            }
        }));

        #[cfg(all(windows, any(test, feature = "desktop-lifecycle-test")))]
        let guarded_fixture = guarded_fixture_token_dir.is_some();
        #[cfg(test)]
        let start_external_adapters =
            listeners.is_none_or(|listeners| !listeners.isolate_external_adapters);
        #[cfg(not(test))]
        let start_external_adapters = true;
        #[cfg(all(windows, any(test, feature = "desktop-lifecycle-test")))]
        let start_external_adapters = start_external_adapters && !guarded_fixture;
        #[cfg(test)]
        assert!(
            !start_external_adapters
                || std::env::var_os("KIKI_TEST_REQUIRE_ISOLATED_CORE").is_none(),
            "Core fixture attempted to start installed simulator or audio adapters"
        );
        if listeners.is_some_and(|listeners| listeners.isolated_desktop) {
            assert!(!start_external_adapters && config.vaicom_mode);
            assert_eq!(config.network.bind_host, "127.0.0.1");
            assert_eq!(config.network.audio_ws_port, 0);
            log::info!(target: LOG_TARGET,
                "Native Integration fixture owns loopback Core IPC and no installed adapters"
            );
        }
        // The dedicated readiness binary still exercises the real audio bind
        // and startup barrier. Only its Standalone simulator tasks are absent.
        let readiness =
            cfg!(kiki_cli_readiness) && matches!(startup, StartupListeners::Standalone { .. });
        let start_simulator = start_external_adapters && !readiness;
        let installed_vaicom = async move {
            #[cfg(kiki_cli_readiness)]
            reject_installed_adapter("VAICOM");
            #[cfg(all(windows, any(test, feature = "desktop-lifecycle-test")))]
            assert!(
                !guarded_fixture,
                "guarded Core fixture attempted to start installed VAICOM"
            );
            VaicomClient::new().await
        };
        let dcs_lua_command_rx = match config.vaicom_mode {
            false => command_rx,
            true if readiness => command_rx,
            // The per-instance token directory marks guarded Integration tests.
            #[cfg(all(windows, any(test, feature = "desktop-lifecycle-test")))]
            true if guarded_fixture => {
                start_fixture_vaicom(command_rx, shutdown_rx.resubscribe(), handles)
            }
            true => {
                if let Some((client, command_rx)) =
                    vaicom_executor(installed_vaicom.await, command_rx)
                {
                    let vaicom_client = Arc::new(client);
                    runtime
                        .write()
                        .await
                        .set_vaicom_client(vaicom_client.clone());

                    // Send initial RequestUpdate so DCS starts broadcasting state chunks
                    if let Err(e) = vaicom_client.send_request_update().await {
                        warn!(target: LOG_TARGET, "VAICOM initial RequestUpdate failed: {}", e);
                    } else {
                        info!(target: LOG_TARGET, "VAICOM sent initial RequestUpdate to DCS");
                    }

                    let vaicom_shutdown = shutdown_rx.resubscribe();
                    let vaicom_world_model = world_model.clone();
                    let vaicom_catalog = runtime.read().await.catalog.clone();
                    handles.push(tokio::spawn(run_vaicom_manager(VaicomManagerContext {
                        catalog: vaicom_catalog,
                        vaicom_client,
                        command_rx,
                        world_model: vaicom_world_model,
                        shutdown: vaicom_shutdown,
                    })));
                }
                // Lua still supplies telemetry, but never executes VAICOM actions.
                mpsc::channel(1).1
            }
        };

        if start_simulator {
            #[cfg(kiki_cli_readiness)]
            reject_installed_adapter("DCS-BIOS");
            handles.push(tokio::spawn(run_udp_listener(
                runtime.clone(),
                world_model.clone(),
                stream_broadcaster.clone(),
                shutdown_rx.resubscribe(),
            )));
        }

        let status_world_model = world_model.clone();
        let status_stream = stream_broadcaster.clone();
        let status_shutdown = shutdown_rx.resubscribe();
        handles.push(tokio::spawn(run_stream_status_monitor(
            status_world_model,
            status_stream,
            status_shutdown,
        )));

        let network = Arc::new(config.network.clone());

        // Startup barrier: the control WS must observe a settled
        // `audio_ws_bound` before its first handshake, otherwise an early
        // Rio client could read `false` purely because the audio task had
        // not finished binding yet — Rio does not retry audio when the
        // handshake omits `audio_ws_port`. The audio task signals this
        // oneshot on every bind-resolution path (success or any early
        // return); the control WS awaits it just before entering its
        // accept loop.
        let (audio_bind_resolved_tx, audio_bind_resolved_rx) =
            tokio::sync::oneshot::channel::<()>();

        let (control_listener, http_listener, admission) = match startup {
            StartupListeners::Managed(listeners) => (
                Some(listeners.control),
                Some(listeners.http),
                Some(listeners.admission),
            ),
            StartupListeners::Standalone { control, http } => (Some(control), Some(http), None),
            StartupListeners::Unbound => (None, None, None),
        };
        let audio_ws_runtime = runtime.clone();
        let audio_ws_shutdown = shutdown_rx.resubscribe();
        let audio_ws_rio_audio_connected = rio_audio_connected.clone();
        let audio_admission = admission.clone();
        let audio_token = ipc_token.clone();
        let audio_bound = audio_ws_bound.clone();
        let audio_network = network.clone();
        handles.push(tokio::spawn(async move {
            if !start_external_adapters {
                // Control IPC still needs the startup barrier to settle.
                // Leave audio_ws_bound false so the handshake omits the port.
                let _ = audio_bind_resolved_tx.send(());
                return;
            }
            if let Some(mut admission) = audio_admission {
                if !admission.wait_until_ready().await {
                    return;
                }
            }
            ws_audio_task::run_audio_ws_server(
                audio_ws_runtime,
                audio_ws_shutdown,
                audio_ws_rio_audio_connected,
                audio_token,
                audio_bound,
                audio_bind_resolved_tx,
                audio_network,
            )
            .await;
        }));

        let ws_runtime = runtime.clone();
        let ws_world_model = world_model.clone();
        let ws_shutdown = shutdown_rx.resubscribe();
        let ws_overlay_tx = overlay_tx.clone();
        let ws_transcript_tx = transcript_tx.clone();
        let ws_rio_status_tx = rio_status_tx.clone();
        let ws_rio_connected = rio_connected.clone();
        let control_admission = admission.clone();
        let ws_token = ipc_token.clone();
        let ws_network = network.clone();
        let control_guard = control_admission
            .as_ref()
            .map(HeadlessAdmission::critical_listener);
        // Finish all awaits before spawning either required task. Cancellation
        // before this point leaves every spawned task in the caller's vector.
        let scoped_http_reads = if ipc_token.is_some() {
            Some(runtime.read().await.dcs_attachments.scoped_http_reads())
        } else {
            None
        };
        let control = tokio::spawn(async move {
            let _guard = control_guard;
            if let Some(listener) = control_listener {
                if let Some(mut admission) = control_admission {
                    if !admission.wait_until_ready().await {
                        return;
                    }
                }
                ws_task::serve_ws_listener(
                    listener,
                    ws_runtime,
                    ws_world_model,
                    ws_shutdown,
                    ws_overlay_tx,
                    ws_transcript_tx,
                    ws_rio_status_tx,
                    ws_rio_connected,
                    ws_token,
                    audio_ws_bound,
                    audio_bind_resolved_rx,
                    ws_network,
                )
                .await;
            } else {
                run_ws_server(
                    ws_runtime,
                    ws_world_model,
                    ws_shutdown,
                    ws_overlay_tx,
                    ws_transcript_tx,
                    ws_rio_status_tx,
                    ws_rio_connected,
                    ws_token,
                    audio_ws_bound,
                    audio_bind_resolved_rx,
                    ws_network,
                )
                .await;
            }
        });

        let http_runtime: Arc<RwLock<dyn ApiRuntime>> = runtime.clone();
        let http_world_model = world_model.clone();
        let http_stream = stream_broadcaster.clone();
        let http_rio_connected = rio_connected.clone();
        let http_shutdown = shutdown_rx.resubscribe();
        let http_token = ipc_token.clone();
        let http_guard = admission.as_ref().map(HeadlessAdmission::critical_listener);
        let http = tokio::spawn(async move {
            let _guard = http_guard;
            if let Some(listener) = http_listener {
                if let Some(mut admission) = admission {
                    if !admission.wait_until_ready().await {
                        return;
                    }
                }
                kiki_api::server::serve_http_listener_with_scoped_reads(
                    listener,
                    http_runtime,
                    http_world_model,
                    http_stream,
                    http_rio_connected,
                    http_shutdown,
                    http_token,
                    scoped_http_reads,
                )
                .await;
            } else {
                run_http_server(
                    http_runtime,
                    http_world_model,
                    http_stream,
                    http_rio_connected,
                    http_shutdown,
                    http_token,
                    network,
                )
                .await;
            }
        });
        if start_simulator {
            #[cfg(kiki_cli_readiness)]
            reject_installed_adapter("DCS Lua");
            handles.push(tokio::spawn(run_dcs_lua_client(
                shutdown_rx.resubscribe(),
                radio_message_tx.clone(),
                dcs_lua_command_rx,
                world_model.clone(),
                stream_broadcaster.clone(),
            )));
        }

        (
            RuntimeHandles {
                runtime_instance_id,
                core_runtime: runtime,
                world_model,
                task_handles: std::mem::take(handles),
                rio_connected,
                rio_audio_connected,
                overlay_tx,
                transcript_tx,
                rio_status_tx,
                ipc_token_dir,
                ipc_token,
            },
            RequiredTasks { control, http },
        )
    }

    pub async fn start(
        config: CoreRuntimeConfig,
        shutdown_rx: broadcast::Receiver<()>,
    ) -> Vec<JoinHandle<()>> {
        Self::start_with_runtime(config, shutdown_rx)
            .await
            .task_handles
    }
}

// Check synchronously before construction/spawn: a panic inside a detached
// task could race Ready or go unnoticed when the parent terminates the CLI.
#[cfg(kiki_cli_readiness)]
fn reject_installed_adapter(name: &str) {
    panic!("readiness child attempted to start installed {name}");
}

fn vaicom_executor(
    client: Result<VaicomClient, kiki_dcs::DcsError>,
    commands: mpsc::Receiver<DcsCommand>,
) -> Option<(VaicomClient, mpsc::Receiver<DcsCommand>)> {
    match client {
        Ok(client) => Some((client, commands)),
        Err(e) => {
            log::error!(target: LOG_TARGET,
                "VAICOM initialization failed: {}. Closing the action queue.", e
            );
            drop(commands);
            None
        }
    }
}

#[cfg(all(windows, any(test, feature = "desktop-lifecycle-test")))]
fn start_fixture_vaicom(
    mut commands: mpsc::Receiver<DcsCommand>,
    mut shutdown: broadcast::Receiver<()>,
    handles: &mut Vec<JoinHandle<()>>,
) -> mpsc::Receiver<DcsCommand> {
    handles.push(tokio::spawn(async move {
        loop {
            let command = tokio::select! {
                biased;
                _ = shutdown.recv() => break,
                command = commands.recv() => command,
            };
            if command.is_none() {
                break;
            }
        }
    }));
    // VAICOM owns these commands in production, so keep them away from
    // the Lua client in the fixture as well.
    let (_, lua_commands) = mpsc::channel(1);
    lua_commands
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vaicom_initialization_failure_blocks_valid_actions() {
        use kiki_api::world_model::ActiveTx;
        use kiki_core::contracts::{ToolOutcome, ToolRequest};

        let (tx, mut rx) = mpsc::channel(1);
        let (overlay, _) = broadcast::channel(16);
        let mut runtime = CoreRuntime::new(tx, true, overlay, None, None, None);
        let mut world = WorldModel::default();
        world.context.active("E1", Some("pilot"));
        world.set_active_tx(ActiveTx::Radio(0));
        let mut ctx = world.validation_context();
        ctx.recipients_on_active_freq = vec![("Enfield12".into(), "Flight".into())];
        let request = ToolRequest {
            expected_context: None,
            version: "1".into(),
            intent: "COMMS.FLIGHT_RADIO_CHECK".into(),
            payload: None,
            context_id: "vaicom-startup".into(),
            trace_id: None,
            timestamp: None,
        };
        let accepted = runtime.process_tool_request(&ctx, request.clone());
        assert!(matches!(accepted.outcome, Some(ToolOutcome::Queued)));
        rx.try_recv().expect("valid radio check");

        let failure = kiki_dcs::DcsError::VaicomBind {
            addr: "0.0.0.0:0".into(),
            source: std::io::ErrorKind::AddrInUse.into(),
        };
        assert!(vaicom_executor(Err(failure), rx).is_none());
        let rejected = runtime.process_tool_request(&ctx, request);
        assert!(matches!(rejected.outcome, Some(ToolOutcome::Blocked)));
        assert!(!rejected.executed);
        assert_eq!(
            rejected.blocked_reason.as_deref(),
            Some("COMMAND_QUEUE_CLOSED")
        );
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fixture_vaicom_drains_each_queue_and_stops_with_its_owner() {
        use std::time::Duration;
        async fn send_commands(tx: &mpsc::Sender<DcsCommand>) {
            for id in ["first", "second"] {
                tx.send(DcsCommand::Ping { id: id.into() }).await.unwrap();
            }
        }

        let (stop_first, first_shutdown) = broadcast::channel(1);
        let (stop_second, second_shutdown) = broadcast::channel(1);
        let (first_tx, first_rx) = mpsc::channel(1);
        let (second_tx, second_rx) = mpsc::channel(1);
        let mut handles = Vec::new();
        let mut first_lua = start_fixture_vaicom(first_rx, first_shutdown, &mut handles);
        let mut second_lua = start_fixture_vaicom(second_rx, second_shutdown, &mut handles);
        let [first_task, second_task]: [_; 2] = handles.try_into().unwrap();

        tokio::time::timeout(Duration::from_secs(5), async {
            // Each capacity-one queue must drain to accept its second command.
            tokio::join!(send_commands(&first_tx), send_commands(&second_tx));
            assert!(first_lua.recv().await.is_none());
            assert!(second_lua.recv().await.is_none());

            stop_first.send(()).unwrap();
            first_task.await.unwrap();
            assert!(first_tx.is_closed());
            send_commands(&second_tx).await;

            stop_second.send(()).unwrap();
            second_task.await.unwrap();
            assert!(second_tx.is_closed());
        })
        .await
        .expect("fixture VAICOM drains and retires each Core queue independently");
    }
}
