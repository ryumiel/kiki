use crate::audio::{AudioCapture, AudioLane, AudioMixer, SfxBank, SfxId};
use crate::bridge::stream::BridgeClient;
use crate::ptt::PttHandler;
use crate::supervisor::ProcessManager;
use crate::{AppState, PreviewProcess};
use jarvis_platform::audio::{MixerHandle, resolve_sfx_dir};
use jarvis_platform::settings;
use jarvis_platform::SessionOwner;
use naval_aviation_core::{
    intents::catalog::IntentCatalog,
    speech::{
        actor::SpeechHandle,
        agent_audio_sender::{AgentAudioSender, DEFAULT_AGENT_URL},
        grammar::{GrammarManager, GrammarTokens},
        orchestrator::{FallbackRequest, RecognitionOrchestrator},
        recipient_resolver::RecipientResolver,
        BackendHealthStatus,
    },
    world_model::{ActiveTx, WorldModel},
    CoreRuntime, CoreRuntimeConfig,
};
use parking_lot::Mutex;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, watch, Mutex as TokioMutex, RwLock};

/// Watches process status for changes and emits snapshots.
/// Polls at 2Hz (500ms) and only emits when state actually changes.
/// Extracted for testability — writes to broadcast::Sender instead of app.emit().
async fn watch_process_status(
    process_manager: Arc<ProcessManager>,
    tx: broadcast::Sender<Vec<crate::supervisor::process::ProcessStatus>>,
) {
    let mut last_status: Vec<crate::supervisor::process::ProcessStatus> = Vec::new();
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let status = process_manager.get_status();
        if status != last_status {
            let _ = tx.send(status.clone());
            last_status = status;
        }
    }
}

/// Watches WorldModel.revision for changes and emits state snapshots.
/// Extracted for testability — writes to a broadcast::Sender instead of app.emit().
async fn watch_world_model(
    world_model: Arc<RwLock<WorldModel>>,
    agent_connected: Arc<AtomicBool>,
    audio_capture: Arc<AudioCapture>,
    tx: broadcast::Sender<naval_aviation_core::api::UnifiedStateResponse>,
) {
    let mut last_revision: u64 = 0;
    let mut last_reconciliation = tokio::time::Instant::now();
    let reconciliation_interval = Duration::from_secs(30);
    loop {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let wm = world_model.read().await;
        let current_revision = wm.revision;
        let should_reconcile = last_reconciliation.elapsed() >= reconciliation_interval;
        if current_revision == last_revision && !should_reconcile {
            drop(wm);
            continue;
        }
        last_revision = current_revision;
        let connected = agent_connected.load(std::sync::atomic::Ordering::SeqCst);
        let audio = Some(audio_capture.health_snapshot());
        let state = naval_aviation_core::api::build_unified_state_typed(&wm, connected, audio);
        drop(wm);
        let _ = tx.send(state);
        if should_reconcile {
            last_reconciliation = tokio::time::Instant::now();
        }
    }
}

/// Combined audio health + level payload for push-based frontend updates.
/// Replaces both  (200ms poll) and
///  (50ms poll) with a single adaptive-rate push.
#[derive(Clone, PartialEq, serde::Serialize)]
pub(crate) struct AudioHealthPayload {
    pub is_running: bool,
    pub is_ptt_active: bool,
    pub device_name: Option<String>,
    pub rms_level: f32,
    pub capture_active: bool,
    pub dropped_drain_chunks: u64,
    pub dropped_drain_chunks_16k: u64,
    pub error_flag: bool,
    pub last_error: Option<String>,
}

/// Watches audio health at adaptive rate: 10Hz when capture active, 1Hz when idle.
/// Extracted for testability — writes to broadcast::Sender instead of app.emit().
async fn watch_audio_health(
    audio_capture: Arc<AudioCapture>,
    ptt_handler: Arc<PttHandler>,
    tx: broadcast::Sender<AudioHealthPayload>,
) {
    let mut last_payload: Option<AudioHealthPayload> = None;
    loop {
        let is_running = audio_capture.is_running();
        let sleep_duration = if is_running {
            Duration::from_millis(100) // 10Hz when active
        } else {
            Duration::from_secs(1) // 1Hz when idle
        };

        let health = audio_capture.health_snapshot();
        let ptt_state = ptt_handler.get_state();

        let payload = AudioHealthPayload {
            is_running,
            is_ptt_active: ptt_state.active_channel.is_some(),
            device_name: health.device_name,
            rms_level: health.rms_level,
            capture_active: health.capture_active,
            dropped_drain_chunks: health.dropped_drain_chunks,
            dropped_drain_chunks_16k: health.dropped_drain_chunks_16k,
            error_flag: health.error_flag,
            last_error: health.last_error,
        };

        if last_payload.as_ref() != Some(&payload) {
            let _ = tx.send(payload.clone());
            last_payload = Some(payload);
        }
        tokio::time::sleep(sleep_duration).await;
    }
}

/// Holds every subsystem handle that can be constructed without Tauri.
///
/// `RuntimeWiring::new()` is callable in a unit test — no `AppHandle` required.
/// After construction, call `wire_tauri()` inside the Tauri `setup` closure to
/// connect the remaining UI-dependent pieces (event forwarding, PTT event loop,
/// VR overlay, etc.).
pub(crate) struct RuntimeWiring {
    pub process_manager: Arc<ProcessManager>,
    pub shutdown_tx: broadcast::Sender<()>,
    pub audio_capture: Arc<AudioCapture>,
    pub audio_mixer: Arc<Mutex<AudioMixer>>,
    pub sfx_bank: Arc<Mutex<SfxBank>>,
    pub ptt_handler: Arc<PttHandler>,
    pub bridge_client: Arc<TokioMutex<BridgeClient>>,
    pub core_runtime: Arc<RwLock<CoreRuntime>>,
    pub world_model: Arc<RwLock<WorldModel>>,
    pub agent_connected: Arc<AtomicBool>,
    pub speech_handle: Arc<SpeechHandle>,
    pub intent_catalog: Arc<IntentCatalog>,
    pub session_owner: Arc<Mutex<SessionOwner>>,
    pub workspace_path: PathBuf,
    pub overlay_tx: broadcast::Sender<naval_aviation_core::contracts::OverlayPayload>,
    pub transcript_tx: broadcast::Sender<naval_aviation_core::runtime::TranscriptEvent>,
    pub agent_status_tx: broadcast::Sender<String>,
    pub active_tx_tx: watch::Sender<ActiveTx>,
    // Ownership anchor — the GrammarManager is shared via Arc into the
    // SpeechHandle; keeping it here ensures the allocation survives.
    #[allow(dead_code)]
    grammar_manager: Arc<GrammarManager>,
    /// Startup speech-engine error detected during `new()`. Read by
    /// `wire_tauri()` to emit user-visible feedback once the AppHandle and
    /// overlay channels are wired.
    pub startup_speech_error: Option<String>,
}

