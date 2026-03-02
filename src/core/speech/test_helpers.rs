//! Shared test infrastructure for the speech recognition module.
//!
//! Contains [`MockBackend`], [`MockState`], [`SlowBackend`], [`CapturingBackend`],
//! [`ConfigurableBackend`], catalog factories, and utility functions used
//! across `actor`, `orchestrator`, `finalizer`, `agent_audio_router`, and
//! PTT event loop tests.
//!
//! # Working Directory Requirement
//!
//! [`make_speech_handle`] and [`make_speech_handle_with_backend`] call
//! `IntentCatalog::load(Path::new("intent_definitions"))` and
//! `RecipientResolver::load(Path::new("intent_definitions"))`.
//! These helpers require tests to run from the repository root (i.e.,
//! `cargo test` invoked from `D:/workspace/jarvis`). They will panic with a
//! descriptive message if the working directory is incorrect.

use std::collections::VecDeque;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use std::{fs, io};

use async_trait::async_trait;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::core::intents::catalog::IntentCatalog;
use crate::core::speech::actor::SpeechHandle;
use crate::core::speech::grammar::GrammarManager;
use crate::core::speech::orchestrator::RecognitionOrchestrator;
use crate::core::speech::recipient_resolver::RecipientResolver;
use crate::core::speech::{
    AudioChunk, BackendHealthStatus, FallbackRequest, RecognitionOutcome, RecognizerBackend,
    SessionConfig, SessionHandle,
};

/// Build and block on a one-shot tokio current-thread runtime.
pub fn run_async<F>(future: F) -> F::Output
where
    F: Future,
{
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("failed to build test runtime")
        .block_on(future)
}

/// Shared mutable state for [`MockBackend`].
pub struct MockState {
    pub next_handle: AtomicU64,
    pub end_calls: Mutex<Vec<SessionHandle>>,
    pub outcomes: Mutex<VecDeque<Result<RecognitionOutcome, String>>>,
    pub partial_results: Mutex<VecDeque<String>>,
    pub swap_results: Mutex<VecDeque<Result<(), String>>>,
}

impl MockState {
    pub fn new(outcomes: Vec<Result<RecognitionOutcome, String>>) -> Self {
        Self {
            next_handle: AtomicU64::new(1),
            end_calls: Mutex::new(Vec::new()),
            outcomes: Mutex::new(outcomes.into()),
            partial_results: Mutex::new(VecDeque::new()),
            swap_results: Mutex::new(VecDeque::new()),
        }
    }
}

/// In-memory mock implementing [`RecognizerBackend`] for deterministic tests.
pub struct MockBackend {
    pub state: Arc<MockState>,
}

#[async_trait]
impl RecognizerBackend for MockBackend {
    async fn start_session(&self, _config: SessionConfig) -> Result<SessionHandle, String> {
        Ok(SessionHandle::new(
            self.state.next_handle.fetch_add(1, Ordering::SeqCst),
        ))
    }

    fn push_audio(&self, _session: &SessionHandle, _chunk: &AudioChunk) -> Result<(), String> {
        Ok(())
    }

    async fn end_session(&self, session: SessionHandle) -> Result<RecognitionOutcome, String> {
        self.state.end_calls.lock().unwrap().push(session);
        self.state
            .outcomes
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| {
                Ok(RecognitionOutcome::Unknown {
                    raw_text: "default".to_string(),
                })
            })
    }

    async fn partial_result(&self, _session: &SessionHandle) -> Result<String, String> {
        Ok(self
            .state
            .partial_results
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_default())
    }

    async fn swap_grammar(
        &self,
        _session: &SessionHandle,
        _grammar_json: &str,
    ) -> Result<(), String> {
        self.state
            .swap_results
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Ok(()))
    }
}

/// Create a unique temp directory for test intent definitions.
pub fn unique_test_dir() -> PathBuf {
    std::env::temp_dir().join(format!("jarvis-test-helpers-{}", Uuid::new_v4()))
}

/// Write a JSON file to a directory, creating it if needed.
fn write_intent_file(dir: &std::path::Path, name: &str, content: &str) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    fs::write(dir.join(name), content)
}

/// Single-class ATC catalog with one intent ("request takeoff").
pub fn load_test_catalog() -> Arc<IntentCatalog> {
    let dir = unique_test_dir();
    write_intent_file(
        &dir,
        "atc.json",
        r#"{
  "recipient_class": "ATC",
  "intents": [
    {
      "id": "COMMS.ATC_REQUEST_TAKEOFF",
      "description": "request takeoff",
      "phrases": ["request takeoff"],
      "vaicom_slug": "wMsgLeaderRequestTakeOff"
    }
  ]
}"#,
    )
    .expect("write atc.json");

    let catalog = IntentCatalog::load(&dir).expect("load test catalog");
    let _ = fs::remove_dir_all(&dir);
    Arc::new(catalog)
}

