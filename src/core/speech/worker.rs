//! In-process Vosk speech recognition worker.
//!
//! [`VoskInProcess`] implements [`RecognizerBackend`] by spawning a dedicated OS thread
//! that runs a single-threaded Tokio runtime for sequential command processing. All
//! Vosk API calls (which are blocking and not `Send`-safe across threads) execute on
//! this one thread, preventing runtime panics under load.
//!
//! Commands are delivered via an `mpsc` channel (`WorkerCommand` enum). Session handles
//! are monotonic `u64` counters that map to open Vosk recognizer instances.
//!
//! ## Auto-restart and circuit breaker
//!
//! When a send detects that the worker channel is closed (i.e. the worker thread has
//! exited or panicked), [`VoskInProcess`] will attempt to restart the worker thread up
//! to [`RestartState::max_restarts`] times.  Once that limit is reached the circuit
//! breaker opens and all subsequent calls return an error immediately without spawning
//! new threads.  The circuit breaker does **not** reset within a session.

#[cfg(feature = "vosk-recognition")]
use std::collections::HashMap;
#[cfg(not(feature = "vosk-recognition"))]
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::{self, JoinHandle};

use async_trait::async_trait;
use parking_lot::Mutex;
use tokio::runtime::Builder;
use tokio::sync::{mpsc, oneshot};

use super::{AudioChunk, BackendHealthStatus, RecognitionOutcome, RecognizerBackend, SessionConfig, SessionHandle};

enum WorkerCommand {
    StartSession {
        config: SessionConfig,
        reply: oneshot::Sender<Result<SessionHandle, String>>,
    },
    PushAudio {
        session: SessionHandle,
        chunk: AudioChunk,
    },
    SwapGrammar {
        session: SessionHandle,
        grammar_json: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    PartialResult {
        session: SessionHandle,
        reply: oneshot::Sender<Result<String, String>>,
    },
    EndSession {
        session: SessionHandle,
        reply: oneshot::Sender<RecognitionOutcome>,
    },
    HealthCheck {
        reply: oneshot::Sender<BackendHealthStatus>,
    },
    Shutdown,
}

// ---------------------------------------------------------------------------
// Circuit-breaker restart state
// ---------------------------------------------------------------------------

struct RestartState {
    restart_count: u32,
    max_restarts: u32,
}

impl RestartState {
    fn new(max_restarts: u32) -> Self {
        Self {
            restart_count: 0,
            max_restarts,
        }
    }

    fn can_restart(&self) -> bool {
        self.restart_count < self.max_restarts
    }

    fn record_restart(&mut self) {
        self.restart_count += 1;
    }
}

// ---------------------------------------------------------------------------
// Inner mutable worker state (replaced on restart)
// ---------------------------------------------------------------------------

struct WorkerInner {
    sender: mpsc::Sender<WorkerCommand>,
    worker: Option<JoinHandle<()>>,
}

// ---------------------------------------------------------------------------
// Public struct
// ---------------------------------------------------------------------------

pub struct VoskInProcess {
    inner: Mutex<WorkerInner>,
    model_path: String,
    restart_state: Mutex<RestartState>,
}

// ---------------------------------------------------------------------------
// Helper: spawn a worker thread and return (sender, handle)
// ---------------------------------------------------------------------------

fn spawn_worker(model_path: &str) -> (mpsc::Sender<WorkerCommand>, JoinHandle<()>) {
    let (sender, receiver) = mpsc::channel(32);
    let mp = model_path.to_string();
    let handle = thread::spawn(move || {
        let runtime = Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("failed to build speech worker runtime");
        runtime.block_on(worker_loop(receiver, mp));
    });
    (sender, handle)
}

// ---------------------------------------------------------------------------
// VoskInProcess impl
// ---------------------------------------------------------------------------

impl VoskInProcess {
    pub fn new(model_path: impl Into<String>) -> Self {
        let model_path = model_path.into();
        let (sender, handle) = spawn_worker(&model_path);

        Self {
            inner: Mutex::new(WorkerInner {
                sender,
                worker: Some(handle),
            }),
            model_path,
            restart_state: Mutex::new(RestartState::new(3)),
        }
    }

