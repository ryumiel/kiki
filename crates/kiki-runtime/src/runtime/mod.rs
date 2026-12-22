mod azimuth;
mod checklist;
mod cli;
mod context_task;
pub(crate) mod dcs_attachment;
#[cfg(test)]
mod journey_tests;
mod lua_task;
mod monitor_tasks;
pub mod simulation;
mod tool_dispatch;
mod udp_task;
mod vaicom_task;
#[cfg(test)]
pub(crate) use vaicom_task::{run_vaicom_manager, worker_comm_snapshot, VaicomManagerContext};
mod ws_audio_task;
mod ws_capability_stream;
mod ws_connection;
mod ws_inbound;
mod ws_task;

pub use cli::run;

use std::sync::{atomic::AtomicBool, Arc};
use std::time::{Duration, Instant};

use tokio::sync::{broadcast, mpsc, RwLock};
use tokio::task::JoinHandle;

use log::{info, warn};

use crate::application::HeadlessAdmission;
use crate::live_feedback::LiveFeedback;
use crate::session_events::SessionEventCoordinator;
use crate::tool_bridge::ToolBridge;
use kiki_api::world_model::{ToolValidationContext, WorldModel};
use kiki_api::{run_http_server, ApiRuntime, StreamBroadcaster};
use kiki_core::checklists::runner::ChecklistEngine;
use kiki_core::config_registry::NetworkConfig;
#[cfg(test)]
use kiki_core::context::FlightPhase;
use kiki_core::context_v2::ControlValue;
#[cfg(test)]
use kiki_core::contracts::ToolRequest;
use kiki_core::contracts::{OverlayPayload, ToolResponse};
use kiki_core::intents::capabilities::CallabilityEntry;
use kiki_core::intents::catalog::IntentCatalog;
use kiki_core::logging::EventLogger;
use kiki_core::routing::RecipientClass;
use kiki_core::rules::RuleEngine;
use kiki_dcs::dcs_bios::DcsControlCatalog;
use kiki_dcs::dcs_lua::{DcsCommand, TelemetryPayload};
use kiki_dcs::ingest::IngestCoordinator;
use kiki_dcs::vaicom::{VaicomClient, VaicomEventListener, VaicomStateListener, VaicomStateUpdate};
use std::collections::HashMap;

use self::checklist::ChecklistEpisode;
use self::lua_task::run_dcs_lua_client;
use self::monitor_tasks::{run_lua_telemetry_consumer, run_stream_status_monitor};
use self::udp_task::run_udp_listener;
#[cfg(not(test))]
use self::vaicom_task::{run_vaicom_manager, VaicomManagerContext};
use self::ws_task::run_ws_server;

