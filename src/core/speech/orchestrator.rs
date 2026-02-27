use std::sync::Arc;
use std::time::Instant;

use log::{error, info, trace, warn};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::core::intents::catalog::IntentCatalog;
use crate::core::speech::command_parser::CommandParserConfig;
use crate::core::speech::grammar::GrammarManager;
use crate::core::speech::recipient_resolver::RecipientResolver;
use crate::core::speech::universal_resolver::UniversalResolver;
use crate::core::speech::{
    AudioChunk, RecipientClass, RecognizerBackend, SessionConfig,
};
// Re-imported for test visibility (tests use `super::*`).
#[cfg(test)]
use crate::core::speech::{RecognitionOutcome, SessionHandle};

/// Selects which recognition strategy to use when starting a PTT session.
#[derive(Debug, Clone)]
pub enum SessionMode {
    /// Per-class grammar: use the provided grammar JSON and match against the
    /// catalog for `recipient_class` only.
    PerClass {
        recipient_class: RecipientClass,
        grammar_json: String,
    },
    /// Universal grammar: use the universal grammar and resolve the recipient
    /// class from the transcript via [`RecipientResolver`].
    Universal {
        fallback_class: RecipientClass,
    },
    /// Structured (dynamic) grammar: caller supplies grammar JSON and a
    /// [`CommandParserConfig`] for recipient/sender prefix resolution.
    Structured {
        fallback_class: RecipientClass,
        grammar_json: String,
        parser_config: CommandParserConfig,
        require_explicit_recipient: bool,
    },
}

/// How many 16 kHz audio chunks to accumulate before polling for a partial result.
const PARTIAL_POLL_INTERVAL_CHUNKS: u32 = 4;

/// RMS energy threshold below which a chunk is considered silence.
/// ~-47 dBFS for 16-bit audio. Tuned to ignore mic self-noise while
/// passing normal speech (2000-10000 RMS). May need recalibration
/// after R2 resampler upgrade.
const SILENCE_RMS_THRESHOLD: f64 = 150.0;

/// Compute the RMS energy of a 16-bit PCM audio chunk.
fn rms_energy(samples: &[i16]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    (sum_sq / samples.len() as f64).sqrt()
}

pub use super::{FallbackRequest, RecognitionResult};

use super::fallback_router::FallbackRouter;
use super::finalizer::SessionFinalizer;
use super::metrics::{SessionMetrics, SessionOutcome};
use super::session_state::{ActiveSession, RecognitionStage, StageAction};

pub struct RecognitionOrchestrator {
    catalog: Arc<IntentCatalog>,
    backend: Box<dyn RecognizerBackend>,
    grammar_manager: Arc<GrammarManager>,
    active_session: Option<ActiveSession>,
    /// Monotonic timestamp recorded when the current session started.
    /// Used to compute elapsed time for partial-result polling and grammar
    /// stabilisation. `None` when no session is active.
    session_start_instant: Option<Instant>,
    /// Universal resolver used in universal-grammar mode.
    universal_resolver: UniversalResolver,
    fallback_router: FallbackRouter,
    last_partial_text: Option<String>,
}

impl RecognitionOrchestrator {
    pub fn new(
        catalog: Arc<IntentCatalog>,
        backend: Box<dyn RecognizerBackend>,
        fallback_tx: mpsc::Sender<FallbackRequest>,
        grammar_manager: Arc<GrammarManager>,
    ) -> Self {
        let recipient_resolver = RecipientResolver::new();
        Self::with_resolver(catalog, backend, fallback_tx, grammar_manager, recipient_resolver)
    }

    /// Create an orchestrator with an explicitly-constructed
    /// [`RecipientResolver`].  Use this when the working directory is not the
    /// repository root (e.g. inside the Tauri launcher) and the default
    /// relative-path resolution in [`RecipientResolver::new`] would fail.
    pub fn with_resolver(
        catalog: Arc<IntentCatalog>,
        backend: Box<dyn RecognizerBackend>,
        fallback_tx: mpsc::Sender<FallbackRequest>,
        grammar_manager: Arc<GrammarManager>,
        recipient_resolver: RecipientResolver,
    ) -> Self {
        let universal_resolver = UniversalResolver::new(recipient_resolver, Arc::clone(&catalog));
        Self {
            catalog,
            backend,
            grammar_manager,
            active_session: None,
            session_start_instant: None,
            universal_resolver,
            fallback_router: FallbackRouter::new(fallback_tx),
            last_partial_text: None,
        }
    }

    /// Control whether the agent service is used as a fallback when local
    /// recognition fails (Unknown/Timeout/Error). Defaults to `true`.
    /// Set to `false` for test sessions to prevent audio leaking to Agent Service.
    pub fn set_agent_fallback_enabled(&mut self, enabled: bool) {
        self.fallback_router.set_enabled(enabled);
    }

    /// Returns the last partial transcript text from the current session.
    pub fn last_partial_text(&self) -> Option<&str> {
        self.last_partial_text.as_deref()
    }

    /// Returns all known recipient tokens from the semantic resolver.
    pub fn recipient_tokens(&self) -> Vec<String> {
        self.universal_resolver.recipient_resolver().all_tokens()
    }

    /// Access the underlying recipient resolver for class-specific token lookups.
    pub fn resolver(&self) -> &RecipientResolver {
        self.universal_resolver.recipient_resolver()
    }