    /// Attempt to restart the worker thread.
    ///
    /// Returns the new sender on success so the caller can immediately retry
    /// its command.  Returns `Err` when the circuit breaker is open.
    fn try_restart(&self) -> Result<mpsc::Sender<WorkerCommand>, String> {
        let mut state = self.restart_state.lock();
        if !state.can_restart() {
            return Err(format!(
                "circuit breaker open: {} of {} restarts exhausted",
                state.restart_count, state.max_restarts
            ));
        }
        state.record_restart();
        let attempt = state.restart_count;
        // Hold restart_state lock across inner lock to prevent TOCTOU double-spawn.
        // Lock ordering is always restart_state -> inner, so no deadlock risk.

        tracing::warn!(attempt, max = 3, "Restarting Vosk worker");

        let mut inner = self.inner.lock();

        // Join the dead thread to avoid leaking OS resources.
        if let Some(handle) = inner.worker.take() {
            let _ = handle.join();
        }

        let (new_sender, new_handle) = spawn_worker(&self.model_path);
        inner.sender = new_sender.clone();
        inner.worker = Some(new_handle);

        Ok(new_sender)
    }

    /// Clone the current sender without holding the lock across await points.
    fn sender(&self) -> mpsc::Sender<WorkerCommand> {
        self.inner.lock().sender.clone()
    }
}

impl Drop for VoskInProcess {
    fn drop(&mut self) {
        let mut inner = self.inner.lock();
        let _ = inner.sender.try_send(WorkerCommand::Shutdown);
        if let Some(handle) = inner.worker.take() {
            let _ = handle.join();
        }
    }
}

// ---------------------------------------------------------------------------
// RecognizerBackend trait implementation
// ---------------------------------------------------------------------------

#[async_trait]
impl RecognizerBackend for VoskInProcess {
    async fn start_session(&self, config: SessionConfig) -> Result<SessionHandle, String> {
        let (reply_tx, reply_rx) = oneshot::channel();
        let sender = self.sender();
        if sender
            .send(WorkerCommand::StartSession {
                config: config.clone(),
                reply: reply_tx,
            })
            .await
            .is_err()
        {
            // Worker died — attempt restart, then retry once with a fresh channel.
            let new_sender = self.try_restart()?;
            let (reply_tx2, reply_rx2) = oneshot::channel();
            new_sender
                .send(WorkerCommand::StartSession {
                    config,
                    reply: reply_tx2,
                })
                .await
                .map_err(|_| "worker offline after restart".to_string())?;
            return reply_rx2
                .await
                .map_err(|_| "worker reply channel closed".to_string())?;
        }

        reply_rx
            .await
            .map_err(|_| "worker reply channel closed".to_string())?
    }

