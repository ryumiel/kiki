use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use serde_json::json;
use tokio::sync::Mutex;

use crate::contracts::{ToolRequest, CONTRACT_VERSION};
use crate::core::world_model::{RadioContext, ToolValidationContext};
use crate::runtime::CoreRuntime;
use crate::core::speech::grammar::GrammarManager;
use crate::core::speech::orchestrator::{RecognitionOrchestrator, RecognitionResult};
use crate::core::speech::radio_session::{
    build_radio_session_start_config, RadioSessionStartConfig,
};
use crate::core::speech::RecipientClass;

/// Core-level speech recognition pipeline that encapsulates the full flow
/// from PTT press to intent dispatch. Replaces the UI-layer VoskPipeline.
pub struct IntentRecognitionPipeline {
    orchestrator: Arc<Mutex<RecognitionOrchestrator>>,
    grammar_manager: Arc<GrammarManager>,
    session_active: Arc<AtomicBool>,
}

/// Outcome of starting a recognition session on PTT press.
#[derive(Debug)]
pub enum PttPressOutcome {
    /// Vosk session started for this recipient class.
    SessionStarted { recipient_class: RecipientClass },
    /// Category couldn't be mapped to a RecipientClass.
    UnmappedCategory { category: Option<String> },
    /// Session start failed.
    Error(String),
}

/// Outcome of ending a recognition session on PTT release.
#[derive(Debug)]
pub enum PttReleaseOutcome {
    /// Intent dispatched through tool bridge.
    Dispatched {
        intent_id: String,
        executed: bool,
        blocked_reason: Option<String>,
    },
    /// Audio sent to fallback (Agent Service).
    Fallback,
    /// No active session was running.
    NoSession,
    /// Recognition error.
    Error(String),
}

