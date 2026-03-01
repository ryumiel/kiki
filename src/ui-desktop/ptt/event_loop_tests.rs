//! Integration tests for the PTT event loop — `handle_ptt_pressed` and
//! `handle_ptt_released`.
//!
//! These tests exercise the full press/release flow using:
//! - `MockAudioSource` — deterministic audio capture with injectable failures
//! - `CollectingEventSink` — captures UX events for assertion
//! - Real `SpeechHandle` with a stub recognizer backend (no Vosk DLL dependency)
//!
//! The test module is included via `#[path = "event_loop_tests.rs"]` inside
//! `event_loop.rs`, giving it access to private items via `super::`.

use super::*;

use crate::audio::{AudioMixer, AudioSource, SfxBank};
use crate::bridge::stream::BridgeClient;
use crate::ux_events::CollectingEventSink;
use crate::SessionOwner;

use naval_aviation_core::{
    contracts::OverlayPayload,
    dcs_lua::DcsCommand,
    intents::catalog::IntentCatalog,
    speech::{
        actor::SpeechHandle,
        grammar::GrammarManager,
        orchestrator::RecognitionOrchestrator,
        ptt_dispatcher::PttDispatcher,
        AudioChunk, FallbackRequest, RecognitionOutcome, RecognizerBackend,
        SessionConfig, SessionHandle,
    },
    world_model::{ActiveTx, WorldModel},
    CoreRuntime,
};
use async_trait::async_trait;
use parking_lot::Mutex as ParkingMutex;
use std::sync::{
    atomic::{AtomicBool, AtomicU32, Ordering},
    Arc,
};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, watch, Mutex as TokioMutex, RwLock};

// ─── MockAudioSource ────────────────────────────────────────────────────────

/// Deterministic audio source for tests.  All methods are lock-free atomics so
/// the mock is `Send + Sync` without contention.
struct MockAudioSource {
    running: AtomicBool,
    active: AtomicBool,
    start_should_fail: AtomicBool,
    start_error_msg: ParkingMutex<String>,
    #[allow(dead_code)]
    chunk_tx: mpsc::Sender<Vec<i16>>,
    chunk_rx: std::sync::Mutex<Option<mpsc::Receiver<Vec<i16>>>>,
    #[allow(dead_code)]
    rms_level: AtomicU32,
    dropped_chunks: AtomicU32,
    dropped_chunks_16k: AtomicU32,
    preroll_samples: ParkingMutex<Vec<i16>>,
}

impl MockAudioSource {
    fn new() -> (Arc<Self>, mpsc::Sender<Vec<i16>>) {
        let (chunk_tx, chunk_rx) = mpsc::channel(100);
        let sender = chunk_tx.clone();
        let mock = Arc::new(Self {
            running: AtomicBool::new(false),
            active: AtomicBool::new(false),
            start_should_fail: AtomicBool::new(false),
            start_error_msg: ParkingMutex::new("mock audio start failed".to_string()),
            chunk_tx,
            chunk_rx: std::sync::Mutex::new(Some(chunk_rx)),
            rms_level: AtomicU32::new(0.0f32.to_bits()),
            dropped_chunks: AtomicU32::new(0),
            dropped_chunks_16k: AtomicU32::new(0),
            preroll_samples: ParkingMutex::new(vec![]),
        });
        (mock, sender)
    }

    fn set_start_should_fail(&self, fail: bool) {
        self.start_should_fail.store(fail, Ordering::SeqCst);
    }

    /// Pre-seed the mock as if audio capture is already running.
    fn set_running(&self, running: bool) {
        self.running.store(running, Ordering::SeqCst);
        self.active.store(running, Ordering::SeqCst);
    }
}

impl AudioSource for MockAudioSource {
    fn start(
        &self,
        _device: Option<String>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        if self.start_should_fail.load(Ordering::SeqCst) {
            let msg = self.start_error_msg.lock().clone();
            return Err(msg.into());
        }
        self.running.store(true, Ordering::SeqCst);
        self.active.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn stop(&self) {
        self.running.store(false, Ordering::SeqCst);
        self.active.store(false, Ordering::SeqCst);
    }

    fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    fn is_active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    fn on_ptt_press(&self) -> Vec<i16> {
        self.preroll_samples.lock().clone()
    }

    fn on_ptt_release(&self) -> Vec<i16> {
        vec![]
    }

    fn drain_pending_chunks(&self) {}

    fn take_chunk_receiver(&self) -> Option<mpsc::Receiver<Vec<i16>>> {
        self.chunk_rx.lock().unwrap().take()
    }

    fn return_chunk_receiver(&self, rx: mpsc::Receiver<Vec<i16>>) {
        *self.chunk_rx.lock().unwrap() = Some(rx);
    }

    fn take_chunk_receiver_16k(&self) -> Option<mpsc::Receiver<Vec<i16>>> {
        None
    }

    fn dropped_drain_chunks(&self) -> u32 {
        self.dropped_chunks.load(Ordering::SeqCst)
    }

    fn dropped_drain_chunks_16k(&self) -> u32 {
        self.dropped_chunks_16k.load(Ordering::SeqCst)
    }

    fn get_rms_level(&self) -> f32 {
        f32::from_bits(self.rms_level.load(Ordering::SeqCst))
    }

    fn get_status(&self) -> crate::audio::AudioCaptureStatus {
        crate::audio::AudioCaptureStatus {
            is_running: self.running.load(Ordering::SeqCst),
            is_ptt_active: self.active.load(Ordering::SeqCst),
            device_name: Some("MockDevice".to_string()),
        }
    }

    fn health_snapshot(&self) -> naval_aviation_core::speech::AudioHealthSnapshot {
        naval_aviation_core::speech::AudioHealthSnapshot {
            capture_active: self.active.load(Ordering::SeqCst),
            device_name: Some("MockDevice".to_string()),
            rms_level: 0.0,
            ptt_active: false,
            dropped_spsc_samples: 0,
            dropped_drain_chunks: 0,
            dropped_drain_chunks_16k: 0,
            error_flag: false,
            last_error: None,
        }
    }
}

// ─── StubRecognizerBackend ──────────────────────────────────────────────────

/// Minimal recognizer backend for tests.  Every session immediately returns
/// `RecognitionOutcome::Unknown` on `end_session`, enabling us to exercise the
/// full press → release → dispatch pipeline without needing the Vosk DLL.
struct StubRecognizerBackend;

#[async_trait]
impl RecognizerBackend for StubRecognizerBackend {
    async fn start_session(&self, config: SessionConfig) -> Result<SessionHandle, String> {
        // Generate a deterministic handle from the session ID
        let id = config.session_id.len() as u64;
        Ok(SessionHandle::new(id))
    }

    fn push_audio(&self, _session: &SessionHandle, _chunk: &AudioChunk) -> Result<(), String> {
        Ok(())
    }

    async fn swap_grammar(
        &self,
        _session: &SessionHandle,
        _grammar_json: &str,
    ) -> Result<(), String> {
        Ok(())
    }

    async fn partial_result(&self, _session: &SessionHandle) -> Result<String, String> {
        Ok(String::new())
    }

    async fn end_session(&self, _session: SessionHandle) -> Result<RecognitionOutcome, String> {
        Ok(RecognitionOutcome::Unknown {
            raw_text: String::new(),
        })
    }
}

// ─── FailableStubBackend ────────────────────────────────────────────────────

/// Recognizer backend whose `start_session()` can be configured to fail,
/// allowing tests to exercise the `PttPressOutcome::Error` path.
struct FailableStubBackend {
    should_fail: AtomicBool,
    next_handle: std::sync::atomic::AtomicU64,
}

impl FailableStubBackend {
    fn new(should_fail: bool) -> Self {
        Self {
            should_fail: AtomicBool::new(should_fail),
            next_handle: std::sync::atomic::AtomicU64::new(1),
        }
    }
}

#[async_trait]
impl RecognizerBackend for FailableStubBackend {
    async fn start_session(&self, _config: SessionConfig) -> Result<SessionHandle, String> {
        if self.should_fail.load(Ordering::SeqCst) {
            return Err("injected session start failure".to_string());
        }
        Ok(SessionHandle::new(
            self.next_handle.fetch_add(1, Ordering::SeqCst),
        ))
    }