    fn push_audio(&self, session: &SessionHandle, chunk: &AudioChunk) -> Result<(), String> {
        let cmd = WorkerCommand::PushAudio {
            session: *session,
            chunk: chunk.clone(),
        };
        let sender = self.sender();
        match sender.try_send(cmd) {
            Ok(()) => Ok(()),
            Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => Err("overloaded".to_string()),
            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                // Worker died — restart and retry once (fire-and-forget audio).
                match self.try_restart() {
                    Err(e) => Err(e),
                    Ok(new_sender) => match new_sender.try_send(WorkerCommand::PushAudio {
                        session: *session,
                        chunk: chunk.clone(),
                    }) {
                        Ok(()) => Ok(()),
                        Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                            Err("overloaded".to_string())
                        }
                        Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                            Err("worker offline after restart".to_string())
                        }
                    },
                }
            }
        }
    }

    async fn swap_grammar(&self, session: &SessionHandle, grammar_json: &str) -> Result<(), String> {
        let (reply_tx, reply_rx) = oneshot::channel();
        let sender = self.sender();
        if sender
            .send(WorkerCommand::SwapGrammar {
                session: *session,
                grammar_json: grammar_json.to_string(),
                reply: reply_tx,
            })
            .await
            .is_err()
        {
            let new_sender = self.try_restart()?;
            let (reply_tx2, reply_rx2) = oneshot::channel();
            new_sender
                .send(WorkerCommand::SwapGrammar {
                    session: *session,
                    grammar_json: grammar_json.to_string(),
                    reply: reply_tx2,
                })
                .await
                .map_err(|_| "worker offline after restart".to_string())?;
            return reply_rx2
                .await
                .map_err(|_| "worker reply channel closed".to_string())?;
        }

        reply_rx
            .await
            .map_err(|_| "worker reply channel closed".to_string())?
    }

    async fn partial_result(&self, session: &SessionHandle) -> Result<String, String> {
        let (reply_tx, reply_rx) = oneshot::channel();
        let sender = self.sender();
        if sender
            .send(WorkerCommand::PartialResult {
                session: *session,
                reply: reply_tx,
            })
            .await
            .is_err()
        {
            let new_sender = self.try_restart()?;
            let (reply_tx2, reply_rx2) = oneshot::channel();
            new_sender
                .send(WorkerCommand::PartialResult {
                    session: *session,
                    reply: reply_tx2,
                })
                .await
                .map_err(|_| "worker offline after restart".to_string())?;
            return reply_rx2
                .await
                .map_err(|_| "worker reply channel closed".to_string())?;
        }

        reply_rx
            .await
            .map_err(|_| "worker reply channel closed".to_string())?
    }

    async fn end_session(&self, session: SessionHandle) -> Result<RecognitionOutcome, String> {
        let (reply_tx, reply_rx) = oneshot::channel();
        let sender = self.sender();
        if sender
            .send(WorkerCommand::EndSession {
                session,
                reply: reply_tx,
            })
            .await
            .is_err()
        {
            let new_sender = self.try_restart()?;
            let (reply_tx2, reply_rx2) = oneshot::channel();
            new_sender
                .send(WorkerCommand::EndSession {
                    session,
                    reply: reply_tx2,
                })
                .await
                .map_err(|_| "worker offline after restart".to_string())?;
            return reply_rx2
                .await
                .map_err(|_| "worker reply channel closed".to_string());
        }

        reply_rx
            .await
            .map_err(|_| "worker reply channel closed".to_string())
    }

    async fn health_check(&self) -> BackendHealthStatus {
        let (reply_tx, reply_rx) = oneshot::channel();
        let sender = self.sender();
        if sender
            .send(WorkerCommand::HealthCheck { reply: reply_tx })
            .await
            .is_err()
        {
            // Worker died — attempt restart, then retry on the new channel.
            match self.try_restart() {
                Ok(new_sender) => {
                    let (reply_tx2, reply_rx2) = oneshot::channel();
                    if new_sender
                        .send(WorkerCommand::HealthCheck { reply: reply_tx2 })
                        .await
                        .is_err()
                    {
                        return BackendHealthStatus::Unavailable {
                            reason: "worker offline after restart".to_string(),
                        };
                    }
                    return reply_rx2.await.unwrap_or(BackendHealthStatus::Unavailable {
                        reason: "worker died while processing health check".to_string(),
                    });
                }
                Err(e) => {
                    return BackendHealthStatus::Unavailable { reason: e };
                }
            }
        }

        reply_rx.await.unwrap_or(BackendHealthStatus::Unavailable {
            reason: "worker died while processing health check".to_string(),
        })
    }
}

