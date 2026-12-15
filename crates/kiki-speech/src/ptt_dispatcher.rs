//! PTT dispatch pipeline: recognition result -> tool request -> execution.
//!
//! Encapsulates the business logic that takes a [`RecognitionResult`] from the
//! speech recognition pipeline and routes it through the executor as a
//! [`ToolRequest`]. This logic is independent of Tauri/UI concerns and belongs
//! in the core layer.

use std::sync::Arc;
use tokio::sync::RwLock;

use super::dispatch::{dispatch_tool_request, IntentExecutor};
use super::structured_payload::build_dispatch_payload;
use super::RecognitionResult;
use kiki_core::contracts::ToolOutcome;
use kiki_core::world_model_types::RadioContext;

pub use kiki_core::world_model_types::ValidationContextProvider;

/// Encapsulates the "recognition result -> tool request -> dispatch" pipeline.
///
/// Constructed by the PTT event loop, owned by the core layer. Holds
/// references to the executor (for executing tool requests) and the validation
/// context provider (for obtaining the current world state).
pub struct PttDispatcher {
    core_runtime: Arc<RwLock<dyn IntentExecutor>>,
    validation_source: Arc<RwLock<dyn ValidationContextProvider>>,
    context_id: String,
}

impl PttDispatcher {
    /// Create a new dispatcher with handles to the executor and validation source.
    ///
    /// `context_id` identifies the caller context for tool requests (e.g. `"cli"`).
    ///
    /// The `core_runtime` argument accepts any `Arc<RwLock<E>>` where `E` implements
    /// [`IntentExecutor`]. The coercion to `Arc<RwLock<dyn IntentExecutor>>` is
    /// performed once inside this constructor so call sites need no explicit casts.
    pub fn new<E: IntentExecutor + 'static, V: ValidationContextProvider + 'static>(
        core_runtime: Arc<RwLock<E>>,
        validation_source: Arc<RwLock<V>>,
        context_id: impl Into<String>,
    ) -> Self {
        let core_runtime: Arc<RwLock<dyn IntentExecutor>> = core_runtime;
        let validation_source: Arc<RwLock<dyn ValidationContextProvider>> = validation_source;
        Self {
            core_runtime,
            validation_source,
            context_id: context_id.into(),
        }
    }

    /// Given a recognition result and radio context, build and dispatch a
    /// [`ToolRequest`](kiki_core::contracts::ToolRequest).
    ///
    /// Returns the dispatch outcome indicating success, ambiguous recipient,
    /// no match, or error.
    ///
    /// # Lock ordering
    /// Acquires `validation_source` (read) then drops it before acquiring
    /// `core_runtime` (write). Never hold both locks simultaneously.
    pub async fn dispatch(
        &self,
        result: &RecognitionResult,
        radio_context: &RadioContext,
    ) -> DispatchOutcome {
        self.dispatch_with_flight_units(result, radio_context, &[])
            .await
    }

