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
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use async_trait::async_trait;
use parking_lot::Mutex;
use tokio::runtime::Builder;
use tokio::sync::{mpsc, oneshot};

use super::{
    AudioChunk, BackendHealthStatus, RecognitionOutcome, RecognizerBackend, SessionConfig,
    SessionHandle, SpeechError,
};

enum WorkerCommand {
    StartSession {
        config: SessionConfig,
        reply: oneshot::Sender<Result<SessionHandle, SpeechError>>,
    },
    PushAudio {
        session: SessionHandle,
        chunk: AudioChunk,
    },
    SwapGrammar {
        session: SessionHandle,
        grammar_json: String,
        reply: oneshot::Sender<Result<(), SpeechError>>,
    },
    PartialResult {
        session: SessionHandle,
        reply: oneshot::Sender<Result<String, SpeechError>>,
    },
    EndSession {
        session: SessionHandle,
        reply: oneshot::Sender<Result<RecognitionOutcome, SpeechError>>,
    },
    HealthCheck {
        reply: oneshot::Sender<BackendHealthStatus>,
    },
    Shutdown,
}

use super::circuit_breaker::RestartState;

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

// Type alias for readability
type WorkerFactory =
    Box<dyn Fn(&str) -> (mpsc::Sender<WorkerCommand>, JoinHandle<()>) + Send + Sync>;

pub struct VoskInProcess {
    inner: Mutex<WorkerInner>,
    model_path: String,
    restart_state: Mutex<RestartState>,
    worker_factory: WorkerFactory,
    admission: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
}

// ---------------------------------------------------------------------------
// Helper: spawn a worker thread and return (sender, handle)
// ---------------------------------------------------------------------------

fn spawn_worker(model_path: &str) -> (mpsc::Sender<WorkerCommand>, JoinHandle<()>) {
    spawn_worker_with_admission(model_path, None)
}

fn spawn_worker_with_admission(
    model_path: &str,
    admission: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
) -> (mpsc::Sender<WorkerCommand>, JoinHandle<()>) {
    let (sender, receiver) = mpsc::channel(32);
    let mp = model_path.to_string();
    let handle = thread::spawn(move || {
        let runtime = Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("failed to build speech worker runtime");
        runtime.block_on(worker_loop(
            receiver,
            mp,
            admission.as_deref(),
            #[cfg(feature = "vosk-recognition")]
            |path| vosk::Model::new(path),
        ));
    });
    (sender, handle)
}

// ---------------------------------------------------------------------------
// VoskInProcess impl
// ---------------------------------------------------------------------------

impl VoskInProcess {
    pub fn new(model_path: impl Into<String>) -> Self {
        Self::with_worker_factory(model_path.into(), Box::new(spawn_worker), None)
    }

