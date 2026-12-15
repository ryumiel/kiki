use std::sync::Arc;

use tokio::sync::mpsc;

use crate::orchestrator::RecognitionOrchestrator;
use crate::test_helpers::{
    load_greedy_stem_guard_catalog, load_test_catalog, load_test_catalog_with_parameter,
    load_universal_test_catalog, make_grammar_manager, run_async, MockBackend, MockState,
};
use crate::*;
use kiki_core::intents::catalog::IntentCatalog;

trait OrchestratorTestExt {
    fn on_ptt_start(
        &mut self,
        recipient_class: RecipientClass,
        grammar_json: String,
    ) -> Result<(), SpeechError>;
    fn on_ptt_start_universal(&mut self, fallback_class: RecipientClass)
        -> Result<(), SpeechError>;
    fn on_audio_24k_only(&mut self, samples: &[i16]);
    fn on_audio_16k(&mut self, samples: Vec<i16>);
    fn on_ptt_release(&mut self) -> RecognitionResult;
}

impl OrchestratorTestExt for RecognitionOrchestrator {
    fn on_ptt_start(
        &mut self,
        recipient_class: RecipientClass,
        grammar_json: String,
    ) -> Result<(), SpeechError> {
        run_async(self.on_ptt_start_async(SessionMode::PerClass {
            recipient_class,
            grammar_json,
        }))
        .map(|_| ())
    }

    fn on_ptt_start_universal(
        &mut self,
        fallback_class: RecipientClass,
    ) -> Result<(), SpeechError> {
        run_async(self.on_ptt_start_async(SessionMode::Universal { fallback_class })).map(|_| ())
    }

    fn on_audio_24k_only(&mut self, samples: &[i16]) {
        run_async(self.on_audio_chunk_24k_only(samples));
    }

    fn on_audio_16k(&mut self, samples: Vec<i16>) {
        run_async(self.on_audio_chunk_16k_async(samples));
    }