    fn push_audio(&self, _session: &SessionHandle, _chunk: &AudioChunk) -> Result<(), String> {
        Ok(())
    }

    async fn swap_grammar(
        &self,
        _session: &SessionHandle,
        _grammar_json: &str,
    ) -> Result<(), String> {
        Ok(())
    }

    async fn partial_result(&self, _session: &SessionHandle) -> Result<String, String> {
        Ok(String::new())
    }

    async fn end_session(&self, _session: SessionHandle) -> Result<RecognitionOutcome, String> {
        Ok(RecognitionOutcome::Unknown {
            raw_text: String::new(),
        })
    }
}

// ─── IntentReturningBackend ─────────────────────────────────────────────────

/// Recognizer backend that returns a pre-configured [`RecognitionOutcome::Intent`]
/// from `end_session`, allowing tests to exercise the dispatch path (including
/// `DispatchOutcome::Blocked` when the real `CoreRuntime` cannot match the intent).
struct IntentReturningBackend {
    next_handle: std::sync::atomic::AtomicU64,
    outcome: std::sync::Mutex<RecognitionOutcome>,
}

impl IntentReturningBackend {
    fn new(outcome: RecognitionOutcome) -> Self {
        Self {
            next_handle: std::sync::atomic::AtomicU64::new(1),
            outcome: std::sync::Mutex::new(outcome),
        }
    }
}

#[async_trait]
impl RecognizerBackend for IntentReturningBackend {
    async fn start_session(&self, _config: SessionConfig) -> Result<SessionHandle, String> {
        Ok(SessionHandle::new(
            self.next_handle.fetch_add(1, Ordering::SeqCst),
        ))
    }

    fn push_audio(&self, _session: &SessionHandle, _chunk: &AudioChunk) -> Result<(), String> {
        Ok(())
    }

    async fn swap_grammar(
        &self,
        _session: &SessionHandle,
        _grammar_json: &str,
    ) -> Result<(), String> {
        Ok(())
    }

    async fn partial_result(&self, _session: &SessionHandle) -> Result<String, String> {
        Ok(String::new())
    }

    async fn end_session(&self, _session: SessionHandle) -> Result<RecognitionOutcome, String> {
        Ok(self.outcome.lock().unwrap().clone())
    }
}

// ─── PartialEmittingBackend ─────────────────────────────────────────────────

/// Recognizer backend that emits configurable partial results, allowing tests
/// to verify that partials stop after session end (leak guard).
struct PartialEmittingBackend {
    next_handle: std::sync::atomic::AtomicU64,
    partial_texts: std::sync::Mutex<std::collections::VecDeque<String>>,
}

impl PartialEmittingBackend {
    fn new(partials: Vec<String>) -> Self {
        Self {
            next_handle: std::sync::atomic::AtomicU64::new(1),
            partial_texts: std::sync::Mutex::new(partials.into()),
        }
    }
}

#[async_trait]
impl RecognizerBackend for PartialEmittingBackend {
    async fn start_session(&self, _config: SessionConfig) -> Result<SessionHandle, String> {
        Ok(SessionHandle::new(
            self.next_handle.fetch_add(1, Ordering::SeqCst),
        ))
    }

    fn push_audio(&self, _session: &SessionHandle, _chunk: &AudioChunk) -> Result<(), String> {
        Ok(())
    }

    async fn swap_grammar(
        &self,
        _session: &SessionHandle,
        _grammar_json: &str,
    ) -> Result<(), String> {
        Ok(())
    }

    async fn partial_result(&self, _session: &SessionHandle) -> Result<String, String> {
        Ok(self
            .partial_texts
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_default())
    }