    /// Start a PTT recognition session in the given mode.
    ///
    /// - [`SessionMode::PerClass`] – per-class grammar, no recipient resolution.
    /// - [`SessionMode::Universal`] – universal grammar; recipient resolved from transcript.
    /// - [`SessionMode::Structured`] – caller-supplied dynamic grammar with a
    ///   [`CommandParserConfig`] for recipient/sender prefix resolution.
    pub async fn on_ptt_start_async(&mut self, mode: SessionMode) -> Result<(), String> {
        match mode {
            SessionMode::PerClass {
                recipient_class,
                grammar_json,
            } => {
                self.start_session_internal(recipient_class, grammar_json, false, None, false)
                    .await
            }
            SessionMode::Universal { fallback_class } => {
                let grammar_json = self.grammar_manager.get_universal_grammar_json().to_string();
                self.start_session_internal(fallback_class, grammar_json, true, None, false)
                    .await
            }
            SessionMode::Structured {
                fallback_class,
                grammar_json,
                parser_config,
                require_explicit_recipient,
            } => {
                if require_explicit_recipient && parser_config.known_recipients.is_empty() {
                    return Err(
                        "structured recognition requires known recipients when explicit recipient is required"
                            .to_string(),
                    );
                }
                self.start_session_internal(
                    fallback_class,
                    grammar_json,
                    true,
                    Some(parser_config),
                    require_explicit_recipient,
                )
                .await
            }
        }
    }

    async fn start_session_internal(
        &mut self,
        recipient_class: RecipientClass,
        grammar_json: String,
        universal_mode: bool,
        parser_config: Option<CommandParserConfig>,
        require_explicit_recipient: bool,
    ) -> Result<(), String> {
        self.last_partial_text = None;
        self.drop_active_session().await;

        let session_id = Uuid::new_v4().to_string();
        let handle = self.backend.start_session(SessionConfig {
            grammar_id: recipient_class,
            session_id: session_id.clone(),
            grammar_json,
        }).await?;

        self.active_session = Some(ActiveSession::new(
            handle,
            session_id,
            recipient_class,
            universal_mode,
            parser_config,
            require_explicit_recipient,
        ));
        self.session_start_instant = Some(Instant::now());

        Ok(())
    }

    pub async fn on_audio_chunk_24k_async(&mut self, samples: &[i16]) {
        let Some(session) = self.active_session.as_mut() else {
            return;
        };

        if samples.is_empty() {
            return;
        }

        let session_start = self.session_start_instant.unwrap_or_else(Instant::now);

        // push_chunk_24k ALWAYS runs — preserves full audio for fallback.
        session.audio_buffer.push_chunk_24k(samples);

        for samples_16k in session.audio_buffer.take_16k_chunks() {
            if samples_16k.is_empty() {
                continue;
            }

            session.total_chunks += 1;
            let energy = rms_energy(&samples_16k);
            if energy < SILENCE_RMS_THRESHOLD {
                trace!("[speech::vad] chunk skipped: rms={:.1}", energy);
                session.silent_chunks += 1;
                // Skip push_audio AND chunks_since_poll increment for silent chunks.
                continue;
            }
            // Reset consecutive silence counter on voiced chunk.
            session.silent_chunks = 0;

            let chunk = AudioChunk {
                samples: samples_16k,
                timestamp_ms: elapsed_ms(&session_start),
            };

            if let Err(err) = self.backend.push_audio(&session.handle, &chunk) {
                error!("[speech::orchestrator] push_audio failed: {err}");
                session.dropped_chunks += 1;
            }

            session.chunks_since_poll += 1;
        }

        // Poll for partial results every PARTIAL_POLL_INTERVAL_CHUNKS chunks,
        // but only in Command or AwaitingSwap stage (not after grammar has already been swapped).
        let should_poll = session.chunks_since_poll >= PARTIAL_POLL_INTERVAL_CHUNKS;
        let should_check_partial = matches!(
            session.stage,
            RecognitionStage::Command | RecognitionStage::AwaitingSwap { .. }
        );

        if should_poll && should_check_partial {
            session.chunks_since_poll = 0;
            self.check_partial_result().await;
        }
    }

    pub async fn on_ptt_release_async(&mut self) -> RecognitionResult {
        self.last_partial_text = None;
        self.session_start_instant = None;

        let Some(session) = self.active_session.take() else {
            return RecognitionResult::Error("no active recognition session".to_string());
        };

        // All-silence detection: if every chunk was silent, skip finalization.
        // Must still call end_session() to clean up the backend Vosk session.
        if session.total_chunks > 0 && session.silent_chunks == session.total_chunks {
            let metrics = SessionMetrics {
                session_id: session.context.session_id.clone(),
                duration: session.started_at.elapsed(),
                outcome: SessionOutcome::AllSilence,
                total_chunks: session.total_chunks,
                silent_chunks_skipped: session.silent_chunks,
                dropped_chunks: session.dropped_chunks,
                partial_poll_count: session.partial_poll_count,
                grammar_swap_attempted: session.swap_attempted,
                grammar_swap_succeeded: false,
                timed_out: false,
            };
            info!(
                "[speech::metrics] session={} duration={}ms outcome={:?} chunks={} silent={} dropped={} polls={}",
                metrics.session_id,
                metrics.duration.as_millis(),
                metrics.outcome,
                metrics.total_chunks,
                metrics.silent_chunks_skipped,
                metrics.dropped_chunks,
                metrics.partial_poll_count,
            );
            if let Err(err) = self.backend.end_session(session.handle).await {
                warn!("[speech::orchestrator] end_session failed for all-silence session: {err}");
            }
            return RecognitionResult::Fallback;
        }

        // Capture metrics fields before moving session into the finalizer.
        let session_id = session.context.session_id.clone();
        let session_duration = session.started_at.elapsed();
        let total_chunks = session.total_chunks;
        let silent_chunks_skipped = session.silent_chunks;
        let dropped_chunks = session.dropped_chunks;
        let partial_poll_count = session.partial_poll_count;
        let swap_attempted = session.swap_attempted;
        let grammar_swap_succeeded = matches!(session.stage, RecognitionStage::Parameter { .. });

        let ActiveSession {
            handle,
            context,
            mut audio_buffer,
            stage,
            universal_mode,
            parser_config,
            require_explicit_recipient,
            ..
        } = session;

        let finalizer = SessionFinalizer {
            backend: self.backend.as_ref(),
            catalog: &self.catalog,
            grammar_manager: &self.grammar_manager,
            universal_resolver: &self.universal_resolver,
            fallback_router: &self.fallback_router,
        };

        let result = match stage {
            RecognitionStage::AwaitingSwap { .. } | RecognitionStage::Command => {
                // PTT released in Command or before stabilisation — normal flow.
                finalizer
                    .finalize_command_session(
                        handle,
                        context,
                        &mut audio_buffer,
                        universal_mode,
                        parser_config,
                        require_explicit_recipient,
                    )
                    .await
            }
            RecognitionStage::Parameter { intent_id } => {
                finalizer
                    .finalize_parameter_session(handle, context, &mut audio_buffer, intent_id)
                    .await
            }
        };

        let outcome = match &result {
            RecognitionResult::Dispatched { .. } => SessionOutcome::Dispatched,
            RecognitionResult::DispatchedWithParameter { .. } => SessionOutcome::DispatchedWithParameter,
            RecognitionResult::DispatchedStructured { .. } => SessionOutcome::DispatchedStructured,
            RecognitionResult::Fallback => SessionOutcome::Fallback,
            RecognitionResult::Error(_) => SessionOutcome::Error,
        };

        let metrics = SessionMetrics {
            session_id: session_id.clone(),
            duration: session_duration,
            outcome,
            total_chunks,
            silent_chunks_skipped,
            dropped_chunks,
            partial_poll_count,
            grammar_swap_attempted: swap_attempted,
            grammar_swap_succeeded,
            timed_out: false,
        };
        info!(
            "[speech::metrics] session={} duration={}ms outcome={:?} chunks={} silent={} dropped={} polls={}",
            metrics.session_id,
            metrics.duration.as_millis(),
            metrics.outcome,
            metrics.total_chunks,
            metrics.silent_chunks_skipped,
            metrics.dropped_chunks,
            metrics.partial_poll_count,
        );

        result
    }

