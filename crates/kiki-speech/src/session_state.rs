//! Session state machine types for the recognition orchestrator.
//!
//! Extracts [`RecognitionStage`] and [`ActiveSession`] from `orchestrator.rs`
//! into a focused module for session lifecycle logic.

use std::time::Instant;

use crate::audio_buffer::AgentAudioBuffer;
use crate::command_parser::CommandParserConfig;
use crate::vad::{VadConfig, VadState};
use crate::SpeechError;
use crate::{AudioChunk, FallbackContext, RecipientClass, SessionHandle};
use kiki_core::intents::catalog::IntentCatalog;

/// How many 16 kHz audio chunks to accumulate before polling for a partial result.
pub(super) const PARTIAL_POLL_INTERVAL_CHUNKS: u32 = 4;

/// Result of ingesting audio into an active session.
pub(super) struct IngestResult {
    /// Voiced 16 kHz chunks that should be forwarded to the recognizer backend.
    pub chunks_to_push: Vec<AudioChunk>,
    /// Whether the partial-result poll interval has been reached.
    pub should_poll_partial: bool,
}

/// Returns elapsed milliseconds since `start` as a monotonic duration.
/// Used for internal timing of partial-result polling and grammar stabilisation.
pub(super) fn elapsed_ms(start: &Instant) -> u64 {
    start.elapsed().as_millis() as u64
}