/// ATC catalog with a plain intent + a parameterized TUNE_RADIO intent.
pub fn load_test_catalog_with_parameter() -> Arc<IntentCatalog> {
    let dir = unique_test_dir();
    write_intent_file(
        &dir,
        "atc.json",
        r#"{
  "recipient_class": "ATC",
  "intents": [
    {
      "id": "COMMS.ATC_REQUEST_TAKEOFF",
      "description": "request takeoff",
      "phrases": ["request takeoff"],
      "vaicom_slug": "wMsgLeaderRequestTakeOff"
    },
    {
      "id": "COMMS.ATC_TUNE_RADIO",
      "description": "tune radio to frequency",
      "phrases": ["tune radio"],
      "parameter_grammar": ["one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "zero", "niner", "point", "[unk]"],
      "vaicom_slug": null
    }
  ]
}"#,
    )
    .expect("write atc.json");

    let catalog = IntentCatalog::load(&dir).expect("load test catalog with parameter");
    let _ = fs::remove_dir_all(&dir);
    Arc::new(catalog)
}

/// Multi-class catalog with ATC + AWACS intents for universal-mode tests.
pub fn load_universal_test_catalog() -> Arc<IntentCatalog> {
    let dir = unique_test_dir();

    write_intent_file(
        &dir,
        "atc.json",
        r#"{
  "recipient_class": "ATC",
  "intents": [
    {
      "id": "COMMS.ATC_REQUEST_TAKEOFF",
      "description": "request takeoff",
      "phrases": ["request takeoff"],
      "vaicom_slug": "wMsgLeaderRequestTakeOff"
    }
  ]
}"#,
    )
    .expect("write atc.json");

    write_intent_file(
        &dir,
        "awacs.json",
        r#"{
  "recipient_class": "AWACS",
  "intents": [
    {
      "id": "COMMS.AWACS_PICTURE",
      "description": "request picture",
      "phrases": ["request picture"],
      "vaicom_slug": null
    },
    {
      "id": "COMMS.AWACS_BOGEY_DOPE",
      "description": "bogey dope",
      "phrases": ["bogey dope"],
      "vaicom_slug": null
    }
  ]
}"#,
    )
    .expect("write awacs.json");

    let catalog = IntentCatalog::load(&dir).expect("load universal test catalog");
    let _ = fs::remove_dir_all(&dir);
    Arc::new(catalog)
}

/// Catalog with overlapping phrase lengths for greedy-stem guard tests.
pub fn load_greedy_stem_guard_catalog() -> Arc<IntentCatalog> {
    let dir = unique_test_dir();
    write_intent_file(
        &dir,
        "atc.json",
        r#"{
  "recipient_class": "ATC",
  "intents": [
    {
      "id": "COMMS.ATC_REQUEST",
      "description": "request (single word)",
      "phrases": ["request"],
      "vaicom_slug": null
    },
    {
      "id": "COMMS.ATC_REQUEST_TAKEOFF",
      "description": "request takeoff",
      "phrases": ["request takeoff"],
      "vaicom_slug": "wMsgLeaderRequestTakeOff"
    }
  ]
}"#,
    )
    .expect("write atc.json");

    let catalog = IntentCatalog::load(&dir).expect("load greedy stem guard catalog");
    let _ = fs::remove_dir_all(&dir);
    Arc::new(catalog)
}

/// Build a [`GrammarManager`] from a catalog.
pub fn make_grammar_manager(catalog: Arc<IntentCatalog>) -> Arc<GrammarManager> {
    Arc::new(GrammarManager::new(catalog))
}

// ── Shared mock backends for actor and orchestrator tests ────────────────────

/// A backend whose [`RecognizerBackend::push_audio`] blocks for a configurable
/// duration, simulating a slow (e.g., CPU-bound) backend implementation.
///
/// **Note:** The sleep is intentionally blocking (`std::thread::sleep`) to
/// mimic a backend that violates the non-blocking contract and to drive
/// overload tests in [`SpeechHandle::push_audio_chunk_24k`].
pub struct SlowBackend {
    pub next_handle: AtomicU64,
    pub push_delay: Duration,
}

impl SlowBackend {
    pub fn new(push_delay: Duration) -> Self {
        Self {
            next_handle: AtomicU64::new(1),
            push_delay,
        }
    }
}

#[async_trait]
impl RecognizerBackend for SlowBackend {
    async fn start_session(&self, _config: SessionConfig) -> Result<SessionHandle, String> {
        Ok(SessionHandle::new(
            self.next_handle.fetch_add(1, Ordering::SeqCst),
        ))
    }