    pub(crate) fn new_with_admission(
        model_path: String,
        admission: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Self {
        let worker_admission = admission.clone();
        Self::with_worker_factory(
            model_path,
            Box::new(move |path| spawn_worker_with_admission(path, Some(worker_admission.clone()))),
            Some(admission),
        )
    }

    fn with_worker_factory(
        model_path: String,
        worker_factory: WorkerFactory,
        admission: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    ) -> Self {
        let (sender, handle) = worker_factory(&model_path);
        Self {
            inner: Mutex::new(WorkerInner {
                sender,
                worker: Some(handle),
            }),
            model_path,
            restart_state: Mutex::new(RestartState::new(3)),
            worker_factory,
            admission,
        }
    }

    /// Test-only constructor: inject a custom worker factory and max restarts.
    #[cfg(test)]
    fn with_factory_and_max_restarts(
        model_path: impl Into<String>,
        factory: WorkerFactory,
        max_restarts: u32,
    ) -> Self {
        let model_path = model_path.into();
        let (sender, handle) = factory(&model_path);
        Self {
            inner: Mutex::new(WorkerInner {
                sender,
                worker: Some(handle),
            }),
            model_path,
            restart_state: Mutex::new(RestartState::new(max_restarts)),
            worker_factory: factory,
            admission: None,
        }
    }

    /// Attempt to restart the worker thread.
    ///
    /// Returns the new sender on success so the caller can immediately retry
    /// its command.  Returns `Err` when the circuit breaker is open.
    fn try_restart(&self) -> Result<mpsc::Sender<WorkerCommand>, SpeechError> {
        let mut state = self.restart_state.lock();
        if self.admission.as_ref().is_some_and(|allows| !allows()) {
            return Err(SpeechError::WorkerOffline);
        }
        if !state.can_restart() {
            return Err(SpeechError::CircuitBreakerOpen {
                used: state.restart_count(),
                max: state.max_restarts(),
            });
        }
        state.record_restart();
        let attempt = state.restart_count();

        tracing::warn!(
            attempt,
            max = state.max_restarts(),
            "Restarting Vosk worker"
        );

        // Lock ordering: restart_state → inner (documented, prevents TOCTOU double-spawn).
        // NOTE: handle.join() below blocks while holding both locks. This is safe because
        // all callers are serialized by the actor's single-threaded runtime. If VoskInProcess
        // is ever used outside the actor pattern, this could cause surprising latency.
        let mut inner = self.inner.lock();

        // Gracefully stop the current worker before joining. In production this is
        // typically a no-op (channel already closed because the worker died), but it
        // prevents test deadlocks where the stub worker is still alive and blocking
        // on recv().
        let _ = inner.sender.try_send(WorkerCommand::Shutdown);

        let failed_join = inner.worker.take().and_then(|handle| handle.join().err());
        if self.admission.as_ref().is_some_and(|allows| !allows()) {
            if let Some(payload) = failed_join {
                // No replacement took custody. Report the failed join through
                // the actor instead of returning a graceful retirement result.
                drop(inner);
                drop(state);
                std::panic::resume_unwind(payload);
            }
            return Err(SpeechError::WorkerOffline);
        }

        // NOTE: If the factory panics (e.g., thread::spawn fails due to OS resource
        // exhaustion), record_restart() has already incremented the counter. With
        // parking_lot::Mutex, the mutex is NOT poisoned on panic. This means the
        // circuit breaker budget is silently consumed. This is accepted risk — factory
        // panics indicate resource exhaustion where rolling back the counter won't help.
        let (new_sender, new_handle) = (self.worker_factory)(&self.model_path);
        inner.sender = new_sender.clone();
        inner.worker = Some(new_handle);

        Ok(new_sender)
    }

    /// Clone the current sender without holding the lock across await points.
    fn sender(&self) -> mpsc::Sender<WorkerCommand> {
        self.inner.lock().sender.clone()
    }

    /// Send a command to the worker with automatic restart-on-failure.
    ///
    /// `build_cmd` is called to construct the command + reply channel. If the
    /// initial send fails (worker died), `try_restart()` is attempted and the
    /// command is rebuilt and sent once more.
    ///
    /// Returns the oneshot receiver for the reply.
    async fn send_with_restart<R, F>(
        &self,
        build_cmd: F,
    ) -> Result<oneshot::Receiver<R>, SpeechError>
    where
        F: Fn() -> (WorkerCommand, oneshot::Receiver<R>),
    {
        let (cmd, reply_rx) = build_cmd();
        let sender = self.sender();
        if sender.send(cmd).await.is_ok() {
            return Ok(reply_rx);
        }

        // Worker died — attempt restart, then retry once.
        let new_sender = self.try_restart()?;
        let (cmd2, reply_rx2) = build_cmd();
        new_sender
            .send(cmd2)
            .await
            .map_err(|_| SpeechError::WorkerOffline)?;
        Ok(reply_rx2)
    }
}

impl Drop for VoskInProcess {
    fn drop(&mut self) {
        let inner = self.inner.get_mut();
        // Closing the channel wakes the worker even when its queue is full.
        let (closed, _) = mpsc::channel(1);
        drop(std::mem::replace(&mut inner.sender, closed));
        if let Some(handle) = inner.worker.take() {
            if let Err(payload) = handle.join() {
                if self.admission.is_some() && !thread::panicking() {
                    // The actor join carries the failure of its owned native worker.
                    std::panic::resume_unwind(payload);
                }
                tracing::error!("Vosk worker panicked before shutdown");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// RecognizerBackend trait implementation
// ---------------------------------------------------------------------------

#[async_trait]
impl RecognizerBackend for VoskInProcess {
    async fn start_session(&self, config: SessionConfig) -> Result<SessionHandle, SpeechError> {
        let reply_rx = self
            .send_with_restart(|| {
                let (tx, rx) = oneshot::channel();
                let cmd = WorkerCommand::StartSession {
                    config: config.clone(),
                    reply: tx,
                };
                (cmd, rx)
            })
            .await?;
        reply_rx.await.map_err(|_| SpeechError::ChannelClosed)?
    }

    fn push_audio(&self, session: &SessionHandle, chunk: &AudioChunk) -> Result<(), SpeechError> {
        let cmd = WorkerCommand::PushAudio {
            session: *session,
            chunk: chunk.clone(),
        };
        let sender = self.sender();
        match sender.try_send(cmd) {
            Ok(()) => Ok(()),
            Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => Err(SpeechError::Overloaded),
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
                            Err(SpeechError::Overloaded)
                        }
                        Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                            Err(SpeechError::WorkerOffline)
                        }
                    },
                }
            }
        }
    }

