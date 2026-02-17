#[cfg(feature = "vosk-recognition")]
use std::collections::HashMap;
#[cfg(not(feature = "vosk-recognition"))]
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::thread::{self, JoinHandle};

use tokio::sync::{mpsc, oneshot};

use super::{AudioChunk, RecognitionOutcome, RecognizerBackend, SessionConfig, SessionHandle};

enum WorkerCommand {
    StartSession {
        config: SessionConfig,
        reply: oneshot::Sender<Result<SessionHandle, String>>,
    },
    PushAudio {
        session: SessionHandle,
        chunk: AudioChunk,
    },
    EndSession {
        session: SessionHandle,
        reply: oneshot::Sender<RecognitionOutcome>,
    },
    Shutdown,
}

pub struct VoskInProcess {
    sender: mpsc::Sender<WorkerCommand>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl VoskInProcess {
    pub fn new(model_path: impl Into<String>) -> Self {
        let model_path = model_path.into();
        let (sender, receiver) = mpsc::channel(32);
        let worker = thread::spawn(move || worker_loop(receiver, model_path));

        Self {
            sender,
            worker: Mutex::new(Some(worker)),
        }
    }
}

impl Drop for VoskInProcess {
    fn drop(&mut self) {
        let _ = self.sender.try_send(WorkerCommand::Shutdown);
        if let Ok(mut guard) = self.worker.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
    }
}

impl RecognizerBackend for VoskInProcess {
    fn start_session(&self, config: SessionConfig) -> Result<SessionHandle, String> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.sender
            .blocking_send(WorkerCommand::StartSession {
                config,
                reply: reply_tx,
            })
            .map_err(|_| "worker offline".to_string())?;

        reply_rx
            .blocking_recv()
            .map_err(|_| "worker reply channel closed".to_string())?
    }

    fn push_audio(&self, session: &SessionHandle, chunk: &AudioChunk) -> Result<(), String> {
        match self.sender.try_send(WorkerCommand::PushAudio {
            session: *session,
            chunk: chunk.clone(),
        }) {
            Ok(()) => Ok(()),
            Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => Err("overloaded".to_string()),
            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                Err("worker offline".to_string())
            }
        }
    }

    fn end_session(&self, session: SessionHandle) -> Result<RecognitionOutcome, String> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.sender
            .blocking_send(WorkerCommand::EndSession {
                session,
                reply: reply_tx,
            })
            .map_err(|_| "worker offline".to_string())?;

        reply_rx
            .blocking_recv()
            .map_err(|_| "worker reply channel closed".to_string())
    }
}

#[cfg(feature = "vosk-recognition")]
fn worker_loop(mut receiver: mpsc::Receiver<WorkerCommand>, model_path: String) {
    let model = match vosk::Model::new(&model_path) {
        Some(model) => Some(model),
        None => None,
    };
    let next_session = AtomicU64::new(1);
    let mut sessions = HashMap::new();

    while let Some(command) = receiver.blocking_recv() {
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
            WorkerCommand::EndSession { session, reply } => {
                let outcome = match sessions.remove(&session) {
                    Some(mut recognizer) => map_final_result(recognizer.final_result()),
                    None => RecognitionOutcome::Error(format!("session not found: {}", session.0)),
                };
                let _ = reply.send(outcome);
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
fn worker_loop(mut receiver: mpsc::Receiver<WorkerCommand>, _model_path: String) {
    let next_session = AtomicU64::new(1);
    let mut sessions = HashSet::new();

    while let Some(command) = receiver.blocking_recv() {
        match command {
            WorkerCommand::StartSession { reply, .. } => {
                let handle = SessionHandle(next_session.fetch_add(1, Ordering::Relaxed));
                sessions.insert(handle);
                let _ = reply.send(Ok(handle));
            }
            WorkerCommand::PushAudio { session, .. } => {
                let _ = sessions.get(&session);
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
            WorkerCommand::Shutdown => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::speech::RecipientClass;

    #[test]
    #[ignore = "Requires VOSK_MODEL_PATH and vosk-recognition feature"]
    #[cfg(feature = "vosk-recognition")]
    fn start_push_end_session_roundtrip() {
        let Ok(model_path) = std::env::var("VOSK_MODEL_PATH") else {
            return;
        };

        let backend = VoskInProcess::new(model_path);
        let session = backend
            .start_session(SessionConfig {
                grammar_id: RecipientClass::ATC,
                session_id: "worker-test".to_string(),
                grammar_json: "[\"request landing\",\"request takeoff\",\"[unk]\"]".to_string(),
            })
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

        let outcome = backend
            .end_session(session)
            .expect("end_session should succeed");

        match outcome {
            RecognitionOutcome::Intent { .. } | RecognitionOutcome::Unknown { .. } => {}
            _ => panic!("unexpected recognition outcome"),
        }
    }
}
