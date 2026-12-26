use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::sync::Mutex;
use std::thread;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use log::{info, warn};
use tokio::runtime::Builder;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::sleep_until;

use crate::grammar::GrammarManager;
use crate::orchestrator::{RecognitionOrchestrator, SessionMode};
use crate::radio_session::{
    build_legacy_radio_session_start_config, build_radio_session_start_config,
    RadioSessionStartConfig,
};
use crate::BackendHealthStatus;
use crate::PttPressOutcome;
use crate::RecipientClass;
use crate::RecognitionResult;
use crate::SpeechError;
use kiki_core::world_model_types::RadioContext;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dropped {
    NoSession,
    Overloaded,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionTerminalCause {
    Timeout,
}

#[derive(Debug, Clone)]
pub struct SessionTerminalEvent {
    pub session_id: String,
    pub terminal_cause: SessionTerminalCause,
    /// Monotonic, in-process timestamp for latency/ordering checks.
    ///
    /// This value is intentionally not persisted or serialized across process
    /// boundaries. It is only used by runtime components in the same process
    /// (e.g., UI event-loop timeout UX propagation timing).
    pub occurred_at: Instant,
}

/// Decision made by the speech actor for a session-matched cancellation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionCancellation {
    Cancelled,
    TimedOut,
    NotCurrent,
}

enum ControlCommand {
    Press {
        context: RadioContext,
        reply: oneshot::Sender<PttPressOutcome>,
    },
    Release {
        reply: oneshot::Sender<RecognitionResult>,
    },
    Cancel {
        session_id: String,
        quiescence: oneshot::Receiver<bool>,
        reply: oneshot::Sender<SessionCancellation>,
    },
    SetCaptureDrops {
        count: u32,
        count_16k: u32,
    },
    StartTest {
        class: RecipientClass,
        reply: oneshot::Sender<Result<(), SpeechError>>,
    },
    StopTest {
        reply: oneshot::Sender<RecognitionResult>,
    },
    HealthCheck {
        reply: oneshot::Sender<BackendHealthStatus>,
    },
}

pub struct SpeechHandle {
    control_tx: mpsc::Sender<ControlCommand>,
    audio_tx: mpsc::Sender<Vec<i16>>,
    partial_rx: watch::Receiver<Option<String>>,
    terminal_rx: watch::Receiver<Option<SessionTerminalEvent>>,
    session_active: Arc<AtomicBool>,
    worker: Mutex<Option<JoinHandle<()>>>,
    stop: watch::Sender<bool>,
    retirement: watch::Sender<Option<bool>>,
}

impl SpeechHandle {
    pub fn new(
        orchestrator: RecognitionOrchestrator,
        grammar_manager: Arc<GrammarManager>,
        session_timeout: Duration,
        audio_rx_16k: mpsc::Receiver<Vec<i16>>,
    ) -> Self {
        Self::new_with_admission(
            orchestrator,
            grammar_manager,
            session_timeout,
            audio_rx_16k,
            Arc::new(|| true),
        )
    }