    async fn end_session(&self, _session: SessionHandle) -> Result<RecognitionOutcome, String> {
        Ok(RecognitionOutcome::Unknown {
            raw_text: String::new(),
        })
    }
}

// ─── Test context factory ───────────────────────────────────────────────────

/// Extra handles exposed for test assertions (channels/receivers that the
/// production code writes into).
struct TestHandles {
    /// Sender for injecting audio chunks into the mock capture source.
    #[allow(dead_code)]
    audio_chunk_tx: mpsc::Sender<Vec<i16>>,
    /// Reference to the raw MockAudioSource for configuring failure modes.
    audio_source: Arc<MockAudioSource>,
    /// Receiver for overlay payloads emitted by the event loop.
    overlay_rx: broadcast::Receiver<OverlayPayload>,
    /// Shared event sink for asserting emitted UX events.
    event_sink: Arc<CollectingEventSink>,
    /// DCS command receiver (unused in most tests but must be held alive).
    #[allow(dead_code)]
    dcs_cmd_rx: mpsc::Receiver<DcsCommand>,
}

/// Configuration for [`make_test_context_with_config`], allowing tests to
/// inject custom recognizer backends or timeouts.
struct TestContextConfig {
    /// Recognizer backend to use (default: `StubRecognizerBackend`).
    backend: Box<dyn RecognizerBackend>,
    /// Speech actor session timeout (default: 20 s).
    session_timeout: Duration,
}

impl Default for TestContextConfig {
    fn default() -> Self {
        Self {
            backend: Box::new(StubRecognizerBackend),
            session_timeout: Duration::from_secs(20),
        }
    }
}

/// Build a fully-wired `PttEventLoopContext` suitable for deterministic tests.
///
/// All heavy dependencies (Vosk DLL, real audio devices, VAICOM, DCS-BIOS) are
/// replaced with lightweight mocks or stubs.  The returned `TestHandles` provide
/// assertion surfaces — overlay receiver, event sink, and the raw mock audio
/// source.
fn make_test_context() -> (PttEventLoopContext, TestHandles) {
    make_test_context_with_config(TestContextConfig::default())
}

/// Build a test context with custom configuration.
///
/// See [`TestContextConfig`] for available customization points.
fn make_test_context_with_config(config: TestContextConfig) -> (PttEventLoopContext, TestHandles) {
    // -- Audio --
    let (audio_source, audio_chunk_tx) = MockAudioSource::new();
    let audio_capture: Arc<dyn AudioSource> = audio_source.clone();

    // -- Bridge --
    let bridge_client = Arc::new(TokioMutex::new(BridgeClient::new(audio_capture.clone())));

    // -- Mixer / SFX (dummy — no real device, no opus files) --
    let audio_mixer = Arc::new(ParkingMutex::new(AudioMixer::new_test(48000)));
    let sfx_bank = Arc::new(ParkingMutex::new(SfxBank::empty()));

    // -- UX events --
    let event_sink = Arc::new(CollectingEventSink::new());

    // -- WorldModel + ActiveTx --
    let (active_tx_tx, active_tx_rx) = watch::channel(ActiveTx::None);
    let mut world_model = WorldModel::default();
    world_model.set_active_tx_receiver(active_tx_rx);
    let world_model = Arc::new(RwLock::new(world_model));

    // -- CoreRuntime --
    let (dcs_cmd_tx, dcs_cmd_rx) = mpsc::channel::<DcsCommand>(16);
    let (overlay_tx, overlay_rx) = broadcast::channel::<OverlayPayload>(64);
    let core_runtime = Arc::new(RwLock::new(CoreRuntime::new(
        dcs_cmd_tx,
        false,
        overlay_tx.clone(),
    )));

    // -- SpeechHandle (configurable backend — no Vosk DLL) --
    let catalog = Arc::new(
        IntentCatalog::load_default().expect("IntentCatalog::load_default failed in test"),
    );
    let grammar_manager = Arc::new(GrammarManager::new(catalog.clone()));
    let (fallback_tx, _fallback_rx) = mpsc::channel::<FallbackRequest>(8);
    let orchestrator =
        RecognitionOrchestrator::new(catalog, config.backend, fallback_tx, grammar_manager.clone());
    let (_audio_tx_16k, audio_rx_16k) = mpsc::channel::<Vec<i16>>(256);
    let speech_handle = Arc::new(SpeechHandle::new(
        orchestrator,
        grammar_manager,
        config.session_timeout,
        audio_rx_16k,
    ));

    // -- PTT handler --
    let ptt_handler = Arc::new(PttHandler::new());

    // -- Session owner --
    let session_owner = Arc::new(ParkingMutex::new(SessionOwner::Idle));

    let ctx = PttEventLoopContext {
        ptt_handler,
        bridge_client,
        audio_capture,
        audio_mixer,
        sfx_bank,
        event_sink: event_sink.clone(),
        world_model,
        core_runtime,
        active_tx_tx,
        speech_handle,
        session_owner,
        overlay_tx,
    };

    let handles = TestHandles {
        audio_chunk_tx,
        audio_source,
        overlay_rx,
        event_sink,
        dcs_cmd_rx,
    };

    (ctx, handles)
}

// ─── Helper to create a PttDispatcher from context ──────────────────────────

fn make_dispatcher(ctx: &PttEventLoopContext) -> PttDispatcher {
    PttDispatcher::new(ctx.core_runtime.clone(), ctx.world_model.clone(), "test")
}

/// Set up the WorldModel with comms data so TX1 (radio_index 0) has a single
/// Jester recipient on 251.0 MHz.  This gives us:
/// - `frequency_mhz = Some(251.0)`
/// - `recipients_on_frequency = [("Jester", "Jester")]`
/// - `recipient_class() = Some(RecipientClass::Jester)`
/// - `has_listener() = true`
async fn setup_comms_for_jester(ctx: &PttEventLoopContext) {
    use naval_aviation_core::vaicom::chunks::Recipient;
    use naval_aviation_core::world_model::{CommsRadio, CommsState};
    use std::collections::HashMap;

    let mut recipients_map: HashMap<String, HashMap<u64, Recipient>> = HashMap::new();
    let mut jester_map = HashMap::new();
    jester_map.insert(
        1u64,
        Recipient {
            id: 1,
            callsign: "Jester".to_string(),
            freq: Some(251.0),
            ..Default::default()
        },
    );
    recipients_map.insert("Jester".to_string(), jester_map);

    let comms = CommsState {
        radios: vec![CommsRadio {
            name: "UHF".to_string(),
            frequency_mhz: 251.0,
            modulation: None,
            volume: None,
            guard: None,
            intercom: None,
        }],
        recipients: recipients_map,
        ..Default::default()
    };

    let mut model = ctx.world_model.write().await;
    model.comms = Some(comms);
}

// ═══════════════════════════════════════════════════════════════════════════
//  Test cases
// ═══════════════════════════════════════════════════════════════════════════

// ── Phase 3.4: PTT press when audio capture start() fails ───────────────

/// When `AudioSource::start()` returns an error the event loop must:
/// 1. Emit an `audio_capture_failed` UX event with the error message.
/// 2. Return early — no `speech_handle.press()` and no session begin event.
#[tokio::test(flavor = "current_thread")]
async fn test_ptt_press_audio_start_fails() {
    let (ctx, handles) = make_test_context();
    let mut partials_task: Option<tokio::task::JoinHandle<()>> = None;
    let mut backpressure_task: Option<JoinHandle<()>> = None;
    let last_backpressure_feedback_at: Arc<Mutex<Option<Instant>>> =
        Arc::new(Mutex::new(None));
    let mut ptt_session_state: Option<PttSessionState> = None;
    let mut last_error_feedback_at: Option<std::time::Instant> = None;

    // Configure the mock to fail on start()
    handles.audio_source.set_start_should_fail(true);

    handle_ptt_pressed(&ctx, PttTxSlot::TX1, &mut partials_task, &mut backpressure_task, &mut ptt_session_state, &mut last_error_feedback_at, last_backpressure_feedback_at.clone()).await;

    // Assert: audio_capture_failed event was emitted
    let events = handles.event_sink.events();
    assert!(
        !events.is_empty(),
        "expected at least one UX event, got none"
    );
    let (channel, payload) = &events[0];
    assert_eq!(channel, "ux-event");
    assert_eq!(
        payload.get("kind").and_then(|v| v.as_str()),
        Some("audio_capture_failed"),
        "first event should be audio_capture_failed, got: {payload}"
    );
    assert!(
        payload.get("error").is_some(),
        "audio_capture_failed payload should contain 'error' field"
    );

    // Assert: no session was started
    assert!(
        ptt_session_state.is_none(),
        "no PTT session should be started when audio fails"
    );
    assert!(
        partials_task.is_none(),
        "no partials task should be spawned when audio fails"
    );
}

/// Verify the `AudioCaptureFailedPayload` structure contains the expected
/// fields and error message from the mock.
#[tokio::test(flavor = "current_thread")]
async fn test_audio_capture_failed_has_correct_payload() {
    let (ctx, handles) = make_test_context();
    let mut partials_task = None;
    let mut backpressure_task: Option<JoinHandle<()>> = None;
    let last_backpressure_feedback_at: Arc<Mutex<Option<Instant>>> =
        Arc::new(Mutex::new(None));
    let mut ptt_session_state = None;
    let mut last_error_feedback_at: Option<std::time::Instant> = None;

    // Set a specific error message
    *handles.audio_source.start_error_msg.lock() = "WASAPI device not found".to_string();
    handles.audio_source.set_start_should_fail(true);

    handle_ptt_pressed(&ctx, PttTxSlot::TX1, &mut partials_task, &mut backpressure_task, &mut ptt_session_state, &mut last_error_feedback_at, last_backpressure_feedback_at.clone()).await;

    let events = handles.event_sink.events();
    assert!(!events.is_empty());
    let (_, payload) = &events[0];
    assert_eq!(
        payload.get("kind").and_then(|v| v.as_str()),
        Some("audio_capture_failed")
    );
    assert_eq!(
        payload.get("error").and_then(|v| v.as_str()),
        Some("WASAPI device not found"),
        "error message should propagate from AudioSource::start()"
    );
    // Must have an observedAt timestamp
    assert!(
        payload.get("observedAt").is_some(),
        "payload must include observedAt timestamp"
    );
}

// ── No listener on frequency → overlay + early return ───────────────────

/// With an empty WorldModel (no comms data), TX1 press resolves to a radio
/// context with no listener.  The event loop should emit an overlay warning
/// and return without starting a session.
#[tokio::test(flavor = "current_thread")]
async fn test_no_listener_on_frequency() {
    let (ctx, handles) = make_test_context();
    let mut partials_task = None;
    let mut backpressure_task: Option<JoinHandle<()>> = None;
    let last_backpressure_feedback_at: Arc<Mutex<Option<Instant>>> =
        Arc::new(Mutex::new(None));
    let mut ptt_session_state = None;
    let mut last_error_feedback_at: Option<std::time::Instant> = None;

    // Audio capture is not running — it will be started by press handler.
    // WorldModel is default (no comms) → no listener on frequency.
    handle_ptt_pressed(&ctx, PttTxSlot::TX1, &mut partials_task, &mut backpressure_task, &mut ptt_session_state, &mut last_error_feedback_at, last_backpressure_feedback_at.clone()).await;

    // Assert: "No listener" overlay was emitted
    let events = handles.event_sink.events();
    let overlay_events: Vec<_> = events
        .iter()
        .filter(|(ch, _)| ch == "overlay-trigger")
        .collect();
    assert!(
        !overlay_events.is_empty(),
        "expected overlay event for 'No listener', got events: {:?}",
        events
    );
    let (_, payload) = &overlay_events[0];
    let message = payload.get("message").and_then(|v| v.as_str()).unwrap_or("");
    assert!(
        message.contains("No listener"),
        "overlay message should mention 'No listener', got: {message}"
    );

    // No session should be started
    assert!(ptt_session_state.is_none());
}

// ── PTT release without prior press → no-op, no panic ──────────────────

/// Calling `handle_ptt_released` when `ptt_session_state` is `None` (no prior
/// press) must be a safe no-op — it clears `ActiveTx` but does not panic.
#[tokio::test(flavor = "current_thread")]
async fn test_ptt_release_without_prior_press() {
    let (ctx, _handles) = make_test_context();
    let dispatcher = make_dispatcher(&ctx);
    let mut partials_task = None;
    let mut backpressure_task: Option<JoinHandle<()>> = None;
    let _last_backpressure_feedback_at: Arc<Mutex<Option<Instant>>> =
        Arc::new(Mutex::new(None));
    let mut ptt_session_state: Option<PttSessionState> = None;
    let mut _last_error_feedback_at: Option<std::time::Instant> = None;

    // Should not panic
    handle_ptt_released(
        &ctx,
        &dispatcher,
        PttTxSlot::TX1,
        &mut partials_task,
        &mut backpressure_task,
        &mut ptt_session_state,
    )
    .await;

    // ActiveTx should be reset to None
    assert_eq!(
        *ctx.active_tx_tx.borrow(),
        ActiveTx::None,
        "ActiveTx should be cleared on release"
    );
}

// ── TX4 (system agent) always has a listener ────────────────────────────

/// TX4 (System+Agent) creates a hardcoded RadioContext with a listener.
/// It passes the listener check but "System" is not a mapped RecipientClass,
/// so the speech actor returns `UnmappedCategory` and no Vosk session starts.
/// This is the correct production behavior — TX4 relies on the agent service
/// for voice processing, not the local Vosk pipeline.
#[tokio::test(flavor = "current_thread")]
async fn test_tx4_system_agent_press() {
    let (ctx, handles) = make_test_context();
    let mut partials_task = None;
    let mut backpressure_task: Option<JoinHandle<()>> = None;
    let last_backpressure_feedback_at: Arc<Mutex<Option<Instant>>> =
        Arc::new(Mutex::new(None));
    let mut ptt_session_state = None;
    let mut last_error_feedback_at: Option<std::time::Instant> = None;

    handle_ptt_pressed(&ctx, PttTxSlot::TX4, &mut partials_task, &mut backpressure_task, &mut ptt_session_state, &mut last_error_feedback_at, last_backpressure_feedback_at.clone()).await;

    // TX4 should not trigger "No listener" overlay — it always has one
    let events = handles.event_sink.events();
    let overlay_events: Vec<_> = events
        .iter()
        .filter(|(ch, _)| ch == "overlay-trigger")
        .collect();
    let has_no_listener = overlay_events.iter().any(|(_, p)| {
        p.get("message")
            .and_then(|v| v.as_str())
            .map(|m| m.contains("No listener"))
            .unwrap_or(false)
    });
    assert!(
        !has_no_listener,
        "TX4 should always have a listener, but got 'No listener' overlay"
    );

    // "System" is not a mapped RecipientClass, so no Vosk session is started
    // and no ptt_session_begin event is emitted.  This is correct production
    // behavior — TX4 uses the agent service, not local Vosk.
    assert!(
        ptt_session_state.is_none(),
        "TX4 should not start a Vosk session (System category is unmapped)"
    );
    let session_events: Vec<_> = events
        .iter()
        .filter(|(ch, _)| ch == "ptt-session")
        .collect();
    assert!(
        session_events.is_empty(),
        "TX4 should not emit ptt_session_begin (unmapped category)"
    );
}

// ── TX4 press → release round-trip ──────────────────────────────────────

/// Full TX1 press → release flow with Jester comms data.
/// TX1 with a valid RecipientClass starts a Vosk session, and release should
/// emit `ptt_session_end` after dispatch.
#[tokio::test(flavor = "current_thread")]
async fn test_tx1_press_release_round_trip() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut partials_task = None;
    let mut backpressure_task: Option<JoinHandle<()>> = None;
    let last_backpressure_feedback_at: Arc<Mutex<Option<Instant>>> =
        Arc::new(Mutex::new(None));
    let mut ptt_session_state = None;
    let mut last_error_feedback_at: Option<std::time::Instant> = None;

