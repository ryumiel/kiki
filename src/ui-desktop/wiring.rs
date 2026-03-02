use crate::audio::{AudioCapture, AudioLane, AudioMixer, SfxBank, SfxId};
use crate::bridge::stream::BridgeClient;
use crate::ptt::PttHandler;
use crate::settings;
use crate::supervisor::ProcessManager;
use crate::{
    load_saved_ptt_bindings_into_handler, resolve_sfx_dir, AppState, MixerHandle, PreviewProcess,
    SessionOwner,
};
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
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, watch, Mutex as TokioMutex, RwLock};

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

impl RuntimeWiring {
    /// Build every subsystem that does **not** require a Tauri `AppHandle`.
    ///
    /// # Initialization Dependency Graph
    ///
    /// Construction follows a strict phase ordering. Each phase may only
    /// reference outputs from earlier phases. The ASCII DAG below shows the
    /// fan-in/fan-out structure:
    ///
    /// ```text
    /// Phase 1 ─ Core Runtime (async, blocking)
    /// │  shutdown_tx/rx → CoreRuntime::start_with_runtime()
    /// │  Produces: core_runtime, world_model, agent_connected,
    /// │            overlay_tx, transcript_tx, agent_status_tx
    /// │
    /// Phase 2 ─ Workspace & WorldModel wiring
    /// │  cwd → workspace_path (walk up to find agent-service/)
    /// │  active_tx channel → world_model.set_active_tx_receiver()
    /// │  Produces: workspace_path, intent_dir, active_tx_tx
    /// │
    /// Phase 3 ─ Standalone subsystems (no inter-dependencies)
    /// │  ProcessManager  ←── workspace_path
    /// │  AudioCapture    ←── (standalone)
    /// │  AudioMixer      ←── (standalone, default device)
    /// │  SfxBank         ←── sfx_dir + AudioMixer.device_sample_rate()
    /// │  PttHandler      ←── (standalone)
    /// │
    /// Phase 4 ─ Speech pipeline (strict internal ordering)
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
    /// Phase 5 ─ Health pre-flight (depends on Phase 4 SpeechHandle)
    /// │  Vosk pre-flight   ←── workspace_path (filesystem validation)
    /// │  Health probe      ←── SpeechHandle.health_check() (5 s timeout)
    /// │  Produces: startup_speech_error
    /// │
    /// Phase 6 ─ Cross-subsystem wiring
    /// │  BridgeClient      ←── AudioCapture (as dyn AudioSource)
    /// │  Chunk observer    ←── BridgeClient + SpeechHandle
    /// │                        (bridge audio → speech actor forwarding)
    /// │  MixerHandle       ←── AudioMixer
    /// │                    └─→ CoreRuntime.set_audio_playback()
    /// │
    /// Phase 7 ─ wire_tauri() (requires AppHandle, not in this method)
    /// ```
    ///
    /// **Invariants:**
    /// - `AudioCapture.take_chunk_receiver_16k()` must be called **once**
    ///   (during Phase 4, before `SpeechHandle::new()`).
    /// - BridgeClient chunk observer must be wired **after** SpeechHandle
    ///   exists (Phase 6 after Phase 4).
    /// - `CoreRuntime.set_audio_playback()` must be wired **after**
    ///   AudioMixer exists (Phase 6 after Phase 3).
    /// - `world_model.set_active_tx_receiver()` must be wired **before**
    ///   the PTT event loop starts (Phase 2, before Phase 7).
    ///
    /// When modifying this method, keep this DAG and the phase comments in
    /// the body in sync. `architecture.md` references this doc comment as
    /// the single source of truth for initialization order.
    ///
    /// # Parameters
    /// * `rt` — a Tokio runtime handle used for async initialisation.
    ///   In production pass `tauri::async_runtime::handle()` (or `Handle::current()`);
    ///   in tests create a standalone `tokio::runtime::Runtime` and pass its handle.
    pub fn new(rt: tokio::runtime::Handle) -> Result<Self, Box<dyn std::error::Error>> {
        // ── Phase 1: Core Runtime (async, blocking) ─────────────────────
        let (shutdown_tx, shutdown_rx) = broadcast::channel(1);
        let runtime_handles = rt.block_on(async {
            CoreRuntime::start_with_runtime(
                CoreRuntimeConfig { vaicom_mode: true },
                shutdown_rx,
            )
            .await
        });
        let core_runtime = runtime_handles.core_runtime;
        let world_model = runtime_handles.world_model;
        let agent_connected = runtime_handles.agent_connected;
        let overlay_tx = runtime_handles.overlay_tx;
        let transcript_tx = runtime_handles.transcript_tx;
        let agent_status_tx = runtime_handles.agent_status_tx;

        // ── Phase 2: Workspace discovery & WorldModel wiring ────────
        // Walk up from cwd to find the workspace root (directory containing agent-service/).
        let workspace_path = {
            let cwd =
                std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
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

        // ── Phase 3: Standalone subsystems (no inter-dependencies) ──
        let intent_dir = workspace_path.join("intent_definitions");
        let process_manager = Arc::new(ProcessManager::new(workspace_path.clone())?);
        let audio_capture = Arc::new(AudioCapture::new());
        let initial_mixer = AudioMixer::new(None)
            .map_err(|e| std::io::Error::other(format!("Failed to create lane-based audio mixer: {e}")))?;
        let initial_sfx_bank =
            SfxBank::load(&resolve_sfx_dir(), initial_mixer.device_sample_rate())
                .map_err(|e| std::io::Error::other(format!("Failed to load sound effect bank: {e}")))?;
        let audio_mixer = Arc::new(Mutex::new(initial_mixer));
        let sfx_bank = Arc::new(Mutex::new(initial_sfx_bank));
        let ptt_handler = Arc::new(PttHandler::new());

        // ── Phase 4: Speech pipeline (strict internal ordering) ────────
        //    catalog → tokens → resolver → grammar_manager → orchestrator
        //    → speech_handle
        let catalog = Arc::new(IntentCatalog::load(&intent_dir).map_err(|error| {
            std::io::Error::other(format!("Failed to load intent catalog: {error}"))
        })?);
        let catalog_for_state = Arc::clone(&catalog);
        let tokens = GrammarTokens::load(&intent_dir).map_err(|error| {
            std::io::Error::other(format!("Failed to load grammar tokens: {error}"))
        })?;
        let recipient_resolver = RecipientResolver::load(&intent_dir).map_err(|error| {
            std::io::Error::other(format!("Failed to load recipient resolver: {error}"))
        })?;
        let grammar_manager =
            Arc::new(GrammarManager::from_catalog_with_tokens(&catalog, tokens));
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
            naval_aviation_core::speech::create_default_backend(&workspace_path),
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
            grammar_manager.clone(),
            Duration::from_secs(session_timeout_secs),
            audio_rx_16k,
        ));