    /// Start the actor only if its application still admits activation.
    pub fn new_with_admission(
        orchestrator: RecognitionOrchestrator,
        grammar_manager: Arc<GrammarManager>,
        session_timeout: Duration,
        audio_rx_16k: mpsc::Receiver<Vec<i16>>,
        allows_activation: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Self {
        let (stop, stopping) = watch::channel(false);
        let (control_tx, control_rx) = mpsc::channel(32);
        let (audio_tx, audio_rx) = mpsc::channel(256);
        let (partial_tx, partial_rx) = watch::channel::<Option<String>>(None);
        let (terminal_tx, terminal_rx) = watch::channel::<Option<SessionTerminalEvent>>(None);
        let session_active = Arc::new(AtomicBool::new(false));
        let session_active_for_actor = Arc::clone(&session_active);

        let worker = thread::Builder::new()
            .name("speech-actor".to_string())
            .spawn(move || {
                let runtime = Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("failed to build speech actor runtime");
                if !allows_activation() {
                    return;
                }
                runtime.block_on(run_actor(
                    orchestrator,
                    grammar_manager,
                    control_rx,
                    audio_rx,
                    audio_rx_16k,
                    partial_tx,
                    terminal_tx,
                    session_active_for_actor,
                    session_timeout,
                    stopping,
                    allows_activation,
                ));
            })
            .expect("failed to spawn speech actor thread");

        Self {
            control_tx,
            audio_tx,
            partial_rx,
            terminal_rx,
            session_active,
            worker: Mutex::new(Some(worker)),
            stop,
            retirement: watch::channel(None).0,
        }
    }

    pub async fn press(&self, context: RadioContext) -> PttPressOutcome {
        let (reply_tx, reply_rx) = oneshot::channel();
        if self
            .control_tx
            .send(ControlCommand::Press {
                context,
                reply: reply_tx,
            })
            .await
            .is_err()
        {
            return PttPressOutcome::Error("speech actor offline".to_string());
        }

        reply_rx
            .await
            .unwrap_or_else(|_| PttPressOutcome::Error("speech actor offline".to_string()))
    }

    pub fn push_audio_chunk_24k(&self, samples: &[i16]) -> Result<(), Dropped> {
        if samples.is_empty() {
            return Ok(());
        }
        if !self.session_active.load(Ordering::SeqCst) {
            return Err(Dropped::NoSession);
        }

        match self.audio_tx.try_send(samples.to_vec()) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(_)) => Err(Dropped::Overloaded),
            Err(mpsc::error::TrySendError::Closed(_)) => Err(Dropped::Closed),
        }
    }

    pub async fn release(&self) -> RecognitionResult {
        let (reply_tx, reply_rx) = oneshot::channel();
        if self
            .control_tx
            .send(ControlCommand::Release { reply: reply_tx })
            .await
            .is_err()
        {
            return RecognitionResult::Error("speech actor offline".to_string());
        }

        reply_rx
            .await
            .unwrap_or_else(|_| RecognitionResult::Error("speech actor offline".to_string()))
    }

    /// Cancel only the named session. Claim it before awaiting the producer's
    /// bounded quiescence signal. A prior matching timeout remains authoritative.
    pub async fn cancel_session(
        &self,
        session_id: &str,
        quiescence: oneshot::Receiver<bool>,
    ) -> SessionCancellation {
        let (reply, result) = oneshot::channel();
        if self
            .control_tx
            .send(ControlCommand::Cancel {
                session_id: session_id.to_owned(),
                quiescence,
                reply,
            })
            .await
            .is_err()
        {
            return SessionCancellation::NotCurrent;
        }
        result.await.unwrap_or(SessionCancellation::NotCurrent)
    }

    /// Report the number of audio chunks dropped by the cpal drain thread during
    /// the current PTT session. Call this just before [`release`] so the count
    /// is available when `SessionMetrics` is constructed.
    ///
    /// Fire-and-forget: if the actor is offline the count is silently dropped.
    pub fn set_capture_drops(&self, count: u32, count_16k: u32) {
        let _ = self
            .control_tx
            .try_send(ControlCommand::SetCaptureDrops { count, count_16k });
    }

    pub async fn start_test(&self, class: RecipientClass) -> Result<(), SpeechError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.control_tx
            .send(ControlCommand::StartTest {
                class,
                reply: reply_tx,
            })
            .await
            .map_err(|_| SpeechError::ActorOffline)?;

        reply_rx.await.map_err(|_| SpeechError::ActorOffline)?
    }

    pub async fn stop_test(&self) -> RecognitionResult {
        let (reply_tx, reply_rx) = oneshot::channel();
        if self
            .control_tx
            .send(ControlCommand::StopTest { reply: reply_tx })
            .await
            .is_err()
        {
            return RecognitionResult::Error("speech actor offline".to_string());
        }

        reply_rx
            .await
            .unwrap_or_else(|_| RecognitionResult::Error("speech actor offline".to_string()))
    }

    pub fn subscribe_partials(&self) -> watch::Receiver<Option<String>> {
        self.partial_rx.clone()
    }

    pub fn subscribe_session_terminal_events(
        &self,
    ) -> watch::Receiver<Option<SessionTerminalEvent>> {
        self.terminal_rx.clone()
    }

    pub fn is_session_active(&self) -> bool {
        self.session_active.load(Ordering::SeqCst)
    }

    /// Probe the underlying recognition backend for readiness.
    ///
    /// Returns `Ok(BackendHealthStatus)` if the actor responded, or
    /// `Err(SpeechError::ActorOffline)` if the actor itself is offline (control channel closed).
    pub async fn health_check(&self) -> Result<BackendHealthStatus, SpeechError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.control_tx
            .send(ControlCommand::HealthCheck { reply: reply_tx })
            .await
            .map_err(|_| SpeechError::ActorOffline)?;

        reply_rx.await.map_err(|_| SpeechError::ActorOffline)
    }

    pub async fn shutdown(&self) {
        let _ = self.shutdown_confirmed().await;
    }

    /// Stop once and observe the actor join. Dropping this future only drops
    /// the observation after the first poll has transferred the join handle.
    pub async fn shutdown_confirmed(&self) -> bool {
        let mut result = self.retirement.subscribe();
        {
            let mut worker = self
                .worker
                .lock()
                .expect("speech worker handle lock poisoned");
            if let Some(handle) = worker.take() {
                self.stop.send_replace(true);
                let retirement = self.retirement.clone();
                tokio::task::spawn_blocking(move || {
                    retirement.send_replace(Some(handle.join().is_ok()));
                });
            }
        }
        let confirmed = result
            .wait_for(Option::is_some)
            .await
            .is_ok_and(|outcome| *outcome == Some(true));
        confirmed
    }
}

/// Start a recognition session from a [`RadioSessionStartConfig`], storing the
/// session-active flag and clearing the partial transcript.
///
/// Shared by both the dynamic (structured) and legacy (grammar-only) Press paths
/// to eliminate duplicated `session_active.store` / `partial_tx.send` /
/// [`PttPressOutcome::SessionStarted`] handling.
async fn start_structured_session(
    orchestrator: &mut RecognitionOrchestrator,
    session_active: &Arc<AtomicBool>,
    partial_tx: &watch::Sender<Option<String>>,
    radio_start: RadioSessionStartConfig,
) -> PttPressOutcome {
    let recipient_class = radio_start.fallback_class;
    match orchestrator
        .on_ptt_start_async(SessionMode::Structured {
            fallback_class: radio_start.fallback_class,
            grammar_json: radio_start.grammar_json,
            parser_config: radio_start.parser_config,
            require_explicit_recipient: radio_start.require_explicit_recipient,
        })
        .await
    {
        Ok(session_id) => {
            session_active.store(true, Ordering::SeqCst);
            let _ = partial_tx.send(None);
            PttPressOutcome::SessionStarted {
                recipient_class,
                session_id,
            }
        }
        Err(error) => {
            session_active.store(false, Ordering::SeqCst);
            PttPressOutcome::Error(error.to_string())
        }
    }
}

