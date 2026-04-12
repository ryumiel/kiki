//! Session finalization logic extracted from the recognition orchestrator.
//!
//! [`SessionFinalizer`] is a short-lived borrowed-context struct constructed
//! at the start of `on_ptt_release_async()` and dropped at the end.  This
//! design avoids splitting ownership of `backend` (which is
//! `Box<dyn RecognizerBackend>` and cannot be shared without `Arc`) while
//! keeping finalization logic out of the orchestrator.

use log::{error, warn};

use crate::audio_buffer::RioAudioBuffer;
use crate::command_parser::CommandParserConfig;
use crate::grammar::GrammarManager;
use crate::universal_resolver::{UniversalResolveResult, UniversalResolver};
use crate::{
    FallbackContext, RecipientClass, RecognitionOutcome, RecognizerBackend, SessionHandle,
};
use kiki_core::intents::catalog::IntentCatalog;

use super::orchestrator::RecognitionResult;
use super::rio_audio_router::RioAudioRouter;

/// Parameters bundled for a single recognition session finalization.
///
/// Avoids long argument lists on `finalize_command_session` and
/// `finalize_universal` by grouping the per-call values together.
pub(super) struct FinalizationContext {
    pub audio_buffer: RioAudioBuffer,
    pub universal_mode: bool,
    pub parser_config: Option<CommandParserConfig>,
    pub require_explicit_recipient: bool,
    pub session_id: Option<String>,
}

/// Short-lived borrowed context for finalizing a recognition session.
///
/// Constructed once per `on_ptt_release_async()` call; all fields are
/// shared references into the orchestrator's owned state.
pub(super) struct SessionFinalizer<'a> {
    pub backend: &'a dyn RecognizerBackend,
    pub catalog: &'a IntentCatalog,
    pub grammar_manager: &'a GrammarManager,
    pub universal_resolver: &'a UniversalResolver,
    pub fallback_router: &'a RioAudioRouter,
    pub confidence_threshold: f32,
}

impl<'a> SessionFinalizer<'a> {
    /// Finalise a normal (single-stage) command session.
    ///
    /// When `universal_mode` is `true` the raw transcript is parsed by the
    /// universal resolver and the recipient token is resolved via
    /// [`RecipientResolver`], enabling class-agnostic structured commands.
    pub async fn finalize_command_session(
        &self,
        handle: SessionHandle,
        fallback_context: FallbackContext,
        fin: &mut FinalizationContext,
    ) -> RecognitionResult {
        let outcome = match self.backend.end_session(handle).await {
            Ok(outcome) => outcome,
            Err(err) => {
                error!("[speech::orchestrator] end_session failed: {err}");
                self.fallback_router
                    .send_if_enabled(fin.audio_buffer.drain_24k_buffer(), fallback_context);
                return RecognitionResult::Error(err.to_string());
            }
        };

        match outcome {
            RecognitionOutcome::Intent {
                id,
                confidence,
                raw_text,
            } => {
                // Treat non-finite confidence (NaN/Inf) as zero so the gate
                // fails closed — NaN comparisons silently return false.
                let confidence = if confidence.is_finite() {
                    confidence
                } else {
                    warn!(
                        "[speech::finalizer] non-finite confidence={confidence} for intent={id}; treating as 0.0"
                    );
                    0.0
                };
                if confidence < self.confidence_threshold {
                    warn!(
                        "[speech::finalizer] rejected low-confidence recognition: \
                         confidence={:.2} threshold={:.2} intent={} text=\"{}\"",
                        confidence, self.confidence_threshold, id, raw_text
                    );
                    self.fallback_router
                        .send_if_enabled(fin.audio_buffer.drain_24k_buffer(), fallback_context);
                    return RecognitionResult::Fallback;
                }
                if fin.universal_mode {
                    self.finalize_universal(
                        raw_text.trim(),
                        fallback_context.recipient_class,
                        fallback_context,
                        fin,
                    )
                } else if let Some(intent_id) =
                    self.resolve_per_class(raw_text.trim(), &id, fallback_context.recipient_class)
                {
                    RecognitionResult::Dispatched {
                        intent_id,
                        raw_transcript: raw_text.to_string(),
                        session_id: fin.session_id.take(),
                    }
                } else {
                    self.fallback_router
                        .send_if_enabled(fin.audio_buffer.drain_24k_buffer(), fallback_context);
                    RecognitionResult::Fallback
                }
            }
            RecognitionOutcome::Unknown { .. }
            | RecognitionOutcome::Timeout
            | RecognitionOutcome::Overloaded => {
                self.fallback_router
                    .send_if_enabled(fin.audio_buffer.drain_24k_buffer(), fallback_context);
                RecognitionResult::Fallback
            }
            RecognitionOutcome::Error(msg) => {
                error!("[speech::orchestrator] recognizer error: {msg}");
                self.fallback_router
                    .send_if_enabled(fin.audio_buffer.drain_24k_buffer(), fallback_context);
                RecognitionResult::Error(msg)
            }
        }
    }