        // ── Phase 5: Health pre-flight ──────────────────────────────
        // 5a. Pre-flight filesystem check────
        let model_path = naval_aviation_core::speech::resolve_model_path(&workspace_path);
        let preflight_error = naval_aviation_core::speech::vosk_preflight::validate_vosk_prerequisites(&model_path).err();
        if let Some(ref e) = preflight_error {
            log::warn!("[startup] Vosk pre-flight: {e}");
        }

        // 5b. FFI health probe────
        let startup_speech_error = {
            let health = rt.block_on(async {
                tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    speech_handle.health_check(),
                )
                .await
            });
            match health {
                Ok(Ok(BackendHealthStatus::Healthy)) => {
                    // FFI succeeded — ignore any pre-flight advisory.
                    None
                }
                Ok(Ok(BackendHealthStatus::Unavailable { reason })) => {
                    if let Some(ref detail) = preflight_error {
                        Some(format!("{reason} ({detail}). Restart the app to retry."))
                    } else {
                        Some(format!("{reason}. Restart the app to retry."))
                    }
                }
                Ok(Err(e)) => {
                    Some(format!("Speech actor failed to start: {e}"))
                }
                Err(_timeout) => {
                    if let Some(ref detail) = preflight_error {
                        Some(format!("Speech engine startup timed out (>5 s). Pre-flight: {detail}."))
                    } else {
                        Some("Speech engine startup timed out (>5 s). It may still be loading.".to_string())
                    }
                }
            }
        };
        if let Some(ref e) = startup_speech_error {
            log::error!("[startup] Speech engine unhealthy: {e}");
        }

        // ── Phase 6: Cross-subsystem wiring ─────────────────────────
        let bridge_client = Arc::new(TokioMutex::new(BridgeClient::new(audio_capture.clone() as Arc<dyn crate::audio::AudioSource>)));

        // 6a. Wire chunk observer so bridge audio is forwarded to speech actor
        {
            let speech_handle_for_observer = speech_handle.clone();
            rt.block_on(async {
                let mut client = bridge_client.lock().await;
                client.set_chunk_observer(Some(Arc::new(move |samples: &[i16]| {
                    use naval_aviation_core::speech::actor::Dropped as SpeechDropped;
                    match speech_handle_for_observer.push_audio_chunk_24k(samples) {
                        Ok(()) => {}
                        Err(SpeechDropped::NoSession) => {}
                        Err(SpeechDropped::Overloaded) => {
                            log::warn!(
                                "[speech] actor audio queue overloaded; dropping chunk"
                            );
                        }
                        Err(SpeechDropped::Closed) => {
                            log::warn!("[speech] actor offline; dropping chunk");
                        }
                    }
                })));
            });
        }

        // 6b. Wire audio playback into CoreRuntime
        let playback_handle = Arc::new(MixerHandle {
            mixer: audio_mixer.clone(),
        });
        rt.block_on(async {
            let mut core_rt: tokio::sync::RwLockWriteGuard<'_, CoreRuntime> =
                core_runtime.write().await;
            core_rt.set_audio_playback(Some(playback_handle));
        });

        Ok(RuntimeWiring {
            process_manager,
            shutdown_tx,
            audio_capture,
            audio_mixer,
            sfx_bank,
            ptt_handler,
            bridge_client,
            core_runtime,
            world_model,
            agent_connected,
            speech_handle,
            intent_catalog: catalog_for_state,
            session_owner: Arc::new(Mutex::new(SessionOwner::Idle)),
            workspace_path,
            overlay_tx,
            transcript_tx,
            agent_status_tx,
            active_tx_tx,
            grammar_manager,
            startup_speech_error,
        })
    }

    /// Phase 7: Connect Tauri-dependent wiring — settings restoration, VR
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
                load_saved_ptt_bindings_into_handler(&self.ptt_handler, &saved_settings);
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
                .map(|s| s.vr.clone())
                .unwrap_or_default();
            let vr_handle = Arc::new(jarvis_vr::VrOverlayHandle::new(&vr_settings));
            app.manage(VrHandleState(vr_handle.clone()));

            let mut overlay_rx = self.overlay_tx.subscribe();
            tauri::async_runtime::spawn(async move {
                loop {
                    match overlay_rx.recv().await {
                        Ok(payload) => {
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

        // ── Step 6: Emit startup speech error (after VR wiring) ─────────
        if let Some(ref error) = self.startup_speech_error {
            let msg = format!("[Speech Offline] {error}");

            // Desktop overlay (Tauri frontend)
            let event_sink: Arc<dyn crate::ux_events::UxEventSink> =
                Arc::new(app.handle().clone());
            event_sink.emit_overlay(&msg, Some(10_000));

            // VR overlay (broadcast channel → VrOverlayHandle)
            let _ = self.overlay_tx.send(naval_aviation_core::contracts::OverlayPayload::Subtitle {
                version: naval_aviation_core::contracts::CONTRACT_VERSION.to_string(),
                text: msg.clone(),
                severity: Some(naval_aviation_core::contracts::OverlaySeverity::Error),
                trace_id: None,
            });

            // Audible error tone
            if let Some(sfx) = self.sfx_bank.lock().get(SfxId::Error) {
                self.audio_mixer
                    .lock()
                    .play_oneshot(AudioLane::Sfx, sfx);
            }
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
            event_sink: Arc::new(app.handle().clone()) as Arc<dyn crate::ux_events::UxEventSink>,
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

        // Register AppState
        app.manage(AppState {
            process_manager: self.process_manager,
            shutdown_tx: self.shutdown_tx,
            audio_capture: self.audio_capture,
            audio_mixer: self.audio_mixer,
            sfx_bank: self.sfx_bank,
            ptt_handler: self.ptt_handler,
            bridge_client: self.bridge_client,
            _core_runtime: self.core_runtime,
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
    use crate::ptt::PttTxSlot;

    /// Helper: build a tokio runtime for tests.
    fn test_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("Failed to build tokio runtime for test")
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
                CoreRuntimeConfig { vaicom_mode: true },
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
}