#[cfg(feature = "vosk-recognition")]
async fn worker_loop(mut receiver: mpsc::Receiver<WorkerCommand>, model_path: String) {
    let model = vosk::Model::new(&model_path);
    let next_session = AtomicU64::new(1);
    let mut sessions = HashMap::new();

    while let Some(command) = receiver.recv().await {
        match command {
            WorkerCommand::StartSession { config, reply } => {
                let Some(model_ref) = model.as_ref() else {
                    let _ = reply.send(Err("failed to load Vosk model".to_string()));
                    continue;
                };

                let grammar: Vec<String> = match serde_json::from_str(&config.grammar_json) {
                    Ok(value) => value,
                    Err(err) => {
                        let _ = reply.send(Err(format!("invalid grammar_json: {err}")));
                        continue;
                    }
                };
                let grammar_refs: Vec<&str> = grammar.iter().map(String::as_str).collect();

                let recognizer =
                    match vosk::Recognizer::new_with_grammar(model_ref, 16_000.0, &grammar_refs) {
                        Some(recognizer) => recognizer,
                        None => {
                            let _ = reply.send(Err("failed to create recognizer".to_string()));
                            continue;
                        }
                    };

                let handle = SessionHandle(next_session.fetch_add(1, Ordering::Relaxed));
                sessions.insert(handle, recognizer);
                let _ = reply.send(Ok(handle));
            }
            WorkerCommand::PushAudio { session, chunk } => {
                if let Some(recognizer) = sessions.get_mut(&session) {
                    let _ = recognizer.accept_waveform(&chunk.samples);
                }
            }
            WorkerCommand::SwapGrammar {
                session,
                grammar_json,
                reply,
            } => {
                let Some(model_ref) = model.as_ref() else {
                    let _ = reply.send(Err("failed to load Vosk model".to_string()));
                    continue;
                };

                if !sessions.contains_key(&session) {
                    let _ = reply.send(Err(format!("session not found: {}", session.0)));
                    continue;
                }

                let grammar: Vec<String> = match serde_json::from_str(&grammar_json) {
                    Ok(value) => value,
                    Err(err) => {
                        let _ = reply.send(Err(format!("invalid grammar_json: {err}")));
                        continue;
                    }
                };
                let grammar_refs: Vec<&str> = grammar.iter().map(String::as_str).collect();

                match vosk::Recognizer::new_with_grammar(model_ref, 16_000.0, &grammar_refs) {
                    Some(new_recognizer) => {
                        sessions.insert(session, new_recognizer);
                        let _ = reply.send(Ok(()));
                    }
                    None => {
                        let _ = reply.send(Err("failed to create parameter recognizer".to_string()));
                    }
                }
            }
            WorkerCommand::PartialResult { session, reply } => {
                let result = match sessions.get_mut(&session) {
                    Some(recognizer) => {
                        let partial = recognizer.partial_result();
                        Ok(partial.partial.to_string())
                    }
                    None => Err(format!("session not found: {}", session.0)),
                };
                let _ = reply.send(result);
            }
            WorkerCommand::EndSession { session, reply } => {
                let outcome = match sessions.remove(&session) {
                    Some(mut recognizer) => map_final_result(recognizer.final_result()),
                    None => RecognitionOutcome::Error(format!("session not found: {}", session.0)),
                };
                let _ = reply.send(outcome);
            }
            WorkerCommand::HealthCheck { reply } => {
                let status = if model.is_some() {
                    BackendHealthStatus::Healthy
                } else {
                    BackendHealthStatus::Unavailable {
                        reason: "Vosk model failed to load".to_string(),
                    }
                };
                let _ = reply.send(status);
            }
            WorkerCommand::Shutdown => break,
        }
    }
}

#[cfg(feature = "vosk-recognition")]
fn map_final_result(result: vosk::CompleteResult) -> RecognitionOutcome {
    let text = result
        .single()
        .map(|single| single.text.to_string())
        .unwrap_or_default();
    let normalized = text.trim();

    if normalized.is_empty() || normalized == "[unk]" {
        RecognitionOutcome::Unknown { raw_text: text }
    } else {
        RecognitionOutcome::Intent {
            id: text.clone(),
            confidence: 1.0,
            raw_text: text,
        }
    }
}