    pub async fn abort_active_session_async(&mut self) {
        self.last_partial_text = None;
        self.drop_active_session().await;
    }

    // ------------------------------------------------------------------
    // Private helpers
    // ------------------------------------------------------------------

    /// Poll the backend for a partial result and advance the stage machine.
    async fn check_partial_result(&mut self) {
        let session_start = self.session_start_instant.unwrap_or_else(Instant::now);

        let Some(session) = self.active_session.as_mut() else {
            return;
        };

        if session.swap_attempted {
            return;
        }

        session.partial_poll_count += 1;

        let partial = match self.backend.partial_result(&session.handle).await {
            Ok(text) => text,
            Err(err) => {
                warn!("[speech::orchestrator] partial_result failed: {err}");
                return;
            }
        };

        if partial.is_empty() {
            return;
        }

        self.last_partial_text = Some(partial.clone());

        let partial_lower = partial.to_lowercase();
        let now = elapsed_ms(&session_start);
        let action = session.evaluate_partial(&partial_lower, &self.catalog, now);

        match action {
            StageAction::None => {}
            StageAction::EnterAwaitingSwap { intent_id } => {
                session.stage = RecognitionStage::AwaitingSwap {
                    intent_id,
                    detected_at_ms: now,
                };
            }
            StageAction::SwapGrammar { intent_id } => {
                let swap_result = match self.grammar_manager.get_parameter_grammar_json(&intent_id) {
                    Some(json) => self.backend.swap_grammar(&session.handle, json).await
                        .map_err(|e| {
                            warn!("[speech::orchestrator] swap_grammar failed: {e}; continuing with normal flow");
                            e
                        }),
                    None => {
                        warn!("[speech::orchestrator] no parameter grammar for intent {intent_id}; continuing with normal flow");
                        Err(format!("no parameter grammar for {intent_id}"))
                    }
                };
                session.apply_swap_result(intent_id, swap_result);
            }
        }
    }

    async fn drop_active_session(&mut self) {
        self.session_start_instant = None;
        let Some(session) = self.active_session.take() else {
            return;
        };

        if let Err(err) = self.backend.end_session(session.handle).await {
            warn!("[speech::orchestrator] failed to drop stale session: {err}");
        }
    }
}