    async fn swap_grammar(
        &self,
        session: &SessionHandle,
        grammar_json: &str,
    ) -> Result<(), SpeechError> {
        let session = *session;
        let gj = grammar_json.to_string();
        let reply_rx = self
            .send_with_restart(|| {
                let (tx, rx) = oneshot::channel();
                let cmd = WorkerCommand::SwapGrammar {
                    session,
                    grammar_json: gj.clone(),
                    reply: tx,
                };
                (cmd, rx)
            })
            .await?;
        reply_rx.await.map_err(|_| SpeechError::ChannelClosed)?
    }

    async fn partial_result(&self, session: &SessionHandle) -> Result<String, SpeechError> {
        let session = *session;
        let reply_rx = self
            .send_with_restart(|| {
                let (tx, rx) = oneshot::channel();
                let cmd = WorkerCommand::PartialResult { session, reply: tx };
                (cmd, rx)
            })
            .await?;
        reply_rx.await.map_err(|_| SpeechError::ChannelClosed)?
    }

    async fn end_session(&self, session: SessionHandle) -> Result<RecognitionOutcome, SpeechError> {
        let reply_rx = self
            .send_with_restart(|| {
                let (tx, rx) = oneshot::channel();
                let cmd = WorkerCommand::EndSession { session, reply: tx };
                (cmd, rx)
            })
            .await?;
        reply_rx.await.map_err(|_| SpeechError::ChannelClosed)?
    }

    async fn health_check(&self) -> BackendHealthStatus {
        let reply_rx = self
            .send_with_restart(|| {
                let (tx, rx) = oneshot::channel();
                (WorkerCommand::HealthCheck { reply: tx }, rx)
            })
            .await;

        match reply_rx {
            Ok(rx) => rx.await.unwrap_or(BackendHealthStatus::Unavailable {
                reason: "worker died while processing health check".to_string(),
            }),
            Err(e) => BackendHealthStatus::Unavailable {
                reason: e.to_string(),
            },
        }
    }
}

