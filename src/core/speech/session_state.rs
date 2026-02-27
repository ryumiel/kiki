//! Session state machine types for the recognition orchestrator.
//!
//! Extracts [`RecognitionStage`] and [`ActiveSession`] from `orchestrator.rs`
//! into a focused module for session lifecycle logic.

use crate::core::intents::catalog::IntentCatalog;
use crate::core::speech::audio_buffer::AudioDualBuffer;
use crate::core::speech::command_parser::CommandParserConfig;
use crate::core::speech::{FallbackContext, RecipientClass, SessionHandle};

/// Tracks which stage of the two-stage recognition flow we are in.
#[derive(Debug)]
pub(super) enum RecognitionStage {
    /// Normal single-stage recognition (default).
    Command,
    /// A partial result matched a parameterized intent; waiting to stabilize
    /// before swapping grammar. Stores the matched intent_id and the timestamp
    /// (ms) when the match was first detected.
    AwaitingSwap {
        intent_id: String,
        detected_at_ms: u64,
    },
    /// Grammar has been swapped to the parameter grammar; collecting parameter
    /// audio. Stores the stage-1 intent_id that triggered the swap.
    Parameter { intent_id: String },
}

pub(super) struct ActiveSession {
    pub handle: SessionHandle,
    pub context: FallbackContext,
    pub audio_buffer: AudioDualBuffer,
    pub stage: RecognitionStage,
    /// Counter of 16 kHz chunks pushed since last partial poll.
    pub chunks_since_poll: u32,
    /// Set to true after a swap_grammar failure to prevent repeated swap attempts.
    pub swap_attempted: bool,
    /// When true, recognition was started with the universal grammar and the
    /// raw transcript will be parsed via CommandParser + RecipientResolver.
    pub universal_mode: bool,
    /// Optional parser config to use in universal mode.
    pub parser_config: Option<CommandParserConfig>,
    /// When true, universal finalization requires an explicit parsed recipient token.
    pub require_explicit_recipient: bool,
}

impl ActiveSession {
    /// Construct a new session in the [`RecognitionStage::Command`] stage.
    pub fn new(
        handle: SessionHandle,
        session_id: String,
        recipient_class: RecipientClass,
        universal_mode: bool,
        parser_config: Option<CommandParserConfig>,
        require_explicit_recipient: bool,
    ) -> Self {
        Self {
            handle,
            context: FallbackContext {
                session_id,
                recipient_class,
            },
            audio_buffer: AudioDualBuffer::new(),
            stage: RecognitionStage::Command,
            chunks_since_poll: 0,
            swap_attempted: false,
            universal_mode,
            parser_config,
            require_explicit_recipient,
        }
    }

    /// Returns true if this session is in universal-grammar mode.
    #[allow(dead_code)]
    pub fn is_universal(&self) -> bool {
        self.universal_mode
    }

    /// Returns a reference to the current recognition stage.
    #[allow(dead_code)]
    pub fn stage(&self) -> &RecognitionStage {
        &self.stage
    }

    /// Returns a mutable reference to the current recognition stage.
    #[allow(dead_code)]
    pub fn stage_mut(&mut self) -> &mut RecognitionStage {
        &mut self.stage
    }

    /// Given a partial transcript, determine what stage transition (if any) is needed.
    ///
    /// Pure logic — no I/O, no backend calls.  The orchestrator is responsible
    /// for calling `backend.partial_result()` first and passing the result here.
    pub(super) fn evaluate_partial(
        &self,
        partial_lower: &str,
        catalog: &IntentCatalog,
        now_ms: u64,
    ) -> StageAction {
        // Find a parameterized intent whose trigger phrase appears in the partial.
        let matched_intent = catalog
            .intents_for_class(self.context.recipient_class)
            .iter()
            .find(|entry| {
                entry.parameter_grammar.is_some()
                    && entry
                        .phrases
                        .iter()
                        .any(|p| partial_lower.contains(p.as_str()))
            })
            .map(|entry| entry.id.clone());

        let Some(intent_id) = matched_intent else {
            return StageAction::None;
        };

        match &self.stage {
            RecognitionStage::Command => StageAction::EnterAwaitingSwap { intent_id },
            RecognitionStage::AwaitingSwap {
                intent_id: existing_id,
                detected_at_ms,
            } => {
                if existing_id != &intent_id {
                    // Different intent — reset the stabilisation window.
                    StageAction::EnterAwaitingSwap { intent_id }
                } else if now_ms.saturating_sub(*detected_at_ms) >= 500 {
                    StageAction::SwapGrammar { intent_id }
                } else {
                    StageAction::None
                }
            }
            RecognitionStage::Parameter { .. } => StageAction::None,
        }
    }

    /// Apply the result of a grammar swap attempt, transitioning the stage accordingly.
    pub(super) fn apply_swap_result(&mut self, intent_id: String, result: Result<(), String>) {
        match result {
            Ok(()) => {
                self.stage = RecognitionStage::Parameter {
                    intent_id,
                };
            }
            Err(_) => {
                self.stage = RecognitionStage::Command;
                self.swap_attempted = true;
            }
        }
    }
}

/// Action returned by [`ActiveSession::evaluate_partial`] describing what the
/// orchestrator should do next.
pub(super) enum StageAction {
    /// No stage transition needed.
    None,
    /// Transition to `AwaitingSwap` with this intent_id (resets stabilisation timer).
    EnterAwaitingSwap { intent_id: String },
    /// The stabilisation window has elapsed; attempt grammar swap for this intent.
    SwapGrammar { intent_id: String },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::speech::SessionHandle;

    fn dummy_handle() -> SessionHandle {
        SessionHandle(0)
    }

    #[test]
    fn new_session_starts_in_command_stage() {
        let session = ActiveSession::new(
            dummy_handle(),
            "test-session".to_string(),
            RecipientClass::ATC,
            false,
            None,
            false,
        );
        assert!(matches!(session.stage(), RecognitionStage::Command));
        assert!(!session.is_universal());
    }

    #[test]
    fn universal_mode_flag_is_propagated() {
        let session = ActiveSession::new(
            dummy_handle(),
            "test-session".to_string(),
            RecipientClass::Tanker,
            true,
            None,
            false,
        );
        assert!(session.is_universal());
    }

    #[test]
    fn stage_mut_allows_transition() {
        let mut session = ActiveSession::new(
            dummy_handle(),
            "test-session".to_string(),
            RecipientClass::ATC,
            false,
            None,
            false,
        );
        *session.stage_mut() = RecognitionStage::AwaitingSwap {
            intent_id: "COMMS.ATC_INBOUND".to_string(),
            detected_at_ms: 1000,
        };
        assert!(matches!(session.stage(), RecognitionStage::AwaitingSwap { .. }));
    }
}