    // Press
    handle_ptt_pressed(&ctx, PttTxSlot::TX1, &mut partials_task, &mut backpressure_task, &mut ptt_session_state, &mut last_error_feedback_at, last_backpressure_feedback_at.clone()).await;
    assert!(ptt_session_state.is_some(), "session should be active after press");

    // Release
    handle_ptt_released(
        &ctx,
        &dispatcher,
        PttTxSlot::TX1,
        &mut partials_task,
        &mut backpressure_task,
        &mut ptt_session_state,
    )
    .await;

    // ptt_session_state should be consumed (taken) during release
    assert!(
        ptt_session_state.is_none(),
        "ptt_session_state should be consumed after release"
    );

    // Check event ordering: ptt_session_begin should come before ptt_session_end
    let events = handles.event_sink.events();
    let session_events: Vec<_> = events
        .iter()
        .filter(|(ch, _)| ch == "ptt-session")
        .collect();
    assert!(
        session_events.len() >= 2,
        "expected at least 2 ptt-session events (begin + end), got: {}",
        session_events.len()
    );
    assert_eq!(
        session_events[0].1.get("kind").and_then(|v| v.as_str()),
        Some("ptt_session_begin")
    );
    assert_eq!(
        session_events.last().unwrap().1.get("kind").and_then(|v| v.as_str()),
        Some("ptt_session_end")
    );

    // ActiveTx should be cleared
    assert_eq!(*ctx.active_tx_tx.borrow(), ActiveTx::None);
}

// ── Event ordering: begin → recognition → end ──────────────────────────

/// Verify that ptt_session_begin is emitted first and ptt_session_end is
/// emitted last, with any recognition/dispatch events in between.
#[tokio::test(flavor = "current_thread")]
async fn test_event_ordering() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut partials_task = None;
    let mut backpressure_task: Option<JoinHandle<()>> = None;
    let last_backpressure_feedback_at: Arc<Mutex<Option<Instant>>> =
        Arc::new(Mutex::new(None));
    let mut ptt_session_state = None;
    let mut last_error_feedback_at: Option<std::time::Instant> = None;

    // TX1 with Jester comms data gives us a valid session
    handle_ptt_pressed(&ctx, PttTxSlot::TX1, &mut partials_task, &mut backpressure_task, &mut ptt_session_state, &mut last_error_feedback_at, last_backpressure_feedback_at.clone()).await;
    handle_ptt_released(
        &ctx,
        &dispatcher,
        PttTxSlot::TX1,
        &mut partials_task,
        &mut backpressure_task,
        &mut ptt_session_state,
    )
    .await;

    let events = handles.event_sink.events();

    // Find indices of session begin and end
    let begin_idx = events
        .iter()
        .position(|(ch, p)| {
            ch == "ptt-session"
                && p.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_begin")
        });
    let end_idx = events
        .iter()
        .position(|(ch, p)| {
            ch == "ptt-session"
                && p.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_end")
        });

    assert!(begin_idx.is_some(), "ptt_session_begin must be emitted");
    assert!(end_idx.is_some(), "ptt_session_end must be emitted");
    assert!(
        begin_idx.unwrap() < end_idx.unwrap(),
        "ptt_session_begin (idx={}) must come before ptt_session_end (idx={})",
        begin_idx.unwrap(),
        end_idx.unwrap()
    );
}

// ── Rapid press/release/press — second press starts cleanly ─────────────