    pub async fn dispatch_with_flight_units(
        &self,
        result: &RecognitionResult,
        radio_context: &RadioContext,
        flight_units: &[(String, u64)],
    ) -> DispatchOutcome {
        match result {
            RecognitionResult::Dispatched {
                intent_id,
                session_id,
                ..
            }
            | RecognitionResult::DispatchedWithParameter {
                intent_id,
                session_id,
                ..
            }
            | RecognitionResult::DispatchedStructured {
                intent_id,
                session_id,
                ..
            } => {
                let trace_id = session_id.clone();
                let dispatch_payload_result = build_dispatch_payload(result, radio_context)
                    .expect("dispatch variant must produce a payload result");

                if dispatch_payload_result.skip_dispatch {
                    return match dispatch_payload_result.ambiguous_candidates {
                        Some(candidates) => DispatchOutcome::AmbiguousRecipient { candidates },
                        None => DispatchOutcome::Blocked {
                            intent_id: intent_id.clone(),
                            blocked_reason: "FREQ_NO_RECIPIENT".into(),
                        },
                    };
                }

                let dispatch_payload = dispatch_payload_result.payload;
                let mut audience = dispatch_payload_result.audience;
                if matches!(result, RecognitionResult::DispatchedStructured {
                    resolved_class: crate::RecipientClass::Flight, command, ..
                } if intent_id == "COMMS.FLIGHT_RADIO_CHECK" && command.recipient_suffix.is_some())
                {
                    let callsign = dispatch_payload
                        .as_ref()
                        .and_then(|p| p.get("recipient"))
                        .and_then(|v| v.as_str());
                    let mut units = flight_units
                        .iter()
                        .filter(|(name, _)| Some(name.as_str()) == callsign);
                    match (units.next(), units.next()) {
                        (Some((_, unit_id)), None) if *unit_id != 0 => {
                            audience = Some(kiki_core::routing::CommAudience::NumberedRadioCheck {
                                unit_id: *unit_id,
                            });
                        }
                        _ => {
                            return DispatchOutcome::Blocked {
                                intent_id: intent_id.clone(),
                                blocked_reason: "FREQ_NO_RECIPIENT".into(),
                            }
                        }
                    }
                }

                // LOCK ORDERING: never hold both validation_source and core_runtime locks simultaneously
                let validation_ctx = self
                    .validation_source
                    .read()
                    .await
                    .provide_validation_context();

                let mut runtime = self.core_runtime.write().await;
                let outcome = dispatch_tool_request(
                    &mut *runtime,
                    &validation_ctx,
                    intent_id.clone(),
                    dispatch_payload,
                    &self.context_id,
                    trace_id,
                    audience,
                );
                drop(runtime);

                let intent_id = outcome.intent_id;
                match outcome.outcome {
                    ToolOutcome::Queued => DispatchOutcome::Queued { intent_id },
                    ToolOutcome::Executed => DispatchOutcome::Executed { intent_id },
                    ToolOutcome::Blocked => {
                        let blocked_reason = outcome
                            .blocked_reason
                            .unwrap_or_else(|| "unknown".to_string());
                        log::warn!("PttDispatcher: blocked {} ({})", intent_id, blocked_reason);
                        DispatchOutcome::Blocked {
                            intent_id,
                            blocked_reason,
                        }
                    }
                }
            }
            RecognitionResult::Fallback => {
                log::info!("PttDispatcher: fallback triggered");
                DispatchOutcome::NoMatch
            }
            RecognitionResult::Error(msg) => {
                log::warn!("PttDispatcher: error: {msg}");
                DispatchOutcome::Error(msg.clone())
            }
        }
    }
}

/// Outcome of dispatching a recognition result through the tool request pipeline.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum DispatchOutcome {
    /// Core admitted the request to its queue. Completion is unknown.
    Queued { intent_id: String },
    /// Core reported synchronous completion.
    Executed { intent_id: String },
    /// Recognition matched an intent but execution was blocked (e.g. validation
    /// rejected the request). Carries the intent and the blocking reason.
    Blocked {
        intent_id: String,
        blocked_reason: String,
    },
    /// Recognition matched an intent but multiple recipients are on the
    /// frequency, making routing ambiguous.
    AmbiguousRecipient { candidates: Vec<String> },
    /// No intent matched the recognition result (fallback or empty transcript).
    NoMatch,
    /// An error occurred during dispatch.
    Error(String),
}

#[cfg(test)]
mod tests {
    use super::super::command_parser::StructuredCommand;
    use super::*;
    use crate::RecipientClass;
    use kiki_core::context::FlightPhase;
    use kiki_core::contracts::{ToolRequest, ToolResponse, CONTRACT_VERSION};
    use kiki_core::world_model_types::{ActiveTx, ToolValidationContext};
    use std::sync::Arc;
    use std::sync::Mutex;
    use tokio::sync::RwLock;

    struct MockValidationSource;