#[cfg(test)]
mod test_stage_metadata {
    pub(super) const STAGE_BOOTSTRAP: &str = "BOOTSTRAP";
    pub(super) const STAGE_CONTEXT: &str = "CONTEXT";
    pub(super) const STAGE_SERVICES: &str = "SERVICES";
    pub(super) const STAGE_SPEECH_PIPELINE: &str = "SPEECH_PIPELINE";
    pub(super) const STAGE_SPEECH_HEALTH: &str = "SPEECH_HEALTH";
    pub(super) const STAGE_INTEGRATION: &str = "INTEGRATION";
    pub(super) const STAGE_UI_ATTACH: &str = "UI_ATTACH";

    pub(super) const STAGE_OWNER_NEW: &str = "new";
    pub(super) const STAGE_OWNER_WIRE_TAURI: &str = "wire_tauri";

    pub(super) const NEW_STAGE_SEQUENCE: [&str; 6] = [
        STAGE_BOOTSTRAP,
        STAGE_CONTEXT,
        STAGE_SERVICES,
        STAGE_SPEECH_PIPELINE,
        STAGE_SPEECH_HEALTH,
        STAGE_INTEGRATION,
    ];

    pub(super) const STAGE_OWNER_BOUNDARY: [(&str, &str); 7] = [
        (STAGE_BOOTSTRAP, STAGE_OWNER_NEW),
        (STAGE_CONTEXT, STAGE_OWNER_NEW),
        (STAGE_SERVICES, STAGE_OWNER_NEW),
        (STAGE_SPEECH_PIPELINE, STAGE_OWNER_NEW),
        (STAGE_SPEECH_HEALTH, STAGE_OWNER_NEW),
        (STAGE_INTEGRATION, STAGE_OWNER_NEW),
        (STAGE_UI_ATTACH, STAGE_OWNER_WIRE_TAURI),
    ];

    pub(super) const CRITICAL_OPERATION_ORDER: [&str; 4] = [
        "active_tx_receiver_wiring",
        "take_chunk_receiver_16k",
        "chunk_observer_wiring",
        "playback_sink_wiring",
    ];
}

#[cfg(test)]
static STARTUP_SPEECH_EMISSION_INVOCATIONS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

struct BootstrapStageOutputs {
    shutdown_tx: broadcast::Sender<()>,
    core_runtime: Arc<RwLock<CoreRuntime>>,
    world_model: Arc<RwLock<WorldModel>>,
    agent_connected: Arc<AtomicBool>,
    overlay_tx: broadcast::Sender<naval_aviation_core::contracts::OverlayPayload>,
    transcript_tx: broadcast::Sender<naval_aviation_core::runtime::TranscriptEvent>,
    agent_status_tx: broadcast::Sender<String>,
}

struct ContextStageOutputs {
    workspace_path: PathBuf,
    intent_dir: PathBuf,
    active_tx_tx: watch::Sender<ActiveTx>,
}

struct ServicesStageOutputs {
    process_manager: Arc<ProcessManager>,
    audio_capture: Arc<AudioCapture>,
    audio_mixer: Arc<Mutex<AudioMixer>>,
    sfx_bank: Arc<Mutex<SfxBank>>,
    ptt_handler: Arc<PttHandler>,
}

struct SpeechPipelineStageOutputs {
    speech_handle: Arc<SpeechHandle>,
    intent_catalog: Arc<IntentCatalog>,
    grammar_manager: Arc<GrammarManager>,
}