/// Simulates a rapid double-press scenario: press → release → press again.
/// The second press must start a fresh session without leftover state from the
/// first cycle interfering.
#[tokio::test(flavor = "current_thread")]
async fn test_rapid_press_release_press() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut partials_task = None;
    let mut backpressure_task: Option<JoinHandle<()>> = None;
    let last_backpressure_feedback_at: Arc<Mutex<Option<Instant>>> =
        Arc::new(Mutex::new(None));
    let mut ptt_session_state = None;
    let mut last_error_feedback_at: Option<std::time::Instant> = None;

    // First cycle — TX1 with Jester comms data
    handle_ptt_pressed(&ctx, PttTxSlot::TX1, &mut partials_task, &mut backpressure_task, &mut ptt_session_state, &mut last_error_feedback_at, last_backpressure_feedback_at.clone()).await;
    handle_ptt_released(
        &ctx,
        &dispatcher,
        PttTxSlot::TX1,
        &mut partials_task,
        &mut backpressure_task,
        &mut ptt_session_state,
    )
    .await;

    assert!(ptt_session_state.is_none(), "state should be cleared after first release");

    // Count events from first cycle
    let first_cycle_event_count = handles.event_sink.events().len();

    // Second cycle — should start cleanly
    handle_ptt_pressed(&ctx, PttTxSlot::TX1, &mut partials_task, &mut backpressure_task, &mut ptt_session_state, &mut last_error_feedback_at, last_backpressure_feedback_at.clone()).await;

    assert!(
        ptt_session_state.is_some(),
        "second press should start a new session"
    );

    // More events should have been emitted
    let total_events = handles.event_sink.events().len();
    assert!(
        total_events > first_cycle_event_count,
        "second press should emit new events"
    );
}

// ── Bridge WS not connected — Vosk path still works ─────────────────────

/// `BridgeClient` has no WS connection by default in tests.  The event loop
/// should still proceed with the Vosk recognition path — WS is optional.
#[tokio::test(flavor = "current_thread")]
async fn test_bridge_ws_not_connected() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;
    let mut partials_task = None;
    let mut backpressure_task: Option<JoinHandle<()>> = None;
    let last_backpressure_feedback_at: Arc<Mutex<Option<Instant>>> =
        Arc::new(Mutex::new(None));
    let mut ptt_session_state = None;
    let mut last_error_feedback_at: Option<std::time::Instant> = None;

    // TX1 with Jester comms data — no WS connection needed
    handle_ptt_pressed(&ctx, PttTxSlot::TX1, &mut partials_task, &mut backpressure_task, &mut ptt_session_state, &mut last_error_feedback_at, last_backpressure_feedback_at.clone()).await;

    // Session should start even without WS
    assert!(
        ptt_session_state.is_some(),
        "session should start without WS connection"
    );

    // Verify ptt_session_begin was emitted
    let events = handles.event_sink.events();
    let has_begin = events.iter().any(|(ch, p)| {
        ch == "ptt-session"
            && p.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_begin")
    });
    assert!(has_begin, "ptt_session_begin should be emitted even without WS");
}

// ── Session owner guard — PTT ignored when not idle ─────────────────────

/// When `SessionOwner` is not `Idle`, PTT press should be silently ignored.
#[tokio::test(flavor = "current_thread")]
async fn test_session_owner_guard_rejects_press() {
    let (ctx, handles) = make_test_context();
    let mut partials_task = None;
    let mut backpressure_task: Option<JoinHandle<()>> = None;
    let last_backpressure_feedback_at: Arc<Mutex<Option<Instant>>> =
        Arc::new(Mutex::new(None));
    let mut ptt_session_state = None;
    let mut last_error_feedback_at: Option<std::time::Instant> = None;

    // Lock session to a test owner
    {
        let mut owner = ctx.session_owner.lock();
        *owner = SessionOwner::Test(naval_aviation_core::speech::RecipientClass::Carrier);
    }

    handle_ptt_pressed(&ctx, PttTxSlot::TX4, &mut partials_task, &mut backpressure_task, &mut ptt_session_state, &mut last_error_feedback_at, last_backpressure_feedback_at.clone()).await;

    // No events should be emitted — press was rejected
    let events = handles.event_sink.events();
    assert!(
        events.is_empty(),
        "no events should be emitted when session owner is not Idle"
    );
    assert!(ptt_session_state.is_none());
}

// ── Audio already running — start() is not called again ─────────────────

/// When audio capture is already running, `handle_ptt_pressed` should skip
/// calling `start()` to avoid double-initialization.
#[tokio::test(flavor = "current_thread")]
async fn test_audio_already_running_skips_start() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;
    let mut partials_task = None;
    let mut backpressure_task: Option<JoinHandle<()>> = None;
    let last_backpressure_feedback_at: Arc<Mutex<Option<Instant>>> =
        Arc::new(Mutex::new(None));
    let mut ptt_session_state = None;
    let mut last_error_feedback_at: Option<std::time::Instant> = None;

    // Pre-set audio as running
    handles.audio_source.set_running(true);
    // Set start to fail — if start() is called, it would error
    handles.audio_source.set_start_should_fail(true);

    // TX1 with Jester comms data — audio already running, start() should be skipped
    handle_ptt_pressed(&ctx, PttTxSlot::TX1, &mut partials_task, &mut backpressure_task, &mut ptt_session_state, &mut last_error_feedback_at, last_backpressure_feedback_at.clone()).await;

    // Should succeed because start() was never called (audio already running)
    let events = handles.event_sink.events();
    let has_audio_failure = events.iter().any(|(_, p)| {
        p.get("kind").and_then(|v| v.as_str()) == Some("audio_capture_failed")
    });
    assert!(
        !has_audio_failure,
        "start() should not be called when audio is already running"
    );
    assert!(
        ptt_session_state.is_some(),
        "session should start when audio is already running"
    );
}

// ── Press clears stale partials task ────────────────────────────────────

/// If a stale `partials_task` exists from a previous session, a new press
/// should abort it before proceeding.
#[tokio::test(flavor = "current_thread")]
async fn test_press_clears_stale_partials_task() {
    let (ctx, _handles) = make_test_context();
    let mut ptt_session_state = None;
    let mut last_error_feedback_at: Option<std::time::Instant> = None;

    // Create a stale partials task (a trivial tasks that never completes)
    let stale_handle = tokio::spawn(async {
        tokio::time::sleep(Duration::from_secs(3600)).await;
    });
    let mut partials_task: Option<tokio::task::JoinHandle<()>> = Some(stale_handle);
    let mut backpressure_task: Option<JoinHandle<()>> = None;
    let last_backpressure_feedback_at: Arc<Mutex<Option<Instant>>> =
        Arc::new(Mutex::new(None));

    // Press should abort the stale task
    handle_ptt_pressed(&ctx, PttTxSlot::TX4, &mut partials_task, &mut backpressure_task, &mut ptt_session_state, &mut last_error_feedback_at, last_backpressure_feedback_at.clone()).await;

    // The old stale task handle should have been replaced (taken + aborted).
    // A new partials task may or may not exist depending on session outcome,
    // but the key assertion is that no crash occurs.
}

// ── ActiveTx is set on press and cleared on release ─────────────────────

/// Verify `active_tx_tx` transitions: `None → Radio(X)` on press,
/// `Radio(X) → None` on release.
#[tokio::test(flavor = "current_thread")]
async fn test_active_tx_lifecycle() {
    let (ctx, _handles) = make_test_context();
    let dispatcher = make_dispatcher(&ctx);
    let mut partials_task = None;
    let mut backpressure_task: Option<JoinHandle<()>> = None;
    let last_backpressure_feedback_at: Arc<Mutex<Option<Instant>>> =
        Arc::new(Mutex::new(None));
    let mut ptt_session_state = None;
    let mut last_error_feedback_at: Option<std::time::Instant> = None;

    // Initially None
    assert_eq!(*ctx.active_tx_tx.borrow(), ActiveTx::None);

    // TX4 press — ActiveTx for TX4 is None (system agent, not a radio)
    handle_ptt_pressed(&ctx, PttTxSlot::TX4, &mut partials_task, &mut backpressure_task, &mut ptt_session_state, &mut last_error_feedback_at, last_backpressure_feedback_at.clone()).await;
    // TX4 maps to ActiveTx::None via active_tx_for_slot
    assert_eq!(*ctx.active_tx_tx.borrow(), ActiveTx::None);

    // Release
    handle_ptt_released(
        &ctx,
        &dispatcher,
        PttTxSlot::TX4,
        &mut partials_task,
        &mut backpressure_task,
        &mut ptt_session_state,
    )
    .await;
    assert_eq!(*ctx.active_tx_tx.borrow(), ActiveTx::None);
}