#[derive(Clone, Debug, serde::Serialize)]
pub struct TranscriptEvent {
    pub text: String,
    pub speaker: Option<String>,
    pub is_final: Option<bool>,
    pub timestamp: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct RadioMessage {
    pub sender: String,
    pub text: String,
}

const DCS_BIOS_MULTICAST: &str = "239.255.50.10";
const DCS_BIOS_PORT: u16 = 5010;

const RULE_EVAL_INTERVAL_MS: u64 = 100;
const DCS_STALE_TIMEOUT_SECS: u64 = 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AudioAbortReason {
    Interrupted,
    Incomplete,
    TransportLost,
    DeviceReset,
    DeviceStalled,
    DeliveryTimeout,
    ProtocolError,
    Shutdown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AudioTerminal {
    Drained,
    Aborted(AudioAbortReason),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AudioTerminalSnapshot {
    pub outcome: AudioTerminal,
    pub checkpoint: Option<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AudioRoute {
    pub id: u64,
    pub healthy: bool,
    pub trusted: bool,
}

pub trait AudioPlaybackSink: Send + Sync {
    fn route(&self) -> Option<AudioRoute> {
        None
    }

    fn begin(&self) -> Result<u64, crate::error::PlaybackError>;
    fn write_samples(
        &self,
        owner: u64,
        pcm16_bytes: &[u8],
    ) -> Result<(), Box<dyn std::error::Error>>;
    fn finish(&self, owner: u64) -> Result<(), crate::error::PlaybackError>;
    fn abort(&self, owner: u64, reason: AudioAbortReason);
    fn terminal(&self, owner: u64) -> Option<AudioTerminal>;
    fn terminal_snapshot(&self, owner: u64) -> Option<AudioTerminalSnapshot> {
        self.terminal(owner).map(|outcome| AudioTerminalSnapshot {
            outcome,
            checkpoint: None,
        })
    }
    fn release(&self, owner: u64);
    fn progress(&self) -> u64;
    fn pending(&self) -> u64;
    fn has_output(&self, owner: u64) -> bool;
}

struct RequiredTasks {
    control: JoinHandle<()>,
    http: JoinHandle<()>,
}

enum StartupListeners {
    Unbound,
    Standalone {
        control: tokio::net::TcpListener,
        http: tokio::net::TcpListener,
    },
    Managed(CriticalListeners),
}

pub(crate) struct CriticalListeners {
    pub control: tokio::net::TcpListener,
    pub http: tokio::net::TcpListener,
    pub admission: HeadlessAdmission,
    pub(crate) isolated_desktop: bool,
    #[cfg(test)]
    pub(crate) isolate_external_adapters: bool,
    #[cfg(all(windows, any(test, feature = "desktop-lifecycle-test")))]
    pub(crate) fixture_ipc_token_dir: Option<std::path::PathBuf>,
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

pub struct RuntimeHandles {
    pub(crate) runtime_instance_id: String,
    pub core_runtime: Arc<RwLock<CoreRuntime>>,
    pub world_model: Arc<RwLock<WorldModel>>,
    pub task_handles: Vec<JoinHandle<()>>,
    pub rio_connected: Arc<AtomicBool>,
    pub rio_audio_connected: Arc<AtomicBool>,
    pub overlay_tx: broadcast::Sender<OverlayPayload>,
    pub transcript_tx: broadcast::Sender<TranscriptEvent>,
    pub rio_status_tx: broadcast::Sender<String>,
    pub ipc_token_dir: Option<std::path::PathBuf>,
    pub ipc_token: Option<Arc<str>>,
}

pub struct CoreRuntime {
    pub(crate) live_feedback: LiveFeedback,
    pub(crate) dcs_attachments: Arc<dcs_attachment::DcsAttachmentIssuer>,
    simulation: Option<simulation::SimulatedExecutor>,
    pub(crate) ingest: IngestCoordinator,
    rules: RuleEngine,
    tool_bridge: ToolBridge,
    checklist_engine: ChecklistEngine,
    checklist_owner: Option<kiki_core::mission_context::Binding>,
    audio_playback: Option<Arc<dyn AudioPlaybackSink>>,
    logger: EventLogger,
    last_rule_eval: Instant,
    command_tx: mpsc::Sender<DcsCommand>,
    pub context_fence: Option<kiki_core::mission_context::DispatchFence>,
    headless_admission: Option<HeadlessAdmission>,
    vaicom_mode: bool,
    vaicom_client: Option<Arc<VaicomClient>>,
    catalog: Arc<IntentCatalog>,
    revision: u64,
    last_telemetry_at: Option<Instant>,
    checklist_episode: ChecklistEpisode,
    session_event_coordinator: Option<Arc<SessionEventCoordinator>>,
}

pub struct CoreRuntimeConfig {
    pub vaicom_mode: bool,
    pub session_dir: Option<std::path::PathBuf>,
    pub data_dir: Option<std::path::PathBuf>,
    pub dcs_bios_dir: Option<std::path::PathBuf>,
    pub dcs_install_dir: Option<std::path::PathBuf>,
    /// Resolved network settings for HTTP and WS listeners. Snapshotted once
    /// at startup from the config registry so every listener, handshake, and
    /// admin check in this process observes the same bind address and ports.
    pub network: kiki_core::config_registry::NetworkConfig,
}

impl CoreRuntime {
    pub fn new(
        command_tx: mpsc::Sender<DcsCommand>,
        vaicom_mode: bool,
        overlay_tx: broadcast::Sender<OverlayPayload>,
        session_dir: Option<std::path::PathBuf>,
        dcs_bios_dir: Option<&std::path::Path>,
        data_dir: Option<&std::path::Path>,
    ) -> Self {
        let ingest = if let Some(dir) = dcs_bios_dir {
            let gauge_lut_dir = data_dir.map(|d| d.join("aircraft").join("f-14"));
            let repo_contracts_dir = std::env::current_exe()
                .ok()
                .and_then(|exe| kiki_core::paths::find_repo_root_from(&exe))
                .map(|r| r.join("contracts").join("aircraft").join("f-14"));
            IngestCoordinator::for_aircraft(
                "F-14B",
                dir,
                gauge_lut_dir.as_deref(),
                repo_contracts_dir.as_deref(),
            )
            .unwrap_or_else(|e| {
                warn!(
                    "Failed to load DCS-BIOS controls from {}: {e}, using empty controls",
                    dir.display()
                );
                IngestCoordinator::new(std::collections::HashMap::new())
            })
        } else {
            warn!("DCS-BIOS JSON directory not configured; BIOS controls will be empty");
            IngestCoordinator::new(std::collections::HashMap::new())
        };

        let live_feedback = LiveFeedback::new(overlay_tx);

        let catalog = match IntentCatalog::load_default() {
            Ok(catalog) => Arc::new(catalog),
            Err(load_error) => {
                let message =
                    format!("Failed to load intent catalog from default locations: {load_error}");

                #[cfg(debug_assertions)]
                panic!("{message}");

                #[cfg(not(debug_assertions))]
                {
                    log::error!("{message}");
                    live_feedback.catalog_unavailable();
                    Arc::new(
                        IntentCatalog::load(std::path::Path::new("nonexistent"))
                            .expect("empty fallback catalog must load"),
                    )
                }
            }
        };

        Self {
            simulation: None,
            ingest,
            rules: RuleEngine::new(),
            tool_bridge: ToolBridge::new(catalog.clone()),
            catalog,
            live_feedback,
            checklist_engine: ChecklistEngine::new(),
            checklist_owner: None,
            audio_playback: None,
            logger: EventLogger::new(session_dir),
            last_rule_eval: Instant::now(),
            command_tx,
            context_fence: None,
            headless_admission: None,
            vaicom_mode,
            vaicom_client: None,
            revision: 0,
            last_telemetry_at: None,
            checklist_episode: ChecklistEpisode::default(),
            session_event_coordinator: None,
            dcs_attachments: Arc::default(),
        }
    }

    pub fn set_vaicom_client(&mut self, client: Arc<VaicomClient>) {
        self.vaicom_client = Some(client);
    }

    pub fn set_audio_playback(&mut self, playback: Option<Arc<dyn AudioPlaybackSink>>) {
        self.audio_playback = playback;
    }

    pub fn set_session_event_coordinator(
        &mut self,
        coordinator: Option<Arc<SessionEventCoordinator>>,
    ) {
        self.session_event_coordinator = coordinator;
    }

    pub fn audio_playback(&self) -> Option<Arc<dyn AudioPlaybackSink>> {
        self.audio_playback.clone()
    }

    pub fn process_telemetry(&mut self, data: &[u8]) -> HashMap<String, ControlValue> {
        self.ingest_telemetry_records(data);
        self.ingest.extract_bios_map()
    }

    fn ingest_telemetry_records(&mut self, data: &[u8]) -> usize {
        if self.last_telemetry_at.is_some() && !self.dcs_connected() {
            self.ingest.expire_projection();
            self.last_telemetry_at = None;
        }
        let count = self.ingest.process_dcs_bios_packet(data);
        if count > 0 {
            self.last_telemetry_at = Some(Instant::now());
            self.revision = self.revision.saturating_add(1);
        }
        count
    }

    /// Configure source checks using the active BIOS tree (never a bundled fallback).
    pub fn configure_gauge_reconstruction(
        &mut self,
        bios_root: &std::path::Path,
        dcs_root: &std::path::Path,
    ) {
        self.ingest.configure_reconstruction(bios_root, dcs_root);
    }

    pub fn process_telemetry_with_gauges(
        &mut self,
        data: &[u8],
    ) -> (
        HashMap<String, ControlValue>,
        kiki_core::gauges::GaugeSnapshot,
    ) {
        let bios = self.process_telemetry(data);
        (bios, self.ingest.reconstructed_gauges())
    }

    pub(crate) fn should_evaluate_rules(&mut self) -> bool {
        if self.last_rule_eval.elapsed() >= Duration::from_millis(RULE_EVAL_INTERVAL_MS) {
            self.last_rule_eval = Instant::now();
            true
        } else {
            false
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(crate) fn current_session_reader(&self) -> Option<std::fs::File> {
        self.logger.current_session_reader()
    }

    pub fn resolve_capabilities(
        &self,
        validation_ctx: &ToolValidationContext,
        recipient_class_filter: Option<RecipientClass>,
    ) -> Vec<CallabilityEntry> {
        crate::capabilities::resolve_capabilities(
            &self.catalog,
            validation_ctx,
            &self.tool_bridge,
            recipient_class_filter,
        )
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn dcs_connected(&self) -> bool {
        self.last_telemetry_at
            .map(|t| t.elapsed() < Duration::from_secs(DCS_STALE_TIMEOUT_SECS))
            .unwrap_or(false)
    }

    pub fn vaicom_enabled(&self) -> bool {
        self.vaicom_mode
    }

    pub fn vaicom_connected(&self) -> bool {
        self.vaicom_client.is_some()
    }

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

    async fn start_core(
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
                    warn!(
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
                    warn!("Failed to write IPC token file: {}. IPC auth disabled.", e);
                    None
                }
            }
        } else {
            // No data_dir and no env var — cannot distribute token, skip auth
            warn!("IPC auth disabled: no data_dir configured and KIKI_IPC_TOKEN not set");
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
                warn!(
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
        let stream_broadcaster = StreamBroadcaster::new(
            Box::new(kiki_dcs::dcs_bios::DcsBiosParser::new()),
            "F-14B".to_string(),
            Box::new(DcsControlCatalog::for_aircraft("F-14B", bios_controls)),
        );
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
            log::info!(
                "Native Integration fixture owns loopback Core IPC and no installed adapters"
            );
        }
        let installed_vaicom = async move {
            #[cfg(all(windows, any(test, feature = "desktop-lifecycle-test")))]
            assert!(
                !guarded_fixture,
                "guarded Core fixture attempted to start installed VAICOM"
            );
            VaicomClient::new().await
        };
        let dcs_lua_command_rx = match config.vaicom_mode {
            false => command_rx,
            // The per-instance token directory marks guarded Integration tests.
            #[cfg(all(windows, any(test, feature = "desktop-lifecycle-test")))]
            true if guarded_fixture => {
                start_fixture_vaicom(command_rx, shutdown_rx.resubscribe(), handles)
            }
            true => match installed_vaicom.await {
                Ok(client) => {
                    let vaicom_client = Arc::new(client);
                    runtime
                        .write()
                        .await
                        .set_vaicom_client(vaicom_client.clone());

                    let (state_tx, state_rx) = mpsc::channel::<VaicomStateUpdate>(32);
                    let (event_tx, event_rx) =
                        mpsc::channel::<kiki_dcs::vaicom::protocol::RadioEvent>(32);

                    let state_listener =
                        VaicomStateListener::new(kiki_dcs::vaicom::VAICOM_STATE_PORT, state_tx);
                    let event_listener =
                        VaicomEventListener::new(kiki_dcs::vaicom::VAICOM_EVENTS_PORT, event_tx);

                    let mut state_shutdown = shutdown_rx.resubscribe();
                    handles.push(tokio::spawn(async move {
                        tokio::select! {
                            _ = state_shutdown.recv() => {}
                            result = state_listener.run() => {
                                if let Err(error) = result {
                                    log::error!("VAICOM state listener error: {error}");
                                }
                            }
                        }
                    }));
                    let mut event_shutdown = shutdown_rx.resubscribe();
                    handles.push(tokio::spawn(async move {
                        tokio::select! {
                            _ = event_shutdown.recv() => {}
                            result = event_listener.run() => {
                                if let Err(error) = result {
                                    log::error!("VAICOM event listener error: {error}");
                                }
                            }
                        }
                    }));

                    // Send initial RequestUpdate so DCS starts broadcasting state chunks
                    if let Err(e) = vaicom_client.send_request_update().await {
                        warn!("VAICOM initial RequestUpdate failed: {}", e);
                    } else {
                        info!("VAICOM sent initial RequestUpdate to DCS");
                    }

                    let vaicom_shutdown = shutdown_rx.resubscribe();
                    let vaicom_radio_tx = radio_message_tx.clone();
                    let vaicom_world_model = world_model.clone();
                    let vaicom_stream = stream_broadcaster.clone();
                    let vaicom_catalog = runtime.read().await.catalog.clone();
                    handles.push(tokio::spawn(run_vaicom_manager(VaicomManagerContext {
                        catalog: vaicom_catalog,
                        vaicom_client,
                        command_rx,
                        state_rx,
                        event_rx,
                        world_model: vaicom_world_model,
                        stream_broadcaster: vaicom_stream,
                        radio_tx: vaicom_radio_tx,
                        shutdown: vaicom_shutdown,
                    })));

                    let (_, rx) = mpsc::channel(1);
                    rx
                }
                Err(e) => {
                    log::error!(
                        "VAICOM initialization failed: {}. Running without VAICOM manager.",
                        e
                    );
                    command_rx
                }
            },
        };

        if start_external_adapters {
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
        if start_external_adapters {
            let (lua_telemetry_tx, lua_telemetry_rx) = mpsc::channel::<TelemetryPayload>(32);
            handles.push(tokio::spawn(run_dcs_lua_client(
                shutdown_rx.resubscribe(),
                radio_message_tx.clone(),
                dcs_lua_command_rx,
                lua_telemetry_tx,
                world_model.clone(),
                stream_broadcaster.clone(),
            )));
            handles.push(tokio::spawn(run_lua_telemetry_consumer(
                lua_telemetry_rx,
                world_model.clone(),
                stream_broadcaster.clone(),
                shutdown_rx.resubscribe(),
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

// Scoped to the one awaited local PTT dispatch. Concurrent sessions and
// external ingress cannot inherit a different press's binding.
tokio::task_local! {
    pub(crate) static PTT_FLIGHT_BINDING: kiki_core::mission_context::Binding;
}
#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
tokio::task_local! {
    pub(crate) static PTT_COMMITTED_RADIO: kiki_api::world_model::CommittedRadioContext;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fixture_vaicom_drains_each_queue_and_stops_with_its_owner() {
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

    #[test]
    fn test_transcript_event_serialization() {
        let event = TranscriptEvent {
            text: "Request marshal".to_string(),
            speaker: Some("Pilot".to_string()),
            is_final: Some(true),
            timestamp: 1234567890,
        };

        let json = serde_json::to_string(&event).unwrap();
        assert!(json.contains("\"text\":\"Request marshal\""));
        assert!(json.contains("\"speaker\":\"Pilot\""));
        assert!(json.contains("\"is_final\":true"));
        assert!(json.contains("\"timestamp\":1234567890"));
    }

    #[test]
    fn test_transcript_event_serialization_without_optional_fields() {
        let event = TranscriptEvent {
            text: "Roger".to_string(),
            speaker: None,
            is_final: None,
            timestamp: 9876543210,
        };

        let json = serde_json::to_string(&event).unwrap();
        assert!(json.contains("\"text\":\"Roger\""));
        assert!(json.contains("\"speaker\":null"));
        assert!(json.contains("\"is_final\":null"));
        assert!(json.contains("\"timestamp\":9876543210"));
    }
}

#[cfg(any(
    test,
    all(any(windows, target_os = "macos"), feature = "audio-hardware")
))]
pub(crate) mod rio_v3_attachment;