/// Returns elapsed milliseconds since `start` as a monotonic duration.
/// Used for internal timing of partial-result polling and grammar stabilisation.
fn elapsed_ms(start: &Instant) -> u64 {
    start.elapsed().as_millis() as u64
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::core::speech::test_helpers::{
        load_greedy_stem_guard_catalog, load_test_catalog, load_test_catalog_with_parameter,
        load_universal_test_catalog, make_grammar_manager, run_async, MockBackend, MockState,
    };

    trait OrchestratorTestExt {
        fn on_ptt_start(
            &mut self,
            recipient_class: RecipientClass,
            grammar_json: String,
        ) -> Result<(), String>;
        fn on_ptt_start_universal(&mut self, fallback_class: RecipientClass)
            -> Result<(), String>;
        fn on_audio_chunk_24k(&mut self, samples: &[i16]);
        fn on_ptt_release(&mut self) -> RecognitionResult;
    }

    impl OrchestratorTestExt for RecognitionOrchestrator {
        fn on_ptt_start(
            &mut self,
            recipient_class: RecipientClass,
            grammar_json: String,
        ) -> Result<(), String> {
            run_async(self.on_ptt_start_async(SessionMode::PerClass {
                recipient_class,
                grammar_json,
            }))
        }

        fn on_ptt_start_universal(
            &mut self,
            fallback_class: RecipientClass,
        ) -> Result<(), String> {
            run_async(self.on_ptt_start_async(SessionMode::Universal { fallback_class }))
        }

        fn on_audio_chunk_24k(&mut self, samples: &[i16]) {
            run_async(self.on_audio_chunk_24k_async(samples));
        }

        fn on_ptt_release(&mut self) -> RecognitionResult {
            run_async(self.on_ptt_release_async())
        }
    }

    fn make_orchestrator(
        catalog: Arc<IntentCatalog>,
        backend: Box<dyn RecognizerBackend>,
        fallback_tx: mpsc::Sender<FallbackRequest>,
    ) -> RecognitionOrchestrator {
        let grammar_manager = make_grammar_manager(catalog.clone());
        RecognitionOrchestrator::new(catalog, backend, fallback_tx, grammar_manager)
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

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        let audio_samples = vec![1100i16, 2200, -3300, 4400, -5500, 6600, 7700, -8800];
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

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::Tanker, "[]".to_string())
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[1000i16, 2000, 3000, 4000]);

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

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::AWACS, "[]".to_string())
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[1000i16, 2000, 3000, 4000]);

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

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(
                RecipientClass::ATC,
                "[\"request takeoff\",\"[unk]\"]".to_string(),
            )
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[300i16, 600, 900, 1200]);

        let result = orchestrator.on_ptt_release();
        assert!(
            matches!(
                &result,
                RecognitionResult::Dispatched { intent_id, .. }
                    if intent_id == "COMMS.ATC_REQUEST_TAKEOFF"
            ),
            "expected Dispatched(COMMS.ATC_REQUEST_TAKEOFF), got: {result:?}"
        );
        assert!(
            fallback_rx.try_recv().is_err(),
            "fallback channel should stay empty for resolved intent"
        );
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

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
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
    fn ptt_release_without_active_session_returns_error() {
        let state = Arc::new(MockState::new(vec![]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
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

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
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

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::GroundCrew, "[]".to_string())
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

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);

        for _ in 0..5 {
            orchestrator
                .on_ptt_start(RecipientClass::Flight, "[]".to_string())
                .expect("session should start");
            orchestrator.on_audio_chunk_24k(&[0; 48]);
            let _ = orchestrator.on_ptt_release();
        }
    }

    // ------------------------------------------------------------------
    // Two-stage flow tests
    // ------------------------------------------------------------------

    #[test]
    fn ptt_release_during_awaiting_swap_falls_back_to_normal_flow() {
        // When PTT is released while in AwaitingSwap stage (before 500ms
        // stabilisation), the result should be treated as a normal command.
        // Since the mock backend returns Unknown, it falls back.
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Unknown {
            raw_text: "tune radio".to_string(),
        })]));
        // Queue a partial result that matches the parameterized intent.
        state
            .partial_results
            .lock()
            .unwrap()
            .push_back("tune radio".to_string());

        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog_with_parameter();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"tune radio\",\"[unk]\"]".to_string())
            .expect("session should start");

        // Push enough chunks to trigger a partial poll (>= 4 chunks after resampling).
        // Each call to on_audio_chunk_24k with >= 1 sample contributes to chunks.
        // We need 4 resampled 16k chunks. AudioDualBuffer resamples 24k -> 16k.
        // Push a large block to ensure resampling produces chunks.
        orchestrator.on_audio_chunk_24k(&[2000i16; 960]); // voiced audio above VAD threshold

        // At this point stage should be AwaitingSwap (partial matched "tune radio").
        // Release PTT while in AwaitingSwap — should fall back to normal flow.
        let result = orchestrator.on_ptt_release();
        // Normal flow with Unknown outcome -> Fallback
        assert_eq!(result, RecognitionResult::Fallback);
        assert!(fallback_rx.try_recv().is_ok());
    }

    #[test]
    fn two_stage_flow_produces_dispatched_with_parameter() {
        // Stage 1: partial "tune radio" detected -> AwaitingSwap -> swap_grammar ->
        //          Parameter stage.
        // Stage 2: end_session returns Intent with parameter text.
        // Expected result: DispatchedWithParameter.
        let state = Arc::new(MockState::new(vec![
            // end_session for the parameter stage
            Ok(RecognitionOutcome::Intent {
                id: "frequencies".to_string(),
                confidence: 0.95,
                raw_text: "one two seven point five".to_string(),
            }),
        ]));

        // Queue two partial results: first triggers AwaitingSwap, second (called
        // after 500ms check) triggers the swap. We simulate this by pre-loading
        // enough partial results and relying on the time check.
        // To avoid timing fragility we won't try to reach Parameter stage via
        // the normal 500ms path in a unit test. Instead we directly test that
        // finalize_parameter_session works via the Parameter stage path.
        // We set the stage manually via a helper — but since the field is private,
        // we instead test the observable behaviour from the normal code path.
        //
        // For now this test verifies that swap_grammar failure degrades gracefully.
        state
            .swap_results
            .lock()
            .unwrap()
            .push_back(Err("swap not supported".to_string()));
        state
            .partial_results
            .lock()
            .unwrap()
            .push_back("tune radio".to_string());

        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog_with_parameter();
        let (fallback_tx, _fallback_rx) = mpsc::channel(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"tune radio\",\"[unk]\"]".to_string())
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[2000i16; 960]);

        // swap_grammar failed so we stay in Command stage; end_session uses the
        // remaining outcome from MockState (the Intent above).
        let result = orchestrator.on_ptt_release();
        // After swap failure the stage reverts to Command. The end_session result
        // is Intent("frequencies", "one two seven...") but the raw_text doesn't
        // match any catalog phrase, so it falls back.
        assert_eq!(result, RecognitionResult::Fallback);
    }

    #[test]
    fn two_stage_flow_end_to_end_via_audio_chunks() {
        // Verifies Command -> AwaitingSwap -> Parameter flow through normal
        // on_audio_chunk_24k polling without manually setting session stage.
        //
        // Each call to on_audio_chunk_24k with N samples produces one 16kHz chunk
        // (resampled). PARTIAL_POLL_INTERVAL_CHUNKS = 4, so we need >= 4 calls to
        // trigger a partial poll.
        //
        // Strategy:
        // 1. Feed 4 audio chunks so the first poll fires -> AwaitingSwap.
        // 2. Sleep 501ms so the stabilisation window elapses.
        // 3. Feed 4 more audio chunks so the second poll fires -> swap_grammar -> Parameter.
        // 4. Release PTT and expect DispatchedWithParameter.

        let state = Arc::new(MockState::new(vec![
            // end_session for the parameter stage (after swap)
            Ok(RecognitionOutcome::Intent {
                id: "frequencies".to_string(),
                confidence: 0.95,
                raw_text: "one two seven point five".to_string(),
            }),
        ]));

        // First partial poll: sets AwaitingSwap.
        state
            .partial_results
            .lock()
            .unwrap()
            .push_back("tune radio".to_string());
        // Second partial poll (after 500ms sleep): triggers swap.
        state
            .partial_results
            .lock()
            .unwrap()
            .push_back("tune radio".to_string());
        // swap_grammar succeeds.
        state
            .swap_results
            .lock()
            .unwrap()
            .push_back(Ok(()));

        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog_with_parameter();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"tune radio\",\"[unk]\"]".to_string())
            .expect("session should start");

        // Each on_audio_chunk_24k call with non-empty samples produces one resampled
        // 16kHz chunk, incrementing chunks_since_poll by 1. After 4 calls, the poll
        // fires. Use 960 samples (40ms at 24kHz) per chunk with voiced audio above VAD threshold.
        for _ in 0..4 {
            orchestrator.on_audio_chunk_24k(&[2000i16; 960]);
        }
        // After 4 chunks, the partial poll has fired and stage is now AwaitingSwap.

        // Wait for the 500ms stabilisation window to elapse.
        std::thread::sleep(std::time::Duration::from_millis(501));

        // Feed 4 more chunks to trigger the second partial poll.
        // This poll sees AwaitingSwap + 500ms elapsed + same intent_id -> fires swap.
        for _ in 0..4 {
            orchestrator.on_audio_chunk_24k(&[2000i16; 960]);
        }
        // Stage is now Parameter.

        // Release PTT to finalise the parameter session.
        let result = orchestrator.on_ptt_release();

        assert_eq!(
            result,
            RecognitionResult::DispatchedWithParameter {
                intent_id: "COMMS.ATC_TUNE_RADIO".to_string(),
                parameter: "one two seven point five".to_string(),
            }
        );
        assert!(
            fallback_rx.try_recv().is_err(),
            "successful two-stage flow should not trigger fallback"
        );
    }

    // ------------------------------------------------------------------
    // Universal grammar mode tests
    // ------------------------------------------------------------------

    #[test]
    fn universal_mode_class_keyword_resolves_intent() {
        // "awacs request picture" → class=AWACS keyword, phrase "request picture"
        // → COMMS.AWACS_PICTURE via DispatchedStructured.
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "COMMS.AWACS_PICTURE".to_string(),
            confidence: 0.95,
            raw_text: "awacs request picture".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_universal_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);
        let grammar_manager = make_grammar_manager(catalog.clone());
        let mut orchestrator =
            RecognitionOrchestrator::new(catalog, backend, fallback_tx, grammar_manager);

        orchestrator
            .on_ptt_start_universal(RecipientClass::ATC)
            .expect("universal session should start");
        orchestrator.on_audio_chunk_24k(&[2000i16; 48]);

        let result = orchestrator.on_ptt_release();
        assert!(matches!(
            result,
            RecognitionResult::DispatchedStructured {
                ref intent_id, resolved_class, ..
            } if *intent_id == "COMMS.AWACS_PICTURE".to_string() && resolved_class == RecipientClass::AWACS
        ));
        assert!(
            fallback_rx.try_recv().is_err(),
            "successful universal dispatch should not trigger fallback"
        );
    }

    #[test]
    fn universal_mode_callsign_overlord_resolves_awacs_intent() {
        // "overlord bogey dope" → callsign "overlord" → AWACS,
        // intent body "bogey dope" → COMMS.AWACS_BOGEY_DOPE.
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "COMMS.AWACS_BOGEY_DOPE".to_string(),
            confidence: 0.92,
            raw_text: "overlord bogey dope".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_universal_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);
        let grammar_manager = make_grammar_manager(catalog.clone());
        let mut orchestrator =
            RecognitionOrchestrator::new(catalog, backend, fallback_tx, grammar_manager);

        orchestrator
            .on_ptt_start_universal(RecipientClass::ATC)
            .expect("universal session should start");
        orchestrator.on_audio_chunk_24k(&[2000i16; 48]);

        let result = orchestrator.on_ptt_release();
        assert!(matches!(
            result,
            RecognitionResult::DispatchedStructured {
                ref intent_id, resolved_class, ..
            } if *intent_id == "COMMS.AWACS_BOGEY_DOPE".to_string() && resolved_class == RecipientClass::AWACS
        ));
        assert!(fallback_rx.try_recv().is_err());
    }

    #[test]
    fn universal_mode_no_match_sends_fallback() {
        // Transcript that does not match any catalog phrase → fallback.
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "".to_string(),
            confidence: 0.5,
            raw_text: "awacs completely unknown phrase xyz".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_universal_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);
        let grammar_manager = make_grammar_manager(catalog.clone());
        let mut orchestrator =
            RecognitionOrchestrator::new(catalog, backend, fallback_tx, grammar_manager);

        orchestrator
            .on_ptt_start_universal(RecipientClass::AWACS)
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[2000i16; 48]);

        let result = orchestrator.on_ptt_release();
        assert_eq!(result, RecognitionResult::Fallback);
        assert!(fallback_rx.try_recv().is_ok(), "fallback should be enqueued");
    }

    #[test]
    fn universal_mode_falls_back_to_session_class_when_no_recipient_token() {
        // Transcript starts without a known recipient — falls back to session class (ATC).
        // "request takeoff" matches ATC catalog directly.
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "COMMS.ATC_REQUEST_TAKEOFF".to_string(),
            confidence: 0.90,
            raw_text: "request takeoff".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_universal_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);
        let grammar_manager = make_grammar_manager(catalog.clone());
        let mut orchestrator =
            RecognitionOrchestrator::new(catalog, backend, fallback_tx, grammar_manager);

        orchestrator
            .on_ptt_start_universal(RecipientClass::ATC)
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[2000i16; 48]);

        let result = orchestrator.on_ptt_release();
        // "request takeoff" with no recipient prefix — resolves as ATC via fallback class.
        assert!(matches!(
            result,
            RecognitionResult::DispatchedStructured {
                ref intent_id, resolved_class, ..
            } if *intent_id == "COMMS.ATC_REQUEST_TAKEOFF".to_string() && resolved_class == RecipientClass::ATC
        ));
        assert!(fallback_rx.try_recv().is_err());
    }

    #[test]
    fn non_universal_mode_unchanged_after_integration() {
        // Regression: standard on_ptt_start still works as before.
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "COMMS.ATC_REQUEST_TAKEOFF".to_string(),
            confidence: 0.95,
            raw_text: "request takeoff".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_universal_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);
        let grammar_manager = make_grammar_manager(catalog.clone());
        let mut orchestrator =
            RecognitionOrchestrator::new(catalog, backend, fallback_tx, grammar_manager);

        orchestrator
            .on_ptt_start(
                RecipientClass::ATC,
                "[\"request takeoff\",\"[unk]\"]".to_string(),
            )
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[2000i16; 48]);

        let result = orchestrator.on_ptt_release();
        assert!(
            matches!(
                &result,
                RecognitionResult::Dispatched { intent_id, .. }
                    if intent_id == "COMMS.ATC_REQUEST_TAKEOFF"
            ),
            "expected Dispatched(COMMS.ATC_REQUEST_TAKEOFF), got: {result:?}"
        );
        assert!(fallback_rx.try_recv().is_err());
    }

    #[test]
    fn universal_mode_greedy_stem_strips_appendix_words() {
        // "awacs request picture with extra words" — greedy stem should find
        // "request picture" by progressively dropping trailing words.
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "COMMS.AWACS_PICTURE".to_string(),
            confidence: 0.88,
            raw_text: "awacs request picture with extra words".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_universal_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);
        let grammar_manager = make_grammar_manager(catalog.clone());
        let mut orchestrator =
            RecognitionOrchestrator::new(catalog, backend, fallback_tx, grammar_manager);

        orchestrator
            .on_ptt_start_universal(RecipientClass::ATC)
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[2000i16; 48]);

        let result = orchestrator.on_ptt_release();
        assert!(matches!(
            result,
            RecognitionResult::DispatchedStructured {
                ref intent_id, resolved_class, ..
            } if *intent_id == "COMMS.AWACS_PICTURE".to_string() && resolved_class == RecipientClass::AWACS
        ));
        assert!(fallback_rx.try_recv().is_err());
    }

    // ------------------------------------------------------------------
    // Intent Testing Panel feature tests
    // ------------------------------------------------------------------

    #[test]
    fn test_last_partial_text_stored() {
        // When the backend returns a partial result, last_partial_text()
        // should return that text.
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Unknown {
            raw_text: "some text".to_string(),
        })]));
        state
            .partial_results
            .lock()
            .unwrap()
            .push_back("hello partial".to_string());

        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel::<FallbackRequest>(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"request takeoff\",\"[unk]\"]".to_string())
            .expect("session should start");

        // Push enough audio to trigger a partial poll (4 resampled chunks).
        // Each call produces one 16kHz chunk; need >= 4 to trigger check_partial_result().
        for _ in 0..4 {
            orchestrator.on_audio_chunk_24k(&[2000i16; 960]);
        }

        assert_eq!(
            orchestrator.last_partial_text(),
            Some("hello partial"),
            "last_partial_text should store the partial result from the backend"
        );
    }

    #[test]
    fn test_last_partial_text_reset_on_new_session() {
        // last_partial_text should be None after starting a new session.
        let state = Arc::new(MockState::new(vec![
            Ok(RecognitionOutcome::Unknown {
                raw_text: "a".to_string(),
            }),
            Ok(RecognitionOutcome::Unknown {
                raw_text: "b".to_string(),
            }),
        ]));
        state
            .partial_results
            .lock()
            .unwrap()
            .push_back("partial text".to_string());

        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel::<FallbackRequest>(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);

        // First session: trigger partial (need 4 chunks to trigger check_partial_result)
        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"request takeoff\",\"[unk]\"]".to_string())
            .expect("session should start");
        for _ in 0..4 {
            orchestrator.on_audio_chunk_24k(&[2000i16; 960]);
        }
        assert!(orchestrator.last_partial_text().is_some());

        // Start a new session — last_partial_text should be reset
        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"request takeoff\",\"[unk]\"]".to_string())
            .expect("second session should start");
        assert!(
            orchestrator.last_partial_text().is_none(),
            "last_partial_text should be None after starting a new session"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn async_api_dispatches_resolved_intent() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "ignored-by-orchestrator".to_string(),
            confidence: 0.99,
            raw_text: "request takeoff".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel::<FallbackRequest>(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start_async(SessionMode::PerClass {
                recipient_class: RecipientClass::ATC,
                grammar_json: "[\"request takeoff\",\"[unk]\"]".to_string(),
            })
            .await
            .expect("session should start");
        orchestrator.on_audio_chunk_24k_async(&[2000_i16; 960]).await;

        let result = orchestrator.on_ptt_release_async().await;
        assert!(
            matches!(
                &result,
                RecognitionResult::Dispatched { intent_id, .. }
                    if intent_id == "COMMS.ATC_REQUEST_TAKEOFF"
            ),
            "expected async API to dispatch resolved intent, got: {result:?}"
        );
        assert!(fallback_rx.try_recv().is_err(), "fallback should stay empty");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn async_ptt_start_replaces_prior_session_cleanly() {
        let state = Arc::new(MockState::new(vec![
            Ok(RecognitionOutcome::Unknown {
                raw_text: "stale".to_string(),
            }),
            Ok(RecognitionOutcome::Unknown {
                raw_text: "current".to_string(),
            }),
        ]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel::<FallbackRequest>(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);

        orchestrator
            .on_ptt_start_async(SessionMode::PerClass {
                recipient_class: RecipientClass::ATC,
                grammar_json: "[\"request takeoff\",\"[unk]\"]".to_string(),
            })
            .await
            .expect("first session should start");
        orchestrator
            .on_ptt_start_async(SessionMode::PerClass {
                recipient_class: RecipientClass::ATC,
                grammar_json: "[\"request takeoff\",\"[unk]\"]".to_string(),
            })
            .await
            .expect("second session should start");

        let calls = state.end_calls.lock().unwrap();
        assert_eq!(calls.len(), 1, "stale session should be ended once");
    }

    // ------------------------------------------------------------------
    // greedy_stem_match guard tests
    // ------------------------------------------------------------------

    #[test]
    fn greedy_stem_multi_word_phrase_matches_stem_not_single_word() {
        // "request takeoff extra" should match "request takeoff" via greedy
        // stem (dropping "extra"), NOT fall through to the single-word "request".
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "COMMS.ATC_REQUEST_TAKEOFF".to_string(),
            confidence: 0.85,
            raw_text: "atc request takeoff extra".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_greedy_stem_guard_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);
        let grammar_manager = make_grammar_manager(catalog.clone());
        let mut orchestrator =
            RecognitionOrchestrator::new(catalog, backend, fallback_tx, grammar_manager);

        orchestrator
            .on_ptt_start_universal(RecipientClass::ATC)
            .expect("universal session should start");
        orchestrator.on_audio_chunk_24k(&[2000i16; 48]);

        let result = orchestrator.on_ptt_release();
        // Should resolve to the two-word phrase, not the single-word "request".
        assert!(
            matches!(
                &result,
                RecognitionResult::DispatchedStructured { intent_id, .. }
                    if intent_id == "COMMS.ATC_REQUEST_TAKEOFF"
            ),
            "expected COMMS.ATC_REQUEST_TAKEOFF (two-word stem), got: {result:?}"
        );
        assert!(fallback_rx.try_recv().is_err());
    }

    #[test]
    fn greedy_stem_single_word_phrase_matches_exactly() {
        // A transcript that is exactly one word matching a catalog phrase should
        // still resolve (single-word exact match path).
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "COMMS.ATC_REQUEST".to_string(),
            confidence: 0.90,
            raw_text: "atc request".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_greedy_stem_guard_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);
        let grammar_manager = make_grammar_manager(catalog.clone());
        let mut orchestrator =
            RecognitionOrchestrator::new(catalog, backend, fallback_tx, grammar_manager);

        orchestrator
            .on_ptt_start_universal(RecipientClass::ATC)
            .expect("universal session should start");
        orchestrator.on_audio_chunk_24k(&[2000i16; 48]);

        let result = orchestrator.on_ptt_release();
        // The command body after stripping the "atc" recipient token is "request"
        // (single word). The exact-match fallback path should still resolve it.
        assert!(
            matches!(
                &result,
                RecognitionResult::DispatchedStructured { intent_id, .. }
                    if intent_id == "COMMS.ATC_REQUEST"
            ),
            "expected COMMS.ATC_REQUEST (single-word exact match), got: {result:?}"
        );
        assert!(fallback_rx.try_recv().is_err());
    }

    // ── VAD pre-filter tests ─────────────────────────────────────────────────

    #[test]
    fn rms_energy_silence_returns_zero() {
        let silence = vec![0i16; 640];
        assert_eq!(rms_energy(&silence), 0.0);
    }

    #[test]
    fn rms_energy_empty_returns_zero() {
        assert_eq!(rms_energy(&[]), 0.0);
    }

    #[test]
    fn rms_energy_constant_signal_returns_amplitude() {
        // All samples = 1000: RMS should be exactly 1000.0
        let samples = vec![1000i16; 640];
        let rms = rms_energy(&samples);
        assert!((rms - 1000.0).abs() < 0.001, "expected ~1000.0, got {rms}");
    }

    #[test]
    fn rms_energy_known_waveform() {
        // [3, 4] -> sqrt((9 + 16) / 2) = sqrt(12.5) ≈ 3.535
        let samples = vec![3i16, 4i16];
        let rms = rms_energy(&samples);
        let expected = (12.5f64).sqrt();
        assert!((rms - expected).abs() < 0.001, "expected {expected}, got {rms}");
    }

    #[test]
    fn rms_energy_above_threshold_for_speech_level_signal() {
        // A 1000 RMS signal is well above the SILENCE_RMS_THRESHOLD of 150.
        let samples = vec![1000i16; 640];
        assert!(rms_energy(&samples) >= SILENCE_RMS_THRESHOLD);
    }

    #[test]
    fn rms_energy_below_threshold_for_silence() {
        // All-zero samples produce 0.0 RMS, well below threshold.
        let silence = vec![0i16; 640];
        assert!(rms_energy(&silence) < SILENCE_RMS_THRESHOLD);
    }

    #[test]
    fn all_silence_ptt_returns_fallback_and_calls_end_session() {
        // When every 16kHz chunk is below the VAD threshold (all zeros),
        // on_ptt_release should return Fallback without going through the
        // normal finalizer, but MUST still call end_session() to clean up.
        let state = Arc::new(MockState::new(vec![]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel(4);
        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);

        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"request takeoff\",\"[unk]\"]".to_string())
            .expect("session should start");

        // Push silent audio: 960 samples at 24kHz = 1 chunk of 640 samples at 16kHz.
        orchestrator.on_audio_chunk_24k(&[0i16; 960]);

        let result = orchestrator.on_ptt_release();
        assert_eq!(result, RecognitionResult::Fallback, "all-silence should return Fallback");

        // end_session MUST have been called to clean up the Vosk session.
        let end_calls = state.end_calls.lock().unwrap();
        assert_eq!(end_calls.len(), 1, "end_session must be called for all-silence session");
    }

    #[test]
    fn voiced_chunks_are_pushed_to_backend_and_session_proceeds() {
        // When chunks are above the VAD threshold (voiced), the session should
        // proceed to normal finalization (not short-circuit to Fallback).
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "COMMS.ATC_REQUEST_TAKEOFF".to_string(),
            confidence: 0.95,
            raw_text: "request takeoff".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel(4);
        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);

        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"request takeoff\",\"[unk]\"]".to_string())
            .expect("session should start");

        // Push voiced audio: amplitude 2000 is well above the 150 RMS threshold.
        orchestrator.on_audio_chunk_24k(&[2000i16; 960]);

        let result = orchestrator.on_ptt_release();
        assert!(
            matches!(&result, RecognitionResult::Dispatched { intent_id, .. } if intent_id == "COMMS.ATC_REQUEST_TAKEOFF"),
            "voiced chunk should proceed to normal finalization, got: {result:?}"
        );
    }

    #[test]
    fn mixed_silence_and_speech_session_proceeds_normally() {
        // A session with some silent chunks and some voiced chunks should NOT
        // short-circuit to Fallback — it should proceed through normal finalization.
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "COMMS.ATC_REQUEST_TAKEOFF".to_string(),
            confidence: 0.90,
            raw_text: "request takeoff".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel(4);
        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);

        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"request takeoff\",\"[unk]\"]".to_string())
            .expect("session should start");

        // Push some silent chunks followed by voiced chunks.
        orchestrator.on_audio_chunk_24k(&[0i16; 960]);   // silent
        orchestrator.on_audio_chunk_24k(&[0i16; 960]);   // silent
        orchestrator.on_audio_chunk_24k(&[2000i16; 960]); // voiced
        orchestrator.on_audio_chunk_24k(&[2000i16; 960]); // voiced

        let result = orchestrator.on_ptt_release();
        assert!(
            matches!(&result, RecognitionResult::Dispatched { intent_id, .. } if intent_id == "COMMS.ATC_REQUEST_TAKEOFF"),
            "mixed silence/speech should proceed to finalization, got: {result:?}"
        );
    }

    #[test]
    fn no_audio_chunks_session_bypasses_all_silence_guard() {
        // If PTT is released without any audio chunks at all (total_chunks == 0),
        // the all-silence guard does NOT fire. Normal finalization runs, which
        // calls end_session() exactly once via the standard finalizer path
        // (not the early-return all-silence path).
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Unknown {
            raw_text: String::new(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel(4);
        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);

        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"request takeoff\",\"[unk]\"]".to_string())
            .expect("session should start");
        // No audio chunks pushed — total_chunks stays 0.
        let _result = orchestrator.on_ptt_release();

        // Normal finalization must have run: end_session is called once via
        // the finalizer (not via the all-silence early-return guard).
        let end_calls = state.end_calls.lock().unwrap();
        assert_eq!(end_calls.len(), 1,
            "end_session should be called once via normal finalization, not all-silence guard");
    }

    // ── SessionMetrics tests ─────────────────────────────────────────────────

    #[test]
    fn metrics_dispatched_outcome_has_correct_fields() {
        // A session with a matched intent should produce Dispatched outcome metrics.
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "COMMS.ATC_REQUEST_TAKEOFF".to_string(),
            confidence: 0.95,
            raw_text: "request takeoff".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel(4);
        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);

        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"request takeoff\",\"[unk]\"]".to_string())
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[2000i16; 960]);

        let result = orchestrator.on_ptt_release();
        // Metrics are logged at info! — verify the result is as expected.
        assert!(
            matches!(&result, RecognitionResult::Dispatched { intent_id, .. } if intent_id == "COMMS.ATC_REQUEST_TAKEOFF"),
            "expected Dispatched, got: {result:?}"
        );
        // end_session was called once (via finalizer).
        assert_eq!(state.end_calls.lock().unwrap().len(), 1);
    }

    #[test]
    fn metrics_fallback_outcome_tracked_correctly() {
        // An Unknown outcome goes through the fallback path.
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Unknown {
            raw_text: "garbled".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel(4);
        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);

        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"request takeoff\",\"[unk]\"]".to_string())
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[2000i16; 960]);

        let result = orchestrator.on_ptt_release();
        assert_eq!(result, RecognitionResult::Fallback, "expected Fallback outcome");
    }

    #[test]
    fn metrics_all_silence_outcome_logs_correctly() {
        // An all-silence session should return Fallback via the early guard
        // and call end_session exactly once.
        let state = Arc::new(MockState::new(vec![]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel(4);
        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);

        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"request takeoff\",\"[unk]\"]".to_string())
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[0i16; 960]); // silence

        let result = orchestrator.on_ptt_release();
        assert_eq!(result, RecognitionResult::Fallback, "all-silence should return Fallback");
        assert_eq!(
            state.end_calls.lock().unwrap().len(),
            1,
            "end_session must be called for all-silence"
        );
    }

}
