mod azimuth;
mod context_task;
pub(crate) mod dcs_attachment;
#[cfg(test)]
mod journey_tests;
mod lua_task;
mod monitor_tasks;
pub mod simulation;
mod udp_task;
mod vaicom_task;
#[cfg(test)]
pub(crate) use vaicom_task::{run_vaicom_manager, worker_comm_snapshot, VaicomManagerContext};
mod ws_audio_task;
mod ws_capability_stream;
mod ws_connection;
mod ws_inbound;
mod ws_task;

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
use kiki_core::checklists::runner::{ChecklistEngine, ChecklistEvidence, ChecklistOperationReason};
use kiki_core::checklists::ChecklistStatus as EngineChecklistStatus;
use kiki_core::config_registry::NetworkConfig;
use kiki_core::context::FlightPhase;
use kiki_core::context_v2::ContextSnapshotV2;
use kiki_core::context_v2::ControlValue;
#[cfg(test)]
use kiki_core::contracts::OverlaySeverity;
use kiki_core::contracts::{OverlayPayload, ToolRequest, ToolResponse};
use kiki_core::intents::capabilities::CallabilityEntry;
use kiki_core::intents::catalog::IntentCatalog;
use kiki_core::logging::EventLogger;
use kiki_core::routing::RecipientClass;
use kiki_core::rules::RuleEngine;
use kiki_dcs::dcs_bios::DcsControlCatalog;
use kiki_dcs::dcs_lua::commands::DcsCommandBuilder;
use kiki_dcs::dcs_lua::{DcsCommand, TelemetryPayload};
use kiki_dcs::ingest::IngestCoordinator;
use kiki_dcs::vaicom::{VaicomClient, VaicomEventListener, VaicomStateListener, VaicomStateUpdate};
use std::collections::HashMap;

const LANDING_CHECKLIST_ID: &str = "CHK.LANDING";
const LANDING_GEAR_LAMP_IDS: [&str; 3] = [
    "PLT_GEAR_L_IND_L",
    "PLT_GEAR_NOSE_IND_L",
    "PLT_GEAR_R_IND_L",
];

fn normalize_checklist_intent(intent: &str) -> String {
    intent
        .strip_prefix("CHECKLIST.")
        .map(|suffix| format!("CHK.{suffix}"))
        .unwrap_or_else(|| intent.to_string())
}

fn checklist_blocked_reason(reason: ChecklistOperationReason) -> &'static str {
    match reason {
        ChecklistOperationReason::UnknownChecklist => "INTENT_UNKNOWN",
        ChecklistOperationReason::Started
        | ChecklistOperationReason::Advanced
        | ChecklistOperationReason::Aborted
        | ChecklistOperationReason::Reset => "WRONG_INPUT",
        ChecklistOperationReason::AlreadyActive
        | ChecklistOperationReason::WrongChecklist
        | ChecklistOperationReason::Inactive
        | ChecklistOperationReason::Terminal
        | ChecklistOperationReason::EvidenceMismatch
        | ChecklistOperationReason::EvidenceUnavailable => "WRONG_INPUT",
    }
}

fn checklist_failure_suggestions(reason: ChecklistOperationReason) -> Option<Vec<String>> {
    let suggestion = match reason {
        ChecklistOperationReason::Started
        | ChecklistOperationReason::Advanced
        | ChecklistOperationReason::Aborted
        | ChecklistOperationReason::Reset => return None,
        ChecklistOperationReason::UnknownChecklist => "Use a known checklist ID.",
        ChecklistOperationReason::AlreadyActive => {
            "Advance or abort the active checklist before starting another."
        }
        ChecklistOperationReason::WrongChecklist => "Use the active checklist ID.",
        ChecklistOperationReason::Inactive => "Start the checklist before advancing or aborting.",
        ChecklistOperationReason::Terminal => {
            "Start the checklist again before advancing or aborting."
        }
        ChecklistOperationReason::EvidenceMismatch => {
            "Correct the current checklist item before advancing."
        }
        ChecklistOperationReason::EvidenceUnavailable => {
            "Telemetry cannot verify this step; say advance to continue."
        }
    };
    Some(vec![suggestion.to_string()])
}

enum ChecklistAction {
    Start,
    Advance,
    Abort,
}

fn parse_checklist_action(payload: &serde_json::Value) -> Option<ChecklistAction> {
    let object = payload.as_object()?;
    if object.len() != 1 {
        return None;
    }
    match object.get("action")?.as_str()? {
        "start" => Some(ChecklistAction::Start),
        "advance" => Some(ChecklistAction::Advance),
        "abort" => Some(ChecklistAction::Abort),
        _ => None,
    }
}

#[derive(Default)]
struct ChecklistEpisode {
    admission_consumed: bool,
    departure_observed: bool,
}

enum ChecklistPhaseObservation {
    Evaluated(Option<EngineChecklistStatus>),
    AcceptedAction {
        pre_action_status: Option<EngineChecklistStatus>,
        starts_new_run: bool,
    },
}

impl ChecklistEpisode {
    fn begin_new_run(&mut self, phase: FlightPhase) {
        self.admission_consumed = phase == FlightPhase::Approach;
        self.departure_observed = false;
    }

    fn observe_active(&mut self, phase: FlightPhase) {
        if phase == FlightPhase::Approach {
            self.admission_consumed = true;
            self.departure_observed = false;
        } else {
            self.departure_observed = true;
        }
    }