/// Tracks which stage of the two-stage recognition flow we are in.
#[derive(Debug)]
pub(super) enum RecognitionStage {
    /// Normal single-stage recognition (default).
    Command,
    /// A partial result matched a parameterized intent; waiting to stabilize
    /// before swapping grammar. Stores the matched intent_id and elapsed
    /// milliseconds since session start (monotonic) when the match was first
    /// detected. All time comparisons are relative; this is NOT wall-clock time.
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
    pub audio_buffer: AgentAudioBuffer,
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
    /// Adaptive VAD state: EMA noise floor tracker + hangover timer.
    /// One instance per session; reset automatically via `ActiveSession::new()`.
    pub vad_state: VadState,
    /// Count of consecutive silent 16kHz chunks (RMS below adaptive threshold).
    /// Resets to 0 on each voiced chunk. Reserved for future silence-based
    /// session termination logic.
    pub consecutive_silent_chunks: u32,
    /// Total silent 16kHz chunks in this session (monotonically increasing,
    /// never reset). Used for the all-silence short-circuit and metrics.
    pub total_silent_chunks: u32,
    /// Total 16kHz chunks received in this session.
    pub total_chunks: u32,
    /// Number of chunks where `push_audio` returned an error.
    pub dropped_chunks: u32,
    /// Number of 24 kHz chunks lost at the drain thread `try_send` boundary.
    pub dropped_capture_chunks: u32,
    /// Number of 16 kHz chunks lost at the cpal drain thread 16 kHz `try_send` boundary.
    pub dropped_16k_capture_chunks: u32,
    /// Number of times `partial_result` was polled during this session.
    pub partial_poll_count: u32,
    /// Monotonic timestamp when this session was created.
    /// Used by metrics (R6) to compute session duration.
    pub started_at: Instant,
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
        vad_config: VadConfig,
    ) -> Self {
        Self {
            handle,
            context: FallbackContext {
                session_id,
                recipient_class,
            },
            audio_buffer: AgentAudioBuffer::new(),
            stage: RecognitionStage::Command,
            chunks_since_poll: 0,
            swap_attempted: false,
            universal_mode,
            parser_config,
            require_explicit_recipient,
            vad_state: VadState::from_config(vad_config),
            consecutive_silent_chunks: 0,
            total_silent_chunks: 0,
            total_chunks: 0,
            dropped_chunks: 0,
            dropped_capture_chunks: 0,
            dropped_16k_capture_chunks: 0,
            partial_poll_count: 0,
            started_at: Instant::now(),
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

    /// Store 24 kHz audio in the fallback ring buffer without resampling.
    /// Used in dual-path mode where 16 kHz audio arrives via `ingest_16k_audio`.
    pub fn store_24k_fallback(&mut self, samples: &[i16]) {
        self.audio_buffer.push_chunk_24k_only(samples);
    }

    /// Ingest a pre-resampled 16 kHz audio chunk directly: run VAD, collect
    /// voiced chunk. Used in dual-path mode (no polyphase FIR resampling).
    pub fn ingest_16k_audio(
        &mut self,
        samples_16k: Vec<i16>,
        session_start: Instant,
    ) -> IngestResult {
        if samples_16k.is_empty() {
            return IngestResult {
                chunks_to_push: Vec::new(),
                should_poll_partial: false,
            };
        }

        self.total_chunks += 1;
        let vad_decision = self.vad_state.process(&samples_16k);

        let mut chunks_to_push = Vec::new();
        if vad_decision.is_silence {
            self.consecutive_silent_chunks += 1;
            self.total_silent_chunks += 1;
        } else {
            self.consecutive_silent_chunks = 0;
            let chunk = AudioChunk {
                samples: samples_16k,
                timestamp_ms: elapsed_ms(&session_start),
            };
            chunks_to_push.push(chunk);
            self.chunks_since_poll += 1;
        }

        let should_poll = self.chunks_since_poll >= PARTIAL_POLL_INTERVAL_CHUNKS
            && matches!(
                self.stage,
                RecognitionStage::Command | RecognitionStage::AwaitingSwap { .. }
            );
        if should_poll {
            self.chunks_since_poll = 0;
        }

        IngestResult {
            chunks_to_push,
            should_poll_partial: should_poll,
        }
    }

    /// Increment the partial-poll counter and evaluate the partial transcript
    /// for a stage transition. Combines the poll-count bookkeeping with the
    /// pure `evaluate_partial` logic.
    pub(super) fn evaluate_and_advance(
        &mut self,
        partial_text: &str,
        catalog: &IntentCatalog,
        now_ms: u64,
    ) -> StageAction {
        self.partial_poll_count += 1;
        self.evaluate_partial(partial_text, catalog, now_ms)
    }

    /// Given a partial transcript, determine what stage transition (if any) is needed.
    ///
    /// Pure logic — no I/O, no backend calls.  The orchestrator is responsible
    /// for calling `backend.partial_result()` first and passing the result here.
    ///
    /// `now_ms` is elapsed milliseconds since session start (monotonic), NOT
    /// wall-clock epoch time. All internal time comparisons (e.g. 500 ms
    /// stabilisation window) are relative to this value.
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
    pub(super) fn apply_swap_result(&mut self, intent_id: String, result: Result<(), SpeechError>) {
        match result {
            Ok(()) => {
                self.stage = RecognitionStage::Parameter { intent_id };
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
    use crate::SessionHandle;
    use kiki_core::intents::catalog::IntentCatalog;
    use std::sync::Arc;

    fn dummy_handle() -> SessionHandle {
        SessionHandle(0)
    }

    fn make_session(class: RecipientClass) -> ActiveSession {
        ActiveSession::new(
            dummy_handle(),
            "test-session".to_string(),
            class,
            false,
            None,
            false,
            VadConfig::default(),
        )
    }

    /// Build a catalog with one plain intent and one parameterized intent for ATC.
    fn load_test_catalog_with_parameter() -> Arc<IntentCatalog> {
        let dir =
            std::env::temp_dir().join(format!("kiki-session-state-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp intent dir");
        std::fs::write(
            dir.join("atc.json"),
            r#"{
  "recipient_class": "ATC",
  "intents": [
    {
      "id": "COMMS.ATC_REQUEST_TAKEOFF",
      "description": "request takeoff",
      "phrases": ["request takeoff"],
      "vaicom_slug": "wMsgLeaderRequestTakeOff"
    },
    {
      "id": "COMMS.ATC_TUNE_RADIO",
      "description": "tune radio to frequency",
      "phrases": ["tune radio"],
      "parameter_grammar": ["one", "two", "three", "[unk]"],
      "vaicom_slug": null
    }
  ]
}"#,
        )
        .expect("write temp intent definition");
        let catalog = IntentCatalog::load(&dir).expect("load temp catalog");
        let _ = std::fs::remove_dir_all(&dir);
        Arc::new(catalog)
    }

    // ---- existing tests ----

    #[test]
    fn new_session_starts_in_command_stage() {
        let session = make_session(RecipientClass::ATC);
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
            VadConfig::default(),
        );
        assert!(session.is_universal());
    }

    #[test]
    fn stage_mut_allows_transition() {
        let mut session = make_session(RecipientClass::ATC);
        *session.stage_mut() = RecognitionStage::AwaitingSwap {
            intent_id: "COMMS.ATC_INBOUND".to_string(),
            detected_at_ms: 1000,
        };
        assert!(matches!(
            session.stage(),
            RecognitionStage::AwaitingSwap { .. }
        ));
    }

    // ---- evaluate_partial tests ----

    #[test]
    fn evaluate_partial_command_stage_no_match_returns_none() {
        let catalog = load_test_catalog_with_parameter();
        let session = make_session(RecipientClass::ATC);
        let action = session.evaluate_partial("hello world", &catalog, 1000);
        assert!(matches!(action, StageAction::None));
    }

    #[test]
    fn evaluate_partial_command_stage_match_returns_enter_awaiting_swap() {
        let catalog = load_test_catalog_with_parameter();
        let session = make_session(RecipientClass::ATC);
        let action = session.evaluate_partial("tune radio", &catalog, 1000);
        match action {
            StageAction::EnterAwaitingSwap { intent_id } => {
                assert_eq!(intent_id, "COMMS.ATC_TUNE_RADIO");
            }
            other => panic!(
                "expected EnterAwaitingSwap, got {:?}",
                std::mem::discriminant(&other)
            ),
        }
    }

    #[test]
    fn evaluate_partial_awaiting_swap_same_intent_before_500ms_returns_none() {
        let catalog = load_test_catalog_with_parameter();
        let mut session = make_session(RecipientClass::ATC);
        session.stage = RecognitionStage::AwaitingSwap {
            intent_id: "COMMS.ATC_TUNE_RADIO".to_string(),
            detected_at_ms: 1000,
        };
        // 200ms later -- still within stabilisation window
        let action = session.evaluate_partial("tune radio", &catalog, 1200);
        assert!(matches!(action, StageAction::None));
    }

    #[test]
    fn evaluate_partial_awaiting_swap_same_intent_after_500ms_returns_swap_grammar() {
        let catalog = load_test_catalog_with_parameter();
        let mut session = make_session(RecipientClass::ATC);
        session.stage = RecognitionStage::AwaitingSwap {
            intent_id: "COMMS.ATC_TUNE_RADIO".to_string(),
            detected_at_ms: 1000,
        };
        // 500ms later -- stabilisation window elapsed
        let action = session.evaluate_partial("tune radio", &catalog, 1500);
        match action {
            StageAction::SwapGrammar { intent_id } => {
                assert_eq!(intent_id, "COMMS.ATC_TUNE_RADIO");
            }
            other => panic!(
                "expected SwapGrammar, got {:?}",
                std::mem::discriminant(&other)
            ),
        }
    }

    #[test]
    fn evaluate_partial_awaiting_swap_different_intent_resets() {
        let catalog = load_test_catalog_with_parameter();
        let mut session = make_session(RecipientClass::ATC);
        // Initially awaiting swap for a different intent
        session.stage = RecognitionStage::AwaitingSwap {
            intent_id: "SOME.OTHER_INTENT".to_string(),
            detected_at_ms: 1000,
        };
        // New partial matches tune radio -- should reset to EnterAwaitingSwap
        let action = session.evaluate_partial("tune radio", &catalog, 1600);
        match action {
            StageAction::EnterAwaitingSwap { intent_id } => {
                assert_eq!(intent_id, "COMMS.ATC_TUNE_RADIO");
            }
            other => panic!(
                "expected EnterAwaitingSwap, got {:?}",
                std::mem::discriminant(&other)
            ),
        }
    }

    #[test]
    fn evaluate_partial_parameter_stage_returns_none() {
        let catalog = load_test_catalog_with_parameter();
        let mut session = make_session(RecipientClass::ATC);
        session.stage = RecognitionStage::Parameter {
            intent_id: "COMMS.ATC_TUNE_RADIO".to_string(),
        };
        let action = session.evaluate_partial("tune radio", &catalog, 2000);
        assert!(matches!(action, StageAction::None));
    }

    // ---- apply_swap_result tests ----

    #[test]
    fn apply_swap_result_ok_transitions_to_parameter() {
        let mut session = make_session(RecipientClass::ATC);
        session.stage = RecognitionStage::AwaitingSwap {
            intent_id: "COMMS.ATC_TUNE_RADIO".to_string(),
            detected_at_ms: 1000,
        };
        session.apply_swap_result("COMMS.ATC_TUNE_RADIO".to_string(), Ok(()));
        assert!(matches!(
            session.stage,
            RecognitionStage::Parameter { ref intent_id } if intent_id == "COMMS.ATC_TUNE_RADIO"
        ));
        assert!(!session.swap_attempted);
    }

    #[test]
    fn apply_swap_result_err_reverts_to_command() {
        let mut session = make_session(RecipientClass::ATC);
        session.stage = RecognitionStage::AwaitingSwap {
            intent_id: "COMMS.ATC_TUNE_RADIO".to_string(),
            detected_at_ms: 1000,
        };
        session.apply_swap_result(
            "COMMS.ATC_TUNE_RADIO".to_string(),
            Err(SpeechError::InvalidGrammar("swap failed".to_string())),
        );
        assert!(matches!(session.stage, RecognitionStage::Command));
        assert!(session.swap_attempted);
    }

    // ---- silent_chunks counter tests (R1) ----

    #[test]
    fn new_session_has_zero_silent_chunk_counters() {
        let session = make_session(RecipientClass::ATC);
        assert_eq!(session.consecutive_silent_chunks, 0);
        assert_eq!(session.total_silent_chunks, 0);
        assert_eq!(session.total_chunks, 0);
    }

    #[test]
    fn total_silent_chunks_accumulates_across_voiced_chunks() {
        // Simulate: 3 silent, 1 voiced, 2 silent — total_silent_chunks should be 5
        let mut session = make_session(RecipientClass::ATC);
        for _ in 0..3 {
            session.total_chunks += 1;
            session.consecutive_silent_chunks += 1;
            session.total_silent_chunks += 1;
        }
        // voiced chunk — resets consecutive but NOT total
        session.total_chunks += 1;
        session.consecutive_silent_chunks = 0;
        for _ in 0..2 {
            session.total_chunks += 1;
            session.consecutive_silent_chunks += 1;
            session.total_silent_chunks += 1;
        }
        assert_eq!(
            session.consecutive_silent_chunks, 2,
            "consecutive resets after voice"
        );
        assert_eq!(session.total_silent_chunks, 5, "total never resets");
        assert_eq!(session.total_chunks, 6);
    }

    #[test]
    fn all_silence_check_uses_total_silent_chunks() {
        let mut session = make_session(RecipientClass::ATC);
        session.total_chunks = 4;
        session.total_silent_chunks = 4;
        session.consecutive_silent_chunks = 4;
        assert_eq!(session.total_silent_chunks, session.total_chunks);
    }

    #[test]
    fn all_silence_check_false_after_interleaved_voice() {
        let mut session = make_session(RecipientClass::ATC);
        session.total_chunks = 5;
        session.total_silent_chunks = 4;
        session.consecutive_silent_chunks = 1;
        assert_ne!(session.total_silent_chunks, session.total_chunks);
    }

    // ---- ingest_16k_audio tests ----

    #[test]
    fn ingest_16k_empty_returns_empty_result() {
        let mut session = make_session(RecipientClass::ATC);
        let result = session.ingest_16k_audio(vec![], Instant::now());
        assert!(result.chunks_to_push.is_empty());
        assert!(!result.should_poll_partial);
    }

    #[test]
    fn ingest_16k_voiced_chunk_increments_counters() {
        let mut session = make_session(RecipientClass::ATC);
        let result = session.ingest_16k_audio(vec![2000i16; 640], Instant::now());
        assert_eq!(session.total_chunks, 1);
        assert_eq!(session.consecutive_silent_chunks, 0);
        assert_eq!(result.chunks_to_push.len(), 1);
    }

    #[test]
    fn ingest_16k_silent_chunk_increments_silent_counters() {
        let mut session = make_session(RecipientClass::ATC);
        let result = session.ingest_16k_audio(vec![0i16; 640], Instant::now());
        assert_eq!(session.total_chunks, 1);
        assert_eq!(session.consecutive_silent_chunks, 1);
        assert_eq!(session.total_silent_chunks, 1);
        assert!(result.chunks_to_push.is_empty());
    }

    #[test]
    fn ingest_16k_should_poll_after_interval() {
        let mut session = make_session(RecipientClass::ATC);
        let start = Instant::now();
        for _ in 0..PARTIAL_POLL_INTERVAL_CHUNKS {
            session.ingest_16k_audio(vec![2000i16; 640], start);
        }
        // After exactly PARTIAL_POLL_INTERVAL_CHUNKS voiced chunks, poll should have triggered
        assert_eq!(
            session.chunks_since_poll, 0,
            "chunks_since_poll should reset after poll"
        );
    }

    #[test]
    fn ingest_16k_no_poll_in_parameter_stage() {
        let mut session = make_session(RecipientClass::ATC);
        session.stage = RecognitionStage::Parameter {
            intent_id: "test".to_string(),
        };
        let start = Instant::now();
        let mut polled = false;
        for _ in 0..PARTIAL_POLL_INTERVAL_CHUNKS + 2 {
            let result = session.ingest_16k_audio(vec![2000i16; 640], start);
            if result.should_poll_partial {
                polled = true;
            }
        }
        assert!(
            !polled,
            "should_poll_partial must be false in Parameter stage"
        );
    }
}