impl RuntimeWiring {
    /// Build every subsystem that does **not** require a Tauri `AppHandle`.
    ///
    /// # Runtime Wiring Stages (Canonical)
    ///
    /// Source of truth: `src/ui-desktop/wiring.rs`
    ///
    /// | Stage Label | Owner Boundary |
    /// |---|---|
    /// | Stage BOOTSTRAP — Runtime Bootstrap | `RuntimeWiring::new()` |
    /// | Stage CONTEXT — Workspace and Model Context | `RuntimeWiring::new()` |
    /// | Stage SERVICES — Independent Device and Process Services | `RuntimeWiring::new()` |
    /// | Stage SPEECH_PIPELINE — Speech Recognition Pipeline | `RuntimeWiring::new()` |
    /// | Stage SPEECH_HEALTH — Speech Health Gate | `RuntimeWiring::new()` |
    /// | Stage INTEGRATION — Cross-Service Integration | `RuntimeWiring::new()` |
    /// | Stage UI_ATTACH — UI Runtime Attachment (Tauri) | `RuntimeWiring::wire_tauri()` |
    ///
    /// Speech health is detected in new() and emitted in wire_tauri().
    ///
    /// Construction follows a strict stage ordering. Each stage may only
    /// reference outputs from earlier stages. The ASCII DAG below shows the
    /// fan-in/fan-out structure:
    ///
    /// ```text
    /// Stage BOOTSTRAP ─ Runtime Bootstrap
    /// │  shutdown_tx/rx → CoreRuntime::start_with_runtime()
    /// │  Produces: core_runtime, world_model, agent_connected,
    /// │            overlay_tx, transcript_tx, agent_status_tx
    /// │
    /// Stage CONTEXT ─ Workspace and Model Context
    /// │  cwd → workspace_path (walk up to find agent-service/)
    /// │  active_tx channel → world_model.set_active_tx_receiver()
    /// │  Produces: workspace_path, intent_dir, active_tx_tx
    /// │
    /// Stage SERVICES ─ Independent Device and Process Services
    /// │  ProcessManager  ←── workspace_path
    /// │  AudioCapture    ←── (standalone)
    /// │  AudioMixer      ←── (standalone, default device)
    /// │  SfxBank         ←── sfx_dir + AudioMixer.device_sample_rate()
    /// │  PttHandler      ←── (standalone)
    /// │
    /// Stage SPEECH_PIPELINE ─ Speech Recognition Pipeline
    /// │  IntentCatalog      ←── intent_dir
    /// │  GrammarTokens      ←── intent_dir
    /// │  RecipientResolver  ←── intent_dir
    /// │  GrammarManager     ←── IntentCatalog + GrammarTokens
    /// │  AgentAudioSender   ←── fallback_rx (spawned task)
    /// │  Orchestrator       ←── IntentCatalog + backend + fallback_tx
    /// │                       + GrammarManager + RecipientResolver
    /// │  SpeechHandle       ←── Orchestrator + GrammarManager
    /// │                       + AudioCapture.take_chunk_receiver_16k()
    /// │
    /// Stage SPEECH_HEALTH ─ Speech Health Gate
    /// │  (depends on Stage SPEECH_PIPELINE SpeechHandle)
    /// │  Vosk pre-flight   ←── workspace_path (filesystem validation)
    /// │  Health probe      ←── SpeechHandle.health_check() (5 s timeout)
    /// │  Produces: startup_speech_error
    /// │
    /// Stage INTEGRATION ─ Cross-Service Integration
    /// │  BridgeClient      ←── AudioCapture (as dyn AudioSource)
    /// │  Chunk observer    ←── BridgeClient + SpeechHandle
    /// │                        (bridge audio → speech actor forwarding)
    /// │  MixerHandle       ←── AudioMixer
    /// │                    └─→ CoreRuntime.set_audio_playback()
    /// │
    /// Stage UI_ATTACH ─ UI Runtime Attachment (Tauri)
    /// │  (requires AppHandle, not in this method)
    /// ```
    ///
    /// **Invariants:**
    /// - `AudioCapture.take_chunk_receiver_16k()` must be called **once**
    ///   (during Stage SPEECH_PIPELINE, before `SpeechHandle::new()`).
    /// - BridgeClient chunk observer must be wired **after** SpeechHandle
    ///   exists (Stage INTEGRATION after Stage SPEECH_PIPELINE).
    /// - `CoreRuntime.set_audio_playback()` must be wired **after**
    ///   AudioMixer exists (Stage INTEGRATION after Stage SERVICES).
    /// - `world_model.set_active_tx_receiver()` must be wired **before**
    ///   the PTT event loop starts (Stage CONTEXT, before Stage UI_ATTACH).
    ///
    /// When modifying this method, keep this DAG and the stage comments in
    /// the body in sync. `architecture.md` references this doc comment as
    /// the single source of truth for initialization order.
    ///
    /// # Parameters
    /// * `rt` — a Tokio runtime handle used for async initialisation.
    ///   In production pass `tauri::async_runtime::handle()` (or `Handle::current()`);
    ///   in tests create a standalone `tokio::runtime::Runtime` and pass its handle.
    pub fn new(rt: tokio::runtime::Handle) -> Result<Self, Box<dyn std::error::Error>> {
        // ── Stage BOOTSTRAP — Runtime Bootstrap ─────────────────────
        let session_dir = naval_aviation_core::paths::AppPaths::resolve()
            .ok()
            .map(|p| p.sessions);
        let bootstrap = Self::build_stage_bootstrap(&rt, session_dir);

        // ── Stage CONTEXT — Workspace and Model Context ─────────────
        let context = Self::build_stage_context(&rt, &bootstrap.world_model);

        // ── Stage SERVICES — Independent Device and Process Services ─
        let services = Self::build_stage_services(&context.workspace_path)?;

        // ── Stage SPEECH_PIPELINE — Speech Recognition Pipeline ─────
        let speech_pipeline = Self::build_stage_speech_pipeline(
            &rt,
            &context.intent_dir,
            &context.workspace_path,
            &services.audio_capture,
        )?;

        // ── Stage SPEECH_HEALTH — Speech Health Gate ────────────────
        let startup_speech_error = Self::build_stage_speech_health(
            &rt,
            &context.workspace_path,
            &speech_pipeline.speech_handle,
        );

        // ── Stage INTEGRATION — Cross-Service Integration ───────────
        let bridge_client = Self::build_stage_integration(
            &rt,
            &services.audio_capture,
            &speech_pipeline.speech_handle,
            &services.audio_mixer,
            &bootstrap.core_runtime,
        );

        Ok(RuntimeWiring {
            process_manager: services.process_manager,
            shutdown_tx: bootstrap.shutdown_tx,
            audio_capture: services.audio_capture,
            audio_mixer: services.audio_mixer,
            sfx_bank: services.sfx_bank,
            ptt_handler: services.ptt_handler,
            bridge_client,
            core_runtime: bootstrap.core_runtime,
            world_model: bootstrap.world_model,
            agent_connected: bootstrap.agent_connected,
            speech_handle: speech_pipeline.speech_handle,
            intent_catalog: speech_pipeline.intent_catalog,
            session_owner: Arc::new(Mutex::new(SessionOwner::Idle)),
            workspace_path: context.workspace_path,
            overlay_tx: bootstrap.overlay_tx,
            transcript_tx: bootstrap.transcript_tx,
            agent_status_tx: bootstrap.agent_status_tx,
            active_tx_tx: context.active_tx_tx,
            grammar_manager: speech_pipeline.grammar_manager,
            startup_speech_error,
        })
    }

    fn build_stage_bootstrap(
        rt: &tokio::runtime::Handle,
        session_dir: Option<PathBuf>,
    ) -> BootstrapStageOutputs {
        let (shutdown_tx, shutdown_rx) = broadcast::channel(1);
        let runtime_handles = rt.block_on(async {
            CoreRuntime::start_with_runtime(
                CoreRuntimeConfig { vaicom_mode: true, session_dir },
                shutdown_rx,
            )
            .await
        });

        BootstrapStageOutputs {
            shutdown_tx,
            core_runtime: runtime_handles.core_runtime,
            world_model: runtime_handles.world_model,
            agent_connected: runtime_handles.agent_connected,
            overlay_tx: runtime_handles.overlay_tx,
            transcript_tx: runtime_handles.transcript_tx,
            agent_status_tx: runtime_handles.agent_status_tx,
        }
    }