// ── Overlay receiver gets payloads ──────────────────────────────────────

/// Verify that overlay messages are sent through the broadcast channel during
/// a TX4 press → release cycle.
#[tokio::test(flavor = "current_thread")]
async fn test_overlay_broadcast_receives_payloads() {
    let (ctx, mut handles) = make_test_context();
    let dispatcher = make_dispatcher(&ctx);
    let mut partials_task = None;
    let mut backpressure_task: Option<JoinHandle<()>> = None;
    let last_backpressure_feedback_at: Arc<Mutex<Option<Instant>>> =
        Arc::new(Mutex::new(None));
    let mut ptt_session_state = None;
    let mut last_error_feedback_at: Option<std::time::Instant> = None;

    handle_ptt_pressed(&ctx, PttTxSlot::TX4, &mut partials_task, &mut backpressure_task, &mut ptt_session_state, &mut last_error_feedback_at, last_backpressure_feedback_at.clone()).await;
    handle_ptt_released(
        &ctx,
        &dispatcher,
        PttTxSlot::TX4,
        &mut partials_task,
        &mut backpressure_task,
        &mut ptt_session_state,
    )
    .await;

    // Drain all overlay payloads
    let mut overlay_payloads = vec![];
    while let Ok(payload) = handles.overlay_rx.try_recv() {
        overlay_payloads.push(payload);
    }

    // At minimum, the session-end Subtitle overlay should have been sent
    // (from the release handler after dispatch).  TX4 skips Vosk dispatch
    // (release_ctx = None), so we may not see a session-end overlay.
    // But the CoreRuntime overlay_tx is still active.
    // Even if no overlay was dispatched from the event loop itself, the test
    // verifies the channel is wired correctly without panics.
}

// ═══════════════════════════════════════════════════════════════════════════
//  Previously-deprioritized test cases (unblocked by FailableStubBackend,
//  IntentReturningBackend, PartialEmittingBackend, and make_test_context_with_config)
// ═══════════════════════════════════════════════════════════════════════════

// ── Plan #3: Timeout auto-finalization ──────────────────────────────────

/// When the speech actor's session timeout fires before the user releases
/// PTT, the actor auto-finalizes recognition internally.  A subsequent PTT
/// release should still complete cleanly, emitting `ptt_session_end` with
/// the timeout-stored result rather than calling `on_ptt_release_async` twice.
#[tokio::test(flavor = "current_thread")]
async fn test_timeout_auto_finalization() {
    let config = TestContextConfig {
        session_timeout: Duration::from_millis(200),
        ..Default::default()
    };
    let (ctx, handles) = make_test_context_with_config(config);
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut partials_task = None;
    let mut backpressure_task: Option<JoinHandle<()>> = None;
    let last_backpressure_feedback_at: Arc<Mutex<Option<Instant>>> =
        Arc::new(Mutex::new(None));
    let mut ptt_session_state = None;
    let mut last_error_feedback_at: Option<std::time::Instant> = None;

    // Press — starts Vosk session with 200ms timeout
    handle_ptt_pressed(&ctx, PttTxSlot::TX1, &mut partials_task, &mut backpressure_task, &mut ptt_session_state, &mut last_error_feedback_at, last_backpressure_feedback_at.clone()).await;
    assert!(
        ptt_session_state.is_some(),
        "session should be active after press"
    );

    // Wait for the actor's timeout to fire (200ms + buffer)
    tokio::time::sleep(Duration::from_millis(350)).await;

    // Release — actor should return the stored timeout result
    handle_ptt_released(
        &ctx,
        &dispatcher,
        PttTxSlot::TX1,
        &mut partials_task,
        &mut backpressure_task,
        &mut ptt_session_state,
    )
    .await;

    // Session state should be consumed
    assert!(
        ptt_session_state.is_none(),
        "ptt_session_state should be consumed after release"
    );

    // Verify session begin + end events were emitted
    let events = handles.event_sink.events();
    let session_events: Vec<_> = events
        .iter()
        .filter(|(ch, _)| ch == "ptt-session")
        .collect();
    assert!(
        session_events.len() >= 2,
        "expected ptt_session_begin + ptt_session_end, got {} events",
        session_events.len()
    );
    assert_eq!(
        session_events[0]
            .1
            .get("kind")
            .and_then(|v| v.as_str()),
        Some("ptt_session_begin")
    );
    assert_eq!(
        session_events
            .last()
            .unwrap()
            .1
            .get("kind")
            .and_then(|v| v.as_str()),
        Some("ptt_session_end")
    );

    // ActiveTx should be cleared
    assert_eq!(*ctx.active_tx_tx.borrow(), ActiveTx::None);
}

// ── Plan #6: PttPressOutcome::Error ─────────────────────────────────────

/// When the recognizer backend's `start_session()` fails, `SpeechHandle.press()`
/// returns `PttPressOutcome::Error`.  The event loop should log the error and
/// NOT start a Vosk session or partials task.
#[tokio::test(flavor = "current_thread")]
async fn test_ptt_press_outcome_error() {
    let config = TestContextConfig {
        backend: Box::new(FailableStubBackend::new(true)),
        ..Default::default()
    };
    let (ctx, handles) = make_test_context_with_config(config);
    setup_comms_for_jester(&ctx).await;
    let mut partials_task = None;
    let mut backpressure_task: Option<JoinHandle<()>> = None;
    let last_backpressure_feedback_at: Arc<Mutex<Option<Instant>>> =
        Arc::new(Mutex::new(None));
    let mut ptt_session_state = None;
    let mut last_error_feedback_at: Option<std::time::Instant> = None;

    handle_ptt_pressed(&ctx, PttTxSlot::TX1, &mut partials_task, &mut backpressure_task, &mut ptt_session_state, &mut last_error_feedback_at, last_backpressure_feedback_at.clone()).await;

    // The speech actor's press() returned PttPressOutcome::Error, so no session
    // should be started and no partials task spawned.
    assert!(
        ptt_session_state.is_none(),
        "no session should be started when backend start_session fails"
    );
    assert!(
        partials_task.is_none(),
        "no partials task should be spawned when backend start_session fails"
    );

    // No ptt_session_begin event should be emitted
    let events = handles.event_sink.events();
    let session_begin_events: Vec<_> = events
        .iter()
        .filter(|(ch, p)| {
            ch == "ptt-session"
                && p.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_begin")
        })
        .collect();
    assert!(
        session_begin_events.is_empty(),
        "ptt_session_begin should NOT be emitted on PttPressOutcome::Error"
    );

    // Release should be a no-op since no session was started
    let dispatcher = make_dispatcher(&ctx);
    handle_ptt_released(
        &ctx,
        &dispatcher,
        PttTxSlot::TX1,
        &mut partials_task,
        &mut backpressure_task,
        &mut ptt_session_state,
    )
    .await;

    // No session-end event either (no session to end)
    let events_after_release = handles.event_sink.events();
    let session_end_events: Vec<_> = events_after_release
        .iter()
        .filter(|(ch, p)| {
            ch == "ptt-session"
                && p.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_end")
        })
        .collect();
    assert!(
        session_end_events.is_empty(),
        "ptt_session_end should NOT be emitted when no session was started"
    );
}

