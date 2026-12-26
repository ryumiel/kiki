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
mod startup;
mod tool_dispatch;
mod udp_task;
mod vaicom_task;
#[cfg(test)]
pub(crate) use vaicom_task::{
    qualified_panel, run_vaicom_manager, worker_comm_snapshot, VaicomManagerContext,
};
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
use kiki_api::{ApiRuntime, StreamBroadcaster};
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
use kiki_dcs::dcs_lua::DcsCommand;
use kiki_dcs::ingest::IngestCoordinator;
use kiki_dcs::vaicom::VaicomClient;
use std::collections::HashMap;

use self::checklist::ChecklistEpisode;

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