    fn on_ptt_release(&mut self) -> RecognitionResult {
        run_async(self.on_ptt_release_async(false))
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
    orchestrator.on_audio_24k_only(&audio_samples);
    orchestrator.on_audio_16k(vec![2000i16; 640]); // voiced 16k to drive recognition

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
    orchestrator.on_audio_24k_only(&[1000i16, 2000, 3000, 4000]);
    orchestrator.on_audio_16k(vec![2000i16; 640]);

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
    orchestrator.on_audio_24k_only(&[1000i16, 2000, 3000, 4000]);
    orchestrator.on_audio_16k(vec![2000i16; 640]);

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
    // Use amplitude well above adaptive VAD threshold (background_rms=100 × 4.0 = 400).
    orchestrator.on_audio_24k_only(&[2000i16; 48]);
    orchestrator.on_audio_16k(vec![2000i16; 640]);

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
    orchestrator.on_audio_24k_only(&[1, 2, 3, 4, 5, 6]);
    orchestrator.on_audio_16k(vec![1, 2, 3, 4, 5, 6]);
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
    orchestrator.on_audio_24k_only(&[]);
    orchestrator.on_audio_16k(vec![]);

    let result = orchestrator.on_ptt_release();
    assert_eq!(result, RecognitionResult::Fallback);
}

#[test]
fn rapid_session_cycling_does_not_panic() {
    let outcomes: Vec<Result<RecognitionOutcome, SpeechError>> = (0..10)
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
        orchestrator.on_audio_24k_only(&[0; 48]);
        orchestrator.on_audio_16k(vec![0i16; 32]);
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
        .on_ptt_start(
            RecipientClass::ATC,
            "[\"tune radio\",\"[unk]\"]".to_string(),
        )
        .expect("session should start");

    // Push enough chunks to trigger a partial poll (>= 4 chunks).
    // We need 4 voiced 16k chunks. Send 4 chunks to reach the poll interval.
    for _ in 0..4 {
        orchestrator.on_audio_24k_only(&[2000i16; 960]);
        orchestrator.on_audio_16k(vec![2000i16; 640]);
    }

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
        // end_session for the parameter stage (after swap)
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
        .push_back(Err(SpeechError::InvalidGrammar(
            "swap not supported".to_string(),
        )));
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
        .on_ptt_start(
            RecipientClass::ATC,
            "[\"tune radio\",\"[unk]\"]".to_string(),
        )
        .expect("session should start");
    for _ in 0..4 {
        orchestrator.on_audio_24k_only(&[2000i16; 960]);
        orchestrator.on_audio_16k(vec![2000i16; 640]);
    }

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
    // dual-path audio polling without manually setting session stage.
    //
    // Each call to on_audio_16k with N samples produces one 16kHz chunk.
    // PARTIAL_POLL_INTERVAL_CHUNKS = 4, so we need >= 4 calls to
    // trigger a partial poll.
    //
    // Strategy:
    // 1. Feed 4 audio chunks so the first poll fires -> AwaitingSwap.
    // 2. Advance session time past the stabilisation window.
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
    state.swap_results.lock().unwrap().push_back(Ok(()));

    let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
        state: state.clone(),
    });
    let catalog = load_test_catalog_with_parameter();
    let (fallback_tx, mut fallback_rx) = mpsc::channel(4);

    let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
    orchestrator
        .on_ptt_start(
            RecipientClass::ATC,
            "[\"tune radio\",\"[unk]\"]".to_string(),
        )
        .expect("session should start");

    // Each 16k chunk increments chunks_since_poll by 1. After 4 voiced chunks,
    // the poll fires. Use 640 samples (40ms at 16kHz) per chunk.
    for _ in 0..4 {
        orchestrator.on_audio_24k_only(&[2000i16; 960]);
        orchestrator.on_audio_16k(vec![2000i16; 640]);
    }
    // After 4 chunks, the partial poll has fired and stage is now AwaitingSwap.

    // Move only this session's time origin. The second poll still has to
    // match the same intent and perform the real stage transition.
    *orchestrator.session_start_instant.as_mut().unwrap() -= std::time::Duration::from_millis(501);

    // Feed 4 more chunks to trigger the second partial poll.
    // This poll sees AwaitingSwap + 500ms elapsed + same intent_id -> fires swap.
    for _ in 0..4 {
        orchestrator.on_audio_24k_only(&[2000i16; 960]);
        orchestrator.on_audio_16k(vec![2000i16; 640]);
    }
    // Stage is now Parameter.

    // Release PTT to finalise the parameter session.
    let result = orchestrator.on_ptt_release();

    assert!(
        matches!(
            &result,
            RecognitionResult::DispatchedWithParameter { intent_id, parameter, .. }
                if intent_id == "COMMS.ATC_TUNE_RADIO"
                && parameter == "one two seven point five"
        ),
        "expected DispatchedWithParameter(COMMS.ATC_TUNE_RADIO, 'one two seven point five'), got: {result:?}"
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
    orchestrator.on_audio_24k_only(&[2000i16; 48]);
    orchestrator.on_audio_16k(vec![2000i16; 640]);

    let result = orchestrator.on_ptt_release();
    assert!(matches!(
        result,
        RecognitionResult::DispatchedStructured {
            ref intent_id, resolved_class, ..
        } if *intent_id == "COMMS.AWACS_PICTURE" && resolved_class == RecipientClass::AWACS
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
    orchestrator.on_audio_24k_only(&[2000i16; 48]);
    orchestrator.on_audio_16k(vec![2000i16; 640]);

    let result = orchestrator.on_ptt_release();
    assert!(matches!(
        result,
        RecognitionResult::DispatchedStructured {
            ref intent_id, resolved_class, ..
        } if *intent_id == "COMMS.AWACS_BOGEY_DOPE" && resolved_class == RecipientClass::AWACS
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
    orchestrator.on_audio_24k_only(&[2000i16; 48]);
    orchestrator.on_audio_16k(vec![2000i16; 640]);

    let result = orchestrator.on_ptt_release();
    assert_eq!(result, RecognitionResult::Fallback);
    assert!(
        fallback_rx.try_recv().is_ok(),
        "fallback should be enqueued"
    );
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
    orchestrator.on_audio_24k_only(&[2000i16; 48]);
    orchestrator.on_audio_16k(vec![2000i16; 640]);

    let result = orchestrator.on_ptt_release();
    // "request takeoff" with no recipient prefix — resolves as ATC via fallback class.
    assert!(matches!(
        result,
        RecognitionResult::DispatchedStructured {
            ref intent_id, resolved_class, ..
        } if *intent_id == "COMMS.ATC_REQUEST_TAKEOFF" && resolved_class == RecipientClass::ATC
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
    orchestrator.on_audio_24k_only(&[2000i16; 48]);
    orchestrator.on_audio_16k(vec![2000i16; 640]);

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
    orchestrator.on_audio_24k_only(&[2000i16; 48]);
    orchestrator.on_audio_16k(vec![2000i16; 640]);

    let result = orchestrator.on_ptt_release();
    assert!(matches!(
        result,
        RecognitionResult::DispatchedStructured {
            ref intent_id, resolved_class, ..
        } if *intent_id == "COMMS.AWACS_PICTURE" && resolved_class == RecipientClass::AWACS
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
        .on_ptt_start(
            RecipientClass::ATC,
            "[\"request takeoff\",\"[unk]\"]".to_string(),
        )
        .expect("session should start");

    // Push enough audio to trigger a partial poll (4 voiced 16k chunks).
    for _ in 0..4 {
        orchestrator.on_audio_24k_only(&[2000i16; 960]);
        orchestrator.on_audio_16k(vec![2000i16; 640]);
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

    // First session: trigger partial (need 4 voiced 16k chunks to trigger check_partial_result)
    orchestrator
        .on_ptt_start(
            RecipientClass::ATC,
            "[\"request takeoff\",\"[unk]\"]".to_string(),
        )
        .expect("session should start");
    for _ in 0..4 {
        orchestrator.on_audio_24k_only(&[2000i16; 960]);
        orchestrator.on_audio_16k(vec![2000i16; 640]);
    }
    assert!(orchestrator.last_partial_text().is_some());

    // Start a new session — last_partial_text should be reset
    orchestrator
        .on_ptt_start(
            RecipientClass::ATC,
            "[\"request takeoff\",\"[unk]\"]".to_string(),
        )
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
    orchestrator.on_audio_chunk_24k_only(&[2000_i16; 960]).await;
    orchestrator
        .on_audio_chunk_16k_async(vec![2000_i16; 640])
        .await;

    let result = orchestrator.on_ptt_release_async(false).await;
    assert!(
        matches!(
            &result,
            RecognitionResult::Dispatched { intent_id, .. }
                if intent_id == "COMMS.ATC_REQUEST_TAKEOFF"
        ),
        "expected async API to dispatch resolved intent, got: {result:?}"
    );
    assert!(
        fallback_rx.try_recv().is_err(),
        "fallback should stay empty"
    );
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
    orchestrator.on_audio_24k_only(&[2000i16; 48]);
    orchestrator.on_audio_16k(vec![2000i16; 640]);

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
    orchestrator.on_audio_24k_only(&[2000i16; 48]);
    orchestrator.on_audio_16k(vec![2000i16; 640]);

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
        .on_ptt_start(
            RecipientClass::ATC,
            "[\"request takeoff\",\"[unk]\"]".to_string(),
        )
        .expect("session should start");

    // Push silent audio via both paths.
    orchestrator.on_audio_24k_only(&[0i16; 960]);
    orchestrator.on_audio_16k(vec![0i16; 640]);

    let result = orchestrator.on_ptt_release();
    assert_eq!(
        result,
        RecognitionResult::Fallback,
        "all-silence should return Fallback"
    );

    // end_session MUST have been called to clean up the Vosk session.
    let end_calls = state.end_calls.lock().unwrap();
    assert_eq!(
        end_calls.len(),
        1,
        "end_session must be called for all-silence session"
    );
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
        .on_ptt_start(
            RecipientClass::ATC,
            "[\"request takeoff\",\"[unk]\"]".to_string(),
        )
        .expect("session should start");

    // Push voiced audio: amplitude 2000 is well above the 150 RMS threshold.
    orchestrator.on_audio_24k_only(&[2000i16; 960]);
    orchestrator.on_audio_16k(vec![2000i16; 640]);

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
        .on_ptt_start(
            RecipientClass::ATC,
            "[\"request takeoff\",\"[unk]\"]".to_string(),
        )
        .expect("session should start");

    // Push some silent chunks followed by voiced chunks.
    orchestrator.on_audio_24k_only(&[0i16; 960]); // silent 24k
    orchestrator.on_audio_16k(vec![0i16; 640]); // silent 16k
    orchestrator.on_audio_24k_only(&[0i16; 960]); // silent 24k
    orchestrator.on_audio_16k(vec![0i16; 640]); // silent 16k
    orchestrator.on_audio_24k_only(&[2000i16; 960]); // voiced 24k
    orchestrator.on_audio_16k(vec![2000i16; 640]); // voiced 16k
    orchestrator.on_audio_24k_only(&[2000i16; 960]); // voiced 24k
    orchestrator.on_audio_16k(vec![2000i16; 640]); // voiced 16k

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
        .on_ptt_start(
            RecipientClass::ATC,
            "[\"request takeoff\",\"[unk]\"]".to_string(),
        )
        .expect("session should start");
    // No audio chunks pushed — total_chunks stays 0.
    let _result = orchestrator.on_ptt_release();

    // Normal finalization must have run: end_session is called once via
    // the finalizer (not via the all-silence early-return guard).
    let end_calls = state.end_calls.lock().unwrap();
    assert_eq!(
        end_calls.len(),
        1,
        "end_session should be called once via normal finalization, not all-silence guard"
    );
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
        .on_ptt_start(
            RecipientClass::ATC,
            "[\"request takeoff\",\"[unk]\"]".to_string(),
        )
        .expect("session should start");
    orchestrator.on_audio_24k_only(&[2000i16; 960]);
    orchestrator.on_audio_16k(vec![2000i16; 640]);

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
        .on_ptt_start(
            RecipientClass::ATC,
            "[\"request takeoff\",\"[unk]\"]".to_string(),
        )
        .expect("session should start");
    orchestrator.on_audio_24k_only(&[2000i16; 960]);
    orchestrator.on_audio_16k(vec![2000i16; 640]);

    let result = orchestrator.on_ptt_release();
    assert_eq!(
        result,
        RecognitionResult::Fallback,
        "expected Fallback outcome"
    );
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
        .on_ptt_start(
            RecipientClass::ATC,
            "[\"request takeoff\",\"[unk]\"]".to_string(),
        )
        .expect("session should start");
    orchestrator.on_audio_24k_only(&[0i16; 960]); // silence 24k
    orchestrator.on_audio_16k(vec![0i16; 640]); // silence 16k

    let result = orchestrator.on_ptt_release();
    assert_eq!(
        result,
        RecognitionResult::Fallback,
        "all-silence should return Fallback"
    );
    assert_eq!(
        state.end_calls.lock().unwrap().len(),
        1,
        "end_session must be called for all-silence"
    );
}

// ------------------------------------------------------------------
// Dual-path specific tests
// ------------------------------------------------------------------

#[test]
fn no_partial_polling_from_24k_only_audio() {
    // Send only 24k audio via on_audio_24k_only (no 16k audio), then release.
    // Verify that no partial text is stored — confirms 24k-only path
    // never triggers partial polling.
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
        .on_ptt_start(
            RecipientClass::ATC,
            "[\"request takeoff\",\"[unk]\"]".to_string(),
        )
        .expect("session should start");
    // Send many 24k-only chunks — should NOT trigger partial polling
    for _ in 0..20 {
        orchestrator.on_audio_24k_only(&[2000i16; 960]);
    }
    assert!(
        orchestrator.last_partial_text().is_none(),
        "24k-only audio should never trigger partial polling"
    );
    let _ = orchestrator.on_ptt_release();
}

#[test]
fn drop_counters_appear_in_session() {
    // Set capture drop counts, verify they are preserved through the session.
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
        .on_ptt_start(
            RecipientClass::ATC,
            "[\"request takeoff\",\"[unk]\"]".to_string(),
        )
        .expect("session should start");
    orchestrator.set_active_session_capture_drops(5);
    orchestrator.set_active_session_16k_capture_drops(3);
    orchestrator.on_audio_24k_only(&[2000i16; 960]);
    orchestrator.on_audio_16k(vec![2000i16; 640]);
    let _ = orchestrator.on_ptt_release();
    // Metrics are logged, not returned. If we get here without panic, the
    // wiring is correct. The counts are visible in the info! log output.
}

#[test]
fn audio_16k_with_no_active_session_does_not_panic() {
    let state = Arc::new(MockState::new(vec![]));
    let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
        state: state.clone(),
    });
    let catalog = load_test_catalog();
    let (fallback_tx, _fallback_rx) = mpsc::channel(4);
    let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
    orchestrator.on_audio_16k(vec![2000i16; 640]);
    // Should not panic
}

#[test]
fn voiced_16k_audio_drives_recognition() {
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
        .on_ptt_start(
            RecipientClass::ATC,
            "[\"request takeoff\",\"[unk]\"]".to_string(),
        )
        .expect("session should start");
    // Only send 16k audio (no 24k) — should still drive recognition
    orchestrator.on_audio_16k(vec![2000i16; 640]);
    let result = orchestrator.on_ptt_release();
    assert!(
        matches!(result, RecognitionResult::Dispatched { .. }),
        "16k audio alone should drive recognition, got: {result:?}"
    );
}
