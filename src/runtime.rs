use std::net::SocketAddr;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::{broadcast, mpsc, RwLock};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;

use crate::adapters::vaicom::state::{detect_new_mission, MissionIdentity};
use crate::api::{run_http_server, StreamBroadcaster};
use crate::checklists::runner::ChecklistEngine;
use crate::core::context_v2::{update_phase_v2, ContextSnapshotV2};
use crate::core::intents::catalog::IntentCatalog;
use crate::contracts::{
    OverlayPayload, OverlaySeverity, ToolRequest, ToolResponse, CONTRACT_VERSION,
};
use crate::core::world_model::{ToolValidationContext, WorldModel};
use crate::dcs_lua::{DcsCommand, DcsEvent, DcsLuaClient, TelemetryPayload};
use crate::ingest::IngestCoordinator;
use crate::logging::EventLogger;
use crate::overlay::{Overlay, OverlayCard};
use crate::rules::RuleEngine;
use crate::tool_bridge::ToolBridge;
use crate::transport::AgentEnvelope;
use crate::vaicom::{
    MissionLifecycleEvent, VaicomClient, VaicomEventListener, VaicomState, VaicomStateListener,
};

#[derive(Clone, Debug, serde::Serialize)]
pub struct TranscriptEvent {
    pub text: String,
    pub speaker: Option<String>,
    pub is_final: Option<bool>,
    pub timestamp: u64,
}

#[derive(Clone, Debug)]
struct RadioMessage {
    sender: String,
    text: String,
}

const DCS_BIOS_MULTICAST: &str = "239.255.50.10";
const DCS_BIOS_PORT: u16 = 5010;
const WS_SERVER_PORT: u16 = 7200;
const RULE_EVAL_INTERVAL_MS: u64 = 100;
const DCS_STALE_TIMEOUT_SECS: u64 = 2;

pub trait AudioPlaybackSink: Send + Sync {
    fn write_samples(&self, pcm16_bytes: &[u8]) -> Result<(), Box<dyn std::error::Error>>;
    fn finish(&self);
    fn flush(&self);
}

pub struct CoreRuntime {
    ingest: IngestCoordinator,
    rules: RuleEngine,
    tool_bridge: ToolBridge,
    checklist_engine: ChecklistEngine,
    overlay: Overlay,
    audio_playback: Option<Arc<dyn AudioPlaybackSink>>,
    logger: EventLogger,
    snapshot: ContextSnapshotV2,
    last_rule_eval: Instant,
    command_tx: mpsc::Sender<DcsCommand>,
    vaicom_mode: bool,
    vaicom_client: Option<Arc<VaicomClient>>,
    revision: u64,
    last_telemetry_at: Option<Instant>,
}

pub struct CoreRuntimeConfig {
    pub vaicom_mode: bool,
}

impl CoreRuntime {
    pub fn new(
        command_tx: mpsc::Sender<DcsCommand>,
        vaicom_mode: bool,
    overlay_tx: broadcast::Sender<OverlayPayload>,
    ) -> Self {
        let ingest = IngestCoordinator::new();
        let telemetry = ingest.current_telemetry();
        let mut snapshot = ingest.ingest_snapshot_v2(&telemetry);
        let (phase, confidence) = update_phase_v2(&snapshot);
        snapshot.phase = phase;
        snapshot.phase_confidence = confidence;

        let overlay = Overlay::with_sender(overlay_tx);

        let catalog = match IntentCatalog::load_default() {
            Ok(catalog) => Arc::new(catalog),
            Err(load_error) => {
                let message = format!(
                    "Failed to load intent catalog from default locations: {load_error}"
                );

                #[cfg(debug_assertions)]
                panic!("{message}");

                #[cfg(not(debug_assertions))]
                {
                    log::error!("{message}");
                    overlay.render_subtitle(
                        "Intent catalog failed to load; COMMS intents unavailable",
                        OverlaySeverity::Error,
                    );
                    Arc::new(
                        IntentCatalog::load(std::path::Path::new("nonexistent"))
                            .expect("empty fallback catalog must load"),
                    )
                }
            }
        };

        Self {
            ingest,
            rules: RuleEngine::new(),
            tool_bridge: ToolBridge::new(catalog),
            checklist_engine: ChecklistEngine::new(),
            overlay,
            audio_playback: None,
            logger: EventLogger::new(),
            snapshot,
            last_rule_eval: Instant::now(),
            command_tx,
            vaicom_mode,
            vaicom_client: None,
            revision: 0,
            last_telemetry_at: None,
        }
    }

    pub fn set_vaicom_client(&mut self, client: Arc<VaicomClient>) {
        self.vaicom_client = Some(client);
    }

    pub fn set_audio_playback(&mut self, playback: Option<Arc<dyn AudioPlaybackSink>>) {
        self.audio_playback = playback;
    }