/// # Safety
///
/// This function **must** run on a single-threaded tokio runtime
/// (`Builder::new_current_thread()`).  The `tokio::select!` loop inside
/// relies on the guarantee that at most one arm executes per iteration.
/// On a multi-threaded runtime, multiple arms could fire concurrently,
/// leading to double-finalization of the recognition session.
///
/// The [`AtomicBool`] swap on `session_active` acts as a serialization
/// guard (see the safety comment block inside the timeout arm), but this
/// guard is only sound because the single-threaded runtime ensures
/// mutual exclusion between `select!` arms.
#[allow(clippy::too_many_arguments)]
async fn run_actor(
    mut orchestrator: RecognitionOrchestrator,
    grammar_manager: Arc<GrammarManager>,
    mut control_rx: mpsc::Receiver<ControlCommand>,
    mut audio_rx: mpsc::Receiver<Vec<i16>>,
    mut audio_rx_16k: mpsc::Receiver<Vec<i16>>,
    partial_tx: watch::Sender<Option<String>>,
    terminal_tx: watch::Sender<Option<SessionTerminalEvent>>,
    session_active: Arc<AtomicBool>,
    session_timeout: Duration,
    mut stopping: watch::Receiver<bool>,
    allows_activation: Arc<dyn Fn() -> bool + Send + Sync>,
) {
    debug_assert!(
        tokio::runtime::Handle::current().runtime_flavor()
            == tokio::runtime::RuntimeFlavor::CurrentThread,
        "speech actor must run on a current_thread runtime"
    );

    // Actor-local timeout deadline. Set when a session starts, cleared on release/stop/shutdown.
    let mut timeout_deadline: Option<tokio::time::Instant> = None;
    // Stores the recognition result when a session is auto-finalized by timeout.
    // The subsequent Release command will return this stored result instead of
    // calling `on_ptt_release_async` again, preventing silent result loss.
    let mut timeout_result: Option<(Option<String>, RecognitionResult)> = None;
    // Session id tracked for authoritative terminal-cause signaling.
    let mut active_session_id: Option<String> = None;

    while !control_rx.is_closed() || !audio_rx.is_closed() {
        // Build a sleep future from the deadline (or a far-future instant if no deadline).
        let timeout_instant = timeout_deadline
            .unwrap_or_else(|| tokio::time::Instant::now() + Duration::from_secs(86400));

        tokio::select! {
            _ = async { let _ = stopping.wait_for(|stopped| *stopped).await; } => break,
            Some(command) = control_rx.recv() => {
                if *stopping.borrow() || !allows_activation() { break; }
                match command {
                    ControlCommand::Press { context, reply } => {
                        let outcome = if let Some(radio_start) = build_radio_session_start_config(
                            &context,
                            grammar_manager.as_ref(),
                            &orchestrator.recipient_tokens(),
                            orchestrator.resolver(),
                        ) {
                            let preview: Vec<String> =
                                radio_start.grammar_phrases.iter().take(10).cloned().collect();
                            info!(
                                "[speech::actor] dynamic radio grammar generated: phrase_count={} fallback_class={} recipients_on_frequency={} preview={:?}",
                                radio_start.grammar_phrases.len(),
                                radio_start.fallback_class,
                                context.recipients_on_frequency.len(),
                                preview,
                            );
                            start_structured_session(
                                &mut orchestrator,
                                &session_active,
                                &partial_tx,
                                radio_start,
                            )
                            .await
                        } else {
                            match context.recipient_class() {
                                Some(recipient_class) => {
                                    let radio_start = build_legacy_radio_session_start_config(
                                        recipient_class,
                                        grammar_manager.as_ref(),
                                    );
                                    start_structured_session(
                                        &mut orchestrator,
                                        &session_active,
                                        &partial_tx,
                                        radio_start,
                                    )
                                    .await
                                }
                                None => {
                                    PttPressOutcome::UnmappedCategory {
                                        category: context.recipient_category.clone(),
                                    }
                                }
                            }
                        };
                        // Set timeout deadline on successful session start and
                        // discard any stale timeout result from a previous session.
                        if matches!(outcome, PttPressOutcome::SessionStarted { .. }) {
                            timeout_deadline = Some(tokio::time::Instant::now() + session_timeout);
                            timeout_result = None;
                            if let PttPressOutcome::SessionStarted { session_id, .. } = &outcome {
                                active_session_id = Some(session_id.clone());
                            }
                        } else {
                            active_session_id = None;
                        }
                        let _ = reply.send(outcome);
                    }
                    ControlCommand::Release { reply } => {
                        timeout_deadline = None;
                        let outcome = if let Some((_, stored)) = timeout_result.take() {
                            // Session already finalized by timeout; return the stored result.
                            stored
                        } else if !session_active.swap(false, Ordering::SeqCst) {
                            RecognitionResult::Error("no active recognition session".to_string())
                        } else {
                            let result = orchestrator.on_ptt_release_async(false).await;
                            let _ = partial_tx.send(None);
                            result
                        };
                        active_session_id = None;
                        let _ = reply.send(outcome);
                    }
                    ControlCommand::Cancel { session_id, quiescence, reply } => {
                        let decision = if active_session_id.as_deref() == Some(session_id.as_str())
                            && session_active.swap(false, Ordering::SeqCst)
                        {
                            timeout_deadline = None;
                            active_session_id = None;
                            let _ = partial_tx.send(None);
                            orchestrator.abort_active_session_async().await;
                            SessionCancellation::Cancelled
                        } else if active_session_id.is_none()
                            && timeout_result.as_ref().is_some_and(|(id, _)| id.as_deref() == Some(session_id.as_str()))
                        {
                            SessionCancellation::TimedOut
                        } else {
                            SessionCancellation::NotCurrent
                        };
                        if decision != SessionCancellation::NotCurrent && quiescence.await == Ok(true) {
                            while audio_rx.try_recv().is_ok() {}
                            while audio_rx_16k.try_recv().is_ok() {}
                        }
                        let _ = reply.send(decision);
                    }
                    ControlCommand::SetCaptureDrops { count, count_16k } => {
                        orchestrator.set_active_session_capture_drops(count);
                        orchestrator.set_active_session_16k_capture_drops(count_16k);
                    }
                    ControlCommand::StartTest { class, reply } => {
                        orchestrator.set_rio_fallback_enabled(false);
                        let grammar_json = grammar_manager.get_grammar_json(class).to_string();
                        let outcome = orchestrator
                            .on_ptt_start_async(SessionMode::PerClass {
                                recipient_class: class,
                                grammar_json,
                            })
                            .await;
                        if let Ok(session_id) = &outcome {
                            session_active.store(true, Ordering::SeqCst);
                            let _ = partial_tx.send(None);
                            timeout_deadline = Some(tokio::time::Instant::now() + session_timeout);
                            active_session_id = Some(session_id.clone());
                        } else {
                            orchestrator.set_rio_fallback_enabled(true);
                            session_active.store(false, Ordering::SeqCst);
                            active_session_id = None;
                        }
                        let _ = reply.send(outcome.map(|_| ()));
                    }
                    ControlCommand::StopTest { reply } => {
                        timeout_deadline = None;
                        let result = if session_active.swap(false, Ordering::SeqCst) {
                            let result = orchestrator.on_ptt_release_async(false).await;
                            orchestrator.set_rio_fallback_enabled(true);
                            result
                        } else {
                            orchestrator.set_rio_fallback_enabled(true);
                            RecognitionResult::Error("no active recognition session".to_string())
                        };
                        active_session_id = None;
                        let _ = partial_tx.send(None);
                        let _ = reply.send(result);
                    }
                    ControlCommand::HealthCheck { reply } => {
                        let status = orchestrator.check_backend_health().await;
                        let _ = reply.send(status);
                    }
                }
            }
            Some(samples) = audio_rx.recv() => {
                if *stopping.borrow() || !allows_activation() { break; }
                if !session_active.load(Ordering::SeqCst) { continue; }
                orchestrator.on_audio_chunk_24k_only(&samples).await;
            }
            Some(samples) = audio_rx_16k.recv() => {
                if *stopping.borrow() || !allows_activation() { break; }
                if !session_active.load(Ordering::SeqCst) {
                    continue;
                }
                orchestrator.on_audio_chunk_16k_async(samples).await;
                publish_partial(&partial_tx, orchestrator.last_partial_text());
            }
            _ = sleep_until(timeout_instant), if timeout_deadline.is_some() => {
                if *stopping.borrow() || !allows_activation() { break; }
                // Race guard: only finalize if the session is still active.
                // If Release already arrived and set session_active=false,
                // swap returns false and we skip finalization (no double-finalize).
                //
                // Safety: the actor runs on a single-threaded tokio runtime
                // (`Builder::new_current_thread()`), so `tokio::select!` arms are
                // mutually exclusive — at most one runs per iteration.  The
                // `session_active` AtomicBool swap provides serialization: whichever
                // arm observes `true` first owns finalization.  The subsequent
                // Release (if any) will find `timeout_result` populated and return
                // that stored result instead of calling `on_ptt_release_async` again.
                if session_active.swap(false, Ordering::SeqCst) {
                    warn!("[speech::actor] session timeout after {:?} — auto-finalizing", session_timeout);
                    if let Some(session_id) = active_session_id.clone() {
                        let _ = terminal_tx.send(Some(SessionTerminalEvent {
                            session_id,
                            terminal_cause: SessionTerminalCause::Timeout,
                            occurred_at: Instant::now(),
                        }));
                    }
                    let result = orchestrator.on_ptt_release_async(true).await;
                    let _ = partial_tx.send(None);
                    timeout_result = Some((active_session_id.clone(), result));
                }
                active_session_id = None;
                timeout_deadline = None;
            }
            else => break,
        }
    }
    session_active.store(false, Ordering::SeqCst);
    orchestrator.abort_active_session_async().await;
    let _ = partial_tx.send(None);
}

