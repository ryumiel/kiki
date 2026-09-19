mod lua_task;
mod monitor_tasks;
pub mod simulation;
mod udp_task;
mod vaicom_task;
mod ws_audio_task;
mod ws_capability_stream;
mod ws_connection;
mod ws_inbound;
mod ws_task;

use std::sync::{atomic::AtomicBool, Arc};
use std::time::{Duration, Instant};

use tokio::sync::{broadcast, mpsc, RwLock};
use tokio::task::JoinHandle;

use log::{debug, info, warn};

use crate::session_events::SessionEventCoordinator;
use crate::tool_bridge::ToolBridge;
use kiki_api::world_model::{ToolValidationContext, WorldModel};
use kiki_api::{run_http_server, ApiRuntime, StreamBroadcaster};
use kiki_core::checklists::runner::ChecklistEngine;
use kiki_core::config_registry::NetworkConfig;
use kiki_core::context_v2::ContextSnapshotV2;
use kiki_core::context_v2::ControlValue;
use kiki_core::contracts::{OverlayPayload, OverlaySeverity, ToolRequest, ToolResponse};
use kiki_core::intents::capabilities::CallabilityEntry;
use kiki_core::intents::catalog::IntentCatalog;
use kiki_core::logging::EventLogger;
use kiki_core::overlay::{Overlay, OverlayCard};
use kiki_core::routing::RecipientClass;
use kiki_core::rules::RuleEngine;
use kiki_dcs::dcs_bios::DcsControlCatalog;
use kiki_dcs::dcs_lua::{DcsCommand, TelemetryPayload};
use kiki_dcs::ingest::IngestCoordinator;
use kiki_dcs::vaicom::{
    MissionLifecycleEvent, VaicomClient, VaicomEventListener, VaicomState, VaicomStateListener,
};
use std::collections::HashMap;

use self::lua_task::run_dcs_lua_client;
use self::monitor_tasks::{run_lua_telemetry_consumer, run_stream_status_monitor};
use self::udp_task::run_udp_listener;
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

pub trait AudioPlaybackSink: Send + Sync {
    fn write_samples(&self, pcm16_bytes: &[u8]) -> Result<(), Box<dyn std::error::Error>>;
    fn finish(&self);
    fn flush(&self);
}

pub struct RuntimeHandles {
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
    simulation: Option<simulation::SimulatedExecutor>,
    pub(crate) ingest: IngestCoordinator,
    rules: RuleEngine,
    tool_bridge: ToolBridge,
    checklist_engine: ChecklistEngine,
    overlay: Overlay,
    audio_playback: Option<Arc<dyn AudioPlaybackSink>>,
    logger: EventLogger,
    last_rule_eval: Instant,
    command_tx: mpsc::Sender<DcsCommand>,
    vaicom_mode: bool,
    vaicom_client: Option<Arc<VaicomClient>>,
    catalog: Arc<IntentCatalog>,
    revision: u64,
    last_telemetry_at: Option<Instant>,
    session_event_coordinator: Option<Arc<SessionEventCoordinator>>,
}

pub struct CoreRuntimeConfig {
    pub vaicom_mode: bool,
    pub session_dir: Option<std::path::PathBuf>,
    pub data_dir: Option<std::path::PathBuf>,
    pub dcs_bios_dir: Option<std::path::PathBuf>,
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