#[cfg(not(feature = "vosk-recognition"))]
async fn worker_loop(mut receiver: mpsc::Receiver<WorkerCommand>, _model_path: String) {
    let next_session = AtomicU64::new(1);
    let mut sessions = HashSet::new();

    while let Some(command) = receiver.recv().await {
        match command {
            WorkerCommand::StartSession { config, reply } => {
                let _ = (config.grammar_id, config.session_id, config.grammar_json);
                let handle = SessionHandle(next_session.fetch_add(1, Ordering::Relaxed));
                sessions.insert(handle);
                let _ = reply.send(Ok(handle));
            }
            WorkerCommand::PushAudio { session, chunk } => {
                let _ = (chunk.samples.len(), chunk.timestamp_ms);
                let _ = sessions.get(&session);
            }
            WorkerCommand::SwapGrammar {
                session,
                grammar_json,
                reply,
            } => {
                let _ = grammar_json;
                if sessions.contains(&session) {
                    let _ = reply.send(Ok(()));
                } else {
                    let _ = reply.send(Err(format!("session not found: {}", session.0)));
                }
            }
            WorkerCommand::PartialResult { session, reply } => {
                if sessions.contains(&session) {
                    let _ = reply.send(Ok(String::new()));
                } else {
                    let _ = reply.send(Err(format!("session not found: {}", session.0)));
                }
            }
            WorkerCommand::EndSession { session, reply } => {
                let outcome = if sessions.remove(&session) {
                    RecognitionOutcome::Unknown {
                        raw_text: "vosk-not-enabled".to_string(),
                    }
                } else {
                    RecognitionOutcome::Error(format!("session not found: {}", session.0))
                };
                let _ = reply.send(outcome);
            }
            WorkerCommand::HealthCheck { reply } => {
                let _ = reply.send(BackendHealthStatus::Unavailable {
                    reason: "vosk-recognition feature not compiled".to_string(),
                });
            }
            WorkerCommand::Shutdown => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::speech::RecipientClass;

    fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("failed to build test runtime")
            .block_on(future)
    }

    #[cfg(not(feature = "vosk-recognition"))]
    #[test]
    fn stub_backend_start_and_end_session() {
        let backend = VoskInProcess::new("nonexistent-model-path");
        let result = block_on(backend.start_session(SessionConfig {
            grammar_id: RecipientClass::ATC,
            session_id: "stub-test".to_string(),
            grammar_json: "[\"[unk]\"]".to_string(),
        }));
        assert!(result.is_ok(), "stub backend should accept start_session");

        let handle = result.unwrap();
        let outcome = block_on(backend
            .end_session(handle))
            .expect("end_session should succeed");
        match outcome {
            RecognitionOutcome::Unknown { raw_text } => {
                assert_eq!(raw_text, "vosk-not-enabled");
            }
            #[cfg(feature = "vosk-recognition")]
            _ => {}
            #[cfg(not(feature = "vosk-recognition"))]
            other => panic!("expected Unknown outcome from stub, got: {:?}", other),
        }
    }

    #[cfg(not(feature = "vosk-recognition"))]
    #[test]
    fn stub_backend_push_audio_accepts_data() {
        let backend = VoskInProcess::new("nonexistent-model-path");
        let handle = block_on(backend
            .start_session(SessionConfig {
                grammar_id: RecipientClass::Carrier,
                session_id: "push-test".to_string(),
                grammar_json: "[\"[unk]\"]".to_string(),
            }))
            .expect("start should succeed");

        let result = backend.push_audio(
            &handle,
            &AudioChunk {
                samples: vec![0; 1600],
                timestamp_ms: 100,
            },
        );
        assert!(result.is_ok(), "push_audio should accept data");

        let _ = block_on(backend.end_session(handle));
    }

    #[cfg(not(feature = "vosk-recognition"))]
    #[test]
    fn stub_backend_end_unknown_session_returns_error() {
        let backend = VoskInProcess::new("nonexistent-model-path");
        let bogus_handle = SessionHandle::new(999);
        let outcome = block_on(backend.end_session(bogus_handle)).expect("should not fail");
        match outcome {
            RecognitionOutcome::Error(msg) => {
                assert!(msg.contains("session not found"));
            }
            other => panic!("expected Error for unknown session, got: {:?}", other),
        }
    }

    #[cfg(not(feature = "vosk-recognition"))]
    #[test]
    fn stub_backend_multiple_sessions() {
        let backend = VoskInProcess::new("nonexistent-model-path");

        let h1 = block_on(backend
            .start_session(SessionConfig {
                grammar_id: RecipientClass::ATC,
                session_id: "s1".to_string(),
                grammar_json: "[]".to_string(),
            }))
            .unwrap();

        let h2 = block_on(backend
            .start_session(SessionConfig {
                grammar_id: RecipientClass::JTAC,
                session_id: "s2".to_string(),
                grammar_json: "[]".to_string(),
            }))
            .unwrap();

        assert_ne!(h1, h2, "different sessions should have different handles");

        let _ = block_on(backend.end_session(h1));
        let _ = block_on(backend.end_session(h2));
    }

    #[cfg(not(feature = "vosk-recognition"))]
    #[test]
    fn stub_backend_swap_grammar_succeeds_for_known_session() {
        let backend = VoskInProcess::new("nonexistent-model-path");
        let handle = block_on(backend
            .start_session(SessionConfig {
                grammar_id: RecipientClass::GroundCrew,
                session_id: "swap-test".to_string(),
                grammar_json: "[\"request refueling\",\"[unk]\"]".to_string(),
            }))
            .expect("start should succeed");

        let result = block_on(backend.swap_grammar(&handle, "[\"jet fuel\",\"diesel\",\"[unk]\"]"));
        assert!(result.is_ok(), "swap_grammar should succeed for a known session");

        let _ = block_on(backend.end_session(handle));
    }

    #[cfg(not(feature = "vosk-recognition"))]
    #[test]
    fn stub_backend_swap_grammar_fails_for_unknown_session() {
        let backend = VoskInProcess::new("nonexistent-model-path");
        let bogus = SessionHandle::new(999);
        let result = block_on(backend.swap_grammar(&bogus, "[\"[unk]\"]"));
        assert!(result.is_err(), "swap_grammar should fail for unknown session");
        assert!(result.unwrap_err().contains("session not found"));
    }

    #[cfg(not(feature = "vosk-recognition"))]
    #[test]
    fn stub_backend_partial_result_returns_empty_string() {
        let backend = VoskInProcess::new("nonexistent-model-path");
        let handle = block_on(backend
            .start_session(SessionConfig {
                grammar_id: RecipientClass::GroundCrew,
                session_id: "partial-test".to_string(),
                grammar_json: "[\"[unk]\"]".to_string(),
            }))
            .expect("start should succeed");

        let result = block_on(backend.partial_result(&handle));
        assert!(result.is_ok(), "partial_result should succeed for a known session");
        assert_eq!(result.unwrap(), "", "stub partial_result should return empty string");

        let _ = block_on(backend.end_session(handle));
    }

    #[cfg(not(feature = "vosk-recognition"))]
    #[test]
    fn stub_backend_partial_result_fails_for_unknown_session() {
        let backend = VoskInProcess::new("nonexistent-model-path");
        let bogus = SessionHandle::new(999);
        let result = block_on(backend.partial_result(&bogus));
        assert!(result.is_err(), "partial_result should fail for unknown session");
        assert!(result.unwrap_err().contains("session not found"));
    }

    #[test]
    #[ignore = "Requires VOSK_MODEL_PATH and vosk-recognition feature"]
    #[cfg(feature = "vosk-recognition")]
    fn start_push_end_session_roundtrip() {
        let Ok(model_path) = std::env::var("VOSK_MODEL_PATH") else {
            return;
        };

        let backend = VoskInProcess::new(model_path);
        let session = block_on(backend
            .start_session(SessionConfig {
                grammar_id: RecipientClass::ATC,
                session_id: "worker-test".to_string(),
                grammar_json: "[\"request landing\",\"request takeoff\",\"[unk]\"]".to_string(),
            }))
            .expect("start_session should succeed");

        backend
            .push_audio(
                &session,
                &AudioChunk {
                    samples: vec![0; 16_000],
                    timestamp_ms: 0,
                },
            )
            .expect("push_audio should succeed");

        let outcome = block_on(backend
            .end_session(session))
            .expect("end_session should succeed");

        match outcome {
            RecognitionOutcome::Intent { .. } | RecognitionOutcome::Unknown { .. } => {}
            _ => panic!("unexpected recognition outcome"),
        }
    }

    #[cfg(not(feature = "vosk-recognition"))]
    #[test]
    fn stub_backend_health_check_returns_unavailable() {
        let backend = VoskInProcess::new("nonexistent-model-path");
        let status = block_on(backend.health_check());
        match status {
            BackendHealthStatus::Unavailable { reason } => {
                assert!(
                    reason.contains("not compiled"),
                    "expected 'not compiled' in reason, got: {reason}"
                );
            }
            BackendHealthStatus::Healthy => {
                panic!("stub backend should report Unavailable, not Healthy")
            }
        }
    }
}
