use super::*;

use super::session::PttMutableState;
use super::test_support::{
    make_dispatcher, make_test_context, make_test_context_with_config, setup_comms_for_jester,
    DeterministicCheckpoint, IntentReturningBackend, PartialEmittingBackend, TestContextConfig,
};

use kiki_speech::RecognitionOutcome;
use std::time::Duration;

#[tokio::test]
async fn mismatched_simulated_release_preserves_physical_release() {
    use crate::ptt::{JoystickButton, PttBinding};

    let (ctx, _handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();
    let handler = &ctx.ptt_handler;
    let events = handler.get_event_rx();
    let mut events = events.lock().await;
    let button = JoystickButton {
        device_uuid: None,
        device_name: "Stick".into(),
        button_code: 1,
    };
    handler.set_binding(
        PttTxSlot::TX1,
        Some(PttBinding {
            button: button.clone(),
            display_name: "Stick 1".into(),
        }),
    );
    handler.on_joystick_button_down(&button).unwrap();
    dispatch_event(
        &ctx,
        &dispatcher,
        events.try_recv().unwrap(),
        &mut state,
        None,
    )
    .await;
    assert_eq!(*ctx.session_owner.lock(), SessionOwner::Ptt(PttTxSlot::TX1));

    handler.simulate_release(PttTxSlot::TX2);
    assert!(events.try_recv().is_err());
    handler.on_joystick_button_up(&button);
    dispatch_event(
        &ctx,
        &dispatcher,
        events.try_recv().unwrap(),
        &mut state,
        None,
    )
    .await;
    assert_eq!(*ctx.session_owner.lock(), SessionOwner::Idle);
    assert!(!ctx.speech_handle.is_session_active());
}

#[cfg(feature = "audio-hardware")]
#[tokio::test]
async fn desktop_quit_joins_ptt_without_publishing_held_preroll() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;
    let (preroll, held_preroll) = tokio::sync::oneshot::channel();
    handles.audio_source.set_preroll_checkpoint(move || {
        preroll.send(()).unwrap();
    });
    let world = ctx.world_model.clone();
    let world_guard = world.write().await;
    let speech = ctx.speech_handle.clone();
    let owner = ctx.session_owner.clone();
    let events = ctx.ptt_handler.get_event_tx();
    let (quit, retiring) = watch::channel(false);
    let ptt = tokio::spawn(run_desktop_ptt_event_loop(ctx, retiring));
    events
        .send(PttEvent::Pressed(PttTxSlot::TX1))
        .await
        .unwrap();
    held_preroll.await.unwrap();

    quit.send_replace(true);
    assert!(tokio::time::timeout(Duration::from_secs(2), ptt)
        .await
        .unwrap()
        .unwrap());
    drop(world_guard);
    assert_eq!(*owner.lock(), SessionOwner::Idle);
    assert!(speech.shutdown_confirmed().await);
}