        let overlay = Overlay::with_sender(overlay_tx);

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
                    overlay.render_subtitle(
                        "Intent catalog failed to load; COMMS intents unavailable",
                        OverlaySeverity::Error,
                        None,
                    );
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
            checklist_engine: ChecklistEngine::new(),
            overlay,
            audio_playback: None,
            logger: EventLogger::new(session_dir),
            last_rule_eval: Instant::now(),
            command_tx,
            vaicom_mode,
            vaicom_client: None,
            revision: 0,
            last_telemetry_at: None,
            session_event_coordinator: None,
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
        self.ingest.process_dcs_bios_packet(data);
        let bios_map = self.ingest.extract_bios_map();
        self.last_telemetry_at = Some(Instant::now());
        self.revision = self.revision.saturating_add(1);
        bios_map
    }

    pub(crate) fn should_evaluate_rules(&mut self) -> bool {
        if self.last_rule_eval.elapsed() >= Duration::from_millis(RULE_EVAL_INTERVAL_MS) {
            self.last_rule_eval = Instant::now();
            true
        } else {
            false
        }
    }

    pub(crate) fn evaluate_rules(&mut self, snapshot: &ContextSnapshotV2) {
        let outcomes = self.rules.evaluate(snapshot);

        for outcome in outcomes {
            if let kiki_core::rules::RuleOutcome::ChecklistSuggested(id) = outcome {
                self.checklist_engine.maybe_start(snapshot, &id);
            }
        }

        self.checklist_engine.advance_if_confident(snapshot);
    }

    pub fn process_tool_request(
        &mut self,
        validation_ctx: &ToolValidationContext,
        request: ToolRequest,
    ) -> ToolResponse {
        if let Some(sim) = &self.simulation {
            if let Some(trace) = request.trace_id.as_ref() {
                if let Some((fingerprint, response)) = sim.results.get(trace) {
                    if fingerprint == &serde_json::to_string(&request).unwrap_or_default() {
                        return response.clone();
                    }
                    return ToolResponse {
                        executed: false,
                        blocked_reason: Some("INTENT_UNKNOWN".into()),
                        suggestions: Some(vec!["SIMULATION: conflicting duplicate trace".into()]),
                        ..response.clone()
                    };
                }
            }
            if sim.results.len() >= 1024 {
                return ToolResponse {
                    version: request.version,
                    executed: false,
                    blocked_reason: Some("NOT_IMPLEMENTED".into()),
                    suggestions: Some(vec![
                        "SIMULATION: deduplication capacity reached; restart explicitly".into(),
                    ]),
                    trace_id: request.trace_id,
                    timestamp: request.timestamp,
                };
            }
        }
        let fingerprint = serde_json::to_string(&request).unwrap_or_default();
        let intent = request.intent.clone();
        let payload = request.payload.clone();
        let trace_id = request.trace_id.clone();
        let session_event_coordinator = self.session_event_coordinator.clone();

        if let (Some(coordinator), Some(trace_id)) =
            (session_event_coordinator.as_ref(), trace_id.as_deref())
        {
            coordinator.queue_action_dispatched(trace_id, &intent);
        }

        let mut simulated_context;
        let validation_ctx = if self
            .simulation
            .as_ref()
            .is_some_and(|sim| sim.scenario == simulation::SimulationScenario::Stale)
        {
            simulated_context = validation_ctx.clone();
            simulated_context.all_recipients.clear();
            simulated_context.recipients_on_active_freq.clear();
            &simulated_context
        } else {
            validation_ctx
        };
        // ToolBridge executes system actions itself. Reject unsupported
        // simulation intents before that side-effecting boundary is reached.
        let mut response = if self.simulation.is_some() && !intent.starts_with("COMMS.") {
            ToolResponse {
                version: request.version,
                executed: false,
                blocked_reason: Some("NOT_IMPLEMENTED".into()),
                suggestions: Some(vec!["SIMULATION: only COMMS execution is supported".into()]),
                trace_id: request.trace_id,
                timestamp: request.timestamp,
            }
        } else {
            self.tool_bridge.execute(validation_ctx, request)
        };

        if let Some(sim) = &mut self.simulation {
            if response.executed {
                sim.apply(&mut response, &intent);
            }
            if let Some(trace) = response.trace_id.clone() {
                sim.results.insert(trace, (fingerprint, response.clone()));
            }
        } else if response.executed {
            if intent.starts_with("COMMS.") {
                let cmd =
                    kiki_dcs::dcs_lua::commands::DcsCommandBuilder::comm_send_intent(&intent, None);
                if let kiki_dcs::dcs_lua::protocol::DcsCommand::CommSend { id, .. } = &cmd {
                    debug!("Enqueued command {}", id);
                }
                if self.command_tx.try_send(cmd).is_err() {
                    warn!("Dropped: Command Queue Full");
                }
            } else if intent.starts_with("JESTER.") {
                let mut sequence_override: Option<Vec<u8>> = None;

                if let Some(ref payload) = payload {
                    if let Some(seq) = payload.get("sequence").and_then(|v| v.as_array()) {
                        let mut parsed: Vec<u8> = Vec::with_capacity(seq.len());
                        let mut ok = true;

                        for item in seq {
                            let Some(n) = item.as_u64() else {
                                ok = false;
                                break;
                            };
                            if n > u8::MAX as u64 {
                                ok = false;
                                break;
                            }
                            parsed.push(n as u8);
                        }

                        if ok && !parsed.is_empty() {
                            sequence_override = Some(parsed);
                        }
                    }
                }

                let resolved_sequence = sequence_override.or_else(|| {
                    self.tool_bridge
                        .catalog()
                        .find_by_id(&intent)
                        .and_then(|entry| entry.sequence.clone())
                });

                if let Some(sequence) = resolved_sequence {
                    let cmd = kiki_dcs::dcs_lua::protocol::DcsCommand::JesterCommand {
                        id: format!("jester-{}", uuid::Uuid::new_v4()),
                        payload: kiki_dcs::dcs_lua::protocol::JesterCommandPayload {
                            sequence,
                            intent_id: Some(intent.clone()),
                        },
                    };
                    if self.command_tx.try_send(cmd).is_err() {
                        warn!("Dropped: Jester Command Queue Full");
                    }
                } else {
                    response.executed = false;
                    response.blocked_reason = Some("NOT_IMPLEMENTED".to_string());
                    log::warn!(
                        "[Core] No Jester sequence found for intent {} (missing payload.sequence and unknown ID)",
                        intent
                    );
                }
            }
        }

        if response.executed {
            self.overlay.render_card(
                OverlayCard::executed("Agent", &intent).with_trace_id(trace_id.as_deref()),
            );
        } else if let Some(reason) = response.blocked_reason.as_deref() {
            self.overlay.render_card(
                OverlayCard::blocked("Agent", &intent, reason).with_trace_id(trace_id.as_deref()),
            );
        }

        if response.executed {
            if let (Some(coordinator), Some(trace_id)) =
                (session_event_coordinator.as_ref(), trace_id.as_deref())
            {
                coordinator.queue_action_completed(trace_id, &intent);
                if !coordinator.has_voice_correlation(trace_id) {
                    coordinator.flush_action_outcomes(trace_id);
                }
            }
        } else if let (Some(reason), Some(coordinator), Some(trace_id)) = (
            response.blocked_reason.as_deref(),
            session_event_coordinator.as_ref(),
            trace_id.as_deref(),
        ) {
            coordinator.queue_action_blocked(trace_id, &intent, reason);
            if !coordinator.has_voice_correlation(trace_id) {
                coordinator.flush_action_outcomes(trace_id);
            }
        }

        self.logger.record_tool(kiki_core::logging::ToolLog {
            intent: &intent,
            executed: response.executed,
            blocked_reason: response.blocked_reason.as_deref(),
            trace_id: trace_id.as_deref(),
        });

        response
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
            if let Some(data_dir) = &config.data_dir {
                if let Err(e) = kiki_core::ipc_token::write_token_file(&token, data_dir) {
                    warn!(
                        "Failed to write IPC token file for env-provided token: {}. Auth remains enabled via KIKI_IPC_TOKEN.",
                        e
                    );
                }
            }
            Some(Arc::from(token.as_str()))
        } else if let Some(data_dir) = &config.data_dir {
            // Generate and write token file.
            // Only enforce auth if the file write succeeded; otherwise clients
            // cannot obtain the token and would be permanently locked out.
            let token = kiki_core::ipc_token::resolve_token();
            match kiki_core::ipc_token::write_token_file(&token, data_dir) {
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
        let world_model = Arc::new(RwLock::new(WorldModel::default()));
        let bios_controls = runtime.read().await.ingest.controls().clone();
        let stream_broadcaster = StreamBroadcaster::new(
            Box::new(kiki_dcs::dcs_bios::DcsBiosParser::new()),
            "F-14B".to_string(),
            Box::new(DcsControlCatalog::new(bios_controls)),
        );
        let (transcript_tx, _) = broadcast::channel::<TranscriptEvent>(64);
        let (rio_status_tx, _) = broadcast::channel::<String>(16);
        let rio_connected = Arc::new(AtomicBool::new(false));
        let rio_audio_connected = Arc::new(AtomicBool::new(false));
        let audio_ws_bound = Arc::new(AtomicBool::new(false));
        let mut handles = Vec::new();

        // Spawn radio message processing task
        // Independent Overlay — only needs the broadcast sender, not CoreRuntime state
        let radio_overlay = Overlay::with_sender(overlay_tx.clone());
        handles.push(tokio::spawn(async move {
            while let Some(msg) = radio_message_rx.recv().await {
                radio_overlay.render_subtitle(
                    &format!("[{}] {}", msg.sender, msg.text),
                    OverlaySeverity::Info,
                    None,
                );
            }
        }));

        let dcs_lua_command_rx = if config.vaicom_mode {
            match VaicomClient::new().await {
                Ok(client) => {
                    let vaicom_client = Arc::new(client);
                    runtime
                        .write()
                        .await
                        .set_vaicom_client(vaicom_client.clone());

                    let (state_tx, state_rx) = mpsc::channel::<VaicomState>(32);
                    let (event_tx, event_rx) =
                        mpsc::channel::<kiki_dcs::vaicom::protocol::RadioEvent>(32);
                    let (lifecycle_tx, lifecycle_rx) = mpsc::channel::<MissionLifecycleEvent>(32);

                    let state_listener =
                        VaicomStateListener::new(kiki_dcs::vaicom::VAICOM_STATE_PORT, state_tx)
                            .with_lifecycle_sender(lifecycle_tx.clone());
                    let event_listener =
                        VaicomEventListener::new(kiki_dcs::vaicom::VAICOM_EVENTS_PORT, event_tx);

                    handles.push(tokio::spawn(async move {
                        if let Err(e) = state_listener.run().await {
                            log::error!("VAICOM state listener error: {}", e);
                        }
                    }));
                    handles.push(tokio::spawn(async move {
                        if let Err(e) = event_listener.run().await {
                            log::error!("VAICOM event listener error: {}", e);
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
                        lifecycle_rx,
                        lifecycle_tx,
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
            }
        } else {
            command_rx
        };

        let udp_runtime = runtime.clone();
        let udp_world_model = world_model.clone();
        let udp_stream = stream_broadcaster.clone();
        let udp_shutdown = shutdown_rx.resubscribe();
        handles.push(tokio::spawn(run_udp_listener(
            udp_runtime,
            udp_world_model,
            udp_stream,
            udp_shutdown,
        )));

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

        let audio_ws_runtime = runtime.clone();
        let audio_ws_shutdown = shutdown_rx.resubscribe();
        let audio_ws_rio_audio_connected = rio_audio_connected.clone();
        handles.push(tokio::spawn(ws_audio_task::run_audio_ws_server(
            audio_ws_runtime,
            audio_ws_shutdown,
            audio_ws_rio_audio_connected,
            ipc_token.clone(),
            audio_ws_bound.clone(),
            audio_bind_resolved_tx,
            network.clone(),
        )));

        let ws_runtime = runtime.clone();
        let ws_world_model = world_model.clone();
        let ws_shutdown = shutdown_rx.resubscribe();
        let ws_overlay_tx = overlay_tx.clone();
        let ws_transcript_tx = transcript_tx.clone();
        let ws_rio_status_tx = rio_status_tx.clone();
        let ws_rio_connected = rio_connected.clone();
        handles.push(tokio::spawn(run_ws_server(
            ws_runtime,
            ws_world_model,
            ws_shutdown,
            ws_overlay_tx,
            ws_transcript_tx,
            ws_rio_status_tx,
            ws_rio_connected,
            ipc_token.clone(),
            audio_ws_bound.clone(),
            audio_bind_resolved_rx,
            network.clone(),
        )));

        let http_runtime: Arc<RwLock<dyn ApiRuntime>> = runtime.clone();
        let http_world_model = world_model.clone();
        let http_stream = stream_broadcaster.clone();
        let http_rio_connected = rio_connected.clone();
        let http_shutdown = shutdown_rx.resubscribe();
        handles.push(tokio::spawn(run_http_server(
            http_runtime,
            http_world_model,
            http_stream,
            http_rio_connected,
            http_shutdown,
            ipc_token.clone(),
            network.clone(),
        )));

        let (lua_telemetry_tx, lua_telemetry_rx) = mpsc::channel::<TelemetryPayload>(32);
        let dcs_lua_shutdown = shutdown_rx.resubscribe();
        let dcs_lua_radio_tx = radio_message_tx.clone();
        handles.push(tokio::spawn(run_dcs_lua_client(
            dcs_lua_shutdown,
            dcs_lua_radio_tx,
            dcs_lua_command_rx,
            lua_telemetry_tx,
        )));

        let lua_world_model = world_model.clone();
        let lua_stream = stream_broadcaster.clone();
        let lua_shutdown = shutdown_rx.resubscribe();
        handles.push(tokio::spawn(run_lua_telemetry_consumer(
            lua_telemetry_rx,
            lua_world_model,
            lua_stream,
            lua_shutdown,
        )));

        RuntimeHandles {
            core_runtime: runtime,
            world_model,
            task_handles: handles,
            rio_connected,
            rio_audio_connected,
            overlay_tx,
            transcript_tx,
            rio_status_tx,
            ipc_token_dir: config.data_dir.clone(),
            ipc_token,
        }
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

/// Headless entrypoint used by kiki-tools (`kiki-runtime` standalone binary).
///
/// `data_dir: None` is intentional: the headless path has no writable data directory,
/// so no IPC token file is written and IPC auth is disabled. There is therefore no
/// token file to clean up on shutdown. The GUI path (RuntimeWiring) provides a
/// data_dir and calls RuntimeWiring::shutdown() which removes the token file.
///
/// # Parameters
/// * `network` — the process-scoped `NetworkConfig` snapshot. Caller
///   resolves this via `kiki_core::bootstrap::resolve_network_config()`
///   at the process edge so every listener and handshake in this
///   process observes the same bind address and ports. `NetworkConfig`
///   is not re-resolved below this call and network env vars
///   (`CORE_BIND_ADDR`, `CORE_HTTP_PORT`, …) are not re-read past the
///   process edge. Other env-driven subsystems (IPC token, DCS-BIOS
///   dir, …) still read their own env vars legitimately.
pub async fn run(network: NetworkConfig) -> Result<(), Box<dyn std::error::Error>> {
    info!("Starting Naval Aviation Core...");
    let (shutdown_tx, shutdown_rx) = broadcast::channel::<()>(1);
    let dcs_bios_dir = kiki_dcs::resolve_dcs_bios_dir(None, true);

    let handles = CoreRuntime::start(
        CoreRuntimeConfig {
            vaicom_mode: true,
            session_dir: None,
            data_dir: None,
            dcs_bios_dir,
            network,
        },
        shutdown_rx,
    )
    .await;

    info!("Ready. Press Ctrl+C to stop.");

    tokio::signal::ctrl_c().await?;
    info!("Shutting down...");

    let _ = shutdown_tx.send(());

    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        for handle in handles {
            let _ = handle.await;
        }
    })
    .await;

    info!("Shutdown complete.");
    Ok(())
}

impl ApiRuntime for CoreRuntime {
    fn process_tool_request(
        &mut self,
        validation_ctx: &ToolValidationContext,
        request: ToolRequest,
    ) -> ToolResponse {
        self.process_tool_request(validation_ctx, request)
    }

    fn resolve_capabilities(
        &self,
        validation_ctx: &ToolValidationContext,
        recipient_class_filter: Option<RecipientClass>,
    ) -> Vec<CallabilityEntry> {
        self.resolve_capabilities(validation_ctx, recipient_class_filter)
    }
}

impl kiki_speech::dispatch::IntentExecutor for CoreRuntime {
    fn execute(
        &mut self,
        validation_ctx: &kiki_api::world_model::ToolValidationContext,
        request: kiki_core::contracts::ToolRequest,
    ) -> kiki_core::contracts::ToolResponse {
        self.process_tool_request(validation_ctx, request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ux_events::CollectingEventSink;
    use kiki_api::world_model::WorldModel;
    use tokio::sync::{broadcast, mpsc};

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

    #[test]
    fn process_tool_request_writes_jsonl_to_session_dir() {
        use kiki_core::contracts::ToolRequest;
        use tempfile::TempDir;

        // Isolated per-test temp dir; auto-removed on drop.
        let session_dir = TempDir::with_prefix("kiki-runtime-jsonl-test-").unwrap();

        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel(1);
        let mut runtime = CoreRuntime::new(
            command_tx,
            false,
            overlay_tx,
            Some(session_dir.path().to_path_buf()),
            None,
            None,
        );

        // Build a minimal ToolValidationContext from a default WorldModel
        let world_model = WorldModel::default();
        let validation_ctx = world_model.validation_context();

        let request = ToolRequest {
            version: "1".to_string(),
            intent: "TEST.NOOP".to_string(),
            payload: None,
            context_id: "test-ctx-001".to_string(),
            trace_id: Some("test-trace-001".to_string()),
            timestamp: None,
        };
        runtime.process_tool_request(&validation_ctx, request);

        // Verify JSONL file was created with at least one valid line
        let files: Vec<_> = std::fs::read_dir(session_dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert!(!files.is_empty(), "session log file should be created");

        let content = std::fs::read_to_string(files[0].path()).unwrap();
        assert!(!content.is_empty(), "session log should have content");
        let first_line = content.lines().next().unwrap();
        let parsed: serde_json::Value = serde_json::from_str(first_line).unwrap();
        assert!(parsed.get("timestamp_ms").is_some());
        assert_eq!(parsed["kind"], "ToolExecuted");
        // With flatten+tag serde, intent is at the top level
        assert!(parsed.get("intent").is_some());
    }

    #[test]
    fn process_tool_request_emits_action_outcome_for_external_trace() {
        use kiki_core::contracts::ToolRequest;

        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel(1);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let world_model = WorldModel::default();
        let validation_ctx = world_model.validation_context();
        let sink = Arc::new(CollectingEventSink::new());
        runtime.set_session_event_coordinator(Some(Arc::new(SessionEventCoordinator::new(
            sink.clone(),
        ))));

        let request = ToolRequest {
            version: "1".to_string(),
            intent: "TEST.NOOP".to_string(),
            payload: None,
            context_id: "ctx-external-1".to_string(),
            trace_id: Some("trace-external".to_string()),
            timestamp: None,
        };

        runtime.process_tool_request(&validation_ctx, request);

        assert!(sink.events().iter().any(|(channel, payload)| {
            channel == "action-outcome" && payload["trace_id"] == "trace-external"
        }));
    }
}
