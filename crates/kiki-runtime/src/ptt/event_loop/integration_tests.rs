use super::*;

use super::session::PttMutableState;
use super::test_support::{
    make_dispatcher, make_test_context, make_test_context_with_config, setup_comms_for_jester,
    IntentReturningBackend, PartialEmittingBackend, TestContextConfig,
};

use kiki_speech::RecognitionOutcome;
use std::time::Duration;

#[tokio::test(flavor = "current_thread")]
async fn single_begin_emission_per_press_sequence() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state).await;
    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;

    let session_events: Vec<_> = handles
        .event_sink
        .events()
        .into_iter()
        .filter(|(ch, _)| ch == "ptt-session")
        .collect();

    let begin_count = session_events
        .iter()
        .filter(|(_, payload)| {
            payload.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_begin")
        })
        .count();
    let end_count = session_events
        .iter()
        .filter(|(_, payload)| {
            payload.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_end")
        })
        .count();

    assert_eq!(begin_count, 1);
    assert_eq!(end_count, 1);
}

#[tokio::test(flavor = "current_thread")]
async fn no_duplicate_begin_under_coalesced_events() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;

    let event_tx = ctx.ptt_handler.get_event_tx();
    let loop_handle = tokio::spawn(run_ptt_event_loop(ctx));

    let _ = event_tx.send(PttEvent::Pressed(PttTxSlot::TX1)).await;
    let _ = event_tx.send(PttEvent::Released(PttTxSlot::TX1)).await;
    let _ = event_tx.send(PttEvent::Pressed(PttTxSlot::TX1)).await;
    let _ = event_tx.send(PttEvent::Released(PttTxSlot::TX1)).await;

    drop(event_tx);
    let _ = tokio::time::timeout(Duration::from_secs(2), loop_handle).await;

    let begin_count = handles
        .event_sink
        .events()
        .into_iter()
        .filter(|(ch, payload)| {
            ch == "ptt-session"
                && payload.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_begin")
        })
        .count();
    let end_count = handles
        .event_sink
        .events()
        .into_iter()
        .filter(|(ch, payload)| {
            ch == "ptt-session"
                && payload.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_end")
        })
        .count();
    assert!(
        begin_count <= 2,
        "expected at most 2 begins, got {begin_count}"
    );
    assert!(
        begin_count >= end_count,
        "begin_count ({begin_count}) must be >= end_count ({end_count})"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn timeout_before_release_ordering() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state).await;
    let terminal_state = state
        .active_session
        .as_ref()
        .map(|session| session.terminal_state.clone())
        .expect("session should start");

    let transition = session::try_mark_timeout(&terminal_state);
    assert!(matches!(
        transition,
        session::TimeoutTransitionOutcome::MarkedTimedOut
    ));

    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;

    let end_events: Vec<_> = handles
        .event_sink
        .events()
        .into_iter()
        .filter(|(ch, payload)| {
            ch == "ptt-session"
                && payload.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_end")
        })
        .collect();
    assert_eq!(end_events.len(), 1);
    assert_eq!(
        end_events[0]
            .1
            .get("timed_out")
            .and_then(|value| value.as_bool()),
        Some(true)
    );
}

#[tokio::test(flavor = "current_thread")]
async fn release_before_timeout_ordering() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state).await;
    let terminal_state = state
        .active_session
        .as_ref()
        .map(|session| session.terminal_state.clone())
        .expect("session should start");

    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;

    let late_timeout = session::try_mark_timeout(&terminal_state);
    assert!(matches!(
        late_timeout,
        session::TimeoutTransitionOutcome::AlreadyTerminal
    ));

    let end_events: Vec<_> = handles
        .event_sink
        .events()
        .into_iter()
        .filter(|(ch, payload)| {
            ch == "ptt-session"
                && payload.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_end")
        })
        .collect();
    assert_eq!(end_events.len(), 1);
    assert_eq!(
        end_events[0]
            .1
            .get("timed_out")
            .and_then(|value| value.as_bool()),
        Some(false)
    );
}

#[tokio::test(flavor = "current_thread")]
async fn exactly_once_completion_semantics_under_repeated_release() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state).await;
    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;
    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;

    let end_count = handles
        .event_sink
        .events()
        .into_iter()
        .filter(|(ch, payload)| {
            ch == "ptt-session"
                && payload.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_end")
        })
        .count();

    assert_eq!(end_count, 1);
}

#[tokio::test(flavor = "current_thread")]
async fn blocked_dispatch_emits_tool_blocked() {
    let config = TestContextConfig {
        backend: Box::new(IntentReturningBackend::new(RecognitionOutcome::Intent {
            id: "JESTER.RADAR_TWS".to_string(),
            confidence: 1.0,
            raw_text: "track while scan".to_string(),
        })),
        ..Default::default()
    };
    let (ctx, handles) = make_test_context_with_config(config);
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state).await;
    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;

    let events = handles.event_sink.events();
    let blocked_events: Vec<_> = events
        .iter()
        .filter(|(ch, payload)| {
            ch == "ux-event" && payload.get("kind").and_then(|v| v.as_str()) == Some("tool_blocked")
        })
        .collect();
    assert!(!blocked_events.is_empty());
    assert!(blocked_events[0].1.get("blocked_reason").is_some());
}

#[tokio::test(flavor = "current_thread")]
async fn partials_stop_after_session_end() {
    let config = TestContextConfig {
        backend: Box::new(PartialEmittingBackend::new(vec![
            "hello".to_string(),
            "hello world".to_string(),
        ])),
        ..Default::default()
    };
    let (ctx, handles) = make_test_context_with_config(config);
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state).await;
    assert!(state.active_session.is_some());

    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;
    assert!(state.active_session.is_none());

    let events_at_end = handles.event_sink.events().len();
    tokio::task::yield_now().await;
    tokio::task::yield_now().await;

    assert_eq!(handles.event_sink.events().len(), events_at_end);
}