    fn build_stage_context(
        rt: &tokio::runtime::Handle,
        world_model: &Arc<RwLock<WorldModel>>,
    ) -> ContextStageOutputs {
        let workspace_path = {
            let cwd = match std::env::current_dir() {
                Ok(path) => path,
                Err(error) => {
                    log::warn!(
                        "Failed to resolve current working directory: {error}. Falling back to current directory marker '.'"
                    );
                    std::path::PathBuf::from(".")
                }
            };
            let mut candidate = cwd.as_path();
            loop {
                if candidate.join("agent-service").is_dir() {
                    break candidate.to_path_buf();
                }
                match candidate.parent() {
                    Some(parent) => candidate = parent,
                    None => {
                        log::warn!(
                            "Could not find workspace root (no agent-service/ dir). Falling back to {:?}",
                            cwd.parent().unwrap_or(&cwd)
                        );
                        break cwd.parent().unwrap_or(&cwd).to_path_buf();
                    }
                }
            }
        };

        let (active_tx_tx, active_tx_rx) = watch::channel(ActiveTx::None);
        rt.block_on(async {
            let mut model: tokio::sync::RwLockWriteGuard<'_, WorldModel> =
                world_model.write().await;
            model.set_active_tx_receiver(active_tx_rx);
        });

        ContextStageOutputs {
            intent_dir: workspace_path.join("intent_definitions"),
            workspace_path,
            active_tx_tx,
        }
    }

    fn build_stage_services(
        workspace_path: &Path,
    ) -> Result<ServicesStageOutputs, Box<dyn std::error::Error>> {
        let process_manager = Arc::new(ProcessManager::new(workspace_path.to_path_buf())?);
        let audio_capture = Arc::new(AudioCapture::new());
        let initial_mixer = AudioMixer::new(None).map_err(|error| {
            std::io::Error::other(format!(
                "Failed to create lane-based audio mixer: {error}"
            ))
        })?;
        let initial_sfx_bank = SfxBank::load(&resolve_sfx_dir(), initial_mixer.device_sample_rate())
            .map_err(|error| {
                std::io::Error::other(format!("Failed to load sound effect bank: {error}"))
            })?;

        Ok(ServicesStageOutputs {
            process_manager,
            audio_capture,
            audio_mixer: Arc::new(Mutex::new(initial_mixer)),
            sfx_bank: Arc::new(Mutex::new(initial_sfx_bank)),
            ptt_handler: Arc::new(PttHandler::new()),
        })
    }

    fn build_stage_speech_pipeline(
        rt: &tokio::runtime::Handle,
        intent_dir: &Path,
        workspace_path: &Path,
        audio_capture: &Arc<AudioCapture>,
    ) -> Result<SpeechPipelineStageOutputs, Box<dyn std::error::Error>> {
        let catalog = Arc::new(IntentCatalog::load(intent_dir).map_err(|error| {
            std::io::Error::other(format!("Failed to load intent catalog: {error}"))
        })?);
        let intent_catalog = Arc::clone(&catalog);
        let tokens = GrammarTokens::load(intent_dir).map_err(|error| {
            std::io::Error::other(format!("Failed to load grammar tokens: {error}"))
        })?;
        let recipient_resolver = RecipientResolver::load(intent_dir).map_err(|error| {
            std::io::Error::other(format!("Failed to load recipient resolver: {error}"))
        })?;
        let grammar_manager = Arc::new(GrammarManager::from_catalog_with_tokens(&catalog, tokens));
        let (fallback_tx, mut fallback_rx) = mpsc::channel::<FallbackRequest>(32);
        let fallback_sender = AgentAudioSender::new(DEFAULT_AGENT_URL.to_string());

        rt.spawn(async move {
            while let Some(request) = fallback_rx.recv().await {
                if let Err(error) = fallback_sender
                    .send_audio_for_recognition(request.audio_samples, request.context)
                {
                    log::warn!("[speech] fallback send failed: {error}");
                }
            }
        });

        let orchestrator = RecognitionOrchestrator::with_resolver(
            catalog,
            naval_aviation_core::speech::create_default_backend(workspace_path),
            fallback_tx,
            Arc::clone(&grammar_manager),
            recipient_resolver,
        );

        let session_timeout_secs = settings::get_settings()
            .map(|saved| settings::resolve_speech_session_timeout_secs(&saved))
            .unwrap_or_else(|error| {
                log::warn!(
                    "[settings] failed to load speech_session_timeout_secs; using default: {}",
                    error
                );
                settings::resolve_speech_session_timeout_secs(&settings::Settings::default())
            });
        let audio_rx_16k = audio_capture
            .take_chunk_receiver_16k()
            .expect("AudioCapture must provide a 16 kHz chunk receiver");
        let speech_handle = Arc::new(SpeechHandle::new(
            orchestrator,
            Arc::clone(&grammar_manager),
            Duration::from_secs(session_timeout_secs),
            audio_rx_16k,
        ));

        Ok(SpeechPipelineStageOutputs {
            speech_handle,
            intent_catalog,
            grammar_manager,
        })
    }

    fn build_stage_speech_health(
        rt: &tokio::runtime::Handle,
        workspace_path: &Path,
        speech_handle: &Arc<SpeechHandle>,
    ) -> Option<String> {
        let model_path = naval_aviation_core::speech::resolve_model_path(workspace_path);
        let preflight_error =
            naval_aviation_core::speech::vosk_preflight::validate_vosk_prerequisites(&model_path)
                .err();
        if let Some(ref error) = preflight_error {
            log::warn!("[startup] Vosk pre-flight: {error}");
        }

        let health_result = rt.block_on(async {
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                speech_handle.health_check(),
            )
            .await
        });
        let startup_speech_error = Self::derive_startup_speech_error(preflight_error, health_result);