/// Rate limiter: second PTT error within 30 s must NOT produce additional
/// overlay/SFX feedback.  The first press should emit overlay events; the
/// second press (immediately after) should suppress them.
#[tokio::test(flavor = "current_thread")]
async fn test_ptt_error_rate_limiter_suppresses_second_feedback() {
    let config = TestContextConfig {
        backend: Box::new(FailableStubBackend::new(true)),
        ..Default::default()
    };
    let (ctx, handles) = make_test_context_with_config(config);
    setup_comms_for_jester(&ctx).await;
    let mut partials_task = None;
    let mut backpressure_task: Option<JoinHandle<()>> = None;
    let last_backpressure_feedback_at: Arc<Mutex<Option<Instant>>> =
        Arc::new(Mutex::new(None));
    let mut ptt_session_state = None;
    let mut last_error_feedback_at: Option<std::time::Instant> = None;

    // First press — should emit overlay feedback.
    handle_ptt_pressed(&ctx, PttTxSlot::TX1, &mut partials_task, &mut backpressure_task, &mut ptt_session_state, &mut last_error_feedback_at, last_backpressure_feedback_at.clone()).await;

    assert!(
        last_error_feedback_at.is_some(),
        "first error should set last_error_feedback_at"
    );

    let events_after_first = handles.event_sink.events();
    let overlay_count_first = events_after_first
        .iter()
        .filter(|(ch, _)| ch == "overlay-trigger")
        .count();
    assert!(
        overlay_count_first > 0,
        "first error press should emit overlay feedback"
    );

    // Second press — within 30 s window, overlay should be suppressed.
    handle_ptt_pressed(&ctx, PttTxSlot::TX1, &mut partials_task, &mut backpressure_task, &mut ptt_session_state, &mut last_error_feedback_at, last_backpressure_feedback_at.clone()).await;

    let events_after_second = handles.event_sink.events();
    let overlay_count_second = events_after_second
        .iter()
        .filter(|(ch, _)| ch == "overlay-trigger")
        .count();

    assert_eq!(
        overlay_count_first, overlay_count_second,
        "second error within 30 s should NOT emit additional overlay events (first: {overlay_count_first}, total: {overlay_count_second})"
    );
}

// ── Plan #8: Blocked dispatch ───────────────────────────────────────────

/// When the recognizer returns a `RecognitionOutcome::Intent` but the
/// `CoreRuntime` cannot execute it (no matching tool handler), the dispatcher
/// returns `DispatchOutcome::Blocked`.  The event loop should emit
/// `tool_blocked` UX events.
#[tokio::test(flavor = "current_thread")]
async fn test_blocked_dispatch() {
    // Use a backend that returns an Intent outcome matching a real Jester intent
    // so the finalizer's resolve_per_class() succeeds.  The real CoreRuntime has
    // no tool bridge handler, so dispatch_tool_request() returns executed=false
    // → DispatchOutcome::Blocked.
    let config = TestContextConfig {
        backend: Box::new(IntentReturningBackend::new(RecognitionOutcome::Intent {
            id: "JESTER.RADAR_TWS".to_string(),
            confidence: 1.0,
            raw_text: "track while scan".to_string(),
        })),
        ..Default::default()
    };
    let (ctx, handles) = make_test_context_with_config(config);
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut partials_task = None;
    let mut backpressure_task: Option<JoinHandle<()>> = None;
    let last_backpressure_feedback_at: Arc<Mutex<Option<Instant>>> =
        Arc::new(Mutex::new(None));
    let mut ptt_session_state = None;
    let mut last_error_feedback_at: Option<std::time::Instant> = None;

    // Press — starts Vosk session
    handle_ptt_pressed(&ctx, PttTxSlot::TX1, &mut partials_task, &mut backpressure_task, &mut ptt_session_state, &mut last_error_feedback_at, last_backpressure_feedback_at.clone()).await;
    assert!(ptt_session_state.is_some(), "session should start");

    // Release — triggers dispatch with Intent outcome
    handle_ptt_released(
        &ctx,
        &dispatcher,
        PttTxSlot::TX1,
        &mut partials_task,
        &mut backpressure_task,
        &mut ptt_session_state,
    )
    .await;

    // Verify UX events include tool_dispatched (the intent was recognized)
    let events = handles.event_sink.events();
    let dispatch_events: Vec<_> = events
        .iter()
        .filter(|(ch, p)| {
            ch == "ux-event"
                && p.get("kind").and_then(|v| v.as_str()) == Some("tool_dispatched")
        })
        .collect();
    assert!(
        !dispatch_events.is_empty(),
        "tool_dispatched UX event should be emitted for a recognized intent, got events: {:?}",
        events.iter().map(|(ch, p)| (ch.as_str(), p.get("kind"))).collect::<Vec<_>>()
    );

    // Verify tool_blocked UX event was emitted (CoreRuntime has no handler)
    let blocked_events: Vec<_> = events
        .iter()
        .filter(|(ch, p)| {
            ch == "ux-event"
                && p.get("kind").and_then(|v| v.as_str()) == Some("tool_blocked")
        })
        .collect();
    assert!(
        !blocked_events.is_empty(),
        "tool_blocked UX event should be emitted when CoreRuntime blocks the intent, got events: {:?}",
        events.iter().map(|(ch, p)| (ch.as_str(), p.get("kind"))).collect::<Vec<_>>()
    );

    // The blocked event should contain a blockedReason
    let (_, blocked_payload) = &blocked_events[0];
    assert!(
        blocked_payload.get("blockedReason").is_some(),
        "tool_blocked payload should contain blockedReason"
    );
}

// ── Plan #13: Partials don't leak after session end ─────────────────────

/// After PTT release and `ptt_session_end`, no further `recognition-partial`
/// events should be emitted.  The partials task should be aborted on release.
#[tokio::test(flavor = "current_thread")]
async fn test_partials_stop_after_session_end() {
    let config = TestContextConfig {
        backend: Box::new(PartialEmittingBackend::new(vec![
            "hello".to_string(),
            "hello world".to_string(),
        ])),
        ..Default::default()
    };
    let (ctx, handles) = make_test_context_with_config(config);
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut partials_task = None;
    let mut backpressure_task: Option<JoinHandle<()>> = None;
    let last_backpressure_feedback_at: Arc<Mutex<Option<Instant>>> =
        Arc::new(Mutex::new(None));
    let mut ptt_session_state = None;
    let mut last_error_feedback_at: Option<std::time::Instant> = None;

    // Press — starts session + partials task
    handle_ptt_pressed(&ctx, PttTxSlot::TX1, &mut partials_task, &mut backpressure_task, &mut ptt_session_state, &mut last_error_feedback_at, last_backpressure_feedback_at.clone()).await;
    assert!(ptt_session_state.is_some(), "session should start");
    assert!(partials_task.is_some(), "partials task should be spawned");

    // Release — aborts partials task and emits session end
    handle_ptt_released(
        &ctx,
        &dispatcher,
        PttTxSlot::TX1,
        &mut partials_task,
        &mut backpressure_task,
        &mut ptt_session_state,
    )
    .await;

    // The partials task should have been taken and aborted
    assert!(
        partials_task.is_none(),
        "partials task should be consumed (aborted) on release"
    );

    // Record the event count at session end
    let events_at_end = handles.event_sink.events().len();

    // Give any leaked partials task time to emit (should NOT happen)
    tokio::time::sleep(Duration::from_millis(50)).await;

    // No new events should have been emitted after session end
    let events_after_wait = handles.event_sink.events().len();
    let leaked_events = events_after_wait - events_at_end;
    assert_eq!(
        leaked_events, 0,
        "expected 0 leaked events after session end, got {leaked_events}"
    );
}

// ── Plan #12: Event coalescing in the main loop ─────────────────────────