impl IntentRecognitionPipeline {
    pub fn new(
        orchestrator: RecognitionOrchestrator,
        grammar_manager: Arc<GrammarManager>,
    ) -> Self {
        Self {
            orchestrator: Arc::new(Mutex::new(orchestrator)),
            grammar_manager,
            session_active: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Whether a recognition session is currently active.
    pub fn is_session_active(&self) -> bool {
        self.session_active.load(Ordering::SeqCst)
    }

    /// Feed a 24 kHz audio chunk into the active session (if any).
    pub async fn on_audio_chunk_24k(&self, samples: &[i16]) {
        if self.session_active.load(Ordering::SeqCst) {
            self.orchestrator
                .lock()
                .await
                .on_audio_chunk_24k_async(samples)
                .await;
        }
    }

    /// Handle PTT press: start a recognition session for the given radio context.
    pub async fn on_press(&self, context: &RadioContext) -> PttPressOutcome {
        if let Some(radio_start) = build_radio_session_start_config(
            context,
            self.grammar_manager.as_ref(),
            &self.orchestrator.lock().await.recipient_tokens(),
        ) {
            let RadioSessionStartConfig {
                fallback_class,
                grammar_json,
                parser_config,
                require_explicit_recipient,
                ..
            } = radio_start;

            let start_result = self
                .orchestrator
                .lock()
                .await
                .on_ptt_start_structured_async(
                    fallback_class,
                    grammar_json,
                    parser_config,
                    require_explicit_recipient,
                )
                .await;

            match start_result {
                Ok(()) => {
                    self.session_active.store(true, Ordering::SeqCst);
                    PttPressOutcome::SessionStarted {
                        recipient_class: fallback_class,
                    }
                }
                Err(msg) => {
                    self.session_active.store(false, Ordering::SeqCst);
                    PttPressOutcome::Error(msg)
                }
            }
        } else {
            let recipient_class = match context.recipient_class() {
                Some(cls) => cls,
                None => {
                    return PttPressOutcome::UnmappedCategory {
                        category: context.recipient_category.clone(),
                    };
                }
            };

            let grammar_json = self
                .grammar_manager
                .get_grammar_json(recipient_class)
                .to_string();

            match self
                .orchestrator
                .lock()
                .await
                .on_ptt_start_async(recipient_class, grammar_json)
                .await
            {
                Ok(()) => {
                    self.session_active.store(true, Ordering::SeqCst);
                    PttPressOutcome::SessionStarted { recipient_class }
                }
                Err(msg) => {
                    self.session_active.store(false, Ordering::SeqCst);
                    PttPressOutcome::Error(msg)
                }
            }
        }
    }

    /// Handle PTT release: finalize recognition and dispatch intent via tool bridge.
    pub async fn on_release(
        &self,
        context: &RadioContext,
        runtime: &mut CoreRuntime,
        validation_ctx: &ToolValidationContext,
    ) -> PttReleaseOutcome {
        if !self.session_active.swap(false, Ordering::SeqCst) {
            return PttReleaseOutcome::NoSession;
        }

        let recognition_result = self
            .orchestrator
            .lock()
            .await
            .on_ptt_release_async()
            .await;

        match recognition_result {
            RecognitionResult::Dispatched { intent_id, .. } => {
                let request = ToolRequest {
                    version: CONTRACT_VERSION.to_string(),
                    intent: intent_id.clone(),
                    payload: context
                        .recipient
                        .as_ref()
                        .map(|recipient| json!({ "recipient": recipient })),
                    context_id: "cli".to_string(),
                    trace_id: None,
                    timestamp: None,
                };
                let response = runtime.process_tool_request(validation_ctx, request);
                PttReleaseOutcome::Dispatched {
                    intent_id,
                    executed: response.executed,
                    blocked_reason: response.blocked_reason,
                }
            }
            RecognitionResult::DispatchedWithParameter {
                intent_id,
                parameter,
            } => {
                let mut payload = serde_json::Map::new();
                if let Some(recipient) = context.recipient.as_ref() {
                    payload.insert("recipient".to_string(), json!(recipient));
                }
                payload.insert("parameter".to_string(), json!(parameter));

                let request = ToolRequest {
                    version: CONTRACT_VERSION.to_string(),
                    intent: intent_id.clone(),
                    payload: Some(serde_json::Value::Object(payload)),
                    context_id: "cli".to_string(),
                    trace_id: None,
                    timestamp: None,
                };
                let response = runtime.process_tool_request(validation_ctx, request);
                PttReleaseOutcome::Dispatched {
                    intent_id,
                    executed: response.executed,
                    blocked_reason: response.blocked_reason,
                }
            }
            RecognitionResult::DispatchedStructured {
                intent_id,
                resolved_class,
                command,
            } => {
                let mut payload = serde_json::Map::new();
                payload.insert("recipient".to_string(), json!(resolved_class.to_string()));
                if let Some(token) = &command.recipient_token {
                    payload.insert("recipient_token".to_string(), json!(token));
                }
                if let Some(sender) = &command.sender_token {
                    payload.insert("sender".to_string(), json!(sender));
                }
                if let Some(cue) = &command.cue {
                    payload.insert("cue".to_string(), json!(cue));
                }
                payload.insert("command_phrase".to_string(), json!(command.command_phrase));
                if !command.appendices.is_empty() {
                    let appendices: Vec<_> = command.appendices.iter().map(|a| {
                        json!({ "introducer": a.introducer, "value": a.value })
                    }).collect();
                    payload.insert("appendices".to_string(), json!(appendices));
                }
                payload.insert("raw_text".to_string(), json!(command.raw_text));

                let request = ToolRequest {
                    version: CONTRACT_VERSION.to_string(),
                    intent: intent_id.clone(),
                    payload: Some(serde_json::Value::Object(payload)),
                    context_id: "cli".to_string(),
                    trace_id: None,
                    timestamp: None,
                };
                let response = runtime.process_tool_request(validation_ctx, request);
                PttReleaseOutcome::Dispatched {
                    intent_id,
                    executed: response.executed,
                    blocked_reason: response.blocked_reason,
                }
            }
            RecognitionResult::Fallback => PttReleaseOutcome::Fallback,
            RecognitionResult::Error(msg) => PttReleaseOutcome::Error(msg),
        }
    }

    /// Access the session_active flag (for test mode audio gating).
    pub fn session_active(&self) -> &Arc<AtomicBool> {
        &self.session_active
    }

    /// Access the underlying orchestrator (e.g., for audio chunk observer setup
    /// or test mode direct control).
    pub fn orchestrator(&self) -> &Arc<Mutex<RecognitionOrchestrator>> {
        &self.orchestrator
    }

    /// Access the grammar manager (for test mode grammar lookup).
    pub fn grammar_manager(&self) -> &Arc<GrammarManager> {
        &self.grammar_manager
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ptt_press_outcome_session_started_debug() {
        let outcome = PttPressOutcome::SessionStarted {
            recipient_class: RecipientClass::ATC,
        };
        let s = format!("{:?}", outcome);
        assert!(s.contains("SessionStarted"));
        assert!(s.contains("ATC"));
    }

    #[test]
    fn test_ptt_press_outcome_unmapped_category_debug() {
        let outcome = PttPressOutcome::UnmappedCategory {
            category: Some("Jester".to_string()),
        };
        let s = format!("{:?}", outcome);
        assert!(s.contains("UnmappedCategory"));
        assert!(s.contains("Jester"));
    }

    #[test]
    fn test_ptt_press_outcome_unmapped_none_category() {
        let outcome = PttPressOutcome::UnmappedCategory { category: None };
        let s = format!("{:?}", outcome);
        assert!(s.contains("UnmappedCategory"));
        assert!(s.contains("None"));
    }

    #[test]
    fn test_ptt_press_outcome_error_debug() {
        let outcome = PttPressOutcome::Error("backend failed".to_string());
        let s = format!("{:?}", outcome);
        assert!(s.contains("Error"));
        assert!(s.contains("backend failed"));
    }

    #[test]
    fn test_ptt_release_outcome_dispatched_debug() {
        let outcome = PttReleaseOutcome::Dispatched {
            intent_id: "COMMS.ATC_REQUEST_TAKEOFF".to_string(),
            executed: true,
            blocked_reason: None,
        };
        let s = format!("{:?}", outcome);
        assert!(s.contains("Dispatched"));
        assert!(s.contains("COMMS.ATC_REQUEST_TAKEOFF"));
    }

    #[test]
    fn test_ptt_release_outcome_fallback_debug() {
        let outcome = PttReleaseOutcome::Fallback;
        let s = format!("{:?}", outcome);
        assert!(s.contains("Fallback"));
    }

    #[test]
    fn test_ptt_release_outcome_no_session_debug() {
        let outcome = PttReleaseOutcome::NoSession;
        let s = format!("{:?}", outcome);
        assert!(s.contains("NoSession"));
    }

    #[test]
    fn test_ptt_release_outcome_error_debug() {
        let outcome = PttReleaseOutcome::Error("recognition failed".to_string());
        let s = format!("{:?}", outcome);
        assert!(s.contains("Error"));
        assert!(s.contains("recognition failed"));
    }

    #[test]
    fn test_ptt_release_outcome_dispatched_blocked() {
        let outcome = PttReleaseOutcome::Dispatched {
            intent_id: "COMMS.ATC_REQUEST_TAKEOFF".to_string(),
            executed: false,
            blocked_reason: Some("weight_on_wheels".to_string()),
        };
        let s = format!("{:?}", outcome);
        assert!(s.contains("executed: false"));
        assert!(s.contains("weight_on_wheels"));
    }
}
