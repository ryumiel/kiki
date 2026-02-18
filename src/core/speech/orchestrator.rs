use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use log::{error, warn};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::core::intents::catalog::IntentCatalog;
use crate::core::speech::audio_buffer::AudioDualBuffer;
use crate::core::speech::{
    AudioChunk, FallbackContext, RecipientClass, RecognitionOutcome, RecognizerBackend,
    SessionConfig, SessionHandle,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecognitionResult {
    Dispatched(String),
    Fallback,
    Error(String),
}

#[derive(Debug, Clone)]
pub struct FallbackRequest {
    pub audio_samples: Vec<i16>,
    pub context: FallbackContext,
}

struct ActiveSession {
    handle: SessionHandle,
    context: FallbackContext,
    audio_buffer: AudioDualBuffer,
}

pub struct RecognitionOrchestrator {
    catalog: Arc<IntentCatalog>,
    backend: Box<dyn RecognizerBackend>,
    fallback_tx: mpsc::Sender<FallbackRequest>,
    active_session: Option<ActiveSession>,
}

impl RecognitionOrchestrator {
    pub fn new(
        catalog: Arc<IntentCatalog>,
        backend: Box<dyn RecognizerBackend>,
        fallback_tx: mpsc::Sender<FallbackRequest>,
    ) -> Self {
        Self {
            catalog,
            backend,
            fallback_tx,
            active_session: None,
        }
    }

    pub fn on_ptt_start(
        &mut self,
        recipient_class: RecipientClass,
        grammar_json: String,
    ) -> Result<(), String> {
        self.drop_active_session();

        let session_id = Uuid::new_v4().to_string();
        let handle = self.backend.start_session(SessionConfig {
            grammar_id: recipient_class,
            session_id: session_id.clone(),
            grammar_json,
        })?;

        self.active_session = Some(ActiveSession {
            handle,
            context: FallbackContext {
                session_id,
                recipient_class,
            },
            audio_buffer: AudioDualBuffer::new(),
        });

        Ok(())
    }

    pub fn on_audio_chunk_24k(&mut self, samples: &[i16]) {
        let Some(session) = self.active_session.as_mut() else {
            return;
        };

        if samples.is_empty() {
            return;
        }

        session.audio_buffer.push_chunk_24k(samples);

        for samples_16k in session.audio_buffer.take_16k_chunks() {
            if samples_16k.is_empty() {
                continue;
            }

            let chunk = AudioChunk {
                samples: samples_16k,
                timestamp_ms: now_ms(),
            };

            if let Err(err) = self.backend.push_audio(&session.handle, &chunk) {
                error!("[speech::orchestrator] push_audio failed: {err}");
            }
        }
    }

    pub fn on_ptt_release(&mut self) -> RecognitionResult {
        let Some(session) = self.active_session.take() else {
            return RecognitionResult::Error("no active recognition session".to_string());
        };

        let ActiveSession {
            handle,
            context,
            mut audio_buffer,
        } = session;

        let outcome = match self.backend.end_session(handle) {
            Ok(outcome) => outcome,
            Err(err) => {
                error!("[speech::orchestrator] end_session failed: {err}");
                self.send_fallback(audio_buffer.drain_24k_buffer(), context);
                return RecognitionResult::Error(err);
            }
        };

        match outcome {
            RecognitionOutcome::Intent { id, raw_text, .. } => {
                if let Some(intent_id) = self
                    .catalog
                    .resolve_phrase(context.recipient_class, raw_text.trim())
                {
                    RecognitionResult::Dispatched(intent_id.to_string())
                } else if let Some(intent_id) =
                    self.catalog.resolve_phrase(context.recipient_class, &id)
                {
                    RecognitionResult::Dispatched(intent_id.to_string())
                } else {
                    self.send_fallback(audio_buffer.drain_24k_buffer(), context);
                    RecognitionResult::Fallback
                }
            }
            RecognitionOutcome::Unknown { .. }
            | RecognitionOutcome::Timeout
            | RecognitionOutcome::Overloaded => {
                self.send_fallback(audio_buffer.drain_24k_buffer(), context);
                RecognitionResult::Fallback
            }
            RecognitionOutcome::Error(msg) => {
                error!("[speech::orchestrator] recognizer error: {msg}");
                self.send_fallback(audio_buffer.drain_24k_buffer(), context);
                RecognitionResult::Error(msg)
            }
        }
    }

    fn drop_active_session(&mut self) {
        let Some(session) = self.active_session.take() else {
            return;
        };

        if let Err(err) = self.backend.end_session(session.handle) {
            warn!("[speech::orchestrator] failed to drop stale session: {err}");
        }
    }

    fn send_fallback(&self, audio_samples: Vec<i16>, context: FallbackContext) {
        let request = FallbackRequest {
            audio_samples,
            context,
        };
        if let Err(err) = self.fallback_tx.try_send(request) {
            warn!("[speech::orchestrator] fallback enqueue failed: {err}");
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    use super::*;

    struct MockState {
        next_handle: AtomicU64,
        end_calls: Mutex<Vec<SessionHandle>>,
        outcomes: Mutex<VecDeque<Result<RecognitionOutcome, String>>>,
    }

    impl MockState {
        fn new(outcomes: Vec<Result<RecognitionOutcome, String>>) -> Self {
            Self {
                next_handle: AtomicU64::new(1),
                end_calls: Mutex::new(Vec::new()),
                outcomes: Mutex::new(outcomes.into()),
            }
        }
    }

    struct MockBackend {
        state: Arc<MockState>,
    }

    impl RecognizerBackend for MockBackend {
        fn start_session(&self, _config: SessionConfig) -> Result<SessionHandle, String> {
            Ok(SessionHandle::new(
                self.state.next_handle.fetch_add(1, Ordering::SeqCst),
            ))
        }

        fn push_audio(&self, _session: &SessionHandle, _chunk: &AudioChunk) -> Result<(), String> {
            Ok(())
        }

        fn end_session(&self, session: SessionHandle) -> Result<RecognitionOutcome, String> {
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
    }

    fn load_test_catalog() -> Arc<IntentCatalog> {
        let dir = unique_test_dir();
        fs::create_dir_all(&dir).expect("create temp intent dir");
        let file = dir.join("atc.json");
        fs::write(
            &file,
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
        .expect("write temp intent definition");

        let catalog = IntentCatalog::load(&dir).expect("load temp catalog");
        let _ = fs::remove_dir_all(&dir);
        Arc::new(catalog)
    }

    fn unique_test_dir() -> PathBuf {
        std::env::temp_dir().join(format!("jarvis-orchestrator-test-{}", Uuid::new_v4()))
    }

    #[test]
    fn fallback_integration_on_unknown_outcome_enqueues_request_with_24k_audio() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Unknown {
            raw_text: "garbled".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel::<FallbackRequest>(4);

        let mut orchestrator = RecognitionOrchestrator::new(catalog, backend, fallback_tx);
        let audio_samples = vec![11, 22, -33, 44, -55, 66, 77, -88];
        orchestrator
            .on_ptt_start(
                RecipientClass::ATC,
                "[\"request takeoff\",\"[unk]\"]".to_string(),
            )
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&audio_samples);

        let result = orchestrator.on_ptt_release();
        assert_eq!(result, RecognitionResult::Fallback);

        let fallback = fallback_rx
            .try_recv()
            .expect("fallback request should be enqueued");
        assert_eq!(fallback.audio_samples, audio_samples);
        assert_eq!(fallback.context.recipient_class, RecipientClass::ATC);
        assert!(
            !fallback.context.session_id.is_empty(),
            "session id should be set"
        );
        assert!(
            fallback_rx.try_recv().is_err(),
            "exactly one fallback request should be enqueued"
        );
    }

    #[test]
    fn fallback_integration_on_overloaded_outcome_triggers_fallback() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Overloaded)]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel::<FallbackRequest>(4);

        let mut orchestrator = RecognitionOrchestrator::new(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::Tanker, "[]".to_string())
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[1, 2, 3, 4]);

        let result = orchestrator.on_ptt_release();
        assert_eq!(result, RecognitionResult::Fallback);

        let fallback = fallback_rx
            .try_recv()
            .expect("fallback request should be enqueued");
        assert_eq!(fallback.context.recipient_class, RecipientClass::Tanker);
    }

    #[test]
    fn fallback_integration_on_timeout_outcome_triggers_fallback() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Timeout)]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel::<FallbackRequest>(4);

        let mut orchestrator = RecognitionOrchestrator::new(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::AWACS, "[]".to_string())
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[10, 20, 30, 40]);

        let result = orchestrator.on_ptt_release();
        assert_eq!(result, RecognitionResult::Fallback);

        let fallback = fallback_rx
            .try_recv()
            .expect("fallback request should be enqueued");
        assert_eq!(fallback.context.recipient_class, RecipientClass::AWACS);
    }

    #[test]
    fn fallback_integration_no_fallback_on_intent_outcome() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "COMMS.ATC_REQUEST_TAKEOFF".to_string(),
            confidence: 0.95,
            raw_text: "request takeoff".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel::<FallbackRequest>(4);

        let mut orchestrator = RecognitionOrchestrator::new(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(
                RecipientClass::ATC,
                "[\"request takeoff\",\"[unk]\"]".to_string(),
            )
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[3, 6, 9, 12]);

        let result = orchestrator.on_ptt_release();
        assert_eq!(
            result,
            RecognitionResult::Dispatched("COMMS.ATC_REQUEST_TAKEOFF".to_string())
        );
        assert!(
            fallback_rx.try_recv().is_err(),
            "fallback channel should stay empty for resolved intent"
        );
    }

    #[test]
    fn intent_outcome_dispatches_resolved_id() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "ignored-by-orchestrator".to_string(),
            confidence: 0.9,
            raw_text: "request takeoff".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel(4);

        let mut orchestrator = RecognitionOrchestrator::new(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(
                RecipientClass::ATC,
                "[\"request takeoff\",\"[unk]\"]".to_string(),
            )
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[0i16; 24]);

        let result = orchestrator.on_ptt_release();

        assert_eq!(
            result,
            RecognitionResult::Dispatched("COMMS.ATC_REQUEST_TAKEOFF".to_string())
        );
    }

    #[test]
    fn unknown_outcome_triggers_fallback_enqueue() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Unknown {
            raw_text: "garbled text".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);

        let mut orchestrator = RecognitionOrchestrator::new(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(
                RecipientClass::ATC,
                "[\"request takeoff\",\"[unk]\"]".to_string(),
            )
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[1, 2, 3, 4, 5, 6]);

        let result = orchestrator.on_ptt_release();
        assert_eq!(result, RecognitionResult::Fallback);

        let fallback = fallback_rx
            .try_recv()
            .expect("fallback request should be enqueued");
        assert_eq!(fallback.context.recipient_class, RecipientClass::ATC);
        assert_eq!(fallback.audio_samples, vec![1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn second_ptt_start_drops_previous_session() {
        let state = Arc::new(MockState::new(vec![
            Ok(RecognitionOutcome::Unknown {
                raw_text: "stale session dropped".to_string(),
            }),
            Ok(RecognitionOutcome::Unknown {
                raw_text: "released current session".to_string(),
            }),
        ]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel(4);

        let mut orchestrator = RecognitionOrchestrator::new(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[]".to_string())
            .expect("first session start");
        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[]".to_string())
            .expect("second session start");

        let _ = orchestrator.on_ptt_release();

        let end_calls = state.end_calls.lock().unwrap().clone();
        assert_eq!(
            end_calls.len(),
            2,
            "expected stale + active end_session calls"
        );
        assert_eq!(end_calls[0], SessionHandle::new(1));
        assert_eq!(end_calls[1], SessionHandle::new(2));
    }

    #[test]
    fn timeout_outcome_triggers_fallback() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Timeout)]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);

        let mut orchestrator = RecognitionOrchestrator::new(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(
                RecipientClass::ATC,
                "[\"request takeoff\",\"[unk]\"]".to_string(),
            )
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[10, 20, 30]);

        let result = orchestrator.on_ptt_release();
        assert_eq!(result, RecognitionResult::Fallback);

        let fallback = fallback_rx.try_recv().expect("fallback should be enqueued");
        assert_eq!(fallback.context.recipient_class, RecipientClass::ATC);
    }

    #[test]
    fn overloaded_outcome_triggers_fallback() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Overloaded)]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);

        let mut orchestrator = RecognitionOrchestrator::new(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::Tanker, "[]".to_string())
            .expect("session should start");

        let result = orchestrator.on_ptt_release();
        assert_eq!(result, RecognitionResult::Fallback);
        assert!(fallback_rx.try_recv().is_ok());
    }

    #[test]
    fn error_outcome_returns_error_result() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Error(
            "model crashed".to_string(),
        ))]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);

        let mut orchestrator = RecognitionOrchestrator::new(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::AWACS, "[]".to_string())
            .expect("session should start");

        let result = orchestrator.on_ptt_release();
        assert_eq!(
            result,
            RecognitionResult::Error("model crashed".to_string())
        );
        assert!(
            fallback_rx.try_recv().is_ok(),
            "error outcome should still enqueue fallback"
        );
    }

    #[test]
    fn ptt_release_without_active_session_returns_error() {
        let state = Arc::new(MockState::new(vec![]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel(4);

        let mut orchestrator = RecognitionOrchestrator::new(catalog, backend, fallback_tx);
        let result = orchestrator.on_ptt_release();
        assert_eq!(
            result,
            RecognitionResult::Error("no active recognition session".to_string())
        );
    }

    #[test]
    fn audio_chunk_with_no_active_session_does_not_panic() {
        let state = Arc::new(MockState::new(vec![]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel(4);

        let mut orchestrator = RecognitionOrchestrator::new(catalog, backend, fallback_tx);
        orchestrator.on_audio_chunk_24k(&[1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn empty_audio_chunk_is_noop() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Unknown {
            raw_text: "empty".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel(4);

        let mut orchestrator = RecognitionOrchestrator::new(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::Crew, "[]".to_string())
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[]);

        let result = orchestrator.on_ptt_release();
        assert_eq!(result, RecognitionResult::Fallback);
    }

    #[test]
    fn rapid_session_cycling_does_not_panic() {
        let outcomes: Vec<Result<RecognitionOutcome, String>> = (0..10)
            .map(|_| {
                Ok(RecognitionOutcome::Unknown {
                    raw_text: "cycling".to_string(),
                })
            })
            .collect();
        let state = Arc::new(MockState::new(outcomes));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel(32);

        let mut orchestrator = RecognitionOrchestrator::new(catalog, backend, fallback_tx);

        for _ in 0..5 {
            orchestrator
                .on_ptt_start(RecipientClass::Flight, "[]".to_string())
                .expect("session should start");
            orchestrator.on_audio_chunk_24k(&[0; 48]);
            let _ = orchestrator.on_ptt_release();
        }
    }

    #[test]
    fn backend_end_session_error_sends_fallback_and_returns_error() {
        let state = Arc::new(MockState::new(vec![Err("backend exploded".to_string())]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);

        let mut orchestrator = RecognitionOrchestrator::new(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::JTAC, "[]".to_string())
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[5, 10, 15]);

        let result = orchestrator.on_ptt_release();
        assert_eq!(
            result,
            RecognitionResult::Error("backend exploded".to_string())
        );
        assert!(
            fallback_rx.try_recv().is_ok(),
            "backend error should still enqueue fallback"
        );
    }
}
