//! Session finalization logic extracted from the recognition orchestrator.
//!
//! [`SessionFinalizer`] is a short-lived borrowed-context struct constructed
//! at the start of `on_ptt_release_async()` and dropped at the end.  This
//! design avoids splitting ownership of `backend` (which is
//! `Box<dyn RecognizerBackend>` and cannot be shared without `Arc`) while
//! keeping finalization logic out of the orchestrator.

use log::error;

use crate::core::intents::catalog::IntentCatalog;
use crate::core::speech::audio_buffer::AudioDualBuffer;
use crate::core::speech::command_parser::CommandParserConfig;
use crate::core::speech::grammar::GrammarManager;
use crate::core::speech::universal_resolver::{UniversalResolveResult, UniversalResolver};
use crate::core::speech::{
    FallbackContext, RecipientClass, RecognitionOutcome, RecognizerBackend, SessionHandle,
};

use super::fallback_router::FallbackRouter;
use super::orchestrator::RecognitionResult;

/// Short-lived borrowed context for finalizing a recognition session.
///
/// Constructed once per `on_ptt_release_async()` call; all fields are
/// shared references into the orchestrator's owned state.
pub(super) struct SessionFinalizer<'a> {
    pub backend: &'a dyn RecognizerBackend,
    pub catalog: &'a IntentCatalog,
    pub grammar_manager: &'a GrammarManager,
    pub universal_resolver: &'a UniversalResolver,
    pub fallback_router: &'a FallbackRouter,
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
        context: FallbackContext,
        audio_buffer: &mut AudioDualBuffer,
        universal_mode: bool,
        parser_config: Option<CommandParserConfig>,
        require_explicit_recipient: bool,
    ) -> RecognitionResult {
        let outcome = match self.backend.end_session(handle).await {
            Ok(outcome) => outcome,
            Err(err) => {
                error!("[speech::orchestrator] end_session failed: {err}");
                self.fallback_router
                    .send_if_enabled(audio_buffer.drain_24k_buffer(), context);
                return RecognitionResult::Error(err);
            }
        };

        match outcome {
            RecognitionOutcome::Intent { id, raw_text, .. } => {
                if universal_mode {
                    self.finalize_universal(
                        raw_text.trim(),
                        context.recipient_class,
                        audio_buffer,
                        context,
                        parser_config,
                        require_explicit_recipient,
                    )
                } else if let Some(intent_id) =
                    self.resolve_per_class(raw_text.trim(), &id, context.recipient_class)
                {
                    RecognitionResult::Dispatched {
                        intent_id,
                        raw_transcript: raw_text.to_string(),
                    }
                } else {
                    self.fallback_router
                        .send_if_enabled(audio_buffer.drain_24k_buffer(), context);
                    RecognitionResult::Fallback
                }
            }
            RecognitionOutcome::Unknown { .. }
            | RecognitionOutcome::Timeout
            | RecognitionOutcome::Overloaded => {
                self.fallback_router
                    .send_if_enabled(audio_buffer.drain_24k_buffer(), context);
                RecognitionResult::Fallback
            }
            RecognitionOutcome::Error(msg) => {
                error!("[speech::orchestrator] recognizer error: {msg}");
                self.fallback_router
                    .send_if_enabled(audio_buffer.drain_24k_buffer(), context);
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
        audio_buffer: &mut AudioDualBuffer,
        intent_id: String,
    ) -> RecognitionResult {
        let outcome = match self.backend.end_session(handle).await {
            Ok(outcome) => outcome,
            Err(err) => {
                error!("[speech::orchestrator] end_session (parameter stage) failed: {err}");
                self.fallback_router
                    .send_if_enabled(audio_buffer.drain_24k_buffer(), context);
                return RecognitionResult::Error(err);
            }
        };

        match outcome {
            RecognitionOutcome::Intent { raw_text, .. } => {
                let parameter = raw_text.trim().to_string();
                if parameter.is_empty() || parameter == "[unk]" {
                    RecognitionResult::Dispatched {
                        intent_id,
                        raw_transcript: String::new(),
                    }
                } else {
                    RecognitionResult::DispatchedWithParameter { intent_id, parameter }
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
        audio_buffer: &mut AudioDualBuffer,
        context: FallbackContext,
        parser_config: Option<CommandParserConfig>,
        require_explicit_recipient: bool,
    ) -> RecognitionResult {
        match self.universal_resolver.resolve(
            raw_text,
            fallback_class,
            parser_config,
            self.grammar_manager,
            require_explicit_recipient,
        ) {
            UniversalResolveResult::Resolved {
                intent_id,
                resolved_class,
                command,
            } => RecognitionResult::DispatchedStructured {
                intent_id,
                resolved_class,
                command: *command,
            },
            UniversalResolveResult::NoExplicitRecipient | UniversalResolveResult::NoMatch => {
                self.fallback_router
                    .send_if_enabled(audio_buffer.drain_24k_buffer(), context);
                RecognitionResult::Fallback
            }
        }
    }

    /// Resolve a per-class intent by trying the raw transcript text first,
    /// then falling back to the Vosk grammar id.
    fn resolve_per_class(
        &self,
        raw_text: &str,
        id: &str,
        class: RecipientClass,
    ) -> Option<String> {
        self.catalog
            .resolve_phrase(class, raw_text)
            .or_else(|| self.catalog.resolve_phrase(class, id))
            .map(|intent_id| intent_id.to_string())
    }
}