    pub fn audio_playback(&self) -> Option<Arc<dyn AudioPlaybackSink>> {
        self.audio_playback.clone()
    }

    pub fn process_telemetry(&mut self, data: &[u8]) {
        self.ingest.process_dcs_bios_packet(data);
        let telemetry = self.ingest.current_telemetry();
        self.snapshot = self.ingest.ingest_snapshot_v2(&telemetry);
        let (phase, confidence) = update_phase_v2(&self.snapshot);
        self.snapshot.phase = phase;
        self.snapshot.phase_confidence = confidence;
        self.last_telemetry_at = Some(Instant::now());
        self.revision = self.revision.saturating_add(1);

        if self.last_rule_eval.elapsed() >= Duration::from_millis(RULE_EVAL_INTERVAL_MS) {
            self.evaluate_rules();
            self.last_rule_eval = Instant::now();
        }
    }

    fn evaluate_rules(&mut self) {
        let outcomes = self.rules.evaluate(&self.snapshot);

        for outcome in outcomes {
            if let crate::rules::RuleOutcome::ChecklistSuggested(id) = outcome {
                self.checklist_engine.maybe_start(&self.snapshot, &id);
            }
        }

        self.checklist_engine.advance_if_confident(&self.snapshot);
    }

    pub fn process_tool_request(
        &mut self,
        validation_ctx: &ToolValidationContext,
        request: ToolRequest,
    ) -> ToolResponse {
        let intent = request.intent.clone();
        let trace_id = request.trace_id.clone();

        let response = self.tool_bridge.execute(validation_ctx, request);

        if response.executed {
            self.overlay
                .render_card(OverlayCard::executed("Agent", &intent));

            if intent.starts_with("COMMS.") {
                let cmd =
                    crate::dcs_lua::commands::DcsCommandBuilder::comm_send_intent(&intent, None);
                if let crate::dcs_lua::protocol::DcsCommand::CommSend { id, .. } = &cmd {
                    println!("[Core] Enqueued command {}", id);
                }
                if self.command_tx.try_send(cmd).is_err() {
                    println!("[Core] Dropped: Command Queue Full");
                }
            } else if intent.starts_with("JESTER.") {
                if let Some(jester_intent) = crate::jester::intents::find_intent(&intent) {
                    let cmd = crate::dcs_lua::protocol::DcsCommand::JesterCommand {
                        id: format!("jester-{}", uuid::Uuid::new_v4()),
                        payload: crate::dcs_lua::protocol::JesterCommandPayload {
                            sequence: jester_intent.sequence.to_vec(),
                            intent_id: Some(intent.clone()),
                        },
                    };
                    if self.command_tx.try_send(cmd).is_err() {
                        println!("[Core] Dropped: Jester Command Queue Full");
                    }
                }
            }
        } else if let Some(reason) = response.blocked_reason.as_deref() {
            self.overlay
                .render_card(OverlayCard::blocked("Agent", &intent, reason));
        }

        self.logger.record_tool(crate::logging::ToolLog {
            intent: &intent,
            executed: response.executed,
            blocked_reason: response.blocked_reason.as_deref(),
            trace_id: trace_id.as_deref(),
        });

        response
    }