fn publish_partial(tx: &watch::Sender<Option<String>>, text: Option<&str>) {
    tx.send_if_modified(|current| {
        if current.as_deref() == text {
            return false;
        }
        *current = text.map(str::to_owned);
        true
    });
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use super::{Dropped, SessionTerminalCause};
    use crate::test_helpers::{
        make_speech_handle, make_speech_handle_with_backend,
        make_speech_handle_with_backend_and_timeout, CapturingBackend, ConfigurableBackend,
        FailingHealthBackend,
    };
    use crate::PttPressOutcome;
    use crate::RecognitionResult;
    use crate::{RecipientClass, RecognitionOutcome, RecognizerBackend, SessionConfig};
    use kiki_core::world_model_types::RadioContext;

    #[test]
    fn partial_notifications_follow_text_changes_and_session_resets() {
        let (tx, mut rx) = super::watch::channel(None);
        for text in ["tower", "tower inbound", "tower"] {
            super::publish_partial(&tx, Some(text));
            assert!(rx.has_changed().unwrap());
            assert_eq!(rx.borrow_and_update().as_deref(), Some(text));

            super::publish_partial(&tx, Some(text));
            assert!(!rx.has_changed().unwrap());
        }

        tx.send(None).unwrap();
        assert!(rx.borrow_and_update().is_none());
        super::publish_partial(&tx, Some("tower"));
        assert!(rx.has_changed().unwrap());
        assert_eq!(rx.borrow().as_deref(), Some("tower"));
    }

    fn handle_with_worker(worker: super::JoinHandle<()>) -> super::SpeechHandle {
        let (control_tx, _) = super::mpsc::channel(1);
        let (audio_tx, _) = super::mpsc::channel(1);
        super::SpeechHandle {
            control_tx,
            audio_tx,
            partial_rx: super::watch::channel(None).1,
            terminal_rx: super::watch::channel(None).1,
            session_active: Default::default(),
            worker: Mutex::new(Some(worker)),
            stop: super::watch::channel(false).0,
            retirement: super::watch::channel(None).0,
        }
    }

    #[tokio::test]
    async fn shutdown_confirmed_retains_join_after_observer_timeout() {
        let (release, held) = std::sync::mpsc::channel();
        let handle = handle_with_worker(std::thread::spawn(move || held.recv().unwrap()));
        assert!(
            tokio::time::timeout(Duration::ZERO, handle.shutdown_confirmed())
                .await
                .is_err()
        );
        assert!(*handle.stop.borrow());
        assert!(handle.worker.lock().unwrap().is_none());
        assert!(handle.retirement.borrow().is_none());

        release.send(()).unwrap();
        let (first, second) =
            tokio::join!(handle.shutdown_confirmed(), handle.shutdown_confirmed());
        assert!(first && second);
    }

    #[tokio::test]
    async fn shutdown_confirmed_reports_failed_join_to_every_observer() {
        let handle = handle_with_worker(std::thread::spawn(|| panic!("speech worker fixture")));
        let (first, second) =
            tokio::join!(handle.shutdown_confirmed(), handle.shutdown_confirmed());
        assert!(!first && !second);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn push_audio_without_session_returns_no_session() {
        let speech = make_speech_handle(Duration::from_millis(0));
        let dropped = speech.push_audio_chunk_24k(&[1, 2, 3, 4]).unwrap_err();
        assert_eq!(dropped, Dropped::NoSession);
        speech.shutdown().await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn start_and_stop_test_toggle_session_active() {
        let speech = make_speech_handle(Duration::from_millis(0));

        assert!(!speech.is_session_active());
        speech
            .start_test(RecipientClass::ATC)
            .await
            .expect("test session should start");
        assert!(speech.is_session_active());

        let _ = speech.stop_test().await;
        assert!(!speech.is_session_active());
        speech.shutdown().await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn rapid_enqueue_reports_overload_when_actor_queue_is_full() {
        let speech = make_speech_handle(Duration::from_millis(8));
        speech
            .start_test(RecipientClass::ATC)
            .await
            .expect("test session should start");

        let mut overloads = 0usize;
        let chunk = vec![123_i16; 960];
        for _ in 0..2_000 {
            match speech.push_audio_chunk_24k(&chunk) {
                Ok(()) | Err(Dropped::NoSession) => {}
                Err(Dropped::Overloaded) => overloads += 1,
                Err(Dropped::Closed) => break,
            }
            if overloads > 0 {
                break;
            }
        }

        let _ = speech.stop_test().await;
        assert!(
            overloads > 0,
            "expected at least one overloaded enqueue under rapid burst"
        );
        speech.shutdown().await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn press_radio_context_loads_dynamic_structured_grammar() {
        let sessions = Arc::new(Mutex::new(Vec::<SessionConfig>::new()));
        let backend: Box<dyn RecognizerBackend> = Box::new(CapturingBackend::new(sessions.clone()));
        let speech = make_speech_handle_with_backend(backend);

        let context = RadioContext {
            radio_index: 2,
            radio_name: Some("AN/ARC-182".to_string()),
            frequency_mhz: Some(251.0),
            player_callsign: Some("Colt 1-1".to_string()),
            recipient: Some("Arco 1-1".to_string()),
            recipient_category: Some("Tanker".to_string()),
            recipients_on_frequency: vec![("Arco 1-1".to_string(), "Tanker".to_string())],
            is_intercom: false,
        };

        let outcome = speech.press(context).await;
        assert!(
            matches!(
                outcome,
                PttPressOutcome::SessionStarted {
                    recipient_class: RecipientClass::Tanker,
                    ..
                }
            ),
            "expected tanker session to start, got: {outcome:?}"
        );

        {
            let captured = sessions.lock().expect("sessions mutex poisoned");
            let session_config = captured
                .last()
                .expect("expected one started session with captured grammar");
            let grammar: Vec<String> = serde_json::from_str(&session_config.grammar_json)
                .expect("captured grammar_json should be valid JSON array");

            assert!(
                grammar
                    .iter()
                    .any(|entry| entry == "approaching for refuel"),
                "dynamic grammar should include base tanker phrase"
            );
            assert!(
                grammar
                    .iter()
                    .any(|entry| entry == "arco approaching for refuel"),
                "dynamic grammar should include recipient+message variant"
            );
            assert!(
                grammar
                    .iter()
                    .any(|entry| entry == "arco colt approaching for refuel"),
                "dynamic grammar should include recipient+sender+message variant"
            );
        }

        let _ = speech.release().await;
        speech.shutdown().await;
    }

    // ── Behavioral tests ─────────────────────────────────────────────────────

    /// press() with a full RadioContext (frequency + recipients) takes the
    /// structured path and returns SessionStarted with the correct RecipientClass.
    #[tokio::test(flavor = "current_thread")]
    async fn press_structured_path_returns_session_started_with_correct_class() {
        let speech = make_speech_handle(Duration::from_millis(0));

        let context = RadioContext {
            radio_index: 0,
            radio_name: Some("AN/ARC-182".to_string()),
            frequency_mhz: Some(251.0),
            player_callsign: Some("Colt 1-1".to_string()),
            recipient: Some("Arco 1-1".to_string()),
            recipient_category: Some("Tanker".to_string()),
            recipients_on_frequency: vec![("Arco 1-1".to_string(), "Tanker".to_string())],
            is_intercom: false,
        };

        let outcome = speech.press(context).await;
        assert!(
            matches!(
                outcome,
                PttPressOutcome::SessionStarted {
                    recipient_class: RecipientClass::Tanker,
                    ..
                }
            ),
            "expected SessionStarted(Tanker) via structured path, got: {outcome:?}"
        );
        let _ = speech.release().await;
        speech.shutdown().await;
    }

    /// press() with a RadioContext that has NO frequency falls back to the
    /// legacy grammar path and still returns SessionStarted.
    #[tokio::test(flavor = "current_thread")]
    async fn press_legacy_path_returns_session_started_when_no_frequency() {
        let speech = make_speech_handle(Duration::from_millis(0));

        let context = RadioContext {
            radio_index: 0,
            radio_name: None,
            frequency_mhz: None,
            player_callsign: None,
            recipient: None,
            recipient_category: Some("ATC".to_string()),
            recipients_on_frequency: vec![],
            is_intercom: false,
        };

        let outcome = speech.press(context).await;
        assert!(
            matches!(
                outcome,
                PttPressOutcome::SessionStarted {
                    recipient_class: RecipientClass::ATC,
                    ..
                }
            ),
            "expected SessionStarted(ATC) via legacy path, got: {outcome:?}"
        );
        let _ = speech.release().await;
        speech.shutdown().await;
    }

    /// press() with an unknown recipient_category returns UnmappedCategory.
    #[tokio::test(flavor = "current_thread")]
    async fn press_unknown_category_returns_unmapped_category() {
        let speech = make_speech_handle(Duration::from_millis(0));

        let context = RadioContext {
            radio_index: 0,
            radio_name: None,
            frequency_mhz: None,
            player_callsign: None,
            recipient: None,
            recipient_category: Some("System".to_string()),
            recipients_on_frequency: vec![],
            is_intercom: false,
        };

        let outcome = speech.press(context).await;
        assert!(
            matches!(
                outcome,
                PttPressOutcome::UnmappedCategory {
                    category: Some(ref c)
                } if c == "System"
            ),
            "expected UnmappedCategory(System), got: {outcome:?}"
        );
        speech.shutdown().await;
    }

    /// release() called without a prior press() returns an error result.
    #[tokio::test(flavor = "current_thread")]
    async fn release_without_prior_press_returns_error() {
        let speech = make_speech_handle(Duration::from_millis(0));
        let result = speech.release().await;
        assert!(
            matches!(result, RecognitionResult::Error(_)),
            "expected Error from release with no active session, got: {result:?}"
        );
        speech.shutdown().await;
    }

    /// After a press() starts a session, release() returns a RecognitionResult
    /// (not an error) and is_session_active() returns false afterwards.
    #[tokio::test(flavor = "current_thread")]
    async fn release_after_press_returns_recognition_result_and_clears_active() {
        let backend: Box<dyn RecognizerBackend> =
            Box::new(ConfigurableBackend::new(RecognitionOutcome::Unknown {
                raw_text: String::new(),
            }));
        let speech = make_speech_handle_with_backend(backend);

        let context = RadioContext {
            radio_index: 0,
            radio_name: None,
            frequency_mhz: None,
            player_callsign: None,
            recipient: None,
            recipient_category: Some("ATC".to_string()),
            recipients_on_frequency: vec![],
            is_intercom: false,
        };

        let press_outcome = speech.press(context).await;
        assert!(
            matches!(press_outcome, PttPressOutcome::SessionStarted { .. }),
            "expected SessionStarted before release, got: {press_outcome:?}"
        );
        assert!(
            speech.is_session_active(),
            "session should be active after press"
        );

        let result = speech.release().await;
        assert!(
            !matches!(result, RecognitionResult::Error(_)),
            "expected non-error result after release, got: {result:?}"
        );
        assert!(
            !speech.is_session_active(),
            "session should be inactive after release"
        );
        speech.shutdown().await;
    }

    /// is_session_active() toggles correctly: false -> true (press) -> false (release).
    #[tokio::test(flavor = "current_thread")]
    async fn session_active_flag_lifecycle_press_then_release() {
        let speech = make_speech_handle(Duration::from_millis(0));

        assert!(!speech.is_session_active(), "initially inactive");

        let context = RadioContext {
            radio_index: 0,
            radio_name: None,
            frequency_mhz: None,
            player_callsign: None,
            recipient: None,
            recipient_category: Some("Flight".to_string()),
            recipients_on_frequency: vec![],
            is_intercom: false,
        };

        let outcome = speech.press(context).await;
        assert!(
            matches!(outcome, PttPressOutcome::SessionStarted { .. }),
            "expected SessionStarted, got: {outcome:?}"
        );
        assert!(speech.is_session_active(), "active after press");

        let _ = speech.release().await;
        assert!(!speech.is_session_active(), "inactive after release");

        speech.shutdown().await;
    }

    // ── Timeout behavioral tests ──────────────────────────────────────────────

    async fn start_cancel_test_session(speech: &super::SpeechHandle) -> String {
        let context = RadioContext {
            radio_index: 0,
            radio_name: None,
            frequency_mhz: None,
            player_callsign: None,
            recipient: None,
            recipient_category: Some("Flight".into()),
            recipients_on_frequency: vec![],
            is_intercom: false,
        };
        match speech.press(context).await {
            PttPressOutcome::SessionStarted { session_id, .. } => session_id,
            other => panic!("expected active session, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn cancel_current_session_claims_before_quiescence_and_preserves_new_session() {
        use super::{oneshot, SessionCancellation};
        let speech = make_speech_handle(Duration::ZERO);
        let old = start_cancel_test_session(&speech).await;
        let (producer, quiescence) = oneshot::channel();
        let cancel = speech.cancel_session(&old, quiescence);
        tokio::pin!(cancel);
        tokio::select! {
            decision = &mut cancel => panic!("cancel finished before producer ACK: {decision:?}"),
            result = tokio::time::timeout(Duration::from_secs(2), async {
                while speech.is_session_active() {
                    tokio::task::yield_now().await;
                }
            }) => result.unwrap(),
        }
        producer.send(true).unwrap();
        assert_eq!(cancel.await, SessionCancellation::Cancelled);
        let current = start_cancel_test_session(&speech).await;
        assert_ne!(old, current);
        let (_producer, quiescence) = oneshot::channel();
        assert_eq!(
            speech.cancel_session(&old, quiescence).await,
            SessionCancellation::NotCurrent
        );
        assert!(speech.is_session_active());
        assert!(!matches!(
            speech.release().await,
            RecognitionResult::Error(_)
        ));
        speech.shutdown().await;
    }

    #[tokio::test]
    async fn cancel_matching_timeout_leaves_cached_result_for_normal_release() {
        use super::{oneshot, SessionCancellation};
        let backend = Box::new(ConfigurableBackend::new(RecognitionOutcome::Unknown {
            raw_text: String::new(),
        }));
        let speech =
            make_speech_handle_with_backend_and_timeout(backend, Duration::from_millis(50));
        let mut terminal = speech.subscribe_session_terminal_events();
        let id = start_cancel_test_session(&speech).await;
        tokio::time::timeout(
            Duration::from_secs(2),
            terminal.wait_for(|event| event.as_ref().is_some_and(|event| event.session_id == id)),
        )
        .await
        .unwrap()
        .unwrap();
        let (producer, quiescence) = oneshot::channel();
        producer.send(true).unwrap();
        assert_eq!(
            speech.cancel_session(&id, quiescence).await,
            SessionCancellation::TimedOut
        );
        assert!(matches!(
            speech.release().await,
            RecognitionResult::Fallback
        ));
        speech.shutdown().await;
    }

    /// When a session times out, the stored result is returned by the subsequent
    /// release() call rather than the "no active recognition session" error.
    #[tokio::test(flavor = "current_thread")]
    async fn timeout_stores_result_for_later_release() {
        let backend: Box<dyn RecognizerBackend> =
            Box::new(ConfigurableBackend::new(RecognitionOutcome::Unknown {
                raw_text: String::new(),
            }));
        let speech =
            make_speech_handle_with_backend_and_timeout(backend, Duration::from_millis(50));

        speech
            .start_test(RecipientClass::ATC)
            .await
            .expect("test session should start");

        // Wait for the timeout to fire.
        tokio::time::sleep(Duration::from_millis(150)).await;

        // release() must return the stored timeout result, not the "no active session" error.
        let result = speech.release().await;
        assert!(
            !matches!(result, RecognitionResult::Error(ref msg) if msg.contains("no active recognition session")),
            "release() after timeout should return the stored result, not 'no active session'; got: {result:?}"
        );

        speech.shutdown().await;
    }

    /// Starting a new session after a timeout discards the stale stored result.
    /// stop_test() on the new session returns a fresh result, not the timed-out one.
    #[tokio::test(flavor = "current_thread")]
    async fn press_after_timeout_clears_stored_result() {
        let backend: Box<dyn RecognizerBackend> =
            Box::new(ConfigurableBackend::new(RecognitionOutcome::Unknown {
                raw_text: String::new(),
            }));
        let speech =
            make_speech_handle_with_backend_and_timeout(backend, Duration::from_millis(50));

        // First session — times out.
        speech
            .start_test(RecipientClass::ATC)
            .await
            .expect("first test session should start");
        tokio::time::sleep(Duration::from_millis(150)).await;

        // Start a second session; this must clear the stale timeout_result.
        speech
            .start_test(RecipientClass::ATC)
            .await
            .expect("second test session should start");

        // Stop the second session normally — it must return a fresh result.
        let result = speech.stop_test().await;
        assert!(
            !matches!(result, RecognitionResult::Error(_)),
            "stop_test() on the new session should return a non-error result, got: {result:?}"
        );

        speech.shutdown().await;
    }

    /// After a session times out, is_session_active() returns false, confirming
    /// the actor auto-finalized the session and stored the result for release().
    #[tokio::test(flavor = "current_thread")]
    async fn timeout_marks_session_inactive_and_stores_result() {
        let sessions = Arc::new(Mutex::new(Vec::<SessionConfig>::new()));
        let backend: Box<dyn RecognizerBackend> = Box::new(CapturingBackend::new(sessions.clone()));
        let speech =
            make_speech_handle_with_backend_and_timeout(backend, Duration::from_millis(50));

        speech
            .start_test(RecipientClass::ATC)
            .await
            .expect("test session should start");
        assert!(speech.is_session_active(), "session active before timeout");

        // Wait for the timeout to fire.
        tokio::time::sleep(Duration::from_millis(150)).await;

        // The actor should have auto-finalized the session.
        assert!(
            !speech.is_session_active(),
            "session should be inactive after timeout auto-finalization"
        );

        // release() must return the stored result (not the "no active session" error),
        // confirming the timeout result was stored for the caller.
        let result = speech.release().await;
        assert!(
            !matches!(result, RecognitionResult::Error(ref msg) if msg.contains("no active recognition session")),
            "release() after timeout should return stored result, not 'no active session'; got: {result:?}"
        );

        // Confirm one session was started via the capturing backend.
        {
            let captured = sessions.lock().expect("sessions mutex poisoned");
            assert_eq!(captured.len(), 1, "expected exactly one captured session");
        }

        speech.shutdown().await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn timeout_emits_terminal_event_with_session_id() {
        let backend: Box<dyn RecognizerBackend> =
            Box::new(ConfigurableBackend::new(RecognitionOutcome::Timeout));
        let speech =
            make_speech_handle_with_backend_and_timeout(backend, Duration::from_millis(120));

        let press_outcome = speech
            .press(RadioContext {
                radio_index: 0,
                radio_name: None,
                frequency_mhz: None,
                player_callsign: None,
                recipient: None,
                recipient_category: Some("Flight".to_string()),
                recipients_on_frequency: vec![],
                is_intercom: false,
            })
            .await;
        let session_id = match press_outcome {
            PttPressOutcome::SessionStarted { session_id, .. } => session_id,
            other => panic!("expected SessionStarted, got {other:?}"),
        };

        let mut terminal_rx = speech.subscribe_session_terminal_events();
        tokio::time::sleep(Duration::from_millis(220)).await;
        terminal_rx
            .changed()
            .await
            .expect("timeout terminal event should be published");
        let terminal_event = terminal_rx
            .borrow()
            .clone()
            .expect("terminal event payload should be present");

        assert_eq!(terminal_event.session_id, session_id);
        assert_eq!(terminal_event.terminal_cause, SessionTerminalCause::Timeout);

        speech.shutdown().await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn health_check_healthy_backend_returns_healthy() {
        use crate::BackendHealthStatus;
        // MockBackend inherits the default Healthy from the trait.
        let speech = make_speech_handle(Duration::from_millis(0));
        let status = speech.health_check().await.expect("actor should be alive");
        assert_eq!(status, BackendHealthStatus::Healthy);
        speech.shutdown().await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn health_check_failing_backend_returns_unavailable() {
        use crate::BackendHealthStatus;
        let backend = Box::new(FailingHealthBackend::new("model not loaded"));
        let speech = make_speech_handle_with_backend(backend);
        let status = speech.health_check().await.expect("actor should be alive");
        match status {
            BackendHealthStatus::Unavailable { reason } => {
                assert!(
                    reason.contains("model not loaded"),
                    "expected 'model not loaded' in reason, got: {reason}"
                );
            }
            BackendHealthStatus::Healthy => {
                panic!("FailingHealthBackend should report Unavailable, not Healthy")
            }
        }
        speech.shutdown().await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn health_check_after_shutdown_returns_error() {
        let speech = make_speech_handle(Duration::from_millis(0));
        speech.shutdown().await;
        let result = speech.health_check().await;
        assert!(
            result.is_err(),
            "health_check after shutdown should return Err"
        );
    }
}