    /// Finalise a two-stage parameter session, combining stage-1 intent with
    /// stage-2 recognised parameter text.
    pub async fn finalize_parameter_session(
        &self,
        handle: SessionHandle,
        context: FallbackContext,
        audio_buffer: &mut RioAudioBuffer,
        intent_id: String,
        session_id: Option<String>,
    ) -> RecognitionResult {
        let outcome = match self.backend.end_session(handle).await {
            Ok(outcome) => outcome,
            Err(err) => {
                error!("[speech::orchestrator] end_session (parameter stage) failed: {err}");
                self.fallback_router
                    .send_if_enabled(audio_buffer.drain_24k_buffer(), context);
                return RecognitionResult::Error(err.to_string());
            }
        };

        match outcome {
            RecognitionOutcome::Intent { raw_text, .. } => {
                let parameter = raw_text.trim().to_string();
                if parameter.is_empty() || parameter == "[unk]" {
                    RecognitionResult::Dispatched {
                        intent_id,
                        raw_transcript: String::new(),
                        session_id,
                    }
                } else {
                    RecognitionResult::DispatchedWithParameter {
                        intent_id,
                        parameter,
                        session_id,
                    }
                }
            }
            RecognitionOutcome::Unknown { .. }
            | RecognitionOutcome::Timeout
            | RecognitionOutcome::Overloaded => {
                // Parameter capture failed — still dispatch the intent without a
                // parameter rather than sending to fallback (stage 1 was valid).
                RecognitionResult::Dispatched {
                    intent_id,
                    raw_transcript: String::new(),
                    session_id,
                }
            }
            RecognitionOutcome::Error(msg) => {
                error!("[speech::orchestrator] recognizer error (parameter stage): {msg}");
                self.fallback_router
                    .send_if_enabled(audio_buffer.drain_24k_buffer(), context);
                RecognitionResult::Error(msg)
            }
        }
    }

    /// Universal-mode finalisation: delegates to [`UniversalResolver::resolve`],
    /// then maps the result to a [`RecognitionResult`].
    fn finalize_universal(
        &self,
        raw_text: &str,
        fallback_class: RecipientClass,
        context: FallbackContext,
        fin: &mut FinalizationContext,
    ) -> RecognitionResult {
        match self.universal_resolver.resolve(
            raw_text,
            fallback_class,
            fin.parser_config.take(),
            self.grammar_manager,
            fin.require_explicit_recipient,
        ) {
            UniversalResolveResult::Resolved {
                intent_id,
                resolved_class,
                command,
            } => RecognitionResult::DispatchedStructured {
                intent_id,
                resolved_class,
                command: *command,
                session_id: fin.session_id.take(),
            },
            UniversalResolveResult::NoExplicitRecipient | UniversalResolveResult::NoMatch => {
                self.fallback_router
                    .send_if_enabled(fin.audio_buffer.drain_24k_buffer(), context);
                RecognitionResult::Fallback
            }
        }
    }