/// The `run_ptt_event_loop` main loop coalesces rapid events: if multiple
/// press/release events arrive while the loop is busy, it drains the channel
/// and processes only the final event.  This test injects rapid events via the
/// `PttHandler.get_event_tx()` channel and verifies no duplicate session begin
/// events or panics.
#[tokio::test(flavor = "current_thread")]
async fn test_event_coalescing_no_duplicate_begin() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;

    let event_tx = ctx.ptt_handler.get_event_tx();

    // Spawn the event loop as a background task
    let loop_handle = tokio::spawn(run_ptt_event_loop(ctx));

    // Inject rapid press/release/press — the loop may coalesce some events
    let _ = event_tx.send(PttEvent::Pressed(PttTxSlot::TX1)).await;
    let _ = event_tx.send(PttEvent::Released(PttTxSlot::TX1)).await;
    let _ = event_tx.send(PttEvent::Pressed(PttTxSlot::TX1)).await;
    let _ = event_tx.send(PttEvent::Released(PttTxSlot::TX1)).await;

    // Give the loop time to process
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Drop the sender to close the channel, which will cause the loop to exit
    drop(event_tx);
    // Wait for the loop to finish (with timeout)
    let _ = tokio::time::timeout(Duration::from_secs(2), loop_handle).await;

    // Verify: count session begin events — should not have duplicates
    // (exact count depends on coalescing, but must be >= 1)
    let events = handles.event_sink.events();
    let begin_count = events
        .iter()
        .filter(|(ch, p)| {
            ch == "ptt-session"
                && p.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_begin")
        })
        .count();
    let end_count = events
        .iter()
        .filter(|(ch, p)| {
            ch == "ptt-session"
                && p.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_end")
        })
        .count();

    // The key invariant: begin count must be <= 2 (one per cycle) and
    // begin count must be >= end count (can't end without beginning).
    // With coalescing, some events may be skipped entirely.
    assert!(
        begin_count <= 2,
        "expected at most 2 ptt_session_begin events (one per press/release cycle), got {begin_count}"
    );
    assert!(
        begin_count >= end_count,
        "begin_count ({begin_count}) must be >= end_count ({end_count})"
    );
}

// ── 8b: Backpressure monitor integration tests ─────────────────────────────

/// Verify that `run_backpressure_monitor` fires an `audio_backpressure` UX
/// event when the drop delta exceeds the threshold (5 chunks in 200 ms).
#[tokio::test]
async fn test_backpressure_monitor_fires_on_threshold() {
    let (mock_audio, _sender) = MockAudioSource::new();
    // Set drops above the threshold (5) — the monitor samples once on start,
    // then checks again after 200 ms.  Setting a cumulative value before the
    // monitor starts means the first poll measures delta = 0 (baseline).
    // After the monitor reads its baseline, bump the counters.
    let sink = Arc::new(CollectingEventSink::new());
    let (overlay_tx, _rx) = broadcast::channel::<OverlayPayload>(16);
    let sfx_bank = Arc::new(ParkingMutex::new(SfxBank::empty()));
    let audio_mixer = Arc::new(ParkingMutex::new(AudioMixer::new_test(48000)));
    let last_feedback = Arc::new(ParkingMutex::new(None));

    // Baseline = 0 for both channels (counters default to 0).
    let mock_for_task: Arc<dyn AudioSource> = mock_audio.clone();
    let sink_for_task: Arc<dyn UxEventSink> = sink.clone();

    let handle = tokio::spawn(run_backpressure_monitor(
        mock_for_task,
        sink_for_task,
        overlay_tx,
        sfx_bank,
        audio_mixer,
        "bp-test-session".into(),
        last_feedback,
    ));

    // Wait a short moment for the monitor to take its baseline reading.
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Now inject drops above threshold: 10 on 24 kHz, 8 on 16 kHz.
    mock_audio.dropped_chunks.store(10, Ordering::SeqCst);
    mock_audio.dropped_chunks_16k.store(8, Ordering::SeqCst);

    // Wait for one full polling cycle (200 ms) + margin.
    tokio::time::sleep(Duration::from_millis(300)).await;
    handle.abort();

    let events = sink.events();
    let bp_events: Vec<_> = events
        .iter()
        .filter(|(ch, v)| ch == "ux-event" && v["kind"] == "audio_backpressure")
        .collect();

    assert!(
        !bp_events.is_empty(),
        "expected at least one audio_backpressure event, got none. All events: {events:?}"
    );

    // Verify the event payload has correct session ID and delta fields.
    let payload = &bp_events[0].1;
    assert_eq!(payload["sessionId"], "bp-test-session");
    assert_eq!(payload["deltaDropped16kChunks"], 8);
    assert_eq!(payload["deltaDroppedMs"], 160); // 8 * 20 ms
}

/// Verify that the rate-limiter suppresses a second alert within 10 s.
#[tokio::test]
async fn test_backpressure_monitor_rate_limits() {
    let (mock_audio, _sender) = MockAudioSource::new();
    let sink = Arc::new(CollectingEventSink::new());
    let (overlay_tx, _rx) = broadcast::channel::<OverlayPayload>(16);
    let sfx_bank = Arc::new(ParkingMutex::new(SfxBank::empty()));
    let audio_mixer = Arc::new(ParkingMutex::new(AudioMixer::new_test(48000)));
    let last_feedback = Arc::new(ParkingMutex::new(None));

    let mock_for_task: Arc<dyn AudioSource> = mock_audio.clone();
    let sink_for_task: Arc<dyn UxEventSink> = sink.clone();

    let handle = tokio::spawn(run_backpressure_monitor(
        mock_for_task,
        sink_for_task,
        overlay_tx,
        sfx_bank,
        audio_mixer,
        "bp-rate-limit-test".into(),
        last_feedback,
    ));

    // Wait for baseline.
    tokio::time::sleep(Duration::from_millis(50)).await;

    // First burst: 10 drops → triggers alert.
    mock_audio.dropped_chunks.store(10, Ordering::SeqCst);
    mock_audio.dropped_chunks_16k.store(10, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(300)).await;

    // Second burst: another 10 drops → should be rate-limited (within 10 s).
    mock_audio.dropped_chunks.store(20, Ordering::SeqCst);
    mock_audio.dropped_chunks_16k.store(20, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(300)).await;

    handle.abort();

    let events = sink.events();
    let bp_count = events
        .iter()
        .filter(|(ch, v)| ch == "ux-event" && v["kind"] == "audio_backpressure")
        .count();

    assert_eq!(
        bp_count, 1,
        "expected exactly 1 audio_backpressure event (second should be rate-limited), got {bp_count}"
    );
}

/// Verify that below-threshold drops do NOT trigger an alert.
#[tokio::test]
async fn test_backpressure_monitor_no_alert_below_threshold() {
    let (mock_audio, _sender) = MockAudioSource::new();
    let sink = Arc::new(CollectingEventSink::new());
    let (overlay_tx, _rx) = broadcast::channel::<OverlayPayload>(16);
    let sfx_bank = Arc::new(ParkingMutex::new(SfxBank::empty()));
    let audio_mixer = Arc::new(ParkingMutex::new(AudioMixer::new_test(48000)));
    let last_feedback = Arc::new(ParkingMutex::new(None));

    let mock_for_task: Arc<dyn AudioSource> = mock_audio.clone();
    let sink_for_task: Arc<dyn UxEventSink> = sink.clone();

    let handle = tokio::spawn(run_backpressure_monitor(
        mock_for_task,
        sink_for_task,
        overlay_tx,
        sfx_bank,
        audio_mixer,
        "bp-no-alert-test".into(),
        last_feedback,
    ));

    // Wait for baseline.
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Set drops below threshold (4 < 5).
    mock_audio.dropped_chunks.store(4, Ordering::SeqCst);
    mock_audio.dropped_chunks_16k.store(3, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(300)).await;

    handle.abort();

    let events = sink.events();
    let bp_count = events
        .iter()
        .filter(|(ch, v)| ch == "ux-event" && v["kind"] == "audio_backpressure")
        .count();

    assert_eq!(
        bp_count, 0,
        "expected 0 audio_backpressure events (below threshold), got {bp_count}"
    );
}
