use std::sync::Arc;
use std::time::Instant;

use log::{error, warn};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::command_parser::CommandParserConfig;
use crate::grammar::GrammarManager;
use crate::recipient_resolver::RecipientResolver;
use crate::universal_resolver::UniversalResolver;
use crate::{RecipientClass, RecognizerBackend, SessionConfig, SpeechError};
use kiki_core::intents::catalog::IntentCatalog;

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
    Universal { fallback_class: RecipientClass },
    /// Structured (dynamic) grammar: caller supplies grammar JSON and a
    /// [`CommandParserConfig`] for recipient/sender prefix resolution.
    Structured {
        fallback_class: RecipientClass,
        grammar_json: String,
        parser_config: CommandParserConfig,
        require_explicit_recipient: bool,
    },
}

pub use super::{FallbackRequest, RecognitionResult};

use super::finalizer::SessionFinalizer;
use super::metrics::{SessionMetrics, SessionOutcome};
use super::rio_audio_router::RioAudioRouter;
use super::session_state::{elapsed_ms, ActiveSession, RecognitionStage, StageAction};
use super::vad::VadConfig;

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
    fallback_router: RioAudioRouter,
    last_partial_text: Option<String>,
    /// Minimum confidence score (0.0–1.0) for local recognition dispatch.
    /// Intents below this threshold are rejected and routed to fallback.
    confidence_threshold: f32,
}

impl RecognitionOrchestrator {
    /// Default minimum confidence for local recognition dispatch.
    pub const DEFAULT_CONFIDENCE_THRESHOLD: f32 =
        kiki_desktop_contracts::settings::DEFAULT_SPEECH_CONFIDENCE_THRESHOLD;

    pub fn new(
        catalog: Arc<IntentCatalog>,
        backend: Box<dyn RecognizerBackend>,
        fallback_tx: mpsc::Sender<FallbackRequest>,
        grammar_manager: Arc<GrammarManager>,
    ) -> Self {
        let recipient_resolver = RecipientResolver::new();
        Self::with_resolver(
            catalog,
            backend,
            fallback_tx,
            grammar_manager,
            recipient_resolver,
            Self::DEFAULT_CONFIDENCE_THRESHOLD,
        )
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
        confidence_threshold: f32,
    ) -> Self {
        // Defensive: non-finite thresholds (NaN, Inf) would disable the gate
        // because `x < NaN` is always false.  Clamp to [0.0, 1.0].
        let confidence_threshold = if confidence_threshold.is_finite() {
            confidence_threshold.clamp(0.0, 1.0)
        } else {
            warn!(
                "[speech::orchestrator] non-finite confidence_threshold={confidence_threshold}; using default {}",
                Self::DEFAULT_CONFIDENCE_THRESHOLD,
            );
            Self::DEFAULT_CONFIDENCE_THRESHOLD
        };
        let universal_resolver = UniversalResolver::new(recipient_resolver, Arc::clone(&catalog));
        Self {
            catalog,
            backend,
            grammar_manager,
            active_session: None,
            session_start_instant: None,
            universal_resolver,
            fallback_router: RioAudioRouter::new(fallback_tx),
            last_partial_text: None,
            confidence_threshold,
        }
    }