    pub fn get_snapshot(&self) -> &ContextSnapshotV2 {
        &self.snapshot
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
    ) -> (
        Arc<RwLock<CoreRuntime>>,
        Arc<RwLock<WorldModel>>,
        Vec<JoinHandle<()>>,
        Arc<AtomicBool>,
        broadcast::Sender<OverlayPayload>,
        broadcast::Sender<TranscriptEvent>,
        broadcast::Sender<String>,
    ) {
        let (command_tx, command_rx) = mpsc::channel::<DcsCommand>(32);
        let (radio_message_tx, mut radio_message_rx) = mpsc::channel::<RadioMessage>(32);
        let (overlay_tx, _) = broadcast::channel::<OverlayPayload>(64);
        let runtime = Arc::new(RwLock::new(CoreRuntime::new(
            command_tx,
            config.vaicom_mode,
            overlay_tx.clone(),
        )));
        let world_model = Arc::new(RwLock::new(WorldModel::default()));
        let stream_broadcaster = StreamBroadcaster::new();
        let (transcript_tx, _) = broadcast::channel::<TranscriptEvent>(64);
        let (agent_status_tx, _) = broadcast::channel::<String>(16);
        let agent_connected = Arc::new(AtomicBool::new(false));
        let mut handles = Vec::new();

        // Spawn radio message processing task
        // Independent Overlay — only needs the broadcast sender, not CoreRuntime state
        let radio_overlay = Overlay::with_sender(overlay_tx.clone());
        handles.push(tokio::spawn(async move {
            while let Some(msg) = radio_message_rx.recv().await {
                radio_overlay.render_subtitle(
                    &format!("[{}] {}", msg.sender, msg.text),
                    OverlaySeverity::Info,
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
                        mpsc::channel::<crate::vaicom::protocol::RadioEvent>(32);
                    let (lifecycle_tx, lifecycle_rx) = mpsc::channel::<MissionLifecycleEvent>(32);

                    let state_listener =
                        VaicomStateListener::new(crate::vaicom::VAICOM_STATE_PORT, state_tx)
                            .with_lifecycle_sender(lifecycle_tx.clone());
                    let event_listener =
                        VaicomEventListener::new(crate::vaicom::VAICOM_EVENTS_PORT, event_tx);

                    handles.push(tokio::spawn(async move {
                        if let Err(e) = state_listener.run().await {
                            println!("[VAICOM] State listener error: {}", e);
                        }
                    }));
                    handles.push(tokio::spawn(async move {
                        if let Err(e) = event_listener.run().await {
                            println!("[VAICOM] Event listener error: {}", e);
                        }
                    }));

                    // Send initial RequestUpdate so DCS starts broadcasting state chunks
                    if let Err(e) = vaicom_client.send_request_update().await {
                        eprintln!("[VAICOM] Initial RequestUpdate failed: {}", e);
                    } else {
                        println!("[VAICOM] Sent initial RequestUpdate to DCS");
                    }

                    let vaicom_shutdown = shutdown_rx.resubscribe();
                    let vaicom_radio_tx = radio_message_tx.clone();
                    let vaicom_world_model = world_model.clone();
                    let vaicom_stream = stream_broadcaster.clone();
                    handles.push(tokio::spawn(run_vaicom_manager(
                        vaicom_client,
                        command_rx,
                        state_rx,
                        event_rx,
                        lifecycle_rx,
                        lifecycle_tx,
                        vaicom_world_model,
                        vaicom_stream,
                        vaicom_radio_tx,
                        vaicom_shutdown,
                    )));

                    let (_, rx) = mpsc::channel(1);
                    rx
                }
                Err(e) => {
                    println!(
                        "[VAICOM] Initialization failed: {}. Running without VAICOM manager.",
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

        let ws_runtime = runtime.clone();
        let ws_world_model = world_model.clone();
        let ws_shutdown = shutdown_rx.resubscribe();
        let ws_overlay_tx = overlay_tx.clone();
        let ws_transcript_tx = transcript_tx.clone();
        let ws_agent_status_tx = agent_status_tx.clone();
        let ws_agent_connected = agent_connected.clone();
        handles.push(tokio::spawn(run_ws_server(
            ws_runtime,
            ws_world_model,
            ws_shutdown,
            ws_overlay_tx,
            ws_transcript_tx,
            ws_agent_status_tx,
            ws_agent_connected,
        )));

        let http_runtime = runtime.clone();
        let http_world_model = world_model.clone();
        let http_stream = stream_broadcaster.clone();
        let http_agent_connected = agent_connected.clone();
        let http_shutdown = shutdown_rx.resubscribe();
        handles.push(tokio::spawn(run_http_server(
            http_runtime,
            http_world_model,
            http_stream,
            http_agent_connected,
            http_shutdown,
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

        (
            runtime,
            world_model,
            handles,
            agent_connected,
            overlay_tx,
            transcript_tx,
            agent_status_tx,
        )
    }

    pub async fn start(
        config: CoreRuntimeConfig,
        shutdown_rx: broadcast::Receiver<()>,
    ) -> Vec<JoinHandle<()>> {
        let (_, _, handles, _, _, _, _) = Self::start_with_runtime(config, shutdown_rx).await;
        handles
    }
}

pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
    println!("[Core] Starting Naval Aviation Core...");
    let (shutdown_tx, shutdown_rx) = broadcast::channel::<()>(1);
    let handles = CoreRuntime::start(CoreRuntimeConfig { vaicom_mode: true }, shutdown_rx).await;

    println!("[Core] Ready. Press Ctrl+C to stop.");

    tokio::signal::ctrl_c().await?;
    println!("\n[Core] Shutting down...");

    let _ = shutdown_tx.send(());

    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        for handle in handles {
            let _ = handle.await;
        }
    })
    .await;

    println!("[Core] Shutdown complete.");
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn run_vaicom_manager(
    vaicom_client: Arc<VaicomClient>,
    mut command_rx: mpsc::Receiver<DcsCommand>,
    mut state_rx: mpsc::Receiver<VaicomState>,
    mut event_rx: mpsc::Receiver<crate::vaicom::protocol::RadioEvent>,
    mut lifecycle_rx: mpsc::Receiver<MissionLifecycleEvent>,
    lifecycle_tx: mpsc::Sender<MissionLifecycleEvent>,
    world_model: Arc<RwLock<WorldModel>>,
    stream_broadcaster: Arc<StreamBroadcaster>,
    radio_tx: mpsc::Sender<RadioMessage>,
    mut shutdown: broadcast::Receiver<()>,
) {
    use crate::vaicom::{RecipientRegistry, VaicomRadioState};

    println!("[VAICOM] Manager started.");
    let mut current_state: Option<VaicomState> = None;
    let mut prev_mission_identity: Option<MissionIdentity> = None;
    let mut in_ready_room_mode = true;
    let mut poll_interval = tokio::time::interval(Duration::from_secs(2));
    poll_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = poll_interval.tick() => {
                if current_state.as_ref().is_none_or(|s| s.is_stale()) {
                    if let Err(e) = vaicom_client.send_request_update().await {
                        eprintln!("[VAICOM] Periodic RequestUpdate failed: {}", e);
                    }
                }
            }
            Some(cmd) = command_rx.recv() => {
                let state_is_stale = current_state.as_ref().is_none_or(|s| s.is_stale());

                if state_is_stale {
                    // Request fresh state and wait briefly for it
                    let _ = vaicom_client.send_request_update().await;
                    tokio::time::sleep(Duration::from_millis(300)).await;

                    // Drain any state updates that arrived
                    while let Ok(state) = state_rx.try_recv() {
                        current_state = Some(state);
                    }

                    let still_stale = current_state.as_ref().is_none_or(|s| s.is_stale());
                    if still_stale {
                        if !in_ready_room_mode {
                            println!("[VAICOM] State stale - entering Ready Room mode");
                            in_ready_room_mode = true;
                        }

                        match &cmd {
                            DcsCommand::CommSend { id, payload, .. } => {
                                let intent_id = payload.intent_id.as_deref().unwrap_or(id);
                                eprintln!("[VAICOM] Comm intent {} blocked: STATE_STALE (Ready Room mode)", intent_id);
                            }
                            DcsCommand::JesterCommand { .. } => {
                                eprintln!("[VAICOM] Jester command blocked: STATE_STALE (Ready Room mode)");
                            }
                            _ => {
                                eprintln!("[VAICOM] Command blocked: STATE_STALE (Ready Room mode)");
                            }
                        }
                        continue;
                    }
                }

                match cmd {
                    DcsCommand::CommSend { id, payload, .. } => {
                        let intent_id = payload.intent_id.as_deref().unwrap_or(&id);
                        println!("[VAICOM] Routing comm intent {}", intent_id);

                        let radio_state = current_state.as_ref()
                            .and_then(VaicomRadioState::from_state)
                            .unwrap_or_default();
                        let registry = current_state.as_ref()
                            .map(RecipientRegistry::from_state)
                            .unwrap_or_default();

                        match crate::vaicom::execute_comm_intent(
                            &vaicom_client,
                            intent_id,
                            payload.recipient.clone(),
                            None,
                            &radio_state,
                            &registry,
                        ).await {
                            Ok(crate::vaicom::CommResult::Executed) => {
                                println!("[VAICOM] Comm intent {} executed", intent_id);
                            }
                            Ok(crate::vaicom::CommResult::Blocked { reason, suggestions }) => {
                                if suggestions.is_empty() {
                                    eprintln!("[VAICOM] Comm intent {} blocked: {}", intent_id, reason);
                                } else {
                                    eprintln!("[VAICOM] Comm intent {} blocked: {}. Suggestions: {:?}", intent_id, reason, suggestions);
                                }
                            }
                            Err(e) => {
                                eprintln!("[VAICOM] Failed to execute comm intent: {}", e);
                            }
                        }
                    }
                    DcsCommand::JesterCommand { payload, .. } => {
                        println!("[VAICOM] Routing Jester command");
                        if let Err(e) = crate::vaicom::execute_jester_command(&vaicom_client, payload.sequence).await {
                             eprintln!("[VAICOM] Failed to execute Jester command: {}", e);
                        }
                    }
                    _ => {
                        println!("[VAICOM] Unsupported command type: {:?}", cmd);
                    }
                }
            }
            Some(state) = state_rx.recv() => {
                if detect_new_mission(prev_mission_identity.as_ref(), &state) {
                    let _ = lifecycle_tx.send(MissionLifecycleEvent::MissionStart).await;
                }
                prev_mission_identity = Some(MissionIdentity::from(&state));

                let was_stale = current_state.as_ref().is_none_or(|s| s.is_stale());
                let is_now_fresh = state.is_fresh();

                if was_stale && is_now_fresh && in_ready_room_mode {
                    println!("[VAICOM] State recovered - leaving Ready Room mode");
                    in_ready_room_mode = false;
                }

                let mut model = world_model.write().await;
                model.update_from_vaicom_state(&state);
                stream_broadcaster.emit_status(&model);
                stream_broadcaster.emit_state(&model);
                current_state = Some(state);
            }
            Some(event) = event_rx.recv() => {
                 let mut model = world_model.write().await;
                 model.update_from_vaicom_event(&event);

                 if let Some(comms) = &mut model.comms {
                     use crate::core::transcript::{TranscriptCategory, TranscriptEntry};
                     let ts = std::time::SystemTime::now()
                         .duration_since(std::time::UNIX_EPOCH)
                         .unwrap_or_default()
                         .as_millis() as u64;
                     comms.transcripts.push(TranscriptEntry {
                         text: event.text.clone(),
                         speaker: Some(event.sender.id.to_string()),
                         category: TranscriptCategory::InGame,
                         timestamp: ts,
                         is_final: Some(true),
                     });
                 }

                 stream_broadcaster.emit_status(&model);
                 let sender = event.sender.id.to_string();
                 let receiver = event.receiver.id.to_string();
                 stream_broadcaster.emit_event(
                     "radio_message",
                     serde_json::json!({
                         "text": event.text,
                         "sender": sender,
                         "receiver": receiver,
                         "eventid": event.eventid,
                         "eventkey": event.eventkey,
                         "fsm": event.fsm,
                     }),
                     &model,
                 );
                 let _ = radio_tx.send(RadioMessage {
                     sender,
                     text: event.text.clone(),
                 }).await;
            }
             Some(lifecycle_event) = lifecycle_rx.recv() => {
                 match lifecycle_event {
                     MissionLifecycleEvent::MissionStart => {
                         println!("[VAICOM] Mission started");
                         // Dedup guard: update prev_mission_identity from current_state to prevent
                         // detect_new_mission from also firing MissionStart on the next state update
                         if let Some(state) = &current_state {
                             prev_mission_identity = Some(MissionIdentity::from(state));
                         }
                         let mut wm = world_model.write().await;
                         if let Some(status) = wm.sources.get_mut(crate::core::world_model::SOURCE_VAICOM_STATE) {
                             status.epoch = status.epoch.saturating_add(1);
                         }
                         stream_broadcaster.emit_status(&wm);
                         stream_broadcaster.emit_event(
                             "mission_start",
                             serde_json::json!({}),
                             &wm,
                         );
                     }
                    MissionLifecycleEvent::MissionEnd => {
                        println!("[VAICOM] Mission ended");
                        let wm = world_model.read().await;
                        stream_broadcaster.emit_event(
                            "mission_end",
                            serde_json::json!({}),
                            &wm,
                        );
                        prev_mission_identity = None;
                        current_state = None;
                        in_ready_room_mode = true;
                    }
                }
            }
            _ = shutdown.recv() => {
                println!("[VAICOM] Shutting down manager.");
                break;
            }
        }
    }
}

async fn run_udp_listener(
    runtime: Arc<RwLock<CoreRuntime>>,
    world_model: Arc<RwLock<WorldModel>>,
    stream_broadcaster: Arc<StreamBroadcaster>,
    mut shutdown: broadcast::Receiver<()>,
) {
    let bind_addr: SocketAddr = format!("0.0.0.0:{}", DCS_BIOS_PORT).parse().unwrap();

    let socket = match UdpSocket::bind(bind_addr).await {
        Ok(s) => s,
        Err(e) => {
            println!("[UDP] Failed to bind: {}. DCS-BIOS telemetry disabled.", e);
            return;
        }
    };

    let multicast_addr: std::net::Ipv4Addr = DCS_BIOS_MULTICAST.parse().unwrap();
    if let Err(e) = socket.join_multicast_v4(multicast_addr, std::net::Ipv4Addr::UNSPECIFIED) {
        println!("[UDP] Failed to join multicast: {}. Continuing anyway.", e);
    }

    println!(
        "[UDP] Listening for DCS-BIOS on {}:{}",
        DCS_BIOS_MULTICAST, DCS_BIOS_PORT
    );

    let mut buf = [0u8; 4096];
    let mut packet_count: u64 = 0;

    loop {
        tokio::select! {
            result = socket.recv_from(&mut buf) => {
                match result {
                    Ok((len, _)) => {
                        let mut rt = runtime.write().await;
                        rt.process_telemetry(&buf[..len]);
                        let runtime_snapshot = rt.get_snapshot().clone();
                        let telemetry = rt.ingest.current_telemetry();
                        drop(rt);
                        let mut model = world_model.write().await;
                         model.update_from_telemetry(&telemetry);
                        stream_broadcaster.ingest_dcs_bios_packet(&buf[..len], &model);
                        stream_broadcaster.emit_telemetry(&model);
                        stream_broadcaster.emit_status(&model);
                        packet_count += 1;

                        if packet_count.is_multiple_of(1000) {
                            let rt = runtime.read().await;
                            let snapshot = rt.get_snapshot();
                            let ias_str = snapshot
                                .kinematics
                                .ias_kts
                                .map(|ias| format!("{:.0}", ias))
                                .unwrap_or_else(|| "N/A".to_string());
                            println!(
                                "[UDP] {} packets | Phase: {:?} | IAS: {} kts",
                                packet_count,
                                runtime_snapshot.phase,
                                ias_str
                            );
                        }
                    }
                    Err(e) => {
                        println!("[UDP] Receive error: {}", e);
                    }
                }
            }
            _ = shutdown.recv() => {
                println!("[UDP] Shutting down listener.");
                break;
            }
        }
    }
}

async fn run_lua_telemetry_consumer(
    mut telemetry_rx: mpsc::Receiver<TelemetryPayload>,
    world_model: Arc<RwLock<WorldModel>>,
    stream_broadcaster: Arc<StreamBroadcaster>,
    mut shutdown: broadcast::Receiver<()>,
) {
    println!("[DCS-Lua] Telemetry consumer started");
    loop {
        tokio::select! {
            Some(payload) = telemetry_rx.recv() => {
                let mut model = world_model.write().await;
                model.update_from_lua_telemetry(&payload);
                stream_broadcaster.emit_telemetry(&model);
                stream_broadcaster.emit_status(&model);
            }
            _ = shutdown.recv() => {
                println!("[DCS-Lua] Telemetry consumer shutting down");
                break;
            }
        }
    }
}

async fn run_stream_status_monitor(
    world_model: Arc<RwLock<WorldModel>>,
    stream_broadcaster: Arc<StreamBroadcaster>,
    mut shutdown: broadcast::Receiver<()>,
) {
    let mut interval = tokio::time::interval(Duration::from_millis(500));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = interval.tick() => {
                let model = world_model.read().await;
                stream_broadcaster.emit_status(&model);
            }
            _ = shutdown.recv() => {
                break;
            }
        }
    }
}

async fn run_ws_server(
    runtime: Arc<RwLock<CoreRuntime>>,
    world_model: Arc<RwLock<WorldModel>>,
    mut shutdown: broadcast::Receiver<()>,
    overlay_tx: broadcast::Sender<OverlayPayload>,
    transcript_tx: broadcast::Sender<TranscriptEvent>,
    agent_status_tx: broadcast::Sender<String>,
    agent_connected: Arc<AtomicBool>,
) {
    let bind_host = std::env::var("CORE_BIND_ADDR").unwrap_or_else(|_| "127.0.0.1".into());
    let addr: SocketAddr = format!("{}:{}", bind_host, WS_SERVER_PORT).parse().unwrap();

    let listener = match TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            println!("[WS] Failed to bind: {}. Agent IPC disabled.", e);
            return;
        }
    };

    println!("[WS] Server listening on ws://{}", addr);

    loop {
        tokio::select! {
            result = listener.accept() => {
                match result {
                    Ok((stream, peer)) => {
                        println!("[WS] Client connected from {}", peer);
                        let conn_runtime = runtime.clone();
                        let conn_world_model = world_model.clone();
                        let conn_shutdown = shutdown.resubscribe();
                        let conn_overlay_rx = overlay_tx.subscribe();
                        let conn_overlay_tx = overlay_tx.clone();
                        let conn_transcript_tx = transcript_tx.clone();
                        let conn_agent_status_tx = agent_status_tx.clone();
                        let conn_agent_connected = agent_connected.clone();
                        tokio::spawn(handle_agent_connection(
                            stream,
                            conn_runtime,
                            conn_world_model,
                            conn_shutdown,
                            conn_overlay_rx,
                            conn_overlay_tx,
                            conn_transcript_tx,
                            conn_agent_status_tx,
                            conn_agent_connected,
                        ));
                    }
                    Err(e) => {
                        println!("[WS] Accept error: {}", e);
                    }
                }
            }
            _ = shutdown.recv() => {
                println!("[WS] Shutting down server.");
                break;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_agent_connection(
    stream: tokio::net::TcpStream,
    runtime: Arc<RwLock<CoreRuntime>>,
    world_model: Arc<RwLock<WorldModel>>,
    mut shutdown: broadcast::Receiver<()>,
    mut overlay_rx: broadcast::Receiver<OverlayPayload>,
    _overlay_tx: broadcast::Sender<OverlayPayload>,
    transcript_tx: broadcast::Sender<TranscriptEvent>,
    agent_status_tx: broadcast::Sender<String>,
    agent_connected: Arc<AtomicBool>,
) {
    let ws_stream = match tokio_tungstenite::accept_async(stream).await {
        Ok(ws) => ws,
        Err(e) => {
            println!("[WS] Handshake failed: {}", e);
            return;
        }
    };

    let (mut write, mut read) = ws_stream.split();

    let handshake = AgentEnvelope::Handshake {
        version: CONTRACT_VERSION.to_string(),
        role: "core".to_string(),
    };
    let handshake_json = serde_json::to_string(&handshake).unwrap();
    if write.send(Message::Text(handshake_json)).await.is_err() {
        return;
    }

    let (response_tx, mut response_rx) = mpsc::channel::<String>(32);

    let write_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                Some(msg) = response_rx.recv() => {
                    if write.send(Message::Text(msg)).await.is_err() {
                        break;
                    }
                }
                Ok(overlay_payload) = overlay_rx.recv() => {
                    let envelope = AgentEnvelope::Overlay { payload: overlay_payload };
                    if let Ok(json) = serde_json::to_string(&envelope) {
                        if write.send(Message::Text(json)).await.is_err() {
                            break;
                        }
                    }
                }
                else => break,
            }
        }
    });

    let mut overlay_ignore_count: u64 = 0;
    loop {
        tokio::select! {
            msg = read.next() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        match serde_json::from_str::<AgentEnvelope>(&text) {
                            Ok(envelope) => {
                                match envelope {
                                    AgentEnvelope::Handshake { version, role } => {
                                        if version != CONTRACT_VERSION {
                                            println!("[WS] Version mismatch: {} vs {}", version, CONTRACT_VERSION);
                                            agent_connected.store(false, Ordering::SeqCst);
                                            break;
                                        }
                                        println!("[WS] Client handshake: role={}", role);
                                        if role == "agent" {
                                            agent_connected.store(true, Ordering::SeqCst);
                                        }
                                    }
                                    AgentEnvelope::ToolRequest { payload } => {
                                        let validation_ctx = {
                                            let wm = world_model.read().await;
                                            wm.validation_context()
                                        };
                                        let mut rt = runtime.write().await;
                                        let response = rt.process_tool_request(&validation_ctx, payload);
                                        let response_envelope = AgentEnvelope::ToolResponse { payload: response };
                                        let response_json = serde_json::to_string(&response_envelope).unwrap();
                                        let _ = response_tx.send(response_json).await;
                                    }
                                    AgentEnvelope::Health { timestamp } => {
                                        let ack = AgentEnvelope::HealthAck { timestamp };
                                        let ack_json = serde_json::to_string(&ack).unwrap();
                                        let _ = response_tx.send(ack_json).await;
                                    }
                                    AgentEnvelope::AudioResponse { audio, sample_rate, is_final, trace_id } => {
                                        use base64::engine::general_purpose::STANDARD;
                                        use base64::Engine;

                                        let playback = {
                                            let rt = runtime.read().await;
                                            rt.audio_playback()
                                        };

                                        if let Some(playback) = playback {
                                            match STANDARD.decode(&audio) {
                                                Ok(pcm_bytes) => {
                                                    if let Err(error) = playback.write_samples(&pcm_bytes) {
                                                        eprintln!(
                                                            "[Runtime] Audio playback failed: trace_id={}, error={}",
                                                            trace_id.as_deref().unwrap_or("none"),
                                                            error
                                                        );
                                                    }
                                                }
                                                Err(error) => {
                                                    eprintln!(
                                                        "[Runtime] Base64 decode failed: trace_id={}, error={}",
                                                        trace_id.as_deref().unwrap_or("none"),
                                                        error
                                                    );
                                                }
                                            }
                                            if is_final {
                                                playback.finish();
                                            }
                                        } else {
                                            println!(
                                                "[Runtime] Audio response received but no playback configured: {} bytes, {}Hz, final={}",
                                                audio.len(),
                                                sample_rate,
                                                is_final
                                            );
                                        }
                                    }
                                    AgentEnvelope::Transcript { text, speaker, is_final } => {
                                        let text_str = text.clone().unwrap_or_default();
                                        println!("[Runtime] Received transcript: speaker={:?}, final={:?}, text={}", speaker, is_final, text_str);

                                        let ts = std::time::SystemTime::now()
                                            .duration_since(std::time::UNIX_EPOCH)
                                            .unwrap_or_default()
                                            .as_millis() as u64;

                                        {
                                            use crate::core::transcript::{TranscriptCategory, TranscriptEntry};
                                            let mut wm = world_model.write().await;
                                            if let Some(comms) = &mut wm.comms {
                                                comms.transcripts.push(TranscriptEntry {
                                                    text: text_str.clone(),
                                                    speaker: speaker.clone(),
                                                    category: TranscriptCategory::Agent,
                                                    timestamp: ts,
                                                    is_final,
                                                });
                                            }
                                        }

                                        let event = TranscriptEvent {
                                            text: text_str,
                                            speaker: speaker.clone(),
                                            is_final,
                                            timestamp: ts,
                                        };

                                        let _ = transcript_tx.send(event);
                                    }
                                    AgentEnvelope::AgentStatus { state } => {
                                        println!("[Runtime] Agent status: {}", state);
                                        let _ = agent_status_tx.send(state);
                                    }
                                    AgentEnvelope::Overlay { payload: _ } => {
                                        overlay_ignore_count += 1;
                                        if overlay_ignore_count == 1 || overlay_ignore_count.is_multiple_of(100) {
                                            eprintln!("[WS] Agent-initiated overlay ignored (count: {})", overlay_ignore_count);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            Err(e) => {
                                eprintln!("[WS] Failed to deserialize envelope: {} | raw: {}", e, &text[..text.len().min(200)]);
                            }
                        }
                    }
                    Some(Ok(Message::Binary(data))) => {
                        use crate::adapters::transport::binary_audio::{decode, MSG_TYPE_AUDIO_DATA};

                        match decode(&data) {
                            Ok(frame) if frame.msg_type == MSG_TYPE_AUDIO_DATA => {
                                let playback = {
                                    let rt = runtime.read().await;
                                    rt.audio_playback()
                                };

                                if let Some(playback) = playback {
                                    if let Err(error) = playback.write_samples(&frame.payload) {
                                        eprintln!("[Runtime] Audio playback failed: error={}", error);
                                    }
                                    if frame.is_final {
                                        playback.finish();
                                    }
                                } else {
                                    println!("[Runtime] Binary audio frame received but no playback configured");
                                }
                            }
                            Ok(frame) => {
                                eprintln!("[Runtime] Unknown binary audio msg_type: 0x{:02X}", frame.msg_type);
                            }
                            Err(error) => {
                                eprintln!("[Runtime] Failed to parse binary audio frame: {}", error);
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        println!("[WS] Client disconnected.");
                        agent_connected.store(false, Ordering::SeqCst);
                        break;
                    }
                    Some(Err(e)) => {
                        println!("[WS] Read error: {}", e);
                        agent_connected.store(false, Ordering::SeqCst);
                        break;
                    }
                    _ => {}
                }
            }
            _ = shutdown.recv() => {
                println!("[WS] Connection shutdown.");
                agent_connected.store(false, Ordering::SeqCst);
                break;
            }
        }
    }

    drop(response_tx);
    let _ = write_task.await;
}

async fn run_dcs_lua_client(
    shutdown: broadcast::Receiver<()>,
    radio_tx: mpsc::Sender<RadioMessage>,
    command_rx: mpsc::Receiver<DcsCommand>,
    telemetry_tx: mpsc::Sender<TelemetryPayload>,
) {
    let (event_tx, mut event_rx) = mpsc::channel::<DcsEvent>(32);

    let mut client = DcsLuaClient::new(event_tx);

    let client_task = tokio::spawn(async move {
        if let Err(e) = client.run(shutdown, command_rx).await {
            println!("[DCS-Lua] Client error: {}", e);
        }
    });

    while let Some(event) = event_rx.recv().await {
        match event {
            DcsEvent::Hello(payload) => {
                println!(
                    "[DCS-Lua] Hello from DCS: version={}, source={:?}",
                    payload.version, payload.source
                );
            }
            DcsEvent::MissionChange { payload } => {
                println!(
                    "[DCS-Lua] Mission changed: {:?} ({:?})",
                    payload.mission_name, payload.theatre
                );
            }
            DcsEvent::SimulationStop { .. } => {
                println!("[DCS-Lua] Simulation stopped");
            }
            DcsEvent::Response(response) => {
                println!(
                    "[DCS-Lua] Response for {}: success={}",
                    response.id, response.success
                );
            }
            DcsEvent::Message { payload } => {
                let sender = payload.sender.as_deref().unwrap_or("Unknown");
                println!("[DCS-Lua] Message from {}: {}", sender, payload.text);

                let _ = radio_tx
                    .send(RadioMessage {
                        sender: sender.to_string(),
                        text: payload.text.clone(),
                    })
                    .await;
            }
            DcsEvent::Telemetry { payload } => {
                if let Err(e) = telemetry_tx.send(*payload).await {
                    eprintln!("[DCS-Lua] Failed to send telemetry: {}", e);
                }
            }
        }
    }

    let _ = client_task.await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::context::FlightPhase;
    use crate::core::context_v2::ContextSnapshotV2;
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
    fn runtime_snapshot_accessor_is_v2() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel(1);
        let runtime = CoreRuntime::new(command_tx, false, overlay_tx);

        let snapshot: &ContextSnapshotV2 = runtime.get_snapshot();
        assert_eq!(snapshot.phase, FlightPhase::Startup);
    }
}