    /// Returns true when an evaluated terminal state belongs to a departed
    /// episode and can be cleared before an eligible new Approach admission.
    fn reconcile(&mut self, phase: FlightPhase, observation: ChecklistPhaseObservation) -> bool {
        let status = match observation {
            ChecklistPhaseObservation::Evaluated(status) => status,
            ChecklistPhaseObservation::AcceptedAction {
                pre_action_status,
                starts_new_run,
            } => {
                if starts_new_run {
                    self.begin_new_run(phase);
                } else if pre_action_status == Some(EngineChecklistStatus::Active) {
                    self.observe_active(phase);
                }
                return false;
            }
        };

        match (phase, status) {
            (FlightPhase::Approach, Some(EngineChecklistStatus::Active)) => {
                self.observe_active(phase);
                false
            }
            (
                FlightPhase::Approach,
                Some(EngineChecklistStatus::Completed | EngineChecklistStatus::Aborted),
            ) if self.departure_observed => {
                self.admission_consumed = false;
                self.departure_observed = false;
                true
            }
            (FlightPhase::Approach, _) => false,
            (_, Some(EngineChecklistStatus::Active)) => {
                self.observe_active(phase);
                false
            }
            (_, Some(EngineChecklistStatus::Completed | EngineChecklistStatus::Aborted)) => {
                self.admission_consumed = false;
                self.departure_observed = false;
                true
            }
            (_, Some(EngineChecklistStatus::Inactive) | None) => false,
        }
    }
}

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

    fn note_checklist_change(&self) {
        if let Some(fence) = &self.context_fence {
            let context = fence.lock().expect("context dispatch fence");
            context
                .checklist_revision
                .try_update(
                    std::sync::atomic::Ordering::AcqRel,
                    std::sync::atomic::Ordering::Acquire,
                    |revision| revision.checked_add(1),
                )
                .expect("checklist revision exhausted");
        }
    }

    pub(crate) fn evaluate_rules(&mut self, snapshot: &ContextSnapshotV2) {
        let phase = snapshot.derived.phase;
        if self.checklist_episode.reconcile(
            phase,
            ChecklistPhaseObservation::Evaluated(self.checklist_engine.status()),
        ) {
            if self.checklist_engine.reset().executed {
                self.note_checklist_change();
            }
            self.live_feedback.reset_checklist();
        }

        let outcomes = self.rules.evaluate(snapshot);
        let mut started = false;

        for outcome in outcomes {
            if let kiki_core::rules::RuleOutcome::ChecklistSuggested(id) = outcome {
                if id == LANDING_CHECKLIST_ID && !self.checklist_episode.admission_consumed {
                    let owner = self.context_fence.as_ref().and_then(|fence| {
                        let current = fence.lock().expect("context dispatch fence");
                        current.player_available.then(|| current.binding.clone())
                    });
                    let before = self.checklist_engine.status();
                    self.checklist_engine.maybe_start(snapshot, &id);
                    started = before != self.checklist_engine.status();
                    if started {
                        self.checklist_owner = owner;
                        self.checklist_episode.reconcile(
                            phase,
                            ChecklistPhaseObservation::AcceptedAction {
                                pre_action_status: before,
                                starts_new_run: true,
                            },
                        );
                    } else if self.checklist_engine.status().is_some() {
                        self.checklist_episode.admission_consumed = true;
                    }
                }
            }
        }

        if started {
            self.note_checklist_change();
            self.live_feedback
                .automatic_checklist(&self.checklist_engine, ChecklistOperationReason::Started);
            return;
        }

        if self.checklist_engine.status() == Some(EngineChecklistStatus::Active) {
            let result = self.checklist_engine.evaluate(self.checklist_evidence());
            if result.executed {
                self.note_checklist_change();
            }
            self.live_feedback
                .automatic_checklist(&self.checklist_engine, result.reason);
        }
    }

    pub fn process_tool_request(
        &mut self,
        validation_ctx: &ToolValidationContext,
        request: ToolRequest,
    ) -> ToolResponse {
        self.process_request_with_audience(validation_ctx, request, None)
    }

    fn process_request_with_audience(
        &mut self,
        validation_ctx: &ToolValidationContext,
        request: ToolRequest,
        audience: Option<kiki_core::routing::CommAudience>,
    ) -> ToolResponse {
        if self
            .headless_admission
            .as_ref()
            .is_some_and(|admission| !admission.allows_work())
        {
            return self.finish_response(
                &request.intent,
                ToolResponse {
                    outcome: Some(kiki_core::contracts::ToolOutcome::Blocked),
                    version: request.version,
                    executed: false,
                    blocked_reason: Some("COMMAND_QUEUE_CLOSED".into()),
                    suggestions: None,
                    trace_id: request.trace_id,
                    timestamp: request.timestamp,
                },
            );
        }
        let context_fence = self.context_fence.clone();
        let expected_context = request.expected_context.clone();
        let admission = context_fence
            .as_ref()
            .map(|fence| fence.lock().expect("context dispatch fence"));
        let requires_binding = request.context_id == "rio-context-v1"
            || audience == Some(kiki_core::routing::CommAudience::OwnFlight);
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        let stale_radio = PTT_COMMITTED_RADIO
            .try_with(|radio| {
                admission.as_ref().is_none_or(|fence| {
                    radio.with_dispatch_context(fence, || ())
                        != kiki_api::world_model::RadioAccess::Current(())
                })
            })
            .unwrap_or(false);
        #[cfg(not(all(any(windows, target_os = "macos"), feature = "audio-hardware")))]
        let stale_radio = false;
        if stale_radio
            || (requires_binding && request.expected_context.is_none())
            || request.expected_context.as_ref().is_some_and(|expected| {
                admission
                    .as_ref()
                    .is_none_or(|current| !current.permits(expected))
            })
        {
            return self.finish_response(
                &request.intent,
                ToolResponse {
                    outcome: Some(kiki_core::contracts::ToolOutcome::Blocked),
                    version: request.version,
                    executed: false,
                    blocked_reason: Some("context_changed".into()),
                    suggestions: None,
                    trace_id: request.trace_id,
                    timestamp: request.timestamp,
                },
            );
        }
        drop(admission);
        if let Some(sim) = &self.simulation {
            if let Some(trace) = request.trace_id.as_ref() {
                if let Some((fingerprint, response)) = sim.results.get(trace) {
                    if fingerprint == &serde_json::to_string(&request).unwrap_or_default() {
                        return response.clone();
                    }
                    return self.finish_response(
                        &request.intent,
                        ToolResponse {
                            outcome: Some(kiki_core::contracts::ToolOutcome::Blocked),
                            executed: false,
                            blocked_reason: Some("INTENT_UNKNOWN".into()),
                            suggestions: Some(vec![
                                "SIMULATION: conflicting duplicate trace".into()
                            ]),
                            ..response.clone()
                        },
                    );
                }
            }
            if sim.results.len() >= 1024 {
                return self.finish_response(
                    &request.intent,
                    ToolResponse {
                        outcome: Some(kiki_core::contracts::ToolOutcome::Blocked),
                        version: request.version,
                        executed: false,
                        blocked_reason: Some("NOT_IMPLEMENTED".into()),
                        suggestions: Some(vec![
                            "SIMULATION: deduplication capacity reached; restart explicitly".into(),
                        ]),
                        trace_id: request.trace_id,
                        timestamp: request.timestamp,
                    },
                );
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
        let is_checklist = self.simulation.is_none()
            && (intent.starts_with("CHK.") || intent.starts_with("CHECKLIST."));

        // ToolBridge executes system actions itself. Reject unsupported
        // simulation intents before that side-effecting boundary is reached.
        let mut response = if self.simulation.is_some() && !intent.starts_with("COMMS.") {
            ToolResponse {
                outcome: None,
                version: request.version,
                executed: false,
                blocked_reason: Some("NOT_IMPLEMENTED".into()),
                suggestions: Some(vec!["SIMULATION: only COMMS execution is supported".into()]),
                trace_id: request.trace_id,
                timestamp: request.timestamp,
            }
        } else if is_checklist {
            self.execute_checklist_action(&request, validation_ctx)
        } else {
            self.tool_bridge
                .execute_with_audience(validation_ctx, request, audience)
        };

        if let Some(sim) = &mut self.simulation {
            if response.executed {
                sim.apply(&mut response, &intent);
            }
        } else if response.executed {
            if intent.starts_with("COMMS.") {
                // Match ToolBridge's explicit-recipient interpretation; absent,
                // non-string, and empty values retain DCS's default selection.
                let recipient = payload
                    .as_ref()
                    .and_then(|payload| payload.get("recipient"))
                    .and_then(|value| value.as_str())
                    .filter(|value| !value.is_empty());
                let cmd = DcsCommandBuilder::comm_send_addressed(&intent, recipient, audience);
                self.admit_command(cmd, &mut response, expected_context.as_ref());
            } else if intent.starts_with("JESTER.") {
                let mapping = kiki_core::aircraft::AircraftCommands::load_f14()
                    .lookup_by_intent_id(&intent)
                    .filter(|entry| entry.verified);
                // Callers supply semantic parameters; Core owns catalog mappings
                // and the conversion to raw device values.
                let parameter_value = mapping.and_then(|entry| {
                    entry.value_parameter.as_ref().map(|parameter| {
                        kiki_dcs::vaicom::jester::tuning::parameter_value(
                            &parameter.name,
                            &parameter.encoding,
                            payload.as_ref(),
                        )
                    })
                });
                let invalid_arguments =
                    mapping.is_some_and(|entry| {
                        if parameter_value.as_ref().is_some_and(Result::is_err) {
                            return true;
                        }
                        if entry.value_parameter.is_none()
                            && entry.device_id.zip(entry.command_id).is_some_and(
                                |(device, command)| dcs_attachment::is_radar_knob(device, command),
                            )
                        {
                            return payload.as_ref().is_some_and(|p| {
                                p.as_object()
                                    .is_none_or(|fields| fields.keys().any(|k| k != "input"))
                            });
                        }
                        let raw_override = entry.device_id == Some(1)
                            && payload.as_ref().is_some_and(|p| {
                                [
                                    "device",
                                    "device_id",
                                    "command",
                                    "command_id",
                                    "value",
                                    "sequence",
                                ]
                                .iter()
                                .any(|key| p.get(key).is_some())
                            });
                        let unexpected_parameter = entry.value_parameter.is_none()
                            && payload.as_ref().is_some_and(|p| {
                                ["index", "channel", "band", "mode", "degrees"]
                                    .iter()
                                    .any(|key| p.get(key).is_some())
                            });
                        raw_override || unexpected_parameter
                    });
                let direct_action = mapping
                    .filter(|entry| matches!(entry.command_type.as_str(), "direct" | "set"))
                    .filter(|_| !invalid_arguments)
                    .and_then(|entry| {
                        let value = match &parameter_value {
                            Some(result) => *result.as_ref().ok()?,
                            None => entry.value.filter(|value| value.is_finite())?,
                        };
                        Some(DcsCommandBuilder::device_action(
                            entry.device_id?,
                            entry.command_id?,
                            Some(value),
                        ))
                    });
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

                // Overrides apply only to known menu commands. Direct mappings
                // always come from Core's catalog, never caller device fields.
                let resolved_sequence = mapping
                    .filter(|entry| entry.command_type == "menu")
                    .and_then(|_| {
                        sequence_override.or_else(|| {
                            self.tool_bridge
                                .catalog()
                                .find_by_id(&intent)
                                .and_then(|entry| entry.sequence.clone())
                        })
                    })
                    .filter(|sequence| !sequence.is_empty());

                if invalid_arguments {
                    response.executed = false;
                    response.blocked_reason = Some("INVALID_ARGUMENTS".into());
                } else if let Some(cmd) = direct_action {
                    self.admit_command(cmd, &mut response, expected_context.as_ref());
                } else if let Some(sequence) = resolved_sequence {
                    let cmd = kiki_dcs::dcs_lua::protocol::DcsCommand::JesterCommand {
                        id: format!("jester-{}", uuid::Uuid::new_v4()),
                        payload: kiki_dcs::dcs_lua::protocol::JesterCommandPayload {
                            sequence,
                            intent_id: Some(intent.clone()),
                        },
                    };
                    self.admit_command(cmd, &mut response, expected_context.as_ref());
                } else {
                    response.executed = false;
                    response.blocked_reason = Some("NOT_IMPLEMENTED".to_string());
                    log::warn!(
                        "[Core] No verified Jester execution mapping found for intent {}",
                        intent
                    );
                }
            }
        }

        if response.outcome.is_none() {
            response.outcome = Some(if response.executed {
                kiki_core::contracts::ToolOutcome::Executed
            } else {
                kiki_core::contracts::ToolOutcome::Blocked
            });
        }
        if let (Some(sim), Some(trace)) = (&mut self.simulation, response.trace_id.clone()) {
            sim.results.insert(trace, (fingerprint, response.clone()));
        }
        let queued = matches!(
            response.outcome,
            Some(kiki_core::contracts::ToolOutcome::Queued)
        );
        if response.executed {
            if let (Some(coordinator), Some(trace_id)) =
                (session_event_coordinator.as_ref(), trace_id.as_deref())
            {
                if queued {
                    coordinator.queue_action_queued(trace_id, &intent);
                } else {
                    coordinator.queue_action_completed(trace_id, &intent);
                }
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
            outcome: response.outcome.clone(),
            blocked_reason: response.blocked_reason.as_deref(),
            trace_id: trace_id.as_deref(),
        });

        if is_checklist {
            self.publish_result(crate::live_feedback::ResultFact::ChecklistResponse(
                &response,
            ));
            response
        } else {
            self.finish_response(&intent, response)
        }
    }

    pub(crate) fn publish_result(&self, result: crate::live_feedback::ResultFact<'_>) {
        self.live_feedback.publish(result);
    }

    pub(crate) fn finish_response(&self, intent: &str, response: ToolResponse) -> ToolResponse {
        if let Some(outcome) = response.outcome.clone() {
            self.publish_result(crate::live_feedback::ResultFact::Action {
                intent,
                outcome,
                reason: response.blocked_reason.as_deref(),
                trace: response.trace_id.as_deref(),
            });
        }
        response
    }

    /// Admission is the only synchronous fact available for queued DCS commands.
    fn admit_command(
        &self,
        cmd: kiki_dcs::dcs_lua::protocol::DcsCommand,
        response: &mut ToolResponse,
        expected: Option<&kiki_core::mission_context::Binding>,
    ) {
        use kiki_core::contracts::ToolOutcome;
        use tokio::sync::mpsc::error::TrySendError;
        let cmd = match expected {
            Some(binding) => DcsCommand::Bound {
                expected_context: binding.clone(),
                command: Box::new(cmd),
            },
            None => cmd,
        };
        let try_send = || self.command_tx.try_send(cmd);
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        let radio = PTT_COMMITTED_RADIO.try_with(Clone::clone).ok();
        #[cfg(not(all(any(windows, target_os = "macos"), feature = "audio-hardware")))]
        let radio: Option<kiki_api::world_model::CommittedRadioContext> = None;
        let admission = self
            .context_fence
            .as_ref()
            .map(|fence| fence.lock().expect("context dispatch fence"));
        let queued = match (radio, &admission) {
            (Some(radio), Some(fence)) if radio.binding() == expected => {
                match radio.with_dispatch_context(fence, try_send) {
                    kiki_api::world_model::RadioAccess::Current(result) => Some(result),
                    _ => None,
                }
            }
            (Some(_), _) => None,
            (None, _) => {
                let permitted = expected.is_none_or(|expected| {
                    admission
                        .as_ref()
                        .is_some_and(|current| current.permits(expected))
                });
                permitted.then(try_send)
            }
        };
        drop(admission);
        let Some(queued) = queued else {
            response.executed = false;
            response.outcome = Some(ToolOutcome::Blocked);
            response.blocked_reason = Some("context_changed".into());
            return;
        };
        match queued {
            Ok(()) => {
                response.outcome = Some(ToolOutcome::Queued);
            }
            Err(error) => {
                let reason = match error {
                    TrySendError::Full(_) => "COMMAND_QUEUE_FULL",
                    TrySendError::Closed(_) => "COMMAND_QUEUE_CLOSED",
                };
                response.executed = false;
                response.outcome = Some(ToolOutcome::Blocked);
                response.blocked_reason = Some(reason.to_string());
                warn!("Command admission rejected: {}", reason);
            }
        }
    }

    fn execute_checklist_action(
        &mut self,
        request: &ToolRequest,
        validation_ctx: &ToolValidationContext,
    ) -> ToolResponse {
        let version = &request.version;
        let timestamp = request.timestamp.as_deref();
        let trace_id = request.trace_id.as_deref();
        let checklist_id = normalize_checklist_intent(&request.intent);
        if !kiki_core::contracts::CHECKLIST_INTENTS.contains(&checklist_id.as_str()) {
            return self.checklist_response(
                false,
                "INTENT_UNKNOWN",
                Some(vec!["Use a known checklist ID.".to_string()]),
                version,
                timestamp,
                trace_id,
            );
        }

        let Some(payload) = request.payload.as_ref() else {
            return self.checklist_response(
                false,
                "WRONG_INPUT",
                Some(vec![
                    "Include one action: start, advance, or abort.".to_string()
                ]),
                version,
                timestamp,
                trace_id,
            );
        };
        let Some(action) = parse_checklist_action(payload) else {
            return self.checklist_response(
                false,
                "WRONG_INPUT",
                Some(vec![
                    "Use exactly one action: start, advance, or abort.".to_string()
                ]),
                version,
                timestamp,
                trace_id,
            );
        };

        let starts_checklist = matches!(action, ChecklistAction::Start);
        let pre_action_status = self.checklist_engine.status();
        // Recheck at the local mutation, where checklist execution differs
        // from queued DCS writes whose sender checks the fence at delivery.
        let fence = self.context_fence.clone();
        let admission = fence
            .as_ref()
            .map(|fence| fence.lock().expect("context dispatch fence"));
        if request.expected_context.as_ref().is_some_and(|expected| {
            admission
                .as_ref()
                .is_none_or(|current| !current.permits(expected))
        }) {
            return self.checklist_response(
                false,
                "context_changed",
                None,
                version,
                timestamp,
                trace_id,
            );
        }
        let result = match action {
            ChecklistAction::Start => self.checklist_engine.start(&checklist_id),
            ChecklistAction::Advance => self
                .checklist_engine
                .advance(&checklist_id, self.checklist_evidence()),
            ChecklistAction::Abort => self.checklist_engine.abort(&checklist_id),
        };
        if starts_checklist && result.executed {
            self.checklist_owner = admission
                .as_ref()
                .and_then(|current| current.player_available.then(|| current.binding.clone()));
        }
        drop(admission);
        if result.executed {
            self.note_checklist_change();
            self.checklist_episode.reconcile(
                validation_ctx.current_phase,
                ChecklistPhaseObservation::AcceptedAction {
                    pre_action_status,
                    starts_new_run: starts_checklist,
                },
            );
        }

        self.live_feedback
            .explicit_checklist(&self.checklist_engine, &result, trace_id);
        self.checklist_response(
            result.executed,
            checklist_blocked_reason(result.reason),
            self.checklist_suggestions(result.reason),
            version,
            timestamp,
            trace_id,
        )
    }

    pub(crate) fn checklist_readout(
        &self,
        binding: &kiki_core::mission_context::Binding,
    ) -> serde_json::Value {
        let state = self.checklist_engine.state().filter(|_| {
            self.checklist_owner
                .as_ref()
                .is_some_and(|owner| owner.player_matches(binding))
        });
        let status = match state.map(|s| &s.status) {
            Some(EngineChecklistStatus::Active) => "active",
            Some(EngineChecklistStatus::Completed) => "completed",
            Some(EngineChecklistStatus::Aborted) => "aborted",
            _ => "inactive",
        };
        let active = state.filter(|s| s.status == EngineChecklistStatus::Active);
        serde_json::json!({
            "status": status,
            "session_id": state.map(|s| s.session_id.to_string()),
            "checklist_id": state.map(|s| &s.definition.id),
            "current_step": active.and_then(|s| s.definition.steps.get(s.current_index)),
            "step_index": active.map(|s| s.current_index),
        })
    }

    fn checklist_evidence(&self) -> ChecklistEvidence {
        if !self.dcs_connected() {
            return ChecklistEvidence::default();
        }

        let mut gear = [None; 3];
        for (slot, control_id) in gear.iter_mut().zip(LANDING_GEAR_LAMP_IDS) {
            *slot = match self.ingest.observed_control_value(control_id) {
                Some(ControlValue::Bool(value)) => Some(value),
                _ => None,
            };
        }
        ChecklistEvidence::with_landing_gear(gear[0], gear[1], gear[2])
    }

    fn checklist_suggestions(&self, reason: ChecklistOperationReason) -> Option<Vec<String>> {
        let mut suggestions = checklist_failure_suggestions(reason).unwrap_or_default();
        if let Some(state) = self.checklist_state_suggestion() {
            suggestions.insert(0, state);
        }
        (!suggestions.is_empty()).then_some(suggestions)
    }

    fn checklist_state_suggestion(&self) -> Option<String> {
        let status = match self.checklist_engine.status()? {
            EngineChecklistStatus::Active => "active",
            EngineChecklistStatus::Completed => "completed",
            EngineChecklistStatus::Aborted => "aborted",
            EngineChecklistStatus::Inactive => return None,
        };
        Some(format!(
            "{} is {status}: {}.",
            self.checklist_engine.active_checklist_id()?,
            self.checklist_engine.current_step()?
        ))
    }

    fn checklist_response(
        &self,
        executed: bool,
        reason: &str,
        suggestions: Option<Vec<String>>,
        version: &str,
        timestamp: Option<&str>,
        trace_id: Option<&str>,
    ) -> ToolResponse {
        ToolResponse {
            outcome: None,
            version: version.to_string(),
            executed,
            blocked_reason: (!executed).then(|| reason.to_string()),
            suggestions,
            trace_id: trace_id.map(str::to_string),
            timestamp: timestamp.map(str::to_string),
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

/// Runtime entrypoint used by the standalone `kiki-cli` binary.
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
    let (shutdown_tx, shutdown_rx) = broadcast::channel(1);
    // Windows invokes its default termination handler if a repeat interrupt
    // finds no Tokio subscriber. Keep the receiver alive through cleanup.
    #[cfg(windows)]
    let mut interrupts = tokio::signal::windows::ctrl_c();
    #[cfg(windows)]
    let stop = async {
        let receiver = interrupts
            .as_mut()
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        receiver
            .recv()
            .await
            .ok_or_else(|| std::io::Error::other("Ctrl+C stream closed"))
    };
    #[cfg(not(windows))]
    let stop = tokio::signal::ctrl_c();

    // Keep custody until the last join, including when startup is cancelled.
    let mut owner = None;
    supervise_cli(shutdown_tx, stop, async |tasks| {
        owner = Some(crate::configuration::ConfigurationOwner::current()?);
        start_cli(network, shutdown_rx, tasks).await
    })
    .await
}

async fn start_cli(
    network: NetworkConfig,
    shutdown_rx: broadcast::Receiver<()>,
    tasks: &mut Vec<JoinHandle<()>>,
) -> Result<RequiredTasks, Box<dyn std::error::Error>> {
    info!("Starting Naval Aviation Core...");
    let settings = crate::settings::get_settings().ok();
    let dcs_bios_dir = kiki_dcs::resolve_dcs_bios_dir(
        settings
            .as_ref()
            .and_then(|s| s.dcs.saved_games_path.as_deref()),
        settings.as_ref().is_none_or(|s| s.dcs.auto_detect),
    );

    let (control, http) = crate::application::bind_core_listeners(&network).await?;
    let (handles, required) = CoreRuntime::start_core(
        CoreRuntimeConfig {
            vaicom_mode: true,
            session_dir: None,
            data_dir: None,
            dcs_bios_dir,
            dcs_install_dir: settings.and_then(|s| s.dcs.install_path).map(Into::into),
            network,
        },
        shutdown_rx,
        StartupListeners::Standalone { control, http },
        tasks,
    )
    .await;
    *tasks = handles.task_handles;
    Ok(required)
}

async fn supervise_cli(
    shutdown_tx: broadcast::Sender<()>,
    stop: impl std::future::Future<Output = std::io::Result<()>>,
    start: impl std::ops::AsyncFnOnce(
        &mut Vec<JoinHandle<()>>,
    ) -> Result<RequiredTasks, Box<dyn std::error::Error>>,
) -> Result<(), Box<dyn std::error::Error>> {
    use futures_util::{stream::FuturesUnordered, StreamExt};

    let mut handles = Vec::new();
    tokio::pin!(stop);
    // Poll first to install Ctrl+C before acquiring any resources.
    let startup = tokio::select! {
        biased;
        signal = &mut stop => signal.map(|_| None).map_err(|e| format!("Ctrl+C failed: {e}")),
        result = start(&mut handles) => result.map(Some).map_err(|e| e.to_string()),
    };
    let outcome = match startup {
        Ok(Some(required)) => wait_for_cli_stop(required, &mut handles, stop).await,
        Ok(None) => Ok(()),
        Err(error) => Err(error),
    };
    info!("Shutting down...");
    let _ = shutdown_tx.send(());

    let mut failures: Vec<_> = outcome.err().into_iter().collect();
    let mut pending: FuturesUnordered<_> = handles.into_iter().collect();
    let deadline = Duration::from_secs(5);
    if tokio::time::timeout(deadline, async {
        while let Some(result) = pending.next().await {
            if let Err(error) = result {
                failures.push(format!("Core task join failed: {error}"));
            }
        }
    })
    .await
    .is_err()
    {
        for task in pending.iter() {
            task.abort();
        }
        failures.push(format!("Core shutdown timed out after {deadline:?}"));
    }
    if !failures.is_empty() {
        return Err(failures.join("; ").into());
    }

    info!("Shutdown complete.");
    Ok(())
}

async fn wait_for_cli_stop(
    RequiredTasks {
        mut control,
        mut http,
    }: RequiredTasks,
    handles: &mut Vec<JoinHandle<()>>,
    stop: impl std::future::Future<Output = std::io::Result<()>>,
) -> Result<(), String> {
    tokio::pin!(stop);
    // A stop may have arrived during the final synchronous startup work.
    let mut ready = false;
    let (listener, result) = loop {
        tokio::select! {
            biased;
            result = &mut control => {
                handles.push(http);
                break ("Core control WebSocket", result);
            }
            result = &mut http => {
                handles.push(control);
                break ("HTTP", result);
            }
            signal = &mut stop => {
                handles.extend([control, http]);
                return signal.map_err(|e| format!("Ctrl+C failed: {e}"));
            }
            () = std::future::ready(()), if !ready => {
                info!("Ready. Press Ctrl+C to stop.");
                ready = true;
            }
        }
    };
    let reason = match result {
        Ok(()) => "returned unexpectedly",
        Err(error) if error.is_panic() => "panicked",
        Err(_) => "was cancelled",
    };
    Err(format!("{listener} listener {reason}"))
}

impl ApiRuntime for CoreRuntime {
    fn local_tool_catalog(&self, world: &WorldModel) -> serde_json::Value {
        crate::core_tools::local_catalog(self, world)
    }

    fn call_local_observed_read(
        &self,
        world: &kiki_api::world_model::WorldModel,
        name: &str,
        arguments: &serde_json::Value,
        binding: &serde_json::Value,
    ) -> Option<serde_json::Value> {
        crate::core_tools::local_observed_read(self, world, name, arguments, binding)
    }

    fn call_local_read(
        &self,
        world: &WorldModel,
        name: &str,
        arguments: &serde_json::Value,
        binding: &serde_json::Value,
    ) -> Option<serde_json::Value> {
        crate::core_tools::local_read(self, world, name, arguments, binding)
    }

    fn call_local_tool(
        &mut self,
        world: &WorldModel,
        name: &str,
        arguments: &serde_json::Value,
        binding: &serde_json::Value,
        trace_id: Option<&str>,
    ) -> Option<serde_json::Value> {
        crate::core_tools::local_call(self, world, name, arguments, binding, trace_id)
    }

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

// Scoped to the one awaited local PTT dispatch. Concurrent sessions and
// external ingress cannot inherit a different press's binding.
tokio::task_local! {
    pub(crate) static PTT_FLIGHT_BINDING: kiki_core::mission_context::Binding;
}
#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
tokio::task_local! {
    pub(crate) static PTT_COMMITTED_RADIO: kiki_api::world_model::CommittedRadioContext;
}

impl kiki_speech::dispatch::IntentExecutor for CoreRuntime {
    fn execute(
        &mut self,
        validation_ctx: &kiki_api::world_model::ToolValidationContext,
        request: kiki_core::contracts::ToolRequest,
        audience: Option<kiki_core::routing::CommAudience>,
    ) -> kiki_core::contracts::ToolResponse {
        let mut request = request;
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        if let Ok(binding) = PTT_COMMITTED_RADIO.try_with(|radio| radio.binding().cloned()) {
            request.expected_context = binding;
        }
        if audience == Some(kiki_core::routing::CommAudience::OwnFlight) {
            request.expected_context = PTT_FLIGHT_BINDING.try_with(Clone::clone).ok();
        }
        self.process_request_with_audience(validation_ctx, request, audience)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ux_events::CollectingEventSink;
    use kiki_api::world_model::WorldModel;
    use tokio::sync::{broadcast, mpsc};

    async fn wait_for_completion(task: tokio::task::AbortHandle) {
        tokio::time::timeout(Duration::from_secs(1), async {
            while !task.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn cli_stop_during_acquisition_joins_partial_tasks_once() {
        let (shutdown, mut worker) = broadcast::channel(2);
        let mut observed = shutdown.subscribe();
        let (request, mut signal) = mpsc::channel(2);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let mut joined = None;
        let run = supervise_cli(
            shutdown,
            async { signal.recv().await.unwrap() },
            async |tasks| {
                let task = tokio::spawn(async move {
                    worker.recv().await.unwrap();
                    drop(listener);
                });
                joined = Some(task.abort_handle());
                tasks.push(task);
                std::future::pending().await
            },
        );
        let mut run = Box::pin(run);
        assert!(futures_util::poll!(&mut run).is_pending());
        request.try_send(Ok(())).unwrap();
        request.try_send(Ok(())).unwrap();
        tokio::time::timeout(Duration::from_secs(1), run)
            .await
            .unwrap()
            .unwrap();
        observed.try_recv().unwrap();
        assert!(observed.try_recv().is_err());
        assert!(joined.unwrap().is_finished());
        tokio::net::TcpListener::bind(address).await.unwrap();
    }

    #[tokio::test]
    async fn cli_signal_registration_failure_skips_acquisition() {
        let (shutdown, mut observed) = broadcast::channel(1);
        let error = supervise_cli(
            shutdown,
            std::future::ready(Err(std::io::Error::other("registration"))),
            async |_| panic!("startup after signal error"),
        )
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), "Ctrl+C failed: registration");
        observed.try_recv().unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn cli_clean_signal_cannot_mask_a_failed_or_stuck_join() {
        for timeout in [false, true] {
            let (shutdown, mut control_stop) = broadcast::channel(1);
            let mut http_stop = shutdown.subscribe();
            let (request, signal) = tokio::sync::oneshot::channel();
            let result = supervise_cli(shutdown, async { signal.await.unwrap() }, async |tasks| {
                tasks.push(tokio::spawn(async move {
                    if timeout {
                        std::future::pending::<()>().await;
                    }
                    panic!("injected task failure");
                }));
                // The stop becomes observable during the final startup poll.
                request.send(Ok(())).unwrap();
                Ok(RequiredTasks {
                    control: tokio::spawn(async move { control_stop.recv().await.unwrap() }),
                    http: tokio::spawn(async move { http_stop.recv().await.unwrap() }),
                })
            })
            .await
            .unwrap_err()
            .to_string();
            if timeout {
                assert_eq!(result, "Core shutdown timed out after 5s");
            } else {
                assert!(result.starts_with("Core task join failed:"), "{result}");
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn cli_shutdown_preserves_signal_and_join_errors_through_timeout() {
        let (shutdown, mut observed) = broadcast::channel(2);
        let mut peer = shutdown.subscribe();
        let (request, signal) = tokio::sync::oneshot::channel();
        let stuck = tokio::spawn(std::future::pending());
        let aborted = stuck.abort_handle();
        let run = supervise_cli(shutdown, async { signal.await.unwrap() }, async |tasks| {
            tasks.push(stuck);
            Ok(RequiredTasks {
                control: tokio::spawn(async move {
                    peer.recv().await.unwrap();
                    panic!("injected task failure");
                }),
                http: tokio::spawn(std::future::pending()),
            })
        });
        tokio::pin!(run);
        assert!(futures_util::poll!(&mut run).is_pending());
        let start = tokio::time::Instant::now();
        request
            .send(Err(std::io::Error::other("signal lost")))
            .unwrap();
        let error = run.await.unwrap_err().to_string();
        assert_eq!(start.elapsed(), Duration::from_secs(5));
        assert!(
            error.starts_with("Ctrl+C failed: signal lost; Core task join failed:"),
            "{error}"
        );
        assert!(error.contains("timed out after 5s"), "{error}");
        observed.try_recv().unwrap();
        assert!(observed.try_recv().is_err());
        tokio::task::yield_now().await;
        assert!(aborted.is_finished());
    }

    #[tokio::test]
    async fn cli_required_listener_loss_at_and_after_ready() {
        for listener in ["HTTP", "Core control WebSocket"] {
            for panic in [false, true] {
                for already_finished in [false, true] {
                    let (shutdown, mut peer) = broadcast::channel(1);
                    let mut requested = shutdown.subscribe();
                    let (inject, trigger) = tokio::sync::oneshot::channel();
                    let failed = tokio::spawn(async move {
                        trigger.await.unwrap();
                        assert!(!panic, "injected listener panic");
                    });
                    let task = failed.abort_handle();
                    let sibling = tokio::spawn(async move { peer.recv().await.unwrap() });
                    let drained = sibling.abort_handle();
                    let (control, http) = if listener == "HTTP" {
                        (sibling, failed)
                    } else {
                        (failed, sibling)
                    };
                    let run = supervise_cli(shutdown, std::future::pending(), async |_| {
                        Ok(RequiredTasks { control, http })
                    });
                    tokio::pin!(run);
                    if !already_finished {
                        assert!(futures_util::poll!(&mut run).is_pending());
                    }
                    inject.send(()).unwrap();
                    if already_finished {
                        // Simulate a task finishing between spawn and the first select.
                        wait_for_completion(task).await;
                    }
                    let error = tokio::time::timeout(Duration::from_secs(1), run)
                        .await
                        .expect("CLI waited for operator input")
                        .unwrap_err();
                    let reason = if panic {
                        "panicked"
                    } else {
                        "returned unexpectedly"
                    };
                    assert_eq!(error.to_string(), format!("{listener} listener {reason}"));
                    requested.try_recv().expect("shutdown was not requested");
                    assert!(drained.is_finished());
                }
            }
        }
    }

    #[tokio::test]
    async fn cli_audio_loss_keeps_core_available_until_intentional_stop() {
        let (shutdown, mut control_stop) = broadcast::channel(1);
        let mut http_stop = shutdown.subscribe();
        let control = tokio::spawn(async move { control_stop.recv().await.unwrap() });
        let http = tokio::spawn(async move { http_stop.recv().await.unwrap() });
        let audio = tokio::spawn(async {});
        let audio_task = audio.abort_handle();
        let tasks = [control.abort_handle(), http.abort_handle()];
        let (stop, signal) = tokio::sync::oneshot::channel();
        let run = supervise_cli(
            shutdown,
            async {
                signal.await.unwrap();
                Ok(())
            },
            async |tasks| {
                tasks.push(audio);
                Ok(RequiredTasks { control, http })
            },
        );
        tokio::pin!(run);
        assert!(futures_util::poll!(&mut run).is_pending());
        wait_for_completion(audio_task).await;
        assert!(futures_util::poll!(&mut run).is_pending());
        assert!(tasks.iter().all(|task| !task.is_finished()));
        stop.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(1), run)
            .await
            .unwrap()
            .unwrap();
        assert!(tasks.iter().all(|task| task.is_finished()));
    }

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

    fn checklist_gear_controls() -> HashMap<String, kiki_dcs::dcs_bios::ControlDef> {
        LANDING_GEAR_LAMP_IDS
            .into_iter()
            .enumerate()
            .map(|(index, id)| {
                (
                    id.to_string(),
                    kiki_dcs::dcs_bios::ControlDef {
                        identifier: id.to_string(),
                        category: "test".to_string(),
                        description: "gear lamp".to_string(),
                        outputs: vec![kiki_dcs::dcs_bios::OutputDef::Integer {
                            address: 0x1200 + (index as u16 * 2),
                            mask: 1,
                            shift_by: 0,
                            max_value: 1,
                        }],
                    },
                )
            })
            .collect()
    }

    fn checklist_gear_controls_with_non_boolean_lamp(
    ) -> HashMap<String, kiki_dcs::dcs_bios::ControlDef> {
        let mut controls = checklist_gear_controls();
        controls.get_mut(LANDING_GEAR_LAMP_IDS[0]).unwrap().outputs =
            vec![kiki_dcs::dcs_bios::OutputDef::Integer {
                address: 0x1200,
                mask: 0b11,
                shift_by: 0,
                max_value: 2,
            }];
        controls
    }

    fn telemetry_packet(address: u16, value: u16) -> Vec<u8> {
        let mut packet = vec![0x55, 0x55, 0x55, 0x55];
        packet.extend(address.to_le_bytes());
        packet.extend(2_u16.to_le_bytes());
        packet.extend(value.to_le_bytes());
        packet
    }

    fn checklist_request(action: &str) -> ToolRequest {
        ToolRequest {
            expected_context: None,
            version: "1".to_string(),
            intent: "CHK.LANDING".to_string(),
            payload: Some(serde_json::json!({ "action": action })),
            context_id: "ctx-checklist".to_string(),
            trace_id: Some(format!("checklist-{action}")),
            timestamp: None,
        }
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
            expected_context: None,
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
            expected_context: None,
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

    #[test]
    fn checklist_mutation_rechecks_context_after_request_admission() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, mut overlay_rx) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot-a"));
        let expected = world.context.lifecycle.binding();
        runtime.context_fence = Some(world.context.dispatch_fence.clone());
        let validation = world.validation_context();
        assert!(world
            .context
            .dispatch_fence
            .lock()
            .unwrap()
            .permits(&expected));
        world.context.active("mission", Some("pilot-b"));

        let request = ToolRequest {
            expected_context: Some(expected),
            version: kiki_core::contracts::CONTRACT_VERSION.into(),
            intent: "CHK.LANDING".into(),
            payload: Some(serde_json::json!({"action": "start"})),
            context_id: "rio-context-v1".into(),
            trace_id: None,
            timestamp: None,
        };
        let response = runtime.execute_checklist_action(&request, &validation);
        assert!(!response.executed);
        assert_eq!(response.blocked_reason.as_deref(), Some("context_changed"));
        assert_eq!(runtime.checklist_engine.status(), None);
        assert!(overlay_rx.try_recv().is_err());
    }

    #[test]
    fn checklist_start_is_executed_by_runtime_and_emits_current_step() {
        use kiki_core::contracts::ToolRequest;

        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, mut overlay_rx) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let plays = crate::live_feedback::record(&mut runtime, true);
        let mut validation_ctx = WorldModel::default().validation_context();
        validation_ctx.current_phase = FlightPhase::Approach;
        let response = runtime.process_tool_request(
            &validation_ctx,
            ToolRequest {
                expected_context: None,
                version: "1".to_string(),
                intent: "CHK.LANDING".to_string(),
                payload: Some(serde_json::json!({ "action": "start" })),
                context_id: "ctx-checklist".to_string(),
                trace_id: Some("checklist-start".to_string()),
                timestamp: None,
            },
        );

        assert!(response.executed);
        assert_eq!(response.blocked_reason, None);
        assert!(matches!(
            overlay_rx.try_recv(),
            Ok(OverlayPayload::Checklist {
                status: kiki_core::contracts::ChecklistStatus::Active,
                current_step,
                trace_id: Some(trace_id),
                ..
            }) if current_step == "Fuel state — CHECK" && trace_id == "checklist-start"
        ));
        assert!(overlay_rx.try_recv().is_err());
        assert_eq!(*plays.lock(), [crate::audio::SfxId::EarconConfirmed]);
    }

    #[test]
    fn malformed_checklist_action_is_rejected_without_execution_feedback() {
        use kiki_core::contracts::ToolRequest;

        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, mut overlay_rx) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let validation_ctx = WorldModel::default().validation_context();
        for payload in [
            serde_json::json!({ "action": "start", "extra": true }),
            serde_json::json!(["start"]),
            serde_json::json!({ "action": { "start": null } }),
        ] {
            let response = runtime.process_tool_request(
                &validation_ctx,
                ToolRequest {
                    expected_context: None,
                    version: "1".to_string(),
                    intent: "CHK.LANDING".to_string(),
                    payload: Some(payload),
                    context_id: "ctx-checklist".to_string(),
                    trace_id: None,
                    timestamp: None,
                },
            );

            assert!(!response.executed);
            assert_eq!(response.blocked_reason.as_deref(), Some("WRONG_INPUT"));
        }
        assert_eq!(runtime.checklist_engine.status(), None);
        assert!(overlay_rx.try_recv().is_err());
    }

    #[test]
    fn unknown_or_missing_checklist_action_does_not_acknowledge_execution() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, mut overlay_rx) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let validation_ctx = WorldModel::default().validation_context();

        let unknown = runtime.process_tool_request(
            &validation_ctx,
            ToolRequest {
                expected_context: None,
                intent: "CHK.UNKNOWN".to_string(),
                ..checklist_request("start")
            },
        );
        assert!(!unknown.executed);
        assert_eq!(unknown.blocked_reason.as_deref(), Some("INTENT_UNKNOWN"));

        let missing = runtime.process_tool_request(
            &validation_ctx,
            ToolRequest {
                expected_context: None,
                payload: None,
                ..checklist_request("start")
            },
        );
        assert!(!missing.executed);
        assert_eq!(missing.blocked_reason.as_deref(), Some("WRONG_INPUT"));
        assert!(overlay_rx.try_recv().is_err());
    }

    #[test]
    fn qualified_flap_phase_reaches_existing_landing_checklist_trigger() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, mut overlay_rx) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let plays = crate::live_feedback::record(&mut runtime, true);
        let mut world = WorldModel::default();
        world.update_from_lua(&kiki_core::context_v2::LuaSnapshot {
            ias_kts: Some(180.0),
            altitude_ft: Some(5000.0),
            ..Default::default()
        });
        let gauges = serde_json::from_value(serde_json::json!({
            "source": {"profile_fingerprint":"fixture", "expected_aircraft":"F-14B",
                "expected_dcs_version":"fixture", "expected_sources":{}, "observed_fingerprints":{},
                "exporter_matches":true, "aircraft_matches":true},
            "unavailable_reason":null, "outputs":[{
                "identifier":"PLT_FLAPS_IND", "component_id":"flaps", "output_index":0,
                "output_spec":{}, "role":"indication", "role_status":"verified",
                "raw":65535, "export_fraction":1.0, "draw_argument":1.0, "argument_number":null,
                "reading":null, "units":null, "categorical_state":"DN_indication",
                "status":"source-derived-categorical", "reason":"fixture"
            }]
        }))
        .unwrap();
        let bios = std::collections::HashMap::from([
            (
                "PLT_GUN_RATE_HIGH".into(),
                kiki_core::context_v2::ControlValue::Bool(true),
            ),
            (
                "PLT_GEAR_LEVER".into(),
                kiki_core::context_v2::ControlValue::Bool(false),
            ),
        ]);
        world.update_from_reconstructed_telemetry(&bios, gauges);
        let current = world.snapshot_for_publication();
        assert_eq!(current.derived.phase, FlightPhase::Approach);
        runtime.evaluate_rules(&current);
        assert_eq!(
            runtime.checklist_engine.status(),
            Some(EngineChecklistStatus::Active)
        );
        assert!(runtime.checklist_episode.admission_consumed);
        assert!(matches!(
            overlay_rx.try_recv(),
            Ok(OverlayPayload::Checklist { trace_id: None, .. })
        ));
        assert!(overlay_rx.try_recv().is_err());
        assert_eq!(*plays.lock(), [crate::audio::SfxId::EarconConfirmed]);
    }

    #[test]
    fn approach_episode_keeps_terminal_checklist_until_departure_rearms_it() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let approach = ContextSnapshotV2 {
            derived: kiki_core::context_v2::DerivedState {
                phase: FlightPhase::Approach,
                phase_confidence: 0.8,
                ..Default::default()
            },
            ..Default::default()
        };

        runtime.evaluate_rules(&approach);
        assert_eq!(
            runtime.checklist_engine.status(),
            Some(EngineChecklistStatus::Active)
        );
        assert!(runtime.checklist_episode.admission_consumed);

        let mut validation_ctx = WorldModel::default().validation_context();
        validation_ctx.current_phase = FlightPhase::Approach;
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("abort"))
                .executed
        );
        runtime.evaluate_rules(&approach);
        assert_eq!(
            runtime.checklist_engine.status(),
            Some(EngineChecklistStatus::Aborted)
        );

        let departure = ContextSnapshotV2 {
            derived: kiki_core::context_v2::DerivedState {
                phase: FlightPhase::Enroute,
                ..Default::default()
            },
            ..Default::default()
        };
        runtime.evaluate_rules(&departure);
        assert_eq!(runtime.checklist_engine.status(), None);
        assert!(!runtime.checklist_episode.admission_consumed);

        // A departure preserves an active checklist. If that departed episode
        // terminates, the next eligible Approach clears it before admission.
        runtime.rules = kiki_core::rules::RuleEngine::new();
        runtime.evaluate_rules(&approach);
        assert_eq!(
            runtime.checklist_engine.status(),
            Some(EngineChecklistStatus::Active)
        );
        runtime.evaluate_rules(&departure);
        assert_eq!(
            runtime.checklist_engine.status(),
            Some(EngineChecklistStatus::Active)
        );
        assert!(runtime.checklist_episode.departure_observed);
        validation_ctx.current_phase = FlightPhase::Enroute;
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("abort"))
                .executed
        );
        runtime.rules = kiki_core::rules::RuleEngine::new();
        runtime.evaluate_rules(&approach);
        assert_eq!(
            runtime.checklist_engine.status(),
            Some(EngineChecklistStatus::Active)
        );
        assert!(!runtime.checklist_episode.departure_observed);
    }

    #[test]
    fn approach_owned_or_explicit_episode_clears_departure_marker() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let mut validation_ctx = WorldModel::default().validation_context();
        validation_ctx.current_phase = FlightPhase::Enroute;
        let approach = ContextSnapshotV2 {
            derived: kiki_core::context_v2::DerivedState {
                phase: FlightPhase::Approach,
                phase_confidence: 0.8,
                ..Default::default()
            },
            ..Default::default()
        };
        let departure = ContextSnapshotV2 {
            derived: kiki_core::context_v2::DerivedState {
                phase: FlightPhase::Enroute,
                ..Default::default()
            },
            ..Default::default()
        };

        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("start"))
                .executed
        );
        runtime.evaluate_rules(&departure);
        assert!(runtime.checklist_episode.departure_observed);
        validation_ctx.current_phase = FlightPhase::Approach;
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("abort"))
                .executed
        );
        assert!(!runtime.checklist_episode.departure_observed);
        runtime.evaluate_rules(&approach);
        assert_eq!(
            runtime.checklist_engine.status(),
            Some(EngineChecklistStatus::Aborted)
        );

        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("start"))
                .executed
        );
        assert!(!runtime.checklist_episode.departure_observed);
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("abort"))
                .executed
        );
        runtime.evaluate_rules(&approach);
        assert_eq!(
            runtime.checklist_engine.status(),
            Some(EngineChecklistStatus::Aborted)
        );
    }

    #[test]
    fn approach_terminal_completion_stays_consumed_before_and_after_reentry_evaluation() {
        for evaluate_reentry_before_completion in [false, true] {
            let (command_tx, _command_rx) = mpsc::channel(1);
            let (overlay_tx, _overlay_rx) = broadcast::channel(4);
            let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
            let mut validation_ctx = WorldModel::default().validation_context();
            validation_ctx.current_phase = FlightPhase::Enroute;
            let departure = ContextSnapshotV2 {
                derived: kiki_core::context_v2::DerivedState {
                    phase: FlightPhase::Enroute,
                    ..Default::default()
                },
                ..Default::default()
            };
            let approach = ContextSnapshotV2 {
                derived: kiki_core::context_v2::DerivedState {
                    phase: FlightPhase::Approach,
                    phase_confidence: 0.8,
                    ..Default::default()
                },
                ..Default::default()
            };

            assert!(
                runtime
                    .process_tool_request(&validation_ctx, checklist_request("start"))
                    .executed
            );
            runtime.evaluate_rules(&departure);
            assert!(runtime.checklist_episode.departure_observed);
            validation_ctx.current_phase = FlightPhase::Approach;
            if evaluate_reentry_before_completion {
                runtime.evaluate_rules(&approach);
            }

            for _ in 0..8 {
                assert!(
                    runtime
                        .process_tool_request(&validation_ctx, checklist_request("advance"))
                        .executed
                );
            }
            assert_eq!(
                runtime.checklist_engine.status(),
                Some(EngineChecklistStatus::Completed)
            );
            assert!(runtime.checklist_episode.admission_consumed);
            assert!(!runtime.checklist_episode.departure_observed);

            // Force an otherwise eligible suggestion after the terminal state.
            runtime.rules = kiki_core::rules::RuleEngine::new();
            runtime.evaluate_rules(&approach);
            assert_eq!(
                runtime.checklist_engine.status(),
                Some(EngineChecklistStatus::Completed)
            );
            assert_eq!(
                runtime.checklist_engine.current_step(),
                Some("Final call — PREP")
            );
        }
    }

    #[test]
    fn rejected_checklist_requests_do_not_reconcile_phase_observations() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let mut validation_ctx = WorldModel::default().validation_context();
        validation_ctx.current_phase = FlightPhase::Enroute;
        let departure = ContextSnapshotV2 {
            derived: kiki_core::context_v2::DerivedState {
                phase: FlightPhase::Enroute,
                ..Default::default()
            },
            ..Default::default()
        };

        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("start"))
                .executed
        );
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("advance"))
                .executed
        );
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("advance"))
                .executed
        );
        runtime.evaluate_rules(&departure);
        runtime.ingest = IngestCoordinator::new(checklist_gear_controls());
        for (address, value) in [(0x1200, 1), (0x1202, 0), (0x1204, 1)] {
            runtime.process_telemetry(&telemetry_packet(address, value));
        }
        let before = (
            runtime.checklist_engine.status(),
            runtime.checklist_engine.current_step().map(str::to_string),
            runtime.checklist_episode.admission_consumed,
            runtime.checklist_episode.departure_observed,
        );

        let mismatch = runtime.process_tool_request(&validation_ctx, checklist_request("advance"));
        assert!(!mismatch.executed);
        assert_eq!(mismatch.blocked_reason.as_deref(), Some("WRONG_INPUT"));
        assert_eq!(
            (
                runtime.checklist_engine.status(),
                runtime.checklist_engine.current_step().map(str::to_string),
                runtime.checklist_episode.admission_consumed,
                runtime.checklist_episode.departure_observed,
            ),
            before
        );

        validation_ctx.current_phase = FlightPhase::Approach;

        for request in [
            ToolRequest {
                expected_context: None,
                payload: Some(serde_json::json!(["abort"])),
                ..checklist_request("abort")
            },
            ToolRequest {
                expected_context: None,
                intent: "CHK.UNKNOWN".to_string(),
                ..checklist_request("abort")
            },
            checklist_request("start"),
            ToolRequest {
                expected_context: None,
                intent: "CHK.STARTUP".to_string(),
                ..checklist_request("advance")
            },
        ] {
            assert!(
                !runtime
                    .process_tool_request(&validation_ctx, request)
                    .executed
            );
            assert_eq!(
                (
                    runtime.checklist_engine.status(),
                    runtime.checklist_engine.current_step().map(str::to_string),
                    runtime.checklist_episode.admission_consumed,
                    runtime.checklist_episode.departure_observed,
                ),
                before
            );
        }

        validation_ctx.current_phase = FlightPhase::Enroute;
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("abort"))
                .executed
        );
        let terminal = (
            runtime.checklist_engine.status(),
            runtime.checklist_engine.current_step().map(str::to_string),
            runtime.checklist_episode.admission_consumed,
            runtime.checklist_episode.departure_observed,
        );
        validation_ctx.current_phase = FlightPhase::Approach;
        for action in ["advance", "abort"] {
            assert!(
                !runtime
                    .process_tool_request(&validation_ctx, checklist_request(action))
                    .executed
            );
            assert_eq!(
                (
                    runtime.checklist_engine.status(),
                    runtime.checklist_engine.current_step().map(str::to_string),
                    runtime.checklist_episode.admission_consumed,
                    runtime.checklist_episode.departure_observed,
                ),
                terminal
            );
        }
    }

    #[test]
    fn outside_approach_completion_rearms_only_after_later_approach() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let mut validation_ctx = WorldModel::default().validation_context();
        validation_ctx.current_phase = FlightPhase::Enroute;
        for action in [
            "start", "advance", "advance", "advance", "advance", "advance", "advance", "advance",
            "advance",
        ] {
            assert!(
                runtime
                    .process_tool_request(&validation_ctx, checklist_request(action))
                    .executed
            );
        }
        assert_eq!(
            runtime.checklist_engine.status(),
            Some(EngineChecklistStatus::Completed)
        );
        assert!(runtime.checklist_episode.departure_observed);

        let approach = ContextSnapshotV2 {
            derived: kiki_core::context_v2::DerivedState {
                phase: FlightPhase::Approach,
                phase_confidence: 0.8,
                ..Default::default()
            },
            ..Default::default()
        };
        runtime.rules = kiki_core::rules::RuleEngine::new();
        runtime.evaluate_rules(&approach);
        assert_eq!(
            runtime.checklist_engine.status(),
            Some(EngineChecklistStatus::Active)
        );
        assert!(runtime.checklist_episode.admission_consumed);
        assert!(!runtime.checklist_episode.departure_observed);
    }

    #[test]
    fn observed_landing_gear_advances_once_and_mismatch_holds_with_warning() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel(16);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        runtime.ingest = IngestCoordinator::new(checklist_gear_controls());
        let validation_ctx = WorldModel::default().validation_context();

        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("start"))
                .executed
        );
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("advance"))
                .executed
        );
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("advance"))
                .executed
        );
        for (address, value) in [(0x1200, 1), (0x1202, 1), (0x1204, 1)] {
            runtime.process_telemetry(&telemetry_packet(address, value));
        }

        let advanced = runtime.process_tool_request(&validation_ctx, checklist_request("advance"));
        assert!(advanced.executed);
        assert_eq!(
            runtime.checklist_engine.current_step(),
            Some("Flaps — FULL")
        );

        // Return to the gear step with explicit fallback, then prove a complete
        // current false indication is held rather than acknowledged as advanced.
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, mut mismatch_overlay_rx) = broadcast::channel(16);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        runtime.ingest = IngestCoordinator::new(checklist_gear_controls());
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("start"))
                .executed
        );
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("advance"))
                .executed
        );
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("advance"))
                .executed
        );
        for (address, value) in [(0x1200, 1), (0x1202, 0), (0x1204, 1)] {
            runtime.process_telemetry(&telemetry_packet(address, value));
        }
        let held = runtime.process_tool_request(&validation_ctx, checklist_request("advance"));
        assert!(!held.executed);
        assert_eq!(held.blocked_reason.as_deref(), Some("WRONG_INPUT"));
        assert_eq!(runtime.checklist_engine.current_step(), Some("Gear — DOWN"));
        assert!((0..8).any(|_| {
            matches!(
                mismatch_overlay_rx.try_recv(),
                Ok(OverlayPayload::Subtitle {
                    severity: Some(OverlaySeverity::Warning),
                    ..
                })
            )
        }));
    }

    #[test]
    fn observed_landing_gear_auto_advances_once_and_emits_the_next_card() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, mut overlay_rx) = broadcast::channel(16);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        runtime.ingest = IngestCoordinator::new(checklist_gear_controls());
        let validation_ctx = WorldModel::default().validation_context();
        let approach = ContextSnapshotV2 {
            derived: kiki_core::context_v2::DerivedState {
                phase: FlightPhase::Approach,
                phase_confidence: 0.8,
                ..Default::default()
            },
            ..Default::default()
        };

        for action in ["start", "advance", "advance"] {
            assert!(
                runtime
                    .process_tool_request(&validation_ctx, checklist_request(action))
                    .executed
            );
        }
        for (address, value) in [(0x1200, 1), (0x1202, 1), (0x1204, 1)] {
            runtime.process_telemetry(&telemetry_packet(address, value));
        }
        while overlay_rx.try_recv().is_ok() {}

        runtime.evaluate_rules(&approach);
        assert_eq!(
            runtime.checklist_engine.current_step(),
            Some("Flaps — FULL")
        );
        assert!(matches!(
            overlay_rx.try_recv(),
            Ok(OverlayPayload::Checklist {
                current_step,
                next_step: Some(next_step),
                ..
            }) if current_step == "Flaps — FULL" && next_step == "DLC — ARM / AS REQUIRED"
        ));

        runtime.evaluate_rules(&approach);
        assert_eq!(
            runtime.checklist_engine.current_step(),
            Some("Flaps — FULL")
        );
        assert!(overlay_rx.try_recv().is_err());
    }

    #[test]
    fn missing_gear_receipt_never_auto_advances_and_allows_explicit_fallback() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        runtime.ingest = IngestCoordinator::new(checklist_gear_controls());
        let validation_ctx = WorldModel::default().validation_context();
        let approach = ContextSnapshotV2 {
            derived: kiki_core::context_v2::DerivedState {
                phase: FlightPhase::Approach,
                phase_confidence: 0.8,
                ..Default::default()
            },
            ..Default::default()
        };

        for action in ["start", "advance", "advance"] {
            assert!(
                runtime
                    .process_tool_request(&validation_ctx, checklist_request(action))
                    .executed
            );
        }
        for (address, value) in [(0x1200, 1), (0x1202, 1)] {
            runtime.process_telemetry(&telemetry_packet(address, value));
        }
        runtime.evaluate_rules(&approach);
        assert_eq!(runtime.checklist_engine.current_step(), Some("Gear — DOWN"));
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("advance"))
                .executed
        );
    }

    #[test]
    fn stale_or_disconnected_gear_evidence_never_auto_advances_and_allows_explicit_fallback() {
        for stale in [false, true] {
            let (command_tx, _command_rx) = mpsc::channel(1);
            let (overlay_tx, _overlay_rx) = broadcast::channel(4);
            let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
            runtime.ingest = IngestCoordinator::new(checklist_gear_controls());
            let validation_ctx = WorldModel::default().validation_context();
            let approach = ContextSnapshotV2 {
                derived: kiki_core::context_v2::DerivedState {
                    phase: FlightPhase::Approach,
                    phase_confidence: 0.8,
                    ..Default::default()
                },
                ..Default::default()
            };

            for action in ["start", "advance", "advance"] {
                assert!(
                    runtime
                        .process_tool_request(&validation_ctx, checklist_request(action))
                        .executed
                );
            }
            if stale {
                for (address, value) in [(0x1200, 1), (0x1202, 1), (0x1204, 1)] {
                    runtime.process_telemetry(&telemetry_packet(address, value));
                }
                runtime.last_telemetry_at =
                    Some(Instant::now() - Duration::from_secs(DCS_STALE_TIMEOUT_SECS + 1));
            }
            runtime.evaluate_rules(&approach);
            assert_eq!(runtime.checklist_engine.current_step(), Some("Gear — DOWN"));
            assert!(
                runtime
                    .process_tool_request(&validation_ctx, checklist_request("advance"))
                    .executed
            );
        }
    }

    #[test]
    fn expired_gear_receipts_require_fresh_complete_frames_after_reconnect() {
        for evaluate_during_gap in [false, true] {
            let (command_tx, _command_rx) = mpsc::channel(1);
            let (overlay_tx, _overlay_rx) = broadcast::channel(4);
            let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
            runtime.ingest = IngestCoordinator::new(checklist_gear_controls());
            let validation_ctx = WorldModel::default().validation_context();
            let approach = ContextSnapshotV2 {
                derived: kiki_core::context_v2::DerivedState {
                    phase: FlightPhase::Approach,
                    phase_confidence: 0.8,
                    ..Default::default()
                },
                ..Default::default()
            };

            for action in ["start", "advance", "advance"] {
                assert!(
                    runtime
                        .process_tool_request(&validation_ctx, checklist_request(action))
                        .executed
                );
            }
            for (address, value) in [(0x1200, 1), (0x1202, 1), (0x1204, 1)] {
                runtime.process_telemetry(&telemetry_packet(address, value));
            }

            runtime.last_telemetry_at =
                Some(Instant::now() - Duration::from_secs(DCS_STALE_TIMEOUT_SECS + 1));
            if evaluate_during_gap {
                runtime.evaluate_rules(&approach);
                assert_eq!(runtime.checklist_engine.current_step(), Some("Gear — DOWN"));
            }

            runtime.process_telemetry(&telemetry_packet(0x1300, 1));
            runtime.evaluate_rules(&approach);
            assert_eq!(runtime.checklist_engine.current_step(), Some("Gear — DOWN"));

            for (address, value) in [(0x1200, 1), (0x1202, 1), (0x1204, 1)] {
                runtime.process_telemetry(&telemetry_packet(address, value));
            }
            runtime.evaluate_rules(&approach);
            assert_eq!(
                runtime.checklist_engine.current_step(),
                Some("Flaps — FULL")
            );
        }
    }

    #[test]
    fn non_boolean_gear_evidence_never_auto_advances_and_allows_explicit_fallback() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        runtime.ingest = IngestCoordinator::new(checklist_gear_controls_with_non_boolean_lamp());
        let validation_ctx = WorldModel::default().validation_context();
        let approach = ContextSnapshotV2 {
            derived: kiki_core::context_v2::DerivedState {
                phase: FlightPhase::Approach,
                phase_confidence: 0.8,
                ..Default::default()
            },
            ..Default::default()
        };

        for action in ["start", "advance", "advance"] {
            assert!(
                runtime
                    .process_tool_request(&validation_ctx, checklist_request(action))
                    .executed
            );
        }
        for (address, value) in [(0x1200, 1), (0x1202, 1), (0x1204, 1)] {
            runtime.process_telemetry(&telemetry_packet(address, value));
        }
        runtime.evaluate_rules(&approach);
        assert_eq!(runtime.checklist_engine.current_step(), Some("Gear — DOWN"));
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("advance"))
                .executed
        );
    }

    #[test]
    fn telemetry_mismatch_warns_once_until_evidence_becomes_unavailable() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, mut overlay_rx) = broadcast::channel(16);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let plays = crate::live_feedback::record(&mut runtime, true);
        runtime.ingest = IngestCoordinator::new(checklist_gear_controls());
        let validation_ctx = WorldModel::default().validation_context();
        let approach = ContextSnapshotV2 {
            derived: kiki_core::context_v2::DerivedState {
                phase: FlightPhase::Approach,
                phase_confidence: 0.8,
                ..Default::default()
            },
            ..Default::default()
        };

        for action in ["start", "advance", "advance"] {
            assert!(
                runtime
                    .process_tool_request(&validation_ctx, checklist_request(action))
                    .executed
            );
        }
        for (address, value) in [(0x1200, 1), (0x1202, 0), (0x1204, 1)] {
            runtime.process_telemetry(&telemetry_packet(address, value));
        }
        while overlay_rx.try_recv().is_ok() {}

        runtime.evaluate_rules(&approach);
        assert!(matches!(
            overlay_rx.try_recv(),
            Ok(OverlayPayload::Subtitle {
                severity: Some(OverlaySeverity::Warning),
                ..
            })
        ));

        runtime.evaluate_rules(&approach);
        assert!(overlay_rx.try_recv().is_err());

        runtime.ingest = IngestCoordinator::new(checklist_gear_controls());
        runtime.evaluate_rules(&approach);
        assert!(overlay_rx.try_recv().is_err());

        for (address, value) in [(0x1200, 1), (0x1202, 0), (0x1204, 1)] {
            runtime.process_telemetry(&telemetry_packet(address, value));
        }
        runtime.evaluate_rules(&approach);
        assert!(matches!(
            overlay_rx.try_recv(),
            Ok(OverlayPayload::Subtitle {
                severity: Some(OverlaySeverity::Warning),
                ..
            })
        ));

        assert_eq!(*plays.lock(), [crate::audio::SfxId::EarconConfirmed; 3]);
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("abort"))
                .executed
        );
        for action in ["start", "advance", "advance"] {
            assert!(
                runtime
                    .process_tool_request(&validation_ctx, checklist_request(action))
                    .executed
            );
        }
        while overlay_rx.try_recv().is_ok() {}
        runtime.evaluate_rules(&approach);
        assert!(matches!(
            overlay_rx.try_recv(),
            Ok(OverlayPayload::Subtitle {
                severity: Some(OverlaySeverity::Warning),
                ..
            })
        ));
    }
}

#[cfg(any(
    test,
    all(any(windows, target_os = "macos"), feature = "audio-hardware")
))]
pub(crate) mod rio_v3_attachment;