#[cfg(feature = "vosk-recognition")]
async fn worker_loop<M: std::borrow::Borrow<vosk::Model>>(
    mut receiver: mpsc::Receiver<WorkerCommand>,
    model_path: String,
    admission: Option<&(dyn Fn() -> bool + Send + Sync)>,
    load_model: impl FnOnce(&str) -> Option<M>,
) {
    if admission.is_some_and(|allows| !allows()) {
        return;
    }
    let model = load_model(&model_path);
    if admission.is_some_and(|allows| !allows()) {
        return;
    }
    let next_session = AtomicU64::new(1);
    let mut sessions = HashMap::new();

    while let Some(command) = receiver.recv().await {
        if admission.is_some_and(|allows| !allows()) {
            break;
        }
        match command {
            WorkerCommand::StartSession { config, reply } => {
                let Some(model_ref) = model.as_ref().map(std::borrow::Borrow::borrow) else {
                    let _ = reply.send(Err(SpeechError::ModelLoadFailed(format!(
                        "Vosk model not loaded from {model_path}"
                    ))));
                    continue;
                };

                let grammar: Vec<String> = match serde_json::from_str(&config.grammar_json) {
                    Ok(value) => value,
                    Err(err) => {
                        let _ = reply.send(Err(SpeechError::InvalidGrammar(err.to_string())));
                        continue;
                    }
                };
                let grammar_refs: Vec<&str> = grammar.iter().map(String::as_str).collect();

                let mut recognizer =
                    match vosk::Recognizer::new_with_grammar(model_ref, 16_000.0, &grammar_refs) {
                        Some(recognizer) => recognizer,
                        None => {
                            let _ = reply.send(Err(SpeechError::RecognizerCreateFailed(
                                "failed to create recognizer".to_string(),
                            )));
                            continue;
                        }
                    };
                recognizer.set_words(true);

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
                let Some(model_ref) = model.as_ref().map(std::borrow::Borrow::borrow) else {
                    let _ = reply.send(Err(SpeechError::ModelLoadFailed(format!(
                        "Vosk model not loaded from {model_path}"
                    ))));
                    continue;
                };

                if !sessions.contains_key(&session) {
                    let _ = reply.send(Err(SpeechError::SessionNotFound { id: session.0 }));
                    continue;
                }

                let grammar: Vec<String> = match serde_json::from_str(&grammar_json) {
                    Ok(value) => value,
                    Err(err) => {
                        let _ = reply.send(Err(SpeechError::InvalidGrammar(err.to_string())));
                        continue;
                    }
                };
                let grammar_refs: Vec<&str> = grammar.iter().map(String::as_str).collect();

                match vosk::Recognizer::new_with_grammar(model_ref, 16_000.0, &grammar_refs) {
                    Some(mut new_recognizer) => {
                        new_recognizer.set_words(true);
                        sessions.insert(session, new_recognizer);
                        let _ = reply.send(Ok(()));
                    }
                    None => {
                        let _ = reply.send(Err(SpeechError::RecognizerCreateFailed(
                            "failed to create parameter recognizer".to_string(),
                        )));
                    }
                }
            }
            WorkerCommand::PartialResult { session, reply } => {
                let result = match sessions.get_mut(&session) {
                    Some(recognizer) => {
                        let partial = recognizer.partial_result();
                        Ok(partial.partial.to_string())
                    }
                    None => Err(SpeechError::SessionNotFound { id: session.0 }),
                };
                let _ = reply.send(result);
            }
            WorkerCommand::EndSession { session, reply } => {
                let outcome = match sessions.remove(&session) {
                    Some(mut recognizer) => Ok(map_final_result(recognizer.final_result())),
                    None => Err(SpeechError::SessionNotFound { id: session.0 }),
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
    let single = match result.single() {
        Some(s) => s,
        None => {
            return RecognitionOutcome::Unknown {
                raw_text: String::new(),
            }
        }
    };
    let text = single.text.to_string();
    let normalized = text.trim();

    if normalized.is_empty() || normalized == "[unk]" {
        RecognitionOutcome::Unknown { raw_text: text }
    } else {
        // Compute phrase-level confidence as the minimum per-word confidence.
        // When set_words(true) is enabled, `result` contains per-word
        // confidence scores.  If the word list is empty, fall back to 0.0
        // so the threshold gate fails closed rather than passing untrusted
        // input through.
        let confidence = single
            .result
            .iter()
            .map(|w| w.conf)
            .reduce(f32::min)
            .unwrap_or(0.0);
        RecognitionOutcome::Intent {
            id: text.clone(),
            confidence,
            raw_text: text,
        }
    }
}

#[cfg(not(feature = "vosk-recognition"))]
async fn worker_loop(
    mut receiver: mpsc::Receiver<WorkerCommand>,
    _model_path: String,
    admission: Option<&(dyn Fn() -> bool + Send + Sync)>,
) {
    let next_session = AtomicU64::new(1);
    let mut sessions = HashSet::new();

    while let Some(command) = receiver.recv().await {
        if admission.is_some_and(|allows| !allows()) {
            break;
        }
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
                    let _ = reply.send(Err(SpeechError::SessionNotFound { id: session.0 }));
                }
            }
            WorkerCommand::PartialResult { session, reply } => {
                if sessions.contains(&session) {
                    let _ = reply.send(Ok(String::new()));
                } else {
                    let _ = reply.send(Err(SpeechError::SessionNotFound { id: session.0 }));
                }
            }
            WorkerCommand::EndSession { session, reply } => {
                let outcome = if sessions.remove(&session) {
                    Ok(RecognitionOutcome::Unknown {
                        raw_text: "vosk-not-enabled".to_string(),
                    })
                } else {
                    Err(SpeechError::SessionNotFound { id: session.0 })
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
    use crate::RecipientClass;
    use std::sync::atomic::{AtomicBool, AtomicU32};

    fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("failed to build test runtime")
            .block_on(future)
    }

    // -----------------------------------------------------------------------
    // Test helper factories (no Vosk DLL needed)
    // -----------------------------------------------------------------------

    /// Create a factory that spawns a minimal worker thread which immediately
    /// runs a stub event loop (reads commands from the channel until Shutdown
    /// or channel close). This simulates a healthy worker without any Vosk.
    fn stub_factory() -> WorkerFactory {
        Box::new(|_model_path: &str| {
            let (sender, mut receiver) = mpsc::channel::<WorkerCommand>(32);
            let handle = std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                rt.block_on(async move {
                    while let Some(cmd) = receiver.recv().await {
                        match cmd {
                            WorkerCommand::Shutdown => break,
                            WorkerCommand::HealthCheck { reply } => {
                                let _ = reply.send(BackendHealthStatus::Healthy);
                            }
                            WorkerCommand::StartSession { reply, config } => {
                                let _ = config;
                                let _ = reply.send(Ok(SessionHandle::new(1)));
                            }
                            WorkerCommand::EndSession { reply, .. } => {
                                let _ = reply.send(Ok(RecognitionOutcome::Unknown {
                                    raw_text: "stub".into(),
                                }));
                            }
                            _ => {} // other commands: silently consume
                        }
                    }
                });
            });
            (sender, handle)
        })
    }

    /// Create a factory whose worker thread immediately exits (drops receiver),
    /// simulating a crashed worker. Each call produces a new dead worker.
    fn dead_factory() -> WorkerFactory {
        Box::new(|_model_path: &str| {
            let (sender, _receiver) = mpsc::channel::<WorkerCommand>(1);
            // Receiver is dropped → sender.send() will fail immediately.
            let handle = std::thread::spawn(|| {});
            (sender, handle)
        })
    }

    /// Helper: replace the inner sender with a dead channel to simulate worker crash.
    fn kill_inner_channel(backend: &VoskInProcess) {
        let (dead_tx, _) = mpsc::channel::<WorkerCommand>(1);
        let mut inner = backend.inner.lock();
        inner.sender = dead_tx;
        // Take the worker handle so try_restart's join() doesn't block forever.
        inner.worker.take();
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
        let outcome = block_on(backend.end_session(handle)).expect("end_session should succeed");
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
        let handle = block_on(backend.start_session(SessionConfig {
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
        let result = block_on(backend.end_session(bogus_handle));
        assert!(
            matches!(result, Err(SpeechError::SessionNotFound { id: 999 })),
            "expected SessionNotFound error, got: {:?}",
            result,
        );
    }

    #[cfg(not(feature = "vosk-recognition"))]
    #[test]
    fn stub_backend_multiple_sessions() {
        let backend = VoskInProcess::new("nonexistent-model-path");

        let h1 = block_on(backend.start_session(SessionConfig {
            grammar_id: RecipientClass::ATC,
            session_id: "s1".to_string(),
            grammar_json: "[]".to_string(),
        }))
        .unwrap();

        let h2 = block_on(backend.start_session(SessionConfig {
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
        let handle = block_on(backend.start_session(SessionConfig {
            grammar_id: RecipientClass::GroundCrew,
            session_id: "swap-test".to_string(),
            grammar_json: "[\"request refueling\",\"[unk]\"]".to_string(),
        }))
        .expect("start should succeed");

        let result = block_on(backend.swap_grammar(&handle, "[\"jet fuel\",\"diesel\",\"[unk]\"]"));
        assert!(
            result.is_ok(),
            "swap_grammar should succeed for a known session"
        );

        let _ = block_on(backend.end_session(handle));
    }

    #[cfg(not(feature = "vosk-recognition"))]
    #[test]
    fn stub_backend_swap_grammar_fails_for_unknown_session() {
        let backend = VoskInProcess::new("nonexistent-model-path");
        let bogus = SessionHandle::new(999);
        let result = block_on(backend.swap_grammar(&bogus, "[\"[unk]\"]"));
        assert!(
            result.is_err(),
            "swap_grammar should fail for unknown session"
        );
        assert!(
            matches!(
                result.unwrap_err(),
                SpeechError::SessionNotFound { id: 999 }
            ),
            "expected SessionNotFound"
        );
    }

    #[cfg(not(feature = "vosk-recognition"))]
    #[test]
    fn stub_backend_partial_result_returns_empty_string() {
        let backend = VoskInProcess::new("nonexistent-model-path");
        let handle = block_on(backend.start_session(SessionConfig {
            grammar_id: RecipientClass::GroundCrew,
            session_id: "partial-test".to_string(),
            grammar_json: "[\"[unk]\"]".to_string(),
        }))
        .expect("start should succeed");

        let result = block_on(backend.partial_result(&handle));
        assert!(
            result.is_ok(),
            "partial_result should succeed for a known session"
        );
        assert_eq!(
            result.unwrap(),
            "",
            "stub partial_result should return empty string"
        );

        let _ = block_on(backend.end_session(handle));
    }

    #[cfg(not(feature = "vosk-recognition"))]
    #[test]
    fn stub_backend_partial_result_fails_for_unknown_session() {
        let backend = VoskInProcess::new("nonexistent-model-path");
        let bogus = SessionHandle::new(999);
        let result = block_on(backend.partial_result(&bogus));
        assert!(
            result.is_err(),
            "partial_result should fail for unknown session"
        );
        assert!(
            matches!(
                result.unwrap_err(),
                SpeechError::SessionNotFound { id: 999 }
            ),
            "expected SessionNotFound"
        );
    }

    #[test]
    #[ignore = "Requires VOSK_MODEL_PATH and vosk-recognition feature"]
    #[cfg(feature = "vosk-recognition")]
    fn start_push_end_session_roundtrip() {
        let Ok(model_path) = std::env::var("VOSK_MODEL_PATH") else {
            return;
        };

        let backend = VoskInProcess::new(model_path);
        let session = block_on(backend.start_session(SessionConfig {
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

        let outcome = block_on(backend.end_session(session)).expect("end_session should succeed");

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

    // -----------------------------------------------------------------------
    // Phase 2: Circuit breaker integration tests (no Vosk DLL)
    // -----------------------------------------------------------------------

    #[test]
    fn try_restart_succeeds_when_circuit_closed() {
        let backend = VoskInProcess::with_factory_and_max_restarts("fake", stub_factory(), 3);
        // Simulate worker death by replacing inner with a dead channel
        kill_inner_channel(&backend);
        let result = backend.try_restart();
        assert!(result.is_ok(), "restart should succeed: {:?}", result.err());
    }

    #[test]
    fn try_restart_fails_when_circuit_open() {
        let backend = VoskInProcess::with_factory_and_max_restarts("fake", stub_factory(), 1);
        // Exhaust the single restart
        let _ = backend.try_restart();
        // Second attempt should fail
        let result = backend.try_restart();
        assert!(result.is_err());
        assert!(
            matches!(
                result.unwrap_err(),
                SpeechError::CircuitBreakerOpen { used: 1, max: 1 }
            ),
            "expected CircuitBreakerOpen"
        );
    }

    #[test]
    fn try_restart_respects_max_restarts() {
        let backend = VoskInProcess::with_factory_and_max_restarts("fake", stub_factory(), 3);
        for i in 0..3 {
            let result = backend.try_restart();
            assert!(result.is_ok(), "restart {i} should succeed");
        }
        let result = backend.try_restart();
        assert!(result.is_err(), "4th restart should fail");
        assert!(
            matches!(
                result.unwrap_err(),
                SpeechError::CircuitBreakerOpen { used: 3, max: 3 }
            ),
            "expected CircuitBreakerOpen(3/3)"
        );
    }

    #[test]
    fn try_restart_replaces_sender() {
        let call_count = Arc::new(AtomicU32::new(0));
        let cc = call_count.clone();
        let factory: WorkerFactory = Box::new(move |_mp: &str| {
            cc.fetch_add(1, Ordering::SeqCst);
            let (sender, mut receiver) = mpsc::channel::<WorkerCommand>(1);
            let handle = std::thread::spawn(move || {
                // Drain the channel so Shutdown doesn't block
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                rt.block_on(async move {
                    while let Some(cmd) = receiver.recv().await {
                        if matches!(cmd, WorkerCommand::Shutdown) {
                            break;
                        }
                    }
                });
            });
            (sender, handle)
        });
        let backend = VoskInProcess::with_factory_and_max_restarts("fake", factory, 5);
        let _ = backend.try_restart();
        let _ = backend.try_restart();
        assert_eq!(call_count.load(Ordering::SeqCst), 3); // 1 initial + 2 restarts
    }

    #[test]
    fn restart_on_dead_worker_recovers() {
        // Build with stub_factory, kill the worker, verify health_check recovers.
        // This tests the full send → fail → try_restart → retry → succeed path.
        let backend = VoskInProcess::with_factory_and_max_restarts("fake", stub_factory(), 3);
        kill_inner_channel(&backend);
        // Now a send will fail, triggering try_restart which uses stub_factory
        let result = block_on(backend.health_check());
        match result {
            BackendHealthStatus::Healthy => {} // recovered via restart
            other => panic!("expected Healthy after restart, got: {:?}", other),
        }
    }

    #[test]
    fn restart_on_dead_worker_with_circuit_open_returns_error() {
        let backend = VoskInProcess::with_factory_and_max_restarts("fake", dead_factory(), 1);
        // dead_factory drops the receiver immediately, so first send fails.
        // try_restart spawns another dead worker (max=1 → succeeds, consumes 1 restart).
        // Retry send also fails → returns "worker offline after restart".
        let result = block_on(backend.start_session(SessionConfig {
            grammar_id: RecipientClass::ATC,
            session_id: "test".to_string(),
            grammar_json: "[\"[unk]\"]".to_string(),
        }));
        assert!(result.is_err());
    }

    /// Defensive test: verifies that the Mutex serializes concurrent restart
    /// attempts correctly. In the production architecture, all calls to
    /// VoskInProcess are serialized by the actor's single-threaded runtime,
    /// so true concurrent restarts cannot occur. This test validates the
    /// Mutex contract, not a production scenario.
    #[test]
    fn restart_serialization_via_lock_is_correct() {
        let backend = Arc::new(VoskInProcess::with_factory_and_max_restarts(
            "fake",
            stub_factory(),
            3,
        ));
        let mut handles = vec![];
        for _ in 0..5 {
            let b = backend.clone();
            handles.push(std::thread::spawn(move || b.try_restart()));
        }
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let successes = results.iter().filter(|r| r.is_ok()).count();
        let failures = results.iter().filter(|r| r.is_err()).count();
        // Exactly 3 should succeed (max_restarts=3), remaining 2 fail
        assert_eq!(successes, 3);
        assert_eq!(failures, 2);
    }

    #[cfg(feature = "vosk-recognition")]
    struct TestModel<'a>(&'a AtomicBool);

    #[cfg(feature = "vosk-recognition")]
    impl std::borrow::Borrow<vosk::Model> for TestModel<'_> {
        fn borrow(&self) -> &vosk::Model {
            panic!("test model has no native recognizer");
        }
    }

    #[cfg(feature = "vosk-recognition")]
    impl Drop for TestModel<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    #[cfg(feature = "vosk-recognition")]
    #[test]
    fn worker_admitted_model_is_owned_until_stop() {
        let released = AtomicBool::new(false);
        let (sender, receiver) = mpsc::channel(2);
        let (reply, health) = oneshot::channel();
        sender
            .try_send(WorkerCommand::HealthCheck { reply })
            .unwrap();
        thread::scope(|scope| {
            let model_released = &released;
            let worker = scope.spawn(move || {
                block_on(worker_loop(
                    receiver,
                    "unused".into(),
                    Some(&|| true),
                    |_| Some(TestModel(model_released)),
                ));
            });
            let status = block_on(async {
                tokio::time::timeout(std::time::Duration::from_secs(2), health).await
            });
            let held = !released.load(Ordering::Acquire);
            let _ = sender.try_send(WorkerCommand::Shutdown);
            drop(sender);
            worker.join().unwrap();
            assert!(matches!(status, Ok(Ok(BackendHealthStatus::Healthy))));
            assert!(held);
            assert!(released.load(Ordering::Acquire));
        });
    }

    #[cfg(feature = "vosk-recognition")]
    #[test]
    fn worker_retired_during_model_construction_never_serves() {
        let allowed = AtomicBool::new(true);
        let released = AtomicBool::new(false);
        let (entered, constructing) = std::sync::mpsc::sync_channel(0);
        let (release, resume) = std::sync::mpsc::sync_channel(0);
        let (sender, receiver) = mpsc::channel(1);
        let (finished, completed) = std::sync::mpsc::channel();
        thread::scope(|scope| {
            let allowed = &allowed;
            let model_released = &released;
            let worker = scope.spawn(move || {
                block_on(worker_loop(
                    receiver,
                    "unused".into(),
                    Some(&|| allowed.load(Ordering::Acquire)),
                    |_| {
                        entered.send(()).unwrap();
                        resume.recv().unwrap();
                        Some(TestModel(model_released))
                    },
                ));
                finished.send(()).unwrap();
            });
            constructing.recv().unwrap();
            allowed.store(false, Ordering::Release);
            release.send(()).unwrap();
            let closed = completed
                .recv_timeout(std::time::Duration::from_secs(2))
                .is_ok();
            drop(sender);
            worker.join().unwrap();
            assert!(closed, "late model kept its command receiver open");
            assert!(released.load(Ordering::Acquire));
        });
    }

    #[test]
    fn worker_restart_reports_failed_join_when_quit_denies_replacement() {
        let allowed = Arc::new(AtomicBool::new(true));
        let (admitted, joining) = std::sync::mpsc::sync_channel(0);
        let (release, held) = std::sync::mpsc::channel();
        let held = Mutex::new(Some(held));
        let factory: WorkerFactory = Box::new(move |_| {
            let (sender, receiver) = mpsc::channel(1);
            let held = held.lock().take().expect("replacement must not spawn");
            let handle = thread::spawn(move || {
                let _receiver = receiver;
                held.recv().unwrap();
                panic!("native worker join fixture");
            });
            (sender, handle)
        });
        let mut backend = VoskInProcess::with_factory_and_max_restarts("unused", factory, 3);
        backend.admission = Some({
            let allowed = allowed.clone();
            Arc::new(move || {
                if allowed.load(Ordering::Acquire) {
                    admitted.send(()).unwrap();
                    return true;
                }
                false
            })
        });
        let actor = thread::spawn(move || {
            let _ = backend.try_restart();
        });
        joining.recv().unwrap();
        allowed.store(false, Ordering::Release);
        release.send(()).unwrap();
        let failure = actor
            .join()
            .expect_err("native join panic must reach the actor join");
        assert_eq!(
            failure.downcast_ref::<&str>(),
            Some(&"native worker join fixture")
        );
    }

    #[test]
    fn worker_restart_does_not_spawn_after_retirement() {
        let allowed = Arc::new(AtomicBool::new(true));
        let mut backend = VoskInProcess::with_factory_and_max_restarts("fake", stub_factory(), 3);
        backend.admission = Some({
            let allowed = allowed.clone();
            Arc::new(move || allowed.load(Ordering::Acquire))
        });
        allowed.store(false, Ordering::Release);
        assert!(matches!(
            backend.try_restart(),
            Err(SpeechError::WorkerOffline)
        ));
        assert!(backend.inner.lock().worker.is_some());
        assert_eq!(backend.restart_state.lock().restart_count(), 0);
    }

    /// Verify that dropping VoskInProcess after restarts closes and joins the
    /// final worker.
    #[test]
    fn drop_after_restart_shuts_down_final_worker() {
        let backend = VoskInProcess::with_factory_and_max_restarts("fake", stub_factory(), 3);
        // Perform a restart
        let _ = backend.try_restart();
        drop(backend);
        // If we reach here, Drop completed successfully.
    }

    // -----------------------------------------------------------------------
    // Phase 3: Crash-recovery scenario tests
    // -----------------------------------------------------------------------

    /// Tests that push_audio recovers after a worker crash mid-session, but
    /// documents that the session itself is lost (the new worker has a fresh
    /// session map).
    #[test]
    fn push_audio_recovers_after_mid_session_crash() {
        let backend = VoskInProcess::with_factory_and_max_restarts("fake", stub_factory(), 3);
        let session = block_on(backend.start_session(SessionConfig {
            grammar_id: RecipientClass::ATC,
            session_id: "crash-test".to_string(),
            grammar_json: "[\"[unk]\"]".to_string(),
        }))
        .expect("start should succeed");

        // Kill worker mid-session
        kill_inner_channel(&backend);

        // push_audio should trigger restart and succeed (channel recovers)
        let result = backend.push_audio(
            &session,
            &AudioChunk {
                samples: vec![0; 160],
                timestamp_ms: 100,
            },
        );
        assert!(result.is_ok(), "push_audio should recover");

        // end_session on the new worker: the session handle from the old worker
        // is unknown to the new worker. This documents the session-loss contract:
        // the circuit breaker restarts the worker, but active sessions are lost.
        let outcome = block_on(backend.end_session(session));
        // The stub worker returns Unknown for any session (it doesn't track them),
        // but a real restarted worker would return an error for the old handle.
        // Either way, the caller must be prepared for session loss after restart.
        assert!(
            outcome.is_ok(),
            "end_session should not panic on restarted worker"
        );
    }

    #[test]
    fn repeated_crashes_exhaust_circuit_breaker() {
        // Factory that always produces dead workers (receiver dropped immediately).
        let backend = VoskInProcess::with_factory_and_max_restarts("fake", dead_factory(), 2);

        // Restart-consumption arithmetic per health_check() call:
        //   1. send(HealthCheck) to current worker → fails (channel closed)
        //   2. try_restart() → spawns new dead worker, consumes 1 restart
        //   3. retry send(HealthCheck) to new worker → fails (also dead)
        //   4. returns Unavailable("worker offline after restart")
        //
        // So each health_check() call consumes exactly 1 restart.
        // With max_restarts=2, two calls exhaust the budget.

        // Call 1: consumes restart #1 (1 of 2 used)
        let status1 = block_on(backend.health_check());
        assert!(matches!(status1, BackendHealthStatus::Unavailable { .. }));

        // Call 2: consumes restart #2 (2 of 2 used, breaker now open)
        let status2 = block_on(backend.health_check());
        assert!(matches!(status2, BackendHealthStatus::Unavailable { .. }));

        // Call 3: send fails → try_restart() → circuit breaker open → Unavailable
        let status3 = block_on(backend.health_check());
        match status3 {
            BackendHealthStatus::Unavailable { reason } => {
                assert!(
                    reason.contains("circuit breaker open"),
                    "expected circuit breaker open in reason string, got: {reason}"
                );
            }
            _ => panic!("expected circuit breaker open"),
        }
    }

    // -----------------------------------------------------------------------
    // Phase 4: send_with_restart retry consolidation tests
    // -----------------------------------------------------------------------

    #[test]
    fn send_with_restart_retries_on_dead_worker() {
        // Create backend with stub_factory, kill the worker, verify recovery
        let backend = VoskInProcess::with_factory_and_max_restarts("fake", stub_factory(), 3);
        kill_inner_channel(&backend);
        let result = block_on(backend.start_session(SessionConfig {
            grammar_id: RecipientClass::ATC,
            session_id: "test".to_string(),
            grammar_json: "[\"[unk]\"]".to_string(),
        }));
        assert!(result.is_ok(), "should recover via restart");
    }

    #[test]
    fn send_with_restart_surfaces_circuit_breaker_error() {
        let backend = VoskInProcess::with_factory_and_max_restarts("fake", dead_factory(), 0);
        let result = block_on(backend.start_session(SessionConfig {
            grammar_id: RecipientClass::ATC,
            session_id: "test".to_string(),
            grammar_json: "[\"[unk]\"]".to_string(),
        }));
        assert!(result.is_err());
        assert!(
            matches!(
                result.unwrap_err(),
                SpeechError::CircuitBreakerOpen { used: 0, max: 0 }
            ),
            "expected CircuitBreakerOpen"
        );
    }
}