    /// Resolve a per-class intent by trying the raw transcript text first,
    /// then falling back to the Vosk grammar id.
    fn resolve_per_class(&self, raw_text: &str, id: &str, class: RecipientClass) -> Option<String> {
        self.catalog
            .resolve_phrase(class, raw_text)
            .or_else(|| self.catalog.resolve_phrase(class, id))
            .map(|intent_id| intent_id.to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tokio::sync::mpsc;

    use super::*;
    use crate::recipient_resolver::RecipientResolver;
    use crate::test_helpers::{
        load_test_catalog, load_test_catalog_with_parameter, make_grammar_manager, run_async,
        MockBackend, MockState,
    };
    use crate::FallbackRequest;

    /// Build a `SessionFinalizer` and its supporting infrastructure for tests.
    struct FinalizerHarness {
        backend: Box<dyn RecognizerBackend>,
        catalog: Arc<IntentCatalog>,
        grammar_manager: Arc<GrammarManager>,
        universal_resolver: UniversalResolver,
        fallback_router: RioAudioRouter,
        fallback_rx: mpsc::Receiver<FallbackRequest>,
    }

    impl FinalizerHarness {
        fn new(
            catalog: Arc<IntentCatalog>,
            outcomes: Vec<Result<RecognitionOutcome, crate::SpeechError>>,
        ) -> Self {
            let state = Arc::new(MockState::new(outcomes));
            let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend { state });
            let grammar_manager = make_grammar_manager(catalog.clone());
            let recipient_resolver = RecipientResolver::new();
            let universal_resolver = UniversalResolver::new(recipient_resolver, catalog.clone());
            let (fallback_tx, fallback_rx) = mpsc::channel::<FallbackRequest>(4);
            let fallback_router = RioAudioRouter::new(fallback_tx);
            Self {
                backend,
                catalog,
                grammar_manager,
                universal_resolver,
                fallback_router,
                fallback_rx,
            }
        }

        fn finalizer(&self) -> SessionFinalizer<'_> {
            self.finalizer_with_threshold(0.0)
        }

        fn finalizer_with_threshold(&self, threshold: f32) -> SessionFinalizer<'_> {
            SessionFinalizer {
                backend: self.backend.as_ref(),
                catalog: &self.catalog,
                grammar_manager: &self.grammar_manager,
                universal_resolver: &self.universal_resolver,
                fallback_router: &self.fallback_router,
                confidence_threshold: threshold,
            }
        }

