//! Shared test infrastructure for the speech recognition module.
//!
//! Contains [`MockBackend`], [`MockState`], catalog factories, and utility
//! functions used across `orchestrator`, `finalizer`, and `fallback_router` tests.

use std::collections::VecDeque;
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::{fs, io};

use async_trait::async_trait;
use uuid::Uuid;

use crate::core::intents::catalog::IntentCatalog;
use crate::core::speech::grammar::GrammarManager;
use crate::core::speech::{
    AudioChunk, RecognitionOutcome, RecognizerBackend, SessionConfig, SessionHandle,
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