    impl ValidationContextProvider for MockValidationSource {
        fn provide_validation_context(&self) -> ToolValidationContext {
            ToolValidationContext {
                active_tx: ActiveTx::None,
                radio_freqs_khz: vec![],
                recipients_on_active_freq: vec![],
                all_recipients: vec![],
                weight_on_wheels: None,
                active_radio_is_intercom: false,
                current_phase: FlightPhase::Startup,
                phase_confidence: 0.0,
                phase_gate_has_finite_lua_ias: false,
            }
        }
    }

    fn empty_radio_context() -> RadioContext {
        RadioContext {
            radio_index: 0,
            radio_name: Some("UHF".to_string()),
            frequency_mhz: Some(251.0),
            player_callsign: None,
            recipient: None,
            recipient_category: None,
            recipients_on_frequency: vec![],
            is_intercom: false,
        }
    }

    fn run_async<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Runtime::new().unwrap().block_on(f)
    }

    // -------------------------------------------------------------------------
    // CapturingExecutor — mock that stores the ToolRequest for E2E inspection.
    // -------------------------------------------------------------------------

    struct CapturingExecutor {
        last_request: Arc<Mutex<Option<ToolRequest>>>,
    }

    impl CapturingExecutor {
        fn new(store: Arc<Mutex<Option<ToolRequest>>>) -> Self {
            Self {
                last_request: store,
            }
        }
    }

    impl super::super::dispatch::IntentExecutor for CapturingExecutor {
        fn execute(
            &mut self,
            _validation_ctx: &ToolValidationContext,
            request: ToolRequest,
            _audience: Option<kiki_core::routing::CommAudience>,
        ) -> ToolResponse {
            *self.last_request.lock().unwrap() = Some(request);
            ToolResponse {
                outcome: None,
                version: CONTRACT_VERSION.to_string(),
                executed: true,
                blocked_reason: None,
                suggestions: None,
                trace_id: None,
                timestamp: None,
            }
        }
    }

    fn capturing_dispatcher() -> (PttDispatcher, Arc<Mutex<Option<ToolRequest>>>) {
        let store: Arc<Mutex<Option<ToolRequest>>> = Arc::new(Mutex::new(None));
        let executor = CapturingExecutor::new(store.clone());
        let executor = Arc::new(RwLock::new(executor));
        let validation_source = Arc::new(RwLock::new(MockValidationSource));
        let dispatcher = PttDispatcher::new(executor, validation_source, "e2e-test");
        (dispatcher, store)
    }

    #[test]
    fn dispatch_fallback_returns_no_match() {
        run_async(async {
            let (dispatcher, _store) = capturing_dispatcher();
            let outcome = dispatcher
                .dispatch(&RecognitionResult::Fallback, &empty_radio_context())
                .await;
            assert_eq!(outcome, DispatchOutcome::NoMatch);
        });
    }

    #[test]
    fn dispatch_error_returns_error() {
        run_async(async {
            let (dispatcher, _store) = capturing_dispatcher();
            let outcome = dispatcher
                .dispatch(
                    &RecognitionResult::Error("mic failure".to_string()),
                    &empty_radio_context(),
                )
                .await;
            assert_eq!(outcome, DispatchOutcome::Error("mic failure".to_string()));
        });
    }

    #[test]
    fn dispatch_simple_intent() {
        run_async(async {
            let (dispatcher, _store) = capturing_dispatcher();
            let outcome = dispatcher
                .dispatch(
                    &RecognitionResult::Dispatched {
                        intent_id: "COMMS.TANKER_REQUEST_REFUEL".to_string(),
                        raw_transcript: "request refuel".to_string(),
                        session_id: None,
                    },
                    &empty_radio_context(),
                )
                .await;
            assert_eq!(
                outcome,
                DispatchOutcome::Executed {
                    intent_id: "COMMS.TANKER_REQUEST_REFUEL".to_string()
                }
            );
        });
    }

    #[test]
    fn dispatch_structured_ambiguous_recipient() {
        run_async(async {
            let (dispatcher, _store) = capturing_dispatcher();
            let radio_ctx = RadioContext {
                radio_index: 0,
                radio_name: Some("UHF".to_string()),
                frequency_mhz: Some(251.0),
                player_callsign: Some("Colt 1".to_string()),
                recipient: Some("Arco 1-1".to_string()),
                recipient_category: Some("Tanker".to_string()),
                recipients_on_frequency: vec![
                    ("Arco 1-1".to_string(), "Tanker".to_string()),
                    ("Arco 1-2".to_string(), "Tanker".to_string()),
                ],
                is_intercom: false,
            };

            let command = StructuredCommand {
                audience: None,
                recipient_token: Some("arco".to_string()),
                recipient_suffix: None,
                sender_token: Some("colt".to_string()),
                sender_suffix: Some("1".to_string()),
                cue: None,
                command_phrase: "request refuel".to_string(),
                appendices: vec![],
                raw_text: "arco colt one request refuel".to_string(),
            };

            let outcome = dispatcher
                .dispatch(
                    &RecognitionResult::DispatchedStructured {
                        intent_id: "COMMS.TANKER_REQUEST_REFUEL".to_string(),
                        resolved_class: RecipientClass::Tanker,
                        command,
                        session_id: None,
                    },
                    &radio_ctx,
                )
                .await;

            match outcome {
                DispatchOutcome::AmbiguousRecipient { candidates } => {
                    assert_eq!(candidates.len(), 2);
                    assert!(candidates.contains(&"Arco 1-1".to_string()));
                    assert!(candidates.contains(&"Arco 1-2".to_string()));
                }
                other => panic!("expected AmbiguousRecipient, got: {:?}", other),
            }
        });
    }

    #[test]
    fn e2e_dispatched_simple_produces_correct_tool_request() {
        run_async(async {
            let (dispatcher, store) = capturing_dispatcher();
            let radio_ctx = RadioContext {
                radio_index: 0,
                radio_name: Some("UHF".to_string()),
                frequency_mhz: Some(251.0),
                player_callsign: None,
                recipient: Some("Arco 1-1".to_string()),
                recipient_category: Some("Tanker".to_string()),
                recipients_on_frequency: vec![("Arco 1-1".to_string(), "Tanker".to_string())],
                is_intercom: false,
            };

            let outcome = dispatcher
                .dispatch(
                    &RecognitionResult::Dispatched {
                        intent_id: "COMMS.TANKER_REQUEST_REFUEL".to_string(),
                        raw_transcript: "request refuel".to_string(),
                        session_id: Some("test-session-id".to_string()),
                    },
                    &radio_ctx,
                )
                .await;

            assert_eq!(
                outcome,
                DispatchOutcome::Executed {
                    intent_id: "COMMS.TANKER_REQUEST_REFUEL".to_string()
                }
            );

            let captured = store
                .lock()
                .unwrap()
                .take()
                .expect("executor must be called");
            assert_eq!(captured.version, CONTRACT_VERSION);
            assert_eq!(captured.intent, "COMMS.TANKER_REQUEST_REFUEL");
            assert_eq!(captured.context_id, "e2e-test");
            assert_eq!(captured.trace_id.as_deref(), Some("test-session-id"));
            let payload = captured
                .payload
                .expect("recipient present => payload must exist");
            assert_eq!(
                payload.get("recipient").and_then(|v| v.as_str()),
                Some("Arco 1-1")
            );
        });
    }

    #[test]
    fn e2e_dispatched_with_parameter_includes_parameter() {
        run_async(async {
            let (dispatcher, store) = capturing_dispatcher();

            let outcome = dispatcher
                .dispatch(
                    &RecognitionResult::DispatchedWithParameter {
                        intent_id: "COMMS.SET_FREQUENCY".to_string(),
                        parameter: "251.0".to_string(),
                        session_id: None,
                    },
                    &empty_radio_context(),
                )
                .await;

            assert_eq!(
                outcome,
                DispatchOutcome::Executed {
                    intent_id: "COMMS.SET_FREQUENCY".to_string()
                }
            );

            let captured = store
                .lock()
                .unwrap()
                .take()
                .expect("executor must be called");
            let payload = captured
                .payload
                .expect("parameter present => payload must exist");
            assert_eq!(
                payload.get("parameter").and_then(|v| v.as_str()),
                Some("251.0")
            );
        });
    }

    #[test]
    fn e2e_dispatched_structured_includes_all_fields() {
        run_async(async {
            let (dispatcher, store) = capturing_dispatcher();
            let radio_ctx = RadioContext {
                radio_index: 0,
                radio_name: Some("UHF".to_string()),
                frequency_mhz: Some(251.0),
                player_callsign: Some("Colt 1".to_string()),
                recipient: Some("Arco 1-1".to_string()),
                recipient_category: Some("Tanker".to_string()),
                recipients_on_frequency: vec![("Arco 1-1".to_string(), "Tanker".to_string())],
                is_intercom: false,
            };

            let command = StructuredCommand {
                audience: None,
                recipient_token: Some("arco".to_string()),
                recipient_suffix: Some("11".to_string()),
                sender_token: Some("colt".to_string()),
                sender_suffix: Some("1".to_string()),
                cue: None,
                command_phrase: "approaching for refuel".to_string(),
                appendices: vec![],
                raw_text: "arco one one colt one approaching for refuel".to_string(),
            };

            let outcome = dispatcher
                .dispatch(
                    &RecognitionResult::DispatchedStructured {
                        intent_id: "COMMS.TANKER_INTENT_TO_REFUEL".to_string(),
                        resolved_class: RecipientClass::Tanker,
                        command,
                        session_id: None,
                    },
                    &radio_ctx,
                )
                .await;

            assert_eq!(
                outcome,
                DispatchOutcome::Executed {
                    intent_id: "COMMS.TANKER_INTENT_TO_REFUEL".to_string()
                }
            );

            let captured = store
                .lock()
                .unwrap()
                .take()
                .expect("executor must be called");
            let payload = captured
                .payload
                .expect("structured dispatch must have payload");
            assert_eq!(
                payload.get("recipient_class").and_then(|v| v.as_str()),
                Some("Tanker")
            );
            assert_eq!(
                payload.get("recipient_token").and_then(|v| v.as_str()),
                Some("arco")
            );
            assert_eq!(
                payload.get("sender_token").and_then(|v| v.as_str()),
                Some("colt")
            );
            assert_eq!(
                payload.get("command_phrase").and_then(|v| v.as_str()),
                Some("approaching for refuel")
            );
            assert_eq!(
                payload.get("recipient_suffix").and_then(|v| v.as_str()),
                Some("11")
            );
            assert!(
                payload.get("raw_text").is_some(),
                "raw_text must be present"
            );
        });
    }

    #[test]
    fn e2e_fallback_does_not_invoke_executor() {
        run_async(async {
            let (dispatcher, store) = capturing_dispatcher();

            let outcome = dispatcher
                .dispatch(&RecognitionResult::Fallback, &empty_radio_context())
                .await;

            assert_eq!(outcome, DispatchOutcome::NoMatch);
            assert!(
                store.lock().unwrap().is_none(),
                "executor must not be called for Fallback"
            );
        });
    }

    #[test]
    fn e2e_error_does_not_invoke_executor() {
        run_async(async {
            let (dispatcher, store) = capturing_dispatcher();

            let outcome = dispatcher
                .dispatch(
                    &RecognitionResult::Error("mic failure".to_string()),
                    &empty_radio_context(),
                )
                .await;

            assert_eq!(outcome, DispatchOutcome::Error("mic failure".to_string()));
            assert!(
                store.lock().unwrap().is_none(),
                "executor must not be called for Error"
            );
        });
    }
}