#[tokio::test]
async fn local_ptt_returns_capture_receiver_on_release_and_retirement() {
    let (ctx, _handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();
    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
    assert!(ctx.audio_capture.take_chunk_receiver().is_none());
    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;
    let chunks = ctx.audio_capture.take_chunk_receiver().unwrap();
    ctx.audio_capture.return_chunk_receiver(chunks);

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
    assert!(ctx.audio_capture.take_chunk_receiver().is_none());
    assert!(state.join_retiring_tasks().await);
    assert!(ctx.audio_capture.take_chunk_receiver().is_some());
    assert!(ctx.speech_handle.shutdown_confirmed().await);
}

#[tokio::test]
async fn application_retiring_ptt_dispatch_does_not_start_capture() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();
    let admission = crate::application::HeadlessAdmission::retiring_for_test();
    dispatch_event(
        &ctx,
        &dispatcher,
        PttEvent::Pressed(PttTxSlot::TX1),
        &mut state,
        Some(&admission),
    )
    .await;
    let running = handles.audio_source.is_running();
    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;
    ctx.speech_handle.shutdown().await;
    assert!(!running, "headless PTT started capture after Quit");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn application_ptt_acquisition_does_not_hold_the_tokio_worker() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let (ctx, handles) = make_test_context();
    let (admission, quit) = HeadlessAdmission::ready_for_test();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, held) = std::sync::mpsc::channel();
    let acquisition_finished = Arc::new(AtomicBool::new(false));
    handles.audio_source.set_before_start({
        let acquisition_finished = acquisition_finished.clone();
        move || {
            entered.send(()).unwrap();
            let _ = held.recv_timeout(Duration::from_secs(2));
            acquisition_finished.store(true, Ordering::Release);
        }
    });
    let ptt = tokio::spawn(async move {
        let dispatcher = make_dispatcher(&ctx);
        let mut state = PttMutableState::default();
        dispatch_event(
            &ctx,
            &dispatcher,
            PttEvent::Pressed(PttTxSlot::TX1),
            &mut state,
            Some(&admission),
        )
        .await;
        ctx.speech_handle.shutdown().await;
        state.active_session.is_none() && !state.headless_press_admitted
    });
    tokio::time::timeout(Duration::from_secs(1), started)
        .await
        .expect("PTT must request capture")
        .unwrap();
    quit();
    let worker_progress = tokio::time::timeout(
        Duration::from_secs(1),
        tokio::spawn(async { tokio::time::sleep(Duration::from_millis(1)).await }),
    )
    .await;
    let held_during_progress = !acquisition_finished.load(Ordering::Acquire);
    let _ = release.send(());

    assert!(matches!(worker_progress, Ok(Ok(()))));
    assert!(
        held_during_progress,
        "capture must not delay the Tokio clock"
    );
    assert!(ptt.await.unwrap(), "retired PTT press must not proceed");
}