    /// Control whether Rio is used as a fallback when local
    /// recognition fails (Unknown/Timeout/Error). Defaults to `true`.
    /// Set to `false` for test sessions to prevent audio leaking to Rio.
    pub fn set_rio_fallback_enabled(&mut self, enabled: bool) {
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

    /// Probe the underlying recognition backend for readiness.
    pub async fn check_backend_health(&self) -> super::BackendHealthStatus {
        self.backend.health_check().await
    }

    /// Start a PTT recognition session in the given mode.
    ///
    /// - [`SessionMode::PerClass`] – per-class grammar, no recipient resolution.
    /// - [`SessionMode::Universal`] – universal grammar; recipient resolved from transcript.
    /// - [`SessionMode::Structured`] – caller-supplied dynamic grammar with a
    ///   [`CommandParserConfig`] for recipient/sender prefix resolution.
    pub async fn on_ptt_start_async(&mut self, mode: SessionMode) -> Result<String, SpeechError> {
        match mode {
            SessionMode::PerClass {
                recipient_class,
                grammar_json,
            } => {
                self.start_session_internal(recipient_class, grammar_json, false, None, false)
                    .await
            }
            SessionMode::Universal { fallback_class } => {
                let grammar_json = self
                    .grammar_manager
                    .get_universal_grammar_json()
                    .to_string();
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
                    return Err(SpeechError::SessionInitFailed(
                        "structured recognition requires known recipients when explicit recipient is required"
                            .to_string(),
                    ));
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
    ) -> Result<String, SpeechError> {
        self.last_partial_text = None;
        self.drop_active_session().await;

        let session_id = Uuid::new_v4().to_string();
        let handle = self
            .backend
            .start_session(SessionConfig {
                grammar_id: recipient_class,
                session_id: session_id.clone(),
                grammar_json,
            })
            .await?;

        self.active_session = Some(ActiveSession::new(
            handle,
            session_id.clone(),
            recipient_class,
            universal_mode,
            parser_config,
            require_explicit_recipient,
            VadConfig::default(),
        ));
        self.session_start_instant = Some(Instant::now());

        Ok(session_id)
    }

    /// Handle 24 kHz audio in dual-path mode: store in fallback ring buffer only.
    /// In dual-path mode, 16 kHz audio arrives separately via [`on_audio_chunk_16k_async`].
    pub async fn on_audio_chunk_24k_only(&mut self, samples: &[i16]) {
        let Some(session) = self.active_session.as_mut() else {
            return;
        };
        if samples.is_empty() {
            return;
        }
        session.store_24k_fallback(samples);
    }

    /// Handle pre-resampled 16 kHz audio: VAD + Vosk push (no polyphase FIR).
    /// Used in dual-path mode where the drain thread provides direct 16 kHz audio.
    pub async fn on_audio_chunk_16k_async(&mut self, samples: Vec<i16>) {
        let Some(session) = self.active_session.as_mut() else {
            return;
        };
        if samples.is_empty() {
            return;
        }

        let session_start = self.session_start_instant.unwrap_or_else(Instant::now);
        let ingest = session.ingest_16k_audio(samples, session_start);

        // Forward voiced chunks to the recognizer backend.
        for chunk in &ingest.chunks_to_push {
            if let Err(err) = self
                .backend
                .push_audio(&self.active_session.as_ref().unwrap().handle, chunk)
            {
                error!("[speech::orchestrator] push_audio failed: {err}");
                self.active_session.as_mut().unwrap().dropped_chunks += 1;
            }
        }

        if ingest.should_poll_partial {
            self.check_partial_result().await;
        }
    }

    pub async fn on_ptt_release_async(&mut self, timed_out: bool) -> RecognitionResult {
        self.last_partial_text = None;
        self.session_start_instant = None;

        let Some(session) = self.active_session.take() else {
            return RecognitionResult::Error("no active recognition session".to_string());
        };

        // All-silence detection: if every chunk was silent, skip finalization.
        // Must still call end_session() to clean up the backend Vosk session.
        if session.total_chunks > 0 && session.total_silent_chunks == session.total_chunks {
            let pending = SessionMetrics::capture(&session);
            if let Err(err) = self.backend.end_session(session.handle).await {
                warn!("[speech::orchestrator] end_session failed for all-silence session: {err}");
            }
            let metrics = pending.finalize(SessionOutcome::AllSilence, timed_out, None);
            metrics.log();
            return RecognitionResult::Fallback;
        }

        // Capture metrics snapshot before destructuring session into the finalizer.
        let pending = SessionMetrics::capture(&session);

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

        let session_id = Some(context.session_id.clone());

        let finalize_start = Instant::now();

        let finalizer = SessionFinalizer {
            backend: self.backend.as_ref(),
            catalog: &self.catalog,
            grammar_manager: &self.grammar_manager,
            universal_resolver: &self.universal_resolver,
            fallback_router: &self.fallback_router,
            confidence_threshold: self.confidence_threshold,
        };

        let result = match stage {
            RecognitionStage::AwaitingSwap { .. } | RecognitionStage::Command => {
                // PTT released in Command or before stabilisation — normal flow.
                let mut fin = crate::finalizer::FinalizationContext {
                    audio_buffer,
                    universal_mode,
                    parser_config,
                    require_explicit_recipient,
                    session_id,
                };
                finalizer
                    .finalize_command_session(handle, context, &mut fin)
                    .await
            }
            RecognitionStage::Parameter { intent_id } => {
                finalizer
                    .finalize_parameter_session(
                        handle,
                        context,
                        &mut audio_buffer,
                        intent_id,
                        session_id,
                    )
                    .await
            }
        };

        let finalization_duration = finalize_start.elapsed();

        let outcome = match &result {
            RecognitionResult::Dispatched { .. } => SessionOutcome::Dispatched,
            RecognitionResult::DispatchedWithParameter { .. } => {
                SessionOutcome::DispatchedWithParameter
            }
            RecognitionResult::DispatchedStructured { .. } => SessionOutcome::DispatchedStructured,
            RecognitionResult::Fallback => SessionOutcome::Fallback,
            RecognitionResult::Error(_) => SessionOutcome::Error,
        };

        let metrics = pending.finalize(outcome, timed_out, Some(finalization_duration));
        metrics.log();

        result
    }

    pub async fn abort_active_session_async(&mut self) {
        self.last_partial_text = None;
        self.drop_active_session().await;
    }

    /// Set the capture drop count on the active session.
    ///
    /// Called by the speech actor when it receives a `SetCaptureDrops` command
    /// from the PTT event loop (just before PTT release). The count reflects
    /// audio chunks dropped by the cpal drain thread's `try_send` during the
    /// current session.
    pub fn set_active_session_capture_drops(&mut self, count: u32) {
        if let Some(session) = self.active_session.as_mut() {
            session.dropped_capture_chunks = count;
        }
    }

    /// Store the 16 kHz drain-thread chunk drop count for the active session.
    pub fn set_active_session_16k_capture_drops(&mut self, count: u32) {
        if let Some(session) = self.active_session.as_mut() {
            session.dropped_16k_capture_chunks = count;
        }
    }

    // ------------------------------------------------------------------
    // Private helpers
    // ------------------------------------------------------------------

    /// Poll the backend for a partial result and advance the stage machine.
    async fn check_partial_result(&mut self) {
        let session_start = self.session_start_instant.unwrap_or_else(Instant::now);

        // Guard: no session or swap already attempted.
        let swap_attempted = self
            .active_session
            .as_ref()
            .is_none_or(|s| s.swap_attempted);
        if swap_attempted {
            return;
        }

        // Borrow backend + session handle to get the partial result.
        let handle = self.active_session.as_ref().unwrap().handle;
        let partial = match self.backend.partial_result(&handle).await {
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

        // Evaluate and advance — borrows active_session mutably.
        let action = {
            let session = self.active_session.as_mut().unwrap();
            session.evaluate_and_advance(&partial_lower, &self.catalog, now)
        };

        match action {
            StageAction::None => {}
            StageAction::EnterAwaitingSwap { intent_id } => {
                let session = self.active_session.as_mut().unwrap();
                session.stage = RecognitionStage::AwaitingSwap {
                    intent_id,
                    detected_at_ms: now,
                };
            }
            StageAction::SwapGrammar { intent_id } => {
                let handle = self.active_session.as_ref().unwrap().handle;
                let swap_result =
                    match self.grammar_manager.get_parameter_grammar_json(&intent_id) {
                        Some(json) => self
                            .backend
                            .swap_grammar(&handle, json)
                            .await
                            .map_err(|e| {
                                warn!("[speech::orchestrator] swap_grammar failed: {e}; continuing with normal flow");
                                e
                            }),
                        None => {
                            warn!("[speech::orchestrator] no parameter grammar for intent {intent_id}; continuing with normal flow");
                            Err(SpeechError::NoParameterGrammar { intent_id: intent_id.clone() })
                        }
                    };
                self.active_session
                    .as_mut()
                    .unwrap()
                    .apply_swap_result(intent_id, swap_result);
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

#[cfg(test)]
#[path = "orchestrator_tests.rs"]
mod tests;