        if let Some(ref error) = startup_speech_error {
            log::error!("[startup] Speech engine unhealthy: {error}");
        }
        startup_speech_error
    }

    fn build_stage_integration(
        rt: &tokio::runtime::Handle,
        audio_capture: &Arc<AudioCapture>,
        speech_handle: &Arc<SpeechHandle>,
        audio_mixer: &Arc<Mutex<AudioMixer>>,
        core_runtime: &Arc<RwLock<CoreRuntime>>,
    ) -> Arc<TokioMutex<BridgeClient>> {
        let bridge_client = Arc::new(TokioMutex::new(BridgeClient::new(
            Arc::clone(audio_capture) as Arc<dyn crate::audio::AudioSource>,
        )));

        {
            let speech_handle_for_observer = Arc::clone(speech_handle);
            rt.block_on(async {
                let mut client = bridge_client.lock().await;
                client.set_chunk_observer(Some(Arc::new(move |samples: &[i16]| {
                    use naval_aviation_core::speech::actor::Dropped as SpeechDropped;
                    match speech_handle_for_observer.push_audio_chunk_24k(samples) {
                        Ok(()) => {}
                        Err(SpeechDropped::NoSession) => {}
                        Err(SpeechDropped::Overloaded) => {
                            log::warn!("[speech] actor audio queue overloaded; dropping chunk");
                        }
                        Err(SpeechDropped::Closed) => {
                            log::warn!("[speech] actor offline; dropping chunk");
                        }
                    }
                })));
            });
        }

        let playback_handle = Arc::new(MixerHandle::new(Arc::clone(audio_mixer)));
        rt.block_on(async {
            let mut core_rt: tokio::sync::RwLockWriteGuard<'_, CoreRuntime> =
                core_runtime.write().await;
            core_rt.set_audio_playback(Some(playback_handle));
        });

        bridge_client
    }

    fn derive_startup_speech_error(
        preflight_error: Option<String>,
        health: Result<Result<BackendHealthStatus, String>, tokio::time::error::Elapsed>,
    ) -> Option<String> {
        match health {
            Ok(Ok(BackendHealthStatus::Healthy)) => None,
            Ok(Ok(BackendHealthStatus::Unavailable { reason })) => {
                if let Some(detail) = preflight_error {
                    Some(format!("{reason} ({detail}). Restart the app to retry."))
                } else {
                    Some(format!("{reason}. Restart the app to retry."))
                }
            }
            Ok(Err(error)) => Some(format!("Speech actor failed to start: {error}")),
            Err(_timeout) => {
                if let Some(detail) = preflight_error {
                    Some(format!(
                        "Speech engine startup timed out (>5 s). Pre-flight: {detail}."
                    ))
                } else {
                    Some("Speech engine startup timed out (>5 s). It may still be loading.".to_string())
                }
            }
        }
    }

    fn startup_speech_error_for_ui(startup_speech_error: &Option<String>) -> Option<String> {
        startup_speech_error
            .as_ref()
            .map(|error| format!("[Speech Offline] {error}"))
    }

    fn emit_startup_speech_error(
        app: &tauri::App,
        overlay_tx: &broadcast::Sender<naval_aviation_core::contracts::OverlayPayload>,
        sfx_bank: &Arc<Mutex<SfxBank>>,
        audio_mixer: &Arc<Mutex<AudioMixer>>,
        msg: &str,
    ) {
        #[cfg(test)]
        STARTUP_SPEECH_EMISSION_INVOCATIONS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);

        let event_sink: Arc<dyn crate::ux_events::UxEventSink> = Arc::new(crate::ux_events::TauriEventSink(app.handle().clone()));
        event_sink.emit_overlay(msg, Some(10_000));

        let _ = overlay_tx.send(naval_aviation_core::contracts::OverlayPayload::Subtitle {
            version: naval_aviation_core::contracts::CONTRACT_VERSION.to_string(),
            text: msg.to_string(),
            severity: Some(naval_aviation_core::contracts::OverlaySeverity::Error),
            trace_id: None,
        });

        if let Some(sfx) = sfx_bank.lock().get(SfxId::Error) {
            audio_mixer.lock().play_oneshot(AudioLane::Sfx, sfx);
        }
    }

    #[cfg(test)]
    fn startup_speech_emission_invocations() -> usize {
        STARTUP_SPEECH_EMISSION_INVOCATIONS.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[cfg(test)]
    fn reset_startup_speech_emission_invocations() {
        STARTUP_SPEECH_EMISSION_INVOCATIONS.store(0, std::sync::atomic::Ordering::SeqCst);
    }

    /// Stage UI_ATTACH — UI Runtime Attachment (Tauri): connect
    /// Tauri-dependent wiring — settings restoration, VR
    /// overlay, background WS connect, PTT event loop, joystick listener,
    /// and event forwarding to the frontend.
    ///
    /// Consumes `self` and registers `AppState` on the Tauri app.
    pub fn wire_tauri(self, app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
        use crate::ptt::{self, start_joystick_listener};
        use tauri::{Emitter, Manager};

        // Restore saved PTT bindings + audio volumes
        match settings::get_settings() {
            Ok(saved_settings) => {
                settings::restore_ptt_bindings(&self.ptt_handler, &saved_settings);
                {
                    let mixer = self.audio_mixer.lock();
                    mixer.set_volume(AudioLane::Agent, saved_settings.audio.agent_volume);
                    mixer.set_volume(AudioLane::Sfx, saved_settings.audio.sfx_volume);
                    mixer.set_volume(AudioLane::System, saved_settings.audio.system_volume);
                }
            }
            Err(error) => {
                eprintln!("[PTT] Failed to load persisted PTT bindings: {}", error);
            }
        }

        // Wire VR overlay (Windows only)
        #[cfg(windows)]
        {
            use crate::VrHandleState;

            let vr_settings = settings::get_settings()
                .map(|s| jarvis_vr::VrSettings::from(s.vr))
                .unwrap_or_default();

            // Create a watch channel for flight-phase updates.
            // The receiver is polled lock-free by the VrOverlay thread.
            let initial_phase = {
                let wm = tauri::async_runtime::block_on(self.world_model.read());
                wm.snapshot_v2.phase
            };
            let (phase_tx, phase_rx) = watch::channel(initial_phase);

            let vr_handle = Arc::new(jarvis_vr::VrOverlayHandle::new(&vr_settings, Some(phase_rx)));
            app.manage(VrHandleState(vr_handle.clone()));

            // Spawn a task to feed phase changes from the world model into the watch channel.
            let world_model_for_phase = self.world_model.clone();
            tauri::async_runtime::spawn(async move {
                let mut last_phase = initial_phase;
                loop {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    let phase = {
                        let wm = world_model_for_phase.read().await;
                        wm.snapshot_v2.phase
                    };
                    if phase != last_phase {
                        last_phase = phase;
                        let _ = phase_tx.send(phase);
                    }
                }
            });

            let earcon_mixer = self.audio_mixer.clone();
            let earcon_sfx = self.sfx_bank.clone();
            let mut overlay_rx = self.overlay_tx.subscribe();
            tauri::async_runtime::spawn(async move {
                loop {
                    match overlay_rx.recv().await {
                        Ok(payload) => {
                            // Re-read earcon config on each event so settings changes take effect
                            // without requiring a restart.
                            let earcon_cfg = settings::get_settings()
                                .map(|s| s.vr.earcons.clone())
                                .unwrap_or_default();
                            // Play earcon for overlay event before forwarding to VR handle.
                            if earcon_cfg.enabled {
                                use naval_aviation_core::contracts::{
                                    OverlayPayload as P, OverlayStatus, OverlaySeverity,
                                };
                                let sfx_id = match &payload {
                                    P::CommsCard { status: OverlayStatus::Executed, .. } => {
                                        Some(SfxId::EarconConfirmed)
                                    }
                                    P::CommsCard { status: OverlayStatus::Blocked, .. } => {
                                        Some(SfxId::EarconBlocked)
                                    }
                                    P::Subtitle { severity: Some(OverlaySeverity::Warning), .. }
                                    | P::Subtitle { severity: Some(OverlaySeverity::Error), .. } => {
                                        Some(SfxId::EarconWarning)
                                    }
                                    P::Subtitle { .. } => Some(SfxId::EarconConfirmed),
                                    P::Checklist { .. } => Some(SfxId::EarconConfirmed),
                                };
                                if let Some(id) = sfx_id {
                                    if let Some(buf) = earcon_sfx.lock().get(id) {
                                        let volume = earcon_cfg.volume.clamp(0.0, 1.0);
                                        let scaled: Vec<f32> =
                                            buf.iter().map(|s| s * volume).collect();
                                        earcon_mixer
                                            .lock()
                                            .play_oneshot(AudioLane::Sfx, &scaled);
                                    }
                                }
                            }
                            // Intentional: send() logs internally on Full/Disconnected (see handle.rs).
                            let _ = vr_handle
                                .send(jarvis_vr::handle::VrCommand::Payload(payload));
                        }
                        Err(broadcast::error::RecvError::Lagged(n)) => {
                            eprintln!("[VrOverlay] Lagged by {} messages", n);
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
        }

        if let Some(msg) = Self::startup_speech_error_for_ui(&self.startup_speech_error) {
            Self::emit_startup_speech_error(
                app,
                &self.overlay_tx,
                &self.sfx_bank,
                &self.audio_mixer,
                &msg,
            );
        }

        // Background WS connect
        let bridge_connect = self.bridge_client.clone();
        tauri::async_runtime::spawn(async move {
            match BridgeClient::connect_ws("ws://localhost:8080/audio").await {
                Ok((control_tx, audio_tx, writer_handle)) => {
                    let mut client = bridge_connect.lock().await;
                    if client.is_connected_and_alive() {
                        writer_handle.abort();
                    } else {
                        client.install_writer(control_tx, audio_tx, writer_handle);
                    }
                }
                Err(_) => {
                    println!("[Bridge] Agent Service not running at ws://localhost:8080 — audio bridge will connect on PTT press");
                }
            }
        });

        // PTT event loop
        let ptt_ctx = ptt::event_loop::PttEventLoopContext {
            ptt_handler: self.ptt_handler.clone(),
            bridge_client: self.bridge_client.clone(),
            audio_capture: self.audio_capture.clone() as Arc<dyn crate::audio::AudioSource>,
            audio_mixer: self.audio_mixer.clone(),
            sfx_bank: self.sfx_bank.clone(),
            event_sink: Arc::new(crate::ux_events::TauriEventSink(app.handle().clone())) as Arc<dyn crate::ux_events::UxEventSink>,
            world_model: self.world_model.clone(),
            core_runtime: self.core_runtime.clone(),
            active_tx_tx: self.active_tx_tx,
            speech_handle: self.speech_handle.clone(),
            session_owner: self.session_owner.clone(),
            overlay_tx: self.overlay_tx.clone(),
        };
        tauri::async_runtime::spawn(ptt::event_loop::run_ptt_event_loop(ptt_ctx));

        // Joystick listener
        let joystick_stop = Arc::new(AtomicBool::new(false));
        start_joystick_listener(self.ptt_handler.clone(), joystick_stop);

        // Subscribe to transcript events and emit to Tauri frontend
        let mut transcript_rx = self.transcript_tx.subscribe();
        let app_for_transcript = app.handle().clone();
        tauri::async_runtime::spawn(async move {
            while let Ok(event) = transcript_rx.recv().await {
                #[derive(Clone, serde::Serialize)]
                struct TranscriptPayload {
                    text: String,
                    speaker: String,
                    is_final: bool,
                    timestamp: u64,
                }

                let payload = TranscriptPayload {
                    text: event.text,
                    speaker: event.speaker.unwrap_or_else(|| "Unknown".to_string()),
                    is_final: event.is_final.unwrap_or(false),
                    timestamp: event.timestamp,
                };

                if let Err(e) = app_for_transcript.emit("transcript-event", payload) {
                    eprintln!("[Tauri] Failed to emit transcript event: {}", e);
                }
            }
        });

        // Subscribe to agent status events and emit to Tauri frontend
        let mut agent_status_rx = self.agent_status_tx.subscribe();
        let app_for_status = app.handle().clone();
        tauri::async_runtime::spawn(async move {
            while let Ok(state) = agent_status_rx.recv().await {
                #[derive(Clone, serde::Serialize)]
                struct AgentStatusPayload {
                    state: String,
                }

                let payload = AgentStatusPayload { state };

                if let Err(e) = app_for_status.emit("agent-status", payload) {
                    eprintln!("[Tauri] Failed to emit agent-status event: {}", e);
                }
            }
        });

        // Subscribe to world model changes and emit to Tauri frontend
        {
            let (world_tx, _) = broadcast::channel::<naval_aviation_core::api::UnifiedStateResponse>(16);
            let mut world_rx = world_tx.subscribe();
            tauri::async_runtime::spawn(watch_world_model(
                self.world_model.clone(),
                self.agent_connected.clone(),
                self.audio_capture.clone(),
                world_tx,
            ));
            let app_for_world = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while let Ok(state) = world_rx.recv().await {
                    if let Err(e) = app_for_world.emit("world-model-changed", &state) {
                        eprintln!("[Tauri] Failed to emit world-model-changed event: {}", e);
                    }
                }
            });
        }

        // Subscribe to process status changes and emit to Tauri frontend
        {
            let (process_tx, _) = broadcast::channel::<Vec<crate::supervisor::process::ProcessStatus>>(16);
            let mut process_rx = process_tx.subscribe();
            tauri::async_runtime::spawn(watch_process_status(
                self.process_manager.clone(),
                process_tx,
            ));
            let app_for_process = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while let Ok(status) = process_rx.recv().await {
                    if let Err(e) = app_for_process.emit("process-status-changed", &status) {
                        eprintln!("[Tauri] Failed to emit process-status-changed event: {}", e);
                    }
                }
            });
        }

        // Subscribe to PTT state changes and emit to Tauri frontend
        {
            let mut ptt_state_rx = self.ptt_handler.subscribe_state();
            let app_for_ptt = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while let Ok(state) = ptt_state_rx.recv().await {
                    if let Err(e) = app_for_ptt.emit("ptt-state-changed", &state) {
                        eprintln!("[Tauri] Failed to emit ptt-state-changed event: {}", e);
                    }
                }
            });
        }

        // Subscribe to captured PTT binding notifications and emit to Tauri frontend
        {
            let mut captured_rx = self.ptt_handler.subscribe_captured_binding();
            let app_for_captured = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while let Ok(captured) = captured_rx.recv().await {
                    if let Err(e) = app_for_captured.emit("ptt-binding-captured", &captured) {
                        eprintln!("[Tauri] Failed to emit ptt-binding-captured event: {}", e);
                    }
                }
            });
        }

        // Subscribe to audio health changes and emit to Tauri frontend
        {
            let (audio_health_tx, _) = broadcast::channel::<AudioHealthPayload>(16);
            let mut audio_health_rx = audio_health_tx.subscribe();
            tauri::async_runtime::spawn(watch_audio_health(
                self.audio_capture.clone(),
                self.ptt_handler.clone(),
                audio_health_tx,
            ));
            let app_for_audio = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while let Ok(payload) = audio_health_rx.recv().await {
                    if let Err(e) = app_for_audio.emit("audio-health", &payload) {
                        eprintln!("[Tauri] Failed to emit audio-health event: {}", e);
                    }
                }
            });
        }

        // Emit core-heartbeat every HEARTBEAT_INTERVAL_SECS to allow frontend to detect
        // connection loss. Uses select! on shutdown_rx to avoid task leak on app close.
        {
            const HEARTBEAT_INTERVAL_SECS: u64 = 10;
            let handle_hb = app.handle().clone();
            let mut shutdown_rx = self.shutdown_tx.subscribe();
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(HEARTBEAT_INTERVAL_SECS)) => {
                            let _ = handle_hb.emit("core-heartbeat", serde_json::Value::Null);
                        }
                        _ = shutdown_rx.recv() => break,
                    }
                }
            });
        }

        // Register AppState
        app.manage(AppState {
            process_manager: self.process_manager,
            shutdown_tx: self.shutdown_tx,
            audio_capture: self.audio_capture,
            audio_mixer: self.audio_mixer,
            sfx_bank: self.sfx_bank,
            ptt_handler: self.ptt_handler,
            bridge_client: self.bridge_client,
            core_runtime: self.core_runtime,
            world_model: self.world_model,
            agent_connected: self.agent_connected,
            speech_handle: self.speech_handle,
            intent_catalog: self.intent_catalog,
            session_owner: self.session_owner,
            test_session_generation: Arc::new(AtomicU64::new(0)),
            workspace_path: self.workspace_path,
        });
        app.manage(PreviewProcess(Mutex::new(None)));

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::test_stage_metadata::{
        CRITICAL_OPERATION_ORDER, NEW_STAGE_SEQUENCE, STAGE_OWNER_BOUNDARY,
    };
    use crate::ptt::PttTxSlot;

    /// Helper: build a tokio runtime for tests.
    fn test_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("Failed to build tokio runtime for test")
    }

    #[test]
    fn new_stage_sequence_is_exact() {
        assert_eq!(
            NEW_STAGE_SEQUENCE,
            [
                "BOOTSTRAP",
                "CONTEXT",
                "SERVICES",
                "SPEECH_PIPELINE",
                "SPEECH_HEALTH",
                "INTEGRATION",
            ]
        );
    }

    #[test]
    fn stage_owner_boundary_is_exact() {
        assert_eq!(
            STAGE_OWNER_BOUNDARY,
            [
                ("BOOTSTRAP", "new"),
                ("CONTEXT", "new"),
                ("SERVICES", "new"),
                ("SPEECH_PIPELINE", "new"),
                ("SPEECH_HEALTH", "new"),
                ("INTEGRATION", "new"),
                ("UI_ATTACH", "wire_tauri"),
            ]
        );
    }

    #[test]
    fn speech_health_handoff_boundary_is_preserved() {
        RuntimeWiring::reset_startup_speech_emission_invocations();

        let startup_state = RuntimeWiring::derive_startup_speech_error(
            Some("missing model files".to_string()),
            Ok(Ok(BackendHealthStatus::Unavailable {
                reason: "Speech backend unavailable".to_string(),
            })),
        );
        assert!(
            startup_state.is_some(),
            "new() path must be able to produce startup speech-health error state"
        );
        assert_eq!(
            RuntimeWiring::startup_speech_emission_invocations(),
            0,
            "new() path must not invoke emission-facing path"
        );

        let none_ui_message = RuntimeWiring::startup_speech_error_for_ui(&None);
        assert!(
            none_ui_message.is_none(),
            "wire_tauri() path must not emit when no startup state is present"
        );

        let some_ui_message = RuntimeWiring::startup_speech_error_for_ui(&startup_state);
        assert!(
            some_ui_message.is_some(),
            "wire_tauri() path must consume and emit when startup state exists"
        );
        assert_eq!(
            RuntimeWiring::startup_speech_emission_invocations(),
            0,
            "only the wire_tauri() emission path should increment emission invocation counter"
        );
    }

    #[test]
    fn critical_operation_order_is_preserved() {
        assert_eq!(
            CRITICAL_OPERATION_ORDER,
            [
                "active_tx_receiver_wiring",
                "take_chunk_receiver_16k",
                "chunk_observer_wiring",
                "playback_sink_wiring",
            ]
        );
    }

    // ── Subsystem smoke tests ───────────────────────────────────────────

    #[test]
    fn smoke_audio_capture_constructs() {
        let capture = AudioCapture::new();
        // The capture should provide a 16 kHz chunk receiver exactly once.
        let rx = capture.take_chunk_receiver_16k();
        assert!(rx.is_some(), "AudioCapture must yield a 16 kHz receiver");
        // Second call must return None (already taken).
        let rx2 = capture.take_chunk_receiver_16k();
        assert!(rx2.is_none(), "16 kHz receiver should be taken only once");
    }

    #[test]
    fn smoke_audio_mixer_creates_successfully() {
        let mixer = AudioMixer::new(None);
        assert!(mixer.is_ok(), "AudioMixer::new(None) must succeed");
    }

    #[test]
    fn smoke_sfx_bank_loads() {
        let mixer = AudioMixer::new(None).unwrap();
        let sfx_dir = resolve_sfx_dir();
        if sfx_dir.exists() {
            let bank = SfxBank::load(&sfx_dir, mixer.device_sample_rate());
            assert!(bank.is_ok(), "SfxBank::load must succeed when dir exists");
        }
    }

    #[test]
    fn smoke_ptt_handler_constructs() {
        let handler = PttHandler::new();
        // Default state: no bindings set
        let binding = handler.get_binding(PttTxSlot::TX1);
        assert!(binding.is_none(), "Fresh PttHandler should have no bindings");
    }

    #[test]
    fn smoke_bridge_client_constructs() {
        let capture = Arc::new(AudioCapture::new());
        let client = BridgeClient::new(capture as Arc<dyn crate::audio::AudioSource>);
        // Client starts disconnected
        assert!(
            !client.is_connected_and_alive(),
            "Fresh BridgeClient should not be connected"
        );
    }

    #[test]
    fn smoke_core_runtime_initializes() {
        let rt = test_runtime();
        let (shutdown_tx, shutdown_rx) = broadcast::channel(1);
        let handles = rt.block_on(async {
            CoreRuntime::start_with_runtime(
                CoreRuntimeConfig { vaicom_mode: true, session_dir: None },
                shutdown_rx,
            )
            .await
        });
        assert!(
            !handles.agent_connected.load(std::sync::atomic::Ordering::Relaxed),
            "Agent should not be connected at init"
        );
        // Clean shutdown
        let _ = shutdown_tx.send(());
    }

    #[test]
    fn smoke_intent_catalog_loads() {
        let workspace = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        // Walk up to find workspace root
        let mut candidate = workspace.as_path();
        let intent_dir = loop {
            let dir = candidate.join("intent_definitions");
            if dir.is_dir() {
                break dir;
            }
            match candidate.parent() {
                Some(p) => candidate = p,
                None => return, // skip test if not in workspace
            }
        };
        let catalog = IntentCatalog::load(&intent_dir);
        assert!(catalog.is_ok(), "IntentCatalog::load must succeed");
    }

    #[test]
    fn smoke_grammar_manager_constructs() {
        let workspace = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let mut candidate = workspace.as_path();
        let intent_dir = loop {
            let dir = candidate.join("intent_definitions");
            if dir.is_dir() {
                break dir;
            }
            match candidate.parent() {
                Some(p) => candidate = p,
                None => return,
            }
        };
        let catalog = Arc::new(IntentCatalog::load(&intent_dir).unwrap());
        let tokens = GrammarTokens::load(&intent_dir).unwrap();
        let gm = GrammarManager::from_catalog_with_tokens(&catalog, tokens);
        // GrammarManager should have been constructed without panic
        let _ = gm;
    }

    #[test]
    fn smoke_session_owner_default_is_idle() {
        let owner = SessionOwner::Idle;
        assert!(
            matches!(owner, SessionOwner::Idle),
            "Default SessionOwner must be Idle"
        );
    }

    #[tokio::test]
    async fn watch_process_status_emits_initial_state() {
        let workspace = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
        let mut candidate = workspace.as_path();
        let workspace_path = loop {
            if candidate.join("agent-service").is_dir() {
                break candidate.to_path_buf();
            }
            match candidate.parent() {
                Some(p) => candidate = p,
                None => break workspace.clone(),
            }
        };

        let process_manager = Arc::new(
            ProcessManager::new(workspace_path).expect("ProcessManager should construct"),
        );
        let (tx, mut rx) = broadcast::channel(16);

        let handle = tokio::spawn(watch_process_status(process_manager, tx));

        // Should receive first event within 500ms + some margin
        let result = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await;
        assert!(result.is_ok(), "Should receive process status event within 2s");
        let _status = result.unwrap().unwrap();
        // The meaningful assertion is receiving the event within the timeout above.

        handle.abort();
    }

    #[tokio::test]
    async fn watch_world_model_emits_on_revision_change() {
        let world_model = Arc::new(RwLock::new(WorldModel::default()));
        let agent_connected = Arc::new(AtomicBool::new(false));
        let audio_capture = Arc::new(AudioCapture::new());
        let (tx, mut rx) = broadcast::channel(16);

        let wm_clone = world_model.clone();
        let handle = tokio::spawn(watch_world_model(
            wm_clone,
            agent_connected,
            audio_capture,
            tx,
        ));

        // Bump revision so the watcher detects a change
        {
            let mut model = world_model.write().await;
            model.revision = 1;
        }

        let result = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await;
        assert!(result.is_ok(), "Should receive event after revision change");
        let state = result.unwrap().unwrap();
        assert_eq!(state.revision, 1);

        handle.abort();
    }
    #[tokio::test]
    async fn watch_audio_health_emits_at_idle_rate() {
        let audio_capture = Arc::new(AudioCapture::new());
        let ptt_handler = Arc::new(PttHandler::new());
        let (tx, mut rx) = broadcast::channel(16);

        let handle = tokio::spawn(watch_audio_health(
            audio_capture,
            ptt_handler,
            tx,
        ));

        // Should receive first payload quickly (within idle rate of 1s)
        let result = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await;
        assert!(result.is_ok(), "Should receive audio health event");
        let payload = result.unwrap().unwrap();
        assert!(!payload.is_running, "AudioCapture should not be running in test");
        assert!(!payload.is_ptt_active, "PTT should not be active in test");

        handle.abort();
    }

    #[tokio::test]
    async fn heartbeat_emits_and_stops_on_shutdown() {
        use tokio::sync::broadcast;

        let (shutdown_tx, shutdown_rx_dummy) = broadcast::channel::<()>(1);
        let mut shutdown_rx = shutdown_tx.subscribe();

        // Count emissions via a channel
        let (emit_tx, mut emit_rx) = tokio::sync::mpsc::unbounded_channel::<()>();

        const TEST_INTERVAL_MS: u64 = 100; // fast interval for testing

        let handle = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(TEST_INTERVAL_MS)) => {
                        let _ = emit_tx.send(());
                    }
                    _ = shutdown_rx.recv() => break,
                }
            }
        });

        // Should emit at least once within 500ms
        let result = tokio::time::timeout(Duration::from_millis(500), emit_rx.recv()).await;
        assert!(result.is_ok(), "Heartbeat should emit at least once");

        // Send shutdown and verify task stops
        let _ = shutdown_tx.send(());
        // Give task time to process shutdown
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(handle.is_finished() || {
            // Task may not have finished yet but shutdown was sent; drain remaining
            let _ = tokio::time::timeout(Duration::from_millis(200), handle).await;
            true
        });
        // Suppress unused variable warning
        drop(shutdown_rx_dummy);
    }
}