    fn push_audio(&self, _session: &SessionHandle, _chunk: &AudioChunk) -> Result<(), String> {
        if !self.push_delay.is_zero() {
            thread::sleep(self.push_delay);
        }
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

/// A backend that records every [`SessionConfig`] passed to
/// [`RecognizerBackend::start_session`], allowing tests to inspect what grammar
/// and configuration was used.
pub struct CapturingBackend {
    pub next_handle: AtomicU64,
    pub sessions: Arc<Mutex<Vec<SessionConfig>>>,
}

impl CapturingBackend {
    pub fn new(sessions: Arc<Mutex<Vec<SessionConfig>>>) -> Self {
        Self {
            next_handle: AtomicU64::new(1),
            sessions,
        }
    }
}

#[async_trait]
impl RecognizerBackend for CapturingBackend {
    async fn start_session(&self, config: SessionConfig) -> Result<SessionHandle, String> {
        self.sessions
            .lock()
            .expect("sessions mutex poisoned")
            .push(config);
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

/// A backend that returns a pre-configured [`RecognitionOutcome`] from
/// [`RecognizerBackend::end_session`], allowing tests to drive specific
/// finalization paths without a real recognizer.
pub struct ConfigurableBackend {
    pub next_handle: AtomicU64,
    pub outcome: RecognitionOutcome,
}

impl ConfigurableBackend {
    pub fn new(outcome: RecognitionOutcome) -> Self {
        Self {
            next_handle: AtomicU64::new(1),
            outcome,
        }
    }
}

#[async_trait]
impl RecognizerBackend for ConfigurableBackend {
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
        Ok(self.outcome.clone())
    }
}

/// Backend that always returns `Unavailable` from `health_check()`.
///
/// Used to verify that the health-check plumbing (actor → orchestrator → backend)
/// surfaces failures correctly, and that startup error composition works.
pub struct FailingHealthBackend {
    pub reason: String,
    #[allow(dead_code)]
    next_handle: AtomicU64,
}

impl FailingHealthBackend {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            next_handle: AtomicU64::new(1),
        }
    }
}

#[async_trait]
impl RecognizerBackend for FailingHealthBackend {
    async fn start_session(&self, _config: SessionConfig) -> Result<SessionHandle, String> {
        Err(self.reason.clone())
    }

    fn push_audio(&self, _session: &SessionHandle, _chunk: &AudioChunk) -> Result<(), String> {
        Err(self.reason.clone())
    }

    async fn swap_grammar(
        &self,
        _session: &SessionHandle,
        _grammar_json: &str,
    ) -> Result<(), String> {
        Err(self.reason.clone())
    }

    async fn partial_result(&self, _session: &SessionHandle) -> Result<String, String> {
        Err(self.reason.clone())
    }

    async fn end_session(&self, _session: SessionHandle) -> Result<RecognitionOutcome, String> {
        Err(self.reason.clone())
    }

    async fn health_check(&self) -> BackendHealthStatus {
        BackendHealthStatus::Unavailable {
            reason: self.reason.clone(),
        }
    }
}

/// Build a [`SpeechHandle`] backed by a [`SlowBackend`] with the given push delay.
///
/// Requires the test to run from the repository root — see module-level doc.
pub fn make_speech_handle(push_delay: Duration) -> SpeechHandle {
    let backend: Box<dyn RecognizerBackend> = Box::new(SlowBackend::new(push_delay));
    make_speech_handle_with_backend(backend)
}

/// Build a [`SpeechHandle`] backed by an arbitrary [`RecognizerBackend`].
///
/// Loads `IntentCatalog` and `RecipientResolver` from `intent_definitions/`
/// relative to the current working directory.
///
/// Requires the test to run from the repository root — see module-level doc.
pub fn make_speech_handle_with_backend(backend: Box<dyn RecognizerBackend>) -> SpeechHandle {
    make_speech_handle_with_backend_and_timeout(backend, Duration::from_secs(20))
}

/// Build a [`SpeechHandle`] backed by an arbitrary [`RecognizerBackend`] with
/// a custom session timeout.
///
/// Useful for timeout-behavior tests that need a short timeout without waiting
/// the default 20 seconds.
///
/// Requires the test to run from the repository root — see module-level doc.
pub fn make_speech_handle_with_backend_and_timeout(
    backend: Box<dyn RecognizerBackend>,
    session_timeout: Duration,
) -> SpeechHandle {
    let catalog = Arc::new(
        IntentCatalog::load(Path::new("intent_definitions"))
            .expect("intent catalog should load — run tests from the repository root"),
    );
    let grammar_manager = Arc::new(GrammarManager::new(catalog.clone()));
    let resolver = RecipientResolver::load(Path::new("intent_definitions"))
        .expect("recipient resolver should load — run tests from the repository root");
    let (fallback_tx, _fallback_rx) = mpsc::channel::<FallbackRequest>(8);
    let orchestrator = RecognitionOrchestrator::with_resolver(
        catalog,
        backend,
        fallback_tx,
        grammar_manager.clone(),
        resolver,
    );

    // Sender intentionally dropped: when all senders are dropped, recv() returns
    // None, and tokio select! with `Some(x) = rx.recv()` permanently disables
    // the arm. These tests only exercise control flow (press/release/timeout),
    // so the 16k path being disabled is correct.
    let (_audio_tx_16k, audio_rx_16k) = mpsc::channel::<Vec<i16>>(256);
    SpeechHandle::new(orchestrator, grammar_manager, session_timeout, audio_rx_16k)
}