        fn make_context(&self) -> FallbackContext {
            FallbackContext {
                session_id: "test-session".to_string(),
                recipient_class: RecipientClass::ATC,
            }
        }
    }

    // ------------------------------------------------------------------
    // Command session outcome tests
    // ------------------------------------------------------------------

    #[test]
    fn command_session_intent_dispatches_resolved_id() {
        let catalog = load_test_catalog();
        let h = FinalizerHarness::new(
            catalog,
            vec![Ok(RecognitionOutcome::Intent {
                id: "ignored-by-orchestrator".to_string(),
                confidence: 0.9,
                raw_text: "request takeoff".to_string(),
            })],
        );
        let handle = SessionHandle::new(1);
        let ctx = h.make_context();
        let buf = RioAudioBuffer::new();

        let mut fin = FinalizationContext {
            audio_buffer: buf,
            universal_mode: false,
            parser_config: None,
            require_explicit_recipient: false,
            session_id: None,
        };
        let result = run_async(
            h.finalizer()
                .finalize_command_session(handle, ctx, &mut fin),
        );

        assert!(
            matches!(
                &result,
                RecognitionResult::Dispatched { intent_id, .. }
                    if intent_id == "COMMS.ATC_REQUEST_TAKEOFF"
            ),
            "expected Dispatched(COMMS.ATC_REQUEST_TAKEOFF), got: {result:?}"
        );
    }

    #[test]
    fn command_session_unknown_returns_fallback() {
        let catalog = load_test_catalog();
        let mut h = FinalizerHarness::new(
            catalog,
            vec![Ok(RecognitionOutcome::Unknown {
                raw_text: "garbled".to_string(),
            })],
        );
        let handle = SessionHandle::new(1);
        let ctx = h.make_context();
        let buf = RioAudioBuffer::new();

        let mut fin = FinalizationContext {
            audio_buffer: buf,
            universal_mode: false,
            parser_config: None,
            require_explicit_recipient: false,
            session_id: None,
        };
        let result = run_async(
            h.finalizer()
                .finalize_command_session(handle, ctx, &mut fin),
        );
        assert_eq!(result, RecognitionResult::Fallback);
        assert!(h.fallback_rx.try_recv().is_ok());
    }

    #[test]
    fn command_session_timeout_returns_fallback() {
        let catalog = load_test_catalog();
        let mut h = FinalizerHarness::new(catalog, vec![Ok(RecognitionOutcome::Timeout)]);
        let handle = SessionHandle::new(1);
        let ctx = h.make_context();
        let buf = RioAudioBuffer::new();

        let mut fin = FinalizationContext {
            audio_buffer: buf,
            universal_mode: false,
            parser_config: None,
            require_explicit_recipient: false,
            session_id: None,
        };
        let result = run_async(
            h.finalizer()
                .finalize_command_session(handle, ctx, &mut fin),
        );
        assert_eq!(result, RecognitionResult::Fallback);
        assert!(h.fallback_rx.try_recv().is_ok());
    }

    #[test]
    fn command_session_overloaded_returns_fallback() {
        let catalog = load_test_catalog();
        let mut h = FinalizerHarness::new(catalog, vec![Ok(RecognitionOutcome::Overloaded)]);
        let handle = SessionHandle::new(1);
        let ctx = h.make_context();
        let buf = RioAudioBuffer::new();

        let mut fin = FinalizationContext {
            audio_buffer: buf,
            universal_mode: false,
            parser_config: None,
            require_explicit_recipient: false,
            session_id: None,
        };
        let result = run_async(
            h.finalizer()
                .finalize_command_session(handle, ctx, &mut fin),
        );
        assert_eq!(result, RecognitionResult::Fallback);
        assert!(h.fallback_rx.try_recv().is_ok());
    }

    #[test]
    fn command_session_error_returns_error() {
        let catalog = load_test_catalog();
        let mut h = FinalizerHarness::new(
            catalog,
            vec![Ok(RecognitionOutcome::Error("model crashed".to_string()))],
        );
        let handle = SessionHandle::new(1);
        let ctx = h.make_context();
        let buf = RioAudioBuffer::new();

        let mut fin = FinalizationContext {
            audio_buffer: buf,
            universal_mode: false,
            parser_config: None,
            require_explicit_recipient: false,
            session_id: None,
        };
        let result = run_async(
            h.finalizer()
                .finalize_command_session(handle, ctx, &mut fin),
        );
        assert_eq!(
            result,
            RecognitionResult::Error("model crashed".to_string())
        );
        assert!(h.fallback_rx.try_recv().is_ok());
    }

    #[test]
    fn command_session_backend_err_sends_fallback() {
        let catalog = load_test_catalog();
        let mut h = FinalizerHarness::new(catalog, vec![Err(crate::SpeechError::WorkerOffline)]);
        let handle = SessionHandle::new(1);
        let ctx = h.make_context();
        let buf = RioAudioBuffer::new();

        let mut fin = FinalizationContext {
            audio_buffer: buf,
            universal_mode: false,
            parser_config: None,
            require_explicit_recipient: false,
            session_id: None,
        };
        let result = run_async(
            h.finalizer()
                .finalize_command_session(handle, ctx, &mut fin),
        );
        assert_eq!(
            result,
            RecognitionResult::Error("worker offline".to_string())
        );
        assert!(h.fallback_rx.try_recv().is_ok());
    }

    #[test]
    fn command_session_dispatched_includes_raw_transcript() {
        let catalog = load_test_catalog();
        let h = FinalizerHarness::new(
            catalog,
            vec![Ok(RecognitionOutcome::Intent {
                id: "COMMS.ATC_REQUEST_TAKEOFF".to_string(),
                confidence: 0.95,
                raw_text: "request takeoff".to_string(),
            })],
        );
        let handle = SessionHandle::new(1);
        let ctx = h.make_context();
        let buf = RioAudioBuffer::new();

        let mut fin = FinalizationContext {
            audio_buffer: buf,
            universal_mode: false,
            parser_config: None,
            require_explicit_recipient: false,
            session_id: None,
        };
        let result = run_async(
            h.finalizer()
                .finalize_command_session(handle, ctx, &mut fin),
        );
        match result {
            RecognitionResult::Dispatched {
                intent_id,
                raw_transcript,
                ..
            } => {
                assert_eq!(intent_id, "COMMS.ATC_REQUEST_TAKEOFF");
                assert_eq!(raw_transcript, "request takeoff");
            }
            other => panic!("expected Dispatched, got: {other:?}"),
        }
    }

    // ------------------------------------------------------------------
    // Parameter session outcome tests
    // ------------------------------------------------------------------

    #[test]
    fn parameter_session_timeout_dispatches_without_parameter() {
        let catalog = load_test_catalog_with_parameter();
        let mut h = FinalizerHarness::new(catalog, vec![Ok(RecognitionOutcome::Timeout)]);
        let handle = SessionHandle::new(1);
        let ctx = h.make_context();
        let mut buf = RioAudioBuffer::new();

        let result = run_async(h.finalizer().finalize_parameter_session(
            handle,
            ctx,
            &mut buf,
            "COMMS.ATC_TUNE_RADIO".to_string(),
            None,
        ));
        assert!(
            matches!(
                &result,
                RecognitionResult::Dispatched { intent_id, .. }
                    if intent_id == "COMMS.ATC_TUNE_RADIO"
            ),
            "expected Dispatched(COMMS.ATC_TUNE_RADIO), got: {result:?}"
        );
        assert!(h.fallback_rx.try_recv().is_err());
    }

    #[test]
    fn parameter_session_text_produces_dispatched_with_parameter() {
        let catalog = load_test_catalog_with_parameter();
        let mut h = FinalizerHarness::new(
            catalog,
            vec![Ok(RecognitionOutcome::Intent {
                id: "freq".to_string(),
                confidence: 0.9,
                raw_text: "one two seven point five".to_string(),
            })],
        );
        let handle = SessionHandle::new(1);
        let ctx = h.make_context();
        let mut buf = RioAudioBuffer::new();

        let result = run_async(h.finalizer().finalize_parameter_session(
            handle,
            ctx,
            &mut buf,
            "COMMS.ATC_TUNE_RADIO".to_string(),
            None,
        ));
        assert_eq!(
            result,
            RecognitionResult::DispatchedWithParameter {
                intent_id: "COMMS.ATC_TUNE_RADIO".to_string(),
                parameter: "one two seven point five".to_string(),
                session_id: None,
            }
        );
        assert!(h.fallback_rx.try_recv().is_err());
    }

    #[test]
    fn parameter_session_unk_dispatches_without_parameter() {
        let catalog = load_test_catalog_with_parameter();
        let mut h = FinalizerHarness::new(
            catalog,
            vec![Ok(RecognitionOutcome::Intent {
                id: "freq".to_string(),
                confidence: 0.5,
                raw_text: "[unk]".to_string(),
            })],
        );
        let handle = SessionHandle::new(1);
        let ctx = h.make_context();
        let mut buf = RioAudioBuffer::new();

        let result = run_async(h.finalizer().finalize_parameter_session(
            handle,
            ctx,
            &mut buf,
            "COMMS.ATC_TUNE_RADIO".to_string(),
            None,
        ));
        assert!(
            matches!(
                &result,
                RecognitionResult::Dispatched { intent_id, .. }
                    if intent_id == "COMMS.ATC_TUNE_RADIO"
            ),
            "expected Dispatched(COMMS.ATC_TUNE_RADIO), got: {result:?}"
        );
        assert!(h.fallback_rx.try_recv().is_err());
    }

    // ------------------------------------------------------------------
    // resolve_per_class tests
    // ------------------------------------------------------------------

    #[test]
    fn resolve_per_class_phrase_match() {
        let catalog = load_test_catalog();
        let grammar_manager = make_grammar_manager(catalog.clone());
        let recipient_resolver = RecipientResolver::new();
        let universal_resolver = UniversalResolver::new(recipient_resolver, catalog.clone());
        let (fallback_tx, _rx) = mpsc::channel::<FallbackRequest>(1);
        let fallback_router = RioAudioRouter::new(fallback_tx);
        let state = Arc::new(MockState::new(vec![]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend { state });

        let finalizer = SessionFinalizer {
            backend: backend.as_ref(),
            catalog: &catalog,
            grammar_manager: &grammar_manager,
            universal_resolver: &universal_resolver,
            fallback_router: &fallback_router,
            confidence_threshold: 0.0,
        };

        let result =
            finalizer.resolve_per_class("request takeoff", "request takeoff", RecipientClass::ATC);
        assert_eq!(result, Some("COMMS.ATC_REQUEST_TAKEOFF".to_string()));
    }

    #[test]
    fn resolve_per_class_no_match() {
        let catalog = load_test_catalog();
        let grammar_manager = make_grammar_manager(catalog.clone());
        let recipient_resolver = RecipientResolver::new();
        let universal_resolver = UniversalResolver::new(recipient_resolver, catalog.clone());
        let (fallback_tx, _rx) = mpsc::channel::<FallbackRequest>(1);
        let fallback_router = RioAudioRouter::new(fallback_tx);
        let state = Arc::new(MockState::new(vec![]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend { state });

        let finalizer = SessionFinalizer {
            backend: backend.as_ref(),
            catalog: &catalog,
            grammar_manager: &grammar_manager,
            universal_resolver: &universal_resolver,
            fallback_router: &fallback_router,
            confidence_threshold: 0.0,
        };

        let result = finalizer.resolve_per_class(
            "unknown gibberish phrase",
            "unknown gibberish phrase",
            RecipientClass::ATC,
        );
        assert!(result.is_none());
    }

    // ------------------------------------------------------------------
    // Confidence threshold gating tests
    // ------------------------------------------------------------------

    #[test]
    fn low_confidence_intent_is_rejected_to_fallback() {
        let catalog = load_test_catalog();
        let mut h = FinalizerHarness::new(
            catalog,
            vec![Ok(RecognitionOutcome::Intent {
                id: "request takeoff".to_string(),
                confidence: 0.1,
                raw_text: "request takeoff".to_string(),
            })],
        );
        let handle = SessionHandle::new(1);
        let ctx = h.make_context();
        let buf = RioAudioBuffer::new();

        let mut fin = FinalizationContext {
            audio_buffer: buf,
            universal_mode: false,
            parser_config: None,
            require_explicit_recipient: false,
            session_id: None,
        };
        let result = run_async(
            h.finalizer_with_threshold(0.5)
                .finalize_command_session(handle, ctx, &mut fin),
        );
        assert_eq!(result, RecognitionResult::Fallback);
        assert!(
            h.fallback_rx.try_recv().is_ok(),
            "low-confidence rejection should route audio to fallback"
        );
    }

    #[test]
    fn above_threshold_intent_is_dispatched() {
        let catalog = load_test_catalog();
        let h = FinalizerHarness::new(
            catalog,
            vec![Ok(RecognitionOutcome::Intent {
                id: "request takeoff".to_string(),
                confidence: 0.8,
                raw_text: "request takeoff".to_string(),
            })],
        );
        let handle = SessionHandle::new(1);
        let ctx = h.make_context();
        let buf = RioAudioBuffer::new();

        let mut fin = FinalizationContext {
            audio_buffer: buf,
            universal_mode: false,
            parser_config: None,
            require_explicit_recipient: false,
            session_id: None,
        };
        let result = run_async(
            h.finalizer_with_threshold(0.5)
                .finalize_command_session(handle, ctx, &mut fin),
        );
        assert!(
            matches!(
                &result,
                RecognitionResult::Dispatched { intent_id, .. }
                    if intent_id == "COMMS.ATC_REQUEST_TAKEOFF"
            ),
            "above-threshold intent should dispatch, got: {result:?}"
        );
    }

    #[test]
    fn at_threshold_intent_is_dispatched() {
        let catalog = load_test_catalog();
        let h = FinalizerHarness::new(
            catalog,
            vec![Ok(RecognitionOutcome::Intent {
                id: "request takeoff".to_string(),
                confidence: 0.5,
                raw_text: "request takeoff".to_string(),
            })],
        );
        let handle = SessionHandle::new(1);
        let ctx = h.make_context();
        let buf = RioAudioBuffer::new();

        let mut fin = FinalizationContext {
            audio_buffer: buf,
            universal_mode: false,
            parser_config: None,
            require_explicit_recipient: false,
            session_id: None,
        };
        let result = run_async(
            h.finalizer_with_threshold(0.5)
                .finalize_command_session(handle, ctx, &mut fin),
        );
        assert!(
            matches!(&result, RecognitionResult::Dispatched { .. }),
            "at-threshold intent should dispatch, got: {result:?}"
        );
    }

    #[test]
    fn zero_threshold_accepts_all_intents() {
        let catalog = load_test_catalog();
        let h = FinalizerHarness::new(
            catalog,
            vec![Ok(RecognitionOutcome::Intent {
                id: "request takeoff".to_string(),
                confidence: 0.001,
                raw_text: "request takeoff".to_string(),
            })],
        );
        let handle = SessionHandle::new(1);
        let ctx = h.make_context();
        let buf = RioAudioBuffer::new();

        let mut fin = FinalizationContext {
            audio_buffer: buf,
            universal_mode: false,
            parser_config: None,
            require_explicit_recipient: false,
            session_id: None,
        };
        let result = run_async(
            h.finalizer_with_threshold(0.0)
                .finalize_command_session(handle, ctx, &mut fin),
        );
        assert!(
            matches!(&result, RecognitionResult::Dispatched { .. }),
            "zero threshold should accept all intents, got: {result:?}"
        );
    }
}