#[tokio::test(flavor = "current_thread")]
async fn single_begin_emission_per_press_sequence() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;

    let session_events: Vec<_> = handles
        .event_sink
        .events()
        .into_iter()
        .filter(|(ch, _)| ch == "voice-session")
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
async fn coalesced_slot_switch_releases_the_held_session_and_allows_reacquisition() {
    let (ctx, handles) = make_test_context();
    test_support::setup_jester_radios(&ctx.world_model, 2).await;
    let world = ctx.world_model.clone();
    let handler = ctx.ptt_handler.clone();
    let owner = ctx.session_owner.clone();
    let speech = ctx.speech_handle.clone();
    let ptt = tokio::spawn(run_ptt_event_loop(ctx));
    let wait_for = async |expected: SessionOwner| {
        tokio::time::timeout(Duration::from_secs(2), async {
            while *owner.lock() != expected
                || speech.is_session_active() != (expected != SessionOwner::Idle)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    };

    // No yield within a burst: exercise both three edges and 33 edges
    // against the bounded 32-event queue.
    for pairs in [1, 16] {
        handler.simulate_press(PttTxSlot::TX1).unwrap();
        wait_for(SessionOwner::Ptt(PttTxSlot::TX1)).await;
        handler.simulate_release(PttTxSlot::TX1);
        for _ in 0..pairs {
            handler.simulate_press(PttTxSlot::TX2).unwrap();
            handler.simulate_release(PttTxSlot::TX2);
        }
        wait_for(SessionOwner::Idle).await;
    }
    // A burst ending in a press must finish TX1 even if TX2 cannot start.
    for radios in [1, 2] {
        test_support::setup_jester_radios(&world, radios).await;
        handler.simulate_press(PttTxSlot::TX1).unwrap();
        wait_for(SessionOwner::Ptt(PttTxSlot::TX1)).await;
        handler.simulate_release(PttTxSlot::TX1);
        handler.simulate_press(PttTxSlot::TX2).unwrap();
        if radios == 1 {
            tokio::time::timeout(Duration::from_secs(2), async {
                while !test_support::overlay_messages(&handles.event_sink)
                    .iter()
                    .any(|message| message.contains("No listener"))
                {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            wait_for(SessionOwner::Idle).await;
        } else {
            wait_for(SessionOwner::Ptt(PttTxSlot::TX2)).await;
        }
        handler.simulate_release(PttTxSlot::TX2);
        wait_for(SessionOwner::Idle).await;
    }
    ptt.abort();
    assert!(ptt.await.unwrap_err().is_cancelled());
    speech.shutdown().await;
}

#[tokio::test(flavor = "current_thread")]
async fn no_duplicate_begin_under_coalesced_events() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;

    let event_tx = ctx.ptt_handler.get_event_tx();
    let events = ctx.ptt_handler.get_event_rx();
    let speech = ctx.speech_handle.clone();
    for event in [
        PttEvent::Pressed(PttTxSlot::TX1),
        PttEvent::Released(PttTxSlot::TX1),
        PttEvent::Pressed(PttTxSlot::TX1),
    ] {
        event_tx.send(event).await.unwrap();
    }
    // Close the input after queueing one burst. The handler owns a sender, so
    // dropping the test sender alone cannot terminate the event loop.
    events.lock().await.close();
    let result = tokio::time::timeout(Duration::from_secs(2), run_ptt_event_loop(ctx)).await;
    speech.shutdown().await;
    result.expect("PTT loop must drain the closed input and exit");

    let kinds: Vec<_> = handles
        .event_sink
        .events()
        .into_iter()
        .filter(|(channel, _)| channel == "voice-session")
        .filter_map(|(_, payload)| payload["kind"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(kinds, ["ptt_session_begin"]);
}

#[tokio::test(flavor = "current_thread")]
async fn timeout_before_release_ordering() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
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
            ch == "voice-session"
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

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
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
            ch == "voice-session"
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

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;
    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;

    let end_count = handles
        .event_sink
        .events()
        .into_iter()
        .filter(|(ch, payload)| {
            ch == "voice-session"
                && payload.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_end")
        })
        .count();

    assert_eq!(end_count, 1);
}

#[tokio::test(flavor = "current_thread")]
async fn mixed_ics_final_reports_ground_crew_for_the_dispatched_launch_request() {
    let config = TestContextConfig {
        backend: Box::new(IntentReturningBackend::new(RecognitionOutcome::Intent {
            id: "COMMS.GROUND_CAT_LAUNCH".into(),
            confidence: 1.0,
            raw_text: "chief request launch".into(),
        })),
        ..Default::default()
    };
    let (ctx, handles) = make_test_context_with_config(config);
    let mut snapshot = test_support::jester_radio_snapshot(1);
    snapshot.radios[0].intercom = Some(true);
    ctx.world_model.write().await.update_from_vaicom(&snapshot);
    let radio = ctx.world_model.read().await.resolve_radio_context(0);
    assert_eq!(radio.recipients_on_frequency.len(), 2);
    assert!(radio.recipient_category.is_none());

    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();
    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;

    let events = handles.event_sink.events();
    let (_, recognition) = events
        .iter()
        .find(|(ch, event)| ch == "voice-session" && event["kind"] == "recognition_final")
        .expect("expected recognition_final");
    assert_eq!(recognition["recipient_class"], "GroundCrew");
    assert_eq!(recognition["intent_id"], "COMMS.GROUND_CAT_LAUNCH");
    assert!(events.iter().any(|(ch, event)| {
        ch == "action-outcome"
            && event["kind"] == "tool_blocked"
            && event["intent_id"] == recognition["intent_id"]
            && event["trace_id"] == recognition["trace_id"]
    }));
}

#[tokio::test(flavor = "current_thread")]
async fn blocked_dispatch_emits_tool_blocked_on_action_outcome_channel() {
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

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;

    let events = handles.event_sink.events();
    let blocked_events: Vec<_> = events
        .iter()
        .filter(|(ch, payload)| {
            ch == "action-outcome"
                && payload.get("kind").and_then(|v| v.as_str()) == Some("tool_blocked")
        })
        .collect();
    assert!(!blocked_events.is_empty());
    assert!(blocked_events[0].1.get("blocked_reason").is_some());
}

#[tokio::test(flavor = "current_thread")]
async fn blocked_flow_orders_final_before_blocked() {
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

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;

    let events = handles.event_sink.events();
    let final_idx = events
        .iter()
        .position(|(ch, payload)| {
            ch == "voice-session"
                && payload.get("kind").and_then(|v| v.as_str()) == Some("recognition_final")
        })
        .expect("expected recognition_final");
    let blocked_idx = events
        .iter()
        .position(|(ch, payload)| {
            ch == "action-outcome"
                && payload.get("kind").and_then(|v| v.as_str()) == Some("tool_blocked")
        })
        .expect("expected tool_blocked");

    assert!(final_idx < blocked_idx);
}

#[tokio::test(flavor = "current_thread")]
async fn emits_voice_session_channel_events_for_local_ptt_flow() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;

    let events = handles.event_sink.events();
    assert!(events.iter().any(|(ch, payload)| {
        ch == "voice-session"
            && payload.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_begin")
    }));
    assert!(events.iter().any(|(ch, payload)| {
        ch == "voice-session"
            && payload.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_end")
    }));
}

#[tokio::test(flavor = "current_thread")]
async fn recognition_final_precedes_action_outcome_on_new_channels() {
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

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;

    let events = handles.event_sink.events();
    let final_idx = events
        .iter()
        .position(|(ch, payload)| {
            ch == "voice-session"
                && payload.get("kind").and_then(|v| v.as_str()) == Some("recognition_final")
        })
        .expect("expected recognition_final on voice-session");
    let action_idx = events
        .iter()
        .position(|(ch, payload)| {
            ch == "action-outcome"
                && payload.get("kind").and_then(|v| v.as_str()) == Some("tool_dispatched")
        })
        .expect("expected tool_dispatched on action-outcome");

    assert!(final_idx < action_idx);
}

#[tokio::test(flavor = "current_thread")]
async fn partials_emit_on_voice_session_channel() {
    assert_partial_delivery_before_release(false).await;
}

#[tokio::test(flavor = "current_thread")]
async fn partials_emit_on_voice_session_channel_after_delayed_recognition() {
    assert_partial_delivery_before_release(true).await;
}

async fn assert_partial_delivery_before_release(delay_recognition: bool) {
    let backend = PartialEmittingBackend::new(vec!["hello".to_string(), "hello world".to_string()]);
    let (backend, checkpoint) = if delay_recognition {
        let (checkpoint, entered, release) = DeterministicCheckpoint::new();
        (
            backend.with_partial_checkpoint(checkpoint),
            Some((entered, release)),
        )
    } else {
        (backend, None)
    };
    let config = TestContextConfig {
        backend: Box::new(backend),
        ..Default::default()
    };
    let (ctx, mut handles) = make_test_context_with_config(config);
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
    let session_id = state
        .active_session
        .as_ref()
        .expect("PTT session should be active")
        .session_state
        .session_id
        .clone();
    for _ in 0..4 {
        handles
            .audio_chunk_16k_tx
            .send(vec![2000; 640])
            .await
            .expect("speech actor should accept audio");
    }

    // This feedback is sent after the same task emits the voice-session payload.
    // Wait for delivery, not for an assumed amount of scheduler progress.
    let partial_delivery = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let super::super::feedback_event::PttFeedbackEvent::RecognitionPartial {
                session_id: observed_session,
                text,
            } = handles
                .feedback_rx
                .recv()
                .await
                .expect("PTT feedback should remain available")
            {
                if observed_session == session_id {
                    break text;
                }
            }
        }
    });
    tokio::pin!(partial_delivery);

    if let Some((entered, release)) = checkpoint {
        tokio::time::timeout(Duration::from_secs(2), entered)
            .await
            .expect("recognizer should reach the partial checkpoint")
            .expect("partial checkpoint should remain connected");
        assert!(futures_util::poll!(&mut partial_delivery).is_pending());
        // The speech actor runs on its own thread. Freeze this runtime only
        // while the actor is held, so virtual time cannot outrun its replies.
        tokio::time::pause();
        tokio::time::advance(Duration::from_millis(100)).await;
        assert!(futures_util::poll!(&mut partial_delivery).is_pending());
        tokio::time::resume();
        release
            .send(())
            .expect("recognizer should still be waiting");
    }

    let partial_text = partial_delivery
        .await
        .expect("expected partial delivery before PTT release");
    assert_eq!(partial_text, "hello");

    let partial_events: Vec<_> = handles
        .event_sink
        .events()
        .into_iter()
        .filter(|(ch, payload)| {
            ch == "voice-session"
                && payload.get("kind").and_then(|v| v.as_str()) == Some("recognition_partial")
        })
        .collect();

    assert!(partial_events.iter().any(|(_, payload)| {
        payload["session_id"] == session_id && payload["text"] == partial_text
    }));

    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;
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

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
    assert!(state.active_session.is_some());

    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;
    assert!(state.active_session.is_none());

    let events_at_end = handles.event_sink.events().len();
    tokio::task::yield_now().await;
    tokio::task::yield_now().await;

    assert_eq!(handles.event_sink.events().len(), events_at_end);
}

/// A supplied recognition result enters the real PTT path. The final command is
/// serialized by VAICOM on loopback so these assertions need no running DCS.
#[tokio::test]
async fn flight_radio_check_release_audience_and_wire_packet() {
    use kiki_core::comms::CommsRecipient;
    use kiki_dcs::dcs_lua::{protocol::CommAudience, DcsCommand};
    use kiki_dcs::vaicom::{intents::execute_queued_comm, CommResult, VaicomClient};

    let catalog = kiki_core::intents::catalog::IntentCatalog::load_default().unwrap();
    let mut literal_packet = None;
    #[derive(Clone, Copy, PartialEq)]
    enum Replacement {
        None,
        MissionAtRelease,
        PlayerAtRelease,
        MissionAfterQueue,
        PlayerAfterQueue,
        OtherMemberOnly,
        ReusedCallsign,
        RenamedMember,
        OffFrequencyMember,
        OtherMemberLeft,
        QualifiedExpired,
        LegacyOnly,
    }
    const PLAYER_ID: u64 = 11;
    const SAME_LABEL_WINGMAN_ID: u64 = 111;
    let same_label_flight = &[PLAYER_ID, SAME_LABEL_WINGMAN_ID][..];
    let ordinary = [
        (
            "flight radio check",
            same_label_flight,
            251.0,
            Some((true, 0)),
        ),
        (
            "enfield radio check",
            same_label_flight,
            251.0,
            Some((true, 0)),
        ),
        ("flight radio check", same_label_flight, 259.0, None),
        ("enfield radio check", same_label_flight, 259.0, None),
        ("flight radio check", &[12, 13][..], 251.0, Some((true, 0))),
        ("enfield radio check", &[12, 13][..], 251.0, Some((true, 0))),
        ("enfield radio check", &[13, 12][..], 251.0, Some((true, 0))),
        ("enfield radio check", &[12][..], 251.0, Some((true, 0))),
        (
            "enfield one two radio check",
            &[12, 13][..],
            251.0,
            Some((false, 12)),
        ),
        ("radio check", &[12][..], 251.0, Some((false, 12))),
        ("enfield radio check", &[22][..], 251.0, Some((true, 0))),
        ("enfield one two radio check", &[22][..], 251.0, None),
        ("enfield radio check", &[12, 13][..], 261.0, None),
        ("enfield one two radio check", &[12, 13][..], 261.0, None),
        ("enfield radio check", &[12, 13][..], 262.0, None),
        ("enfield one two radio check", &[12, 13][..], 262.0, None),
        ("enfield radio check", &[12, 13][..], 260.0, Some((true, 0))),
        (
            "enfield one two radio check",
            &[12, 13][..],
            260.0,
            Some((false, 12)),
        ),
    ]
    .into_iter()
    .map(|(words, members, mhz, expected)| (words, members, mhz, expected, Replacement::None));
    let replacement_cases = ["flight radio check", "enfield radio check"]
        .into_iter()
        .flat_map(|words| {
            [
                (
                    words,
                    &[12, 13][..],
                    251.0,
                    None,
                    Replacement::MissionAtRelease,
                ),
                (
                    words,
                    &[12, 13][..],
                    251.0,
                    None,
                    Replacement::PlayerAtRelease,
                ),
                (
                    words,
                    &[12, 13][..],
                    251.0,
                    Some((true, 0)),
                    Replacement::MissionAfterQueue,
                ),
                (
                    words,
                    &[12, 13][..],
                    251.0,
                    Some((true, 0)),
                    Replacement::PlayerAfterQueue,
                ),
            ]
        });
    let numbered_cases = [
        Replacement::OtherMemberOnly,
        Replacement::ReusedCallsign,
        Replacement::RenamedMember,
        Replacement::OffFrequencyMember,
        Replacement::OtherMemberLeft,
        Replacement::QualifiedExpired,
        Replacement::LegacyOnly,
    ]
    .map(|change| {
        (
            "enfield one two radio check",
            &[12, 13][..],
            251.0,
            Some((false, 12)),
            change,
        )
    });
    for (words, members, release_mhz, expected, replacement) in
        ordinary.chain(replacement_cases).chain(numbered_cases)
    {
        let config = TestContextConfig {
            backend: Box::new(IntentReturningBackend::new(RecognitionOutcome::Intent {
                id: "COMMS.FLIGHT_RADIO_CHECK".into(),
                confidence: 1.0,
                raw_text: words.into(),
            })),
            ..Default::default()
        };
        let (ctx, mut handles) = make_test_context_with_config(config);
        setup_comms_for_jester(&ctx).await;
        let (binding, fence) = {
            let mut model = ctx.world_model.write().await;
            model.context.active("mission", Some("pilot"));
            let comms = model.comms.as_mut().unwrap();
            comms.roster_observed = true;
            comms.player.callsign = Some("Enfield11".into());
            comms.player.unit_id = Some(PLAYER_ID);
            comms.recipients.clear();
            for &id in members {
                comms.recipients.entry("Flight".into()).or_default().insert(
                    id,
                    CommsRecipient {
                        id,
                        callsign: if id == SAME_LABEL_WINGMAN_ID {
                            "Enfield 1-1".into()
                        } else {
                            format!("Enfield{id}")
                        },
                        freq: Some(251.0),
                        altfreq: match id {
                            PLAYER_ID => Some(vec![259.0]),
                            12 => Some(vec![260.0]),
                            _ => None,
                        },
                        ..Default::default()
                    },
                );
            }
            comms.recipients.entry("Allies".into()).or_default().insert(
                31,
                CommsRecipient {
                    id: 31,
                    callsign: "Springfield31".into(),
                    freq: Some(262.0),
                    ..Default::default()
                },
            );
            (
                model.context.lifecycle.binding(),
                model.context.dispatch_fence.clone(),
            )
        };
        ctx.core_runtime.write().await.context_fence = Some(fence.clone());

        let dispatcher = make_dispatcher(&ctx);
        let mut state = PttMutableState::default();
        press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
        assert!(state.active_session.is_some());
        ctx.world_model.write().await.comms.as_mut().unwrap().radios[0].frequency_mhz = release_mhz;
        {
            let mut model = ctx.world_model.write().await;
            match replacement {
                Replacement::MissionAtRelease => {
                    model.context.active("next mission", Some("pilot"));
                }
                Replacement::PlayerAtRelease => {
                    model.context.player_changed(Some("next player"));
                }
                _ => {}
            }
        }
        release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;
        ctx.speech_handle.shutdown().await;
        let command = handles.dcs_cmd_rx.try_recv().ok();
        let Some((group, unit)) = expected else {
            assert!(command.is_none(), "{words} on {release_mhz}: {command:?}");
            continue;
        };
        let (command, expected_context) = match command {
            Some(DcsCommand::Bound {
                expected_context,
                command,
            }) => {
                assert!(group);
                assert_eq!(expected_context, binding);
                (Some(*command), Some(expected_context))
            }
            command => {
                assert!(!group);
                (command, None)
            }
        };
        let Some(DcsCommand::CommSend { payload, .. }) = command else {
            panic!("missing {words} on {release_mhz}");
        };
        assert!(handles.dcs_cmd_rx.try_recv().is_err(), "duplicate command");
        assert_eq!(
            payload.intent_id.as_deref(),
            Some("COMMS.FLIGHT_RADIO_CHECK")
        );
        let expected_audience = if group {
            Some(CommAudience::OwnFlight)
        } else if words == "enfield one two radio check" {
            Some(CommAudience::NumberedRadioCheck { unit_id: unit })
        } else {
            None
        };
        assert_eq!(payload.audience, expected_audience);
        assert!(serde_json::to_value(&payload)
            .unwrap()
            .get("audience")
            .is_none());

        let capture = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let client = VaicomClient::with_target(capture.local_addr().unwrap())
            .await
            .unwrap();
        let client = match expected_context {
            Some(expected) => client.with_context(fence, expected),
            None => client,
        };
        {
            let mut model = ctx.world_model.write().await;
            match replacement {
                Replacement::MissionAfterQueue => {
                    model.context.active("next mission", Some("pilot"));
                }
                Replacement::PlayerAfterQueue => {
                    model.context.player_changed(Some("next player"));
                }
                _ => {}
            }
            let comms = model.comms.as_mut().unwrap();
            let flight = comms.recipients.get_mut("Flight").unwrap();
            match replacement {
                Replacement::OtherMemberOnly => {
                    flight.remove(&12).unwrap();
                }
                Replacement::ReusedCallsign => {
                    let mut substitute = flight.remove(&12).unwrap();
                    substitute.id = 112;
                    flight.insert(112, substitute);
                }
                Replacement::RenamedMember => {
                    flight.get_mut(&12).unwrap().callsign = "Enfield14".into()
                }
                Replacement::OffFrequencyMember => {
                    let member = flight.get_mut(&12).unwrap();
                    member.freq = Some(299.0);
                    member.altfreq = None;
                }
                Replacement::OtherMemberLeft => {
                    flight.remove(&13).unwrap();
                }
                _ => {}
            }
            model.producer_context_enabled = replacement != Replacement::LegacyOnly;
            let source = model
                .sources
                .get_mut(kiki_api::world_model::SOURCE_VAICOM_STATE)
                .unwrap();
            source.connected = true;
            source.stale = false;
            let now = std::time::Instant::now();
            source.last_seen_at = Some(if replacement == Replacement::QualifiedExpired {
                now - Duration::from_secs(60)
            } else {
                now
            });
        }
        let model = ctx.world_model.read().await;
        let (radio, registry, player_unit) = crate::runtime::qualified_panel(&model)
            .map(|comms| crate::runtime::worker_comm_snapshot(comms, payload.audience))
            .unwrap_or_default();
        drop(model);
        let result = execute_queued_comm(
            &client,
            &catalog,
            payload.intent_id.as_deref().unwrap(),
            &payload,
            &radio,
            &registry,
            player_unit,
        )
        .await;
        if matches!(
            replacement,
            Replacement::OtherMemberOnly
                | Replacement::ReusedCallsign
                | Replacement::RenamedMember
                | Replacement::OffFrequencyMember
                | Replacement::QualifiedExpired
                | Replacement::LegacyOnly
        ) {
            let mut buf = [0; 8192];
            if matches!(result, Ok(CommResult::Executed)) {
                let len = tokio::time::timeout(Duration::from_secs(1), capture.recv(&mut buf))
                    .await
                    .unwrap()
                    .unwrap();
                panic!(
                    "unexpected radio-check packet: {}",
                    String::from_utf8_lossy(&buf[..len])
                );
            }
            assert!(matches!(result, Ok(CommResult::Blocked { .. })));
            assert!(
                matches!(capture.try_recv(&mut buf), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
            );
            continue;
        }
        if matches!(
            replacement,
            Replacement::MissionAfterQueue | Replacement::PlayerAfterQueue
        ) {
            assert!(
                matches!(result, Err(kiki_dcs::vaicom::CommError::VaicomError(ref reason)) if reason == "context_changed")
            );
            assert!(
                matches!(capture.try_recv(&mut [0; 8192]), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock)
            );
            continue;
        }
        assert_eq!(result.unwrap(), CommResult::Executed);
        let mut buf = [0; 8192];
        let size = tokio::time::timeout(Duration::from_secs(1), capture.recv(&mut buf))
            .await
            .unwrap()
            .unwrap();
        let packet: serde_json::Value = serde_json::from_slice(&buf[..size]).unwrap();
        assert_eq!(packet["selectunit"], unit);
        assert_eq!(packet["command"], 4021);
        assert_eq!(packet["parameters"], serde_json::json!([]));
        if group {
            assert_eq!(packet["selectrecipient"], "");
            assert_eq!(
                literal_packet.get_or_insert_with(|| packet.clone()),
                &packet
            );
        } else {
            assert_eq!(packet["selectrecipient"], "Enfield12");
        }
        assert!(
            matches!(capture.try_recv(&mut buf), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock)
        );
    }
}
