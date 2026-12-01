use crate::application::HeadlessAdmission;
use crate::audio::{AudioLane, SfxId};
use crate::bridge::stream::BridgeClient;
use crate::ux_events::AudioCaptureFailedPayload;
use crate::ux_events::PttSessionState;
use crate::{AudioError, SessionOwner};

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
use kiki_api::world_model::ActiveTx;
use kiki_speech::PttPressOutcome;

use super::context::{active_tx_for_slot, resolve_press_context};
use super::feedback::emit_press_error_feedback_with_cooldown;
use super::session::{PttMutableState, PttSession, PttSessionTerminalState};
use super::tasks::{
    spawn_backpressure_task, spawn_partials_task, spawn_timeout_feedback_task, PartialPublication,
};
use super::{utc_timestamp_epoch_ms, utc_timestamp_ms, PttEventLoopContext, PttTxSlot};

pub(crate) async fn handle_pressed(
    ctx: &PttEventLoopContext,
    channel: PttTxSlot,
    state: &mut PttMutableState,
    admission: Option<&HeadlessAdmission>,
) {
    if !ctx.audio_capture.allows_capture() {
        return;
    }
    if let Some(stale) = state.active_session.take() {
        state.retire_session(stale);
    }

    {
        let owner = ctx.session_owner.lock();
        if !matches!(*owner, SessionOwner::Idle) {
            log::warn!(
                "[{}] PTT Pressed: ignored — session owned by {:?}",
                utc_timestamp_ms(),
                *owner
            );
            return;
        }
    }

    log::info!(
        "[{}] PTT Pressed: begin channel={:?}",
        utc_timestamp_ms(),
        channel
    );

    log::debug!(
        "[{}] PTT Pressed: audio_capture running={}",
        utc_timestamp_ms(),
        ctx.audio_capture.is_running()
    );

    let start = if ctx.audio_capture.is_running() {
        None
    } else if admission.is_some() {
        let capture = ctx.audio_capture.clone();
        Some(
            tokio::task::spawn_blocking(move || capture.start(None))
                .await
                .unwrap_or_else(|error| Err(AudioError::Hardware(error.to_string()).into())),
        )
    } else {
        Some(ctx.audio_capture.start(None))
    };
    if admission.is_some_and(|gate| !gate.allows_work()) {
        state.headless_press_admitted = false;
        return;
    }
    if let Some(start) = start {
        match start {
            Ok(()) => {
                log::info!(
                    "[{}] PTT Pressed: audio capture started (default device)",
                    utc_timestamp_ms()
                );
            }
            Err(error) => {
                log::warn!(
                    "[{}] PTT Pressed: audio capture start failed: {}",
                    utc_timestamp_ms(),
                    error
                );
                ctx.event_sink.emit_ux_event(
                    "ux-event",
                    serde_json::to_value(AudioCaptureFailedPayload::new(error.to_string()))
                        .unwrap(),
                );
                return;
            }
        }
    }

    log::debug!(
        "[{}] PTT Pressed: draining pending chunks...",
        utc_timestamp_ms()
    );
    ctx.audio_capture.drain_pending_chunks();
    log::debug!(
        "[{}] PTT Pressed: drain complete, capturing preroll",
        utc_timestamp_ms()
    );

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    let tagged_radio = state.tagged_radio.is_some();
    #[cfg(not(all(any(windows, target_os = "macos"), feature = "audio-hardware")))]
    let tagged_radio = false;
    let preroll_samples = if tagged_radio {
        Vec::new()
    } else {
        ctx.audio_capture.on_ptt_press()
    };
    if !ctx.audio_capture.allows_capture() {
        return;
    }
    let ptt_start_ms = utc_timestamp_epoch_ms();
    let preroll: Vec<u8> = preroll_samples
        .iter()
        .flat_map(|s| s.to_le_bytes())
        .collect();

    if let Some(ptt_sfx) = ctx.sfx_bank.lock().get(SfxId::PttPushed) {
        ctx.audio_mixer.lock().play_oneshot(AudioLane::Sfx, ptt_sfx);
    }

    log::info!(
        "[{}] PTT Pressed: on_ptt_press captured preroll_samples={}",
        utc_timestamp_ms(),
        preroll_samples.len()
    );

    let previous_active_tx = *ctx.active_tx_tx.borrow();
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    let committed_tx = state.tagged_radio.as_ref().and_then(|press| {
        press
            .committed
            .as_ref()
            .map(|radio| ActiveTx::Radio(radio.radio().radio_index))
    });
    #[cfg(not(all(any(windows, target_os = "macos"), feature = "audio-hardware")))]
    let committed_tx = None;
    let next_active_tx = match committed_tx {
        Some(tx) => tx,
        None => active_tx_for_slot(channel, ctx.world_model.as_ref()).await,
    };
    if let Err(error) = ctx.active_tx_tx.send(next_active_tx) {
        log::warn!(
            "[{}] ActiveTx update failed {:?} -> {:?}: {}",
            utc_timestamp_ms(),
            previous_active_tx,
            next_active_tx,
            error
        );
    } else {
        log::info!(
            "[{}] ActiveTx: {:?} -> {:?}",
            utc_timestamp_ms(),
            previous_active_tx,
            next_active_tx
        );
    }

    let resolve = resolve_press_context(channel, ctx.world_model.as_ref());
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    let press_context = match &state.tagged_radio {
        Some(snapshot) => snapshot.clone(),
        None => resolve.await,
    };
    #[cfg(not(all(any(windows, target_os = "macos"), feature = "audio-hardware")))]
    let press_context = resolve.await;
    let bridge_context = press_context.bridge_context;
    let radio_ctx = press_context.radio_ctx;
    let has_listener = press_context.has_listener;

    log::info!(
        "[{}] PTT Pressed: context resolved channel={:?} freq={} listener={}",
        utc_timestamp_ms(),
        channel,
        bridge_context
            .frequency_mhz
            .map(|f| format!("{:.3}", f))
            .unwrap_or_else(|| "none".to_string()),
        has_listener
    );

    if !has_listener {
        ctx.event_sink
            .emit_overlay("No listener on this frequency", Some(3000));
        log::warn!(
            "[{}] PTT Pressed: no listener on freq={}, skipping stream start",
            utc_timestamp_ms(),
            bridge_context
                .frequency_mhz
                .map(|f| format!("{:.3}", f))
                .unwrap_or_else(|| "unknown".to_string())
        );
        return;
    }

    if let Some(ref rctx) = radio_ctx {
        let press_outcome = ctx.speech_handle.press(rctx.clone()).await;
        match press_outcome {
            PttPressOutcome::SessionStarted {
                recipient_class,
                session_id,
            } => {
                log::info!(
                    "[{}] Vosk session started class={recipient_class} session_id={session_id}",
                    utc_timestamp_ms()
                );

                let channel_name = bridge_context
                    .radio_name
                    .clone()
                    .unwrap_or_else(|| format!("{channel:?}"));
                ctx.session_event_coordinator
                    .register_voice_trace(session_id.clone(), session_id.clone());
                ctx.session_event_coordinator.emit_voice_session_begin(
                    session_id.clone(),
                    channel_name.clone(),
                    ptt_start_ms,
                );

                let session_state = PttSessionState::new(session_id.clone(), channel_name);
                let terminal_state =
                    std::sync::Arc::new(parking_lot::Mutex::new(PttSessionTerminalState::Active));

                let partials_open = state
                    .local_only
                    .then(|| std::sync::Arc::new(parking_lot::Mutex::new(true)));
                let partials_task = spawn_partials_task(
                    ctx.speech_handle.clone(),
                    PartialPublication {
                        open: partials_open.clone(),
                        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
                        epoch: state.partial_epoch.clone(),
                        #[cfg(all(
                            test,
                            any(windows, target_os = "macos"),
                            feature = "audio-hardware"
                        ))]
                        before_partial: state.before_partial.take(),
                    },
                    ctx.session_event_coordinator.clone(),
                    ctx.overlay_tx.clone(),
                    ctx.feedback_tx.clone(),
                    session_id.clone(),
                );

                let backpressure_task = spawn_backpressure_task(
                    ctx.audio_capture.clone(),
                    ctx.event_sink.clone(),
                    ctx.overlay_tx.clone(),
                    ctx.feedback_tx.clone(),
                    session_id.clone(),
                    state.last_backpressure_feedback_at.clone(),
                );

                let timeout_feedback_task = spawn_timeout_feedback_task(
                    ctx.speech_handle.clone(),
                    ctx.event_sink.clone(),
                    ctx.overlay_tx.clone(),
                    ctx.feedback_tx.clone(),
                    session_id,
                    terminal_state.clone(),
                    #[cfg(test)]
                    state.allow_timeout_watcher.clone(),
                );

                state.active_session = Some(PttSession {
                    press_binding: press_context.binding,
                    session_state,
                    channel,
                    ptt_start_ms,
                    partials_task,
                    partials_open,
                    backpressure_task,
                    timeout_feedback_task,
                    terminal_state,
                });
            }
            PttPressOutcome::UnmappedCategory { category } => {
                log::debug!(
                    "[{}] Vosk skipped: unmapped category {category:?}",
                    utc_timestamp_ms()
                );
            }
            PttPressOutcome::Error(e) => {
                log::warn!("[{}] Vosk start failed: {e}", utc_timestamp_ms());
                emit_press_error_feedback_with_cooldown(
                    ctx.event_sink.as_ref(),
                    &ctx.overlay_tx,
                    &ctx.feedback_tx,
                    &mut state.last_error_feedback_at,
                    &e,
                );
            }
        }
    }

    if tagged_radio {
        return;
    }
    if state.local_only {
        if radio_ctx.is_some() && !preroll_samples.is_empty() {
            let _ = ctx.speech_handle.push_audio_chunk_24k(&preroll_samples);
        }
        if let Some(mut chunks) = ctx.audio_capture.take_chunk_receiver() {
            let (stop, mut stopped) = tokio::sync::oneshot::channel();
            let capture = ctx.audio_capture.clone();
            let speech = ctx.speech_handle.clone();
            let task = tokio::spawn(async move {
                loop {
                    tokio::select! {
                        biased;
                        _ = &mut stopped => break,
                        samples = chunks.recv() => match samples {
                            Some(samples) if capture.allows_capture() => {
                                let _ = speech.push_audio_chunk_24k(&samples);
                            }
                            _ => break,
                        },
                    }
                }
                capture.return_chunk_receiver(chunks);
            });
            state.local_capture = Some((Some(stop), task));
        }
        return;
    }

    {
        let mut client = ctx.bridge_client.lock().await;
        if client
            .publish_capture(|| {
                if radio_ctx.is_some() && !preroll_samples.is_empty() {
                    let _ = ctx.speech_handle.push_audio_chunk_24k(&preroll_samples);
                }
            })
            .is_none()
        {
            return;
        }
        client.start_capture();
    }

    let should_connect = {
        let mut client = ctx.bridge_client.lock().await;
        if client.is_connected_and_alive() {
            false
        } else {
            client.mark_disconnected();
            true
        }
    };

    if should_connect {
        BridgeClient::connect_in_background(&ctx.bridge_client).await;
    }

    {
        let mut client = ctx.bridge_client.lock().await;
        if client.is_connected_and_alive() {
            match client.prepare_start_audio_streaming(Some(bridge_context), preroll, ptt_start_ms)
            {
                Ok((control_tx, command)) => {
                    let Some(sent) = client.publish_capture_control(&control_tx, command) else {
                        return;
                    };
                    if let Err(error) = sent {
                        client.mark_disconnected();
                        log::warn!(
                            "[{}] BridgeClient: start_audio_streaming send failed: {}",
                            utc_timestamp_ms(),
                            error
                        );
                    } else {
                        log::info!("[{}] PTT Pressed: WS streaming started", utc_timestamp_ms());
                    }
                }
                Err(error) => {
                    log::debug!(
                        "[{}] BridgeClient: WS not ready, Vosk-only mode: {}",
                        utc_timestamp_ms(),
                        error
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::session::{PttMutableState, PttSession, PttSessionTerminalState};
    use super::super::test_support::{
        make_test_context, make_test_context_with_config, setup_comms_for_jester,
        FailableStubBackend, TestContextConfig,
    };
    use super::*;
    use crate::ux_events::PttSessionState;
    use crate::SessionOwner;
    use parking_lot::Mutex as ParkingMutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    #[tokio::test]
    async fn managed_rio_startup_preconnects_audio_for_first_tx4() {
        use super::super::release::handle_released;
        use super::super::test_support::make_dispatcher;
        use crate::supervisor::{
            ProcessManager, ProcessState, ProcessStatus, RioPreferences, RioVoiceState,
            RioVoiceStatus,
        };
        use futures_util::StreamExt;
        use kiki_core::config_registry::NetworkConfig;
        use tokio::time::timeout;
        use tokio_tungstenite::tungstenite::Message;

        let (ctx, _handles) = make_test_context();
        let dispatcher = make_dispatcher(&ctx);
        let mut state = PttMutableState::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        ctx.bridge_client
            .lock()
            .await
            .set_test_connect_url(format!("ws://{}", listener.local_addr().unwrap()));
        let process = ProcessManager::new(".".into(), NetworkConfig::default()).unwrap();
        process.attach_managed_capture(&ctx.bridge_client);
        let status = ProcessStatus {
            name: "Rio".into(),
            state: ProcessState::Running,
            pid: None,
            uptime_seconds: None,
            rio_voice: Some(RioVoiceStatus {
                launch: "fixture-launch".into(),
                provider: RioPreferences::default().provider,
                state: RioVoiceState::WaitingForAudio,
            }),
        };
        process.warm_managed_capture(&status).await;
        assert!(!ctx.audio_capture.is_running());
        assert!(!ctx
            .bridge_client
            .lock()
            .await
            .capture_ready_for("fixture-launch"));
        let (tcp, _) = timeout(Duration::from_secs(3), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut receiver = tokio_tungstenite::accept_async(tcp).await.unwrap();
        timeout(Duration::from_secs(3), async {
            while !ctx
                .bridge_client
                .lock()
                .await
                .capture_ready_for("fixture-launch")
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        handle_pressed(&ctx, PttTxSlot::TX4, &mut state, None).await;
        handle_released(&ctx, &dispatcher, PttTxSlot::TX4, &mut state).await;
        timeout(Duration::from_secs(3), async {
            let Some(Ok(Message::Text(begin))) = receiver.next().await else {
                panic!("missing Begin")
            };
            let begin: serde_json::Value = serde_json::from_str(&begin).unwrap();
            assert_eq!(begin["type"], "ptt_start");
            loop {
                let Some(Ok(Message::Binary(frame))) = receiver.next().await else {
                    panic!("missing final frame")
                };
                if kiki_dcs::transport::binary_audio::decode(&frame)
                    .unwrap()
                    .is_final
                {
                    break;
                }
            }
        })
        .await
        .unwrap();
        ctx.bridge_client
            .lock()
            .await
            .select_managed_launch(Some("next-launch"));
        assert!(!ctx
            .bridge_client
            .lock()
            .await
            .capture_ready_for("next-launch"));
    }

    struct DropSignal {
        dropped: Arc<AtomicBool>,
    }

    impl Drop for DropSignal {
        fn drop(&mut self) {
            self.dropped.store(true, Ordering::SeqCst);
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn audio_start_failure_emits_audio_capture_failed() {
        let (ctx, handles) = make_test_context();
        let mut state = PttMutableState::default();
        handles.audio_source.set_start_should_fail(true);

        handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;

        let events = handles.event_sink.events();
        assert!(!events.is_empty());
        assert_eq!(events[0].0, "ux-event");
        assert_eq!(
            events[0].1.get("kind").and_then(|v| v.as_str()),
            Some("audio_capture_failed")
        );
        assert!(state.active_session.is_none());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn no_listener_returns_early_with_overlay() {
        let (ctx, handles) = make_test_context();
        let mut state = PttMutableState::default();

        handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;

        let overlay_events: Vec<_> = handles
            .event_sink
            .events()
            .into_iter()
            .filter(|(ch, _)| ch == "overlay-trigger")
            .collect();
        assert!(!overlay_events.is_empty());
        assert!(overlay_events[0]
            .1
            .get("message")
            .and_then(|v| v.as_str())
            .is_some_and(|msg| msg.contains("No listener")));
        assert!(state.active_session.is_none());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn session_owner_guard_rejects_press() {
        let (ctx, handles) = make_test_context();
        let mut state = PttMutableState::default();
        {
            let mut owner = ctx.session_owner.lock();
            *owner = SessionOwner::Test(kiki_speech::RecipientClass::Carrier);
        }

        handle_pressed(&ctx, PttTxSlot::TX4, &mut state, None).await;

        assert!(handles.event_sink.events().is_empty());
        assert!(state.active_session.is_none());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tx1_press_starts_session_when_comms_are_present() {
        let (ctx, _handles) = make_test_context();
        setup_comms_for_jester(&ctx).await;
        let mut state = PttMutableState::default();

        handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;

        assert!(state.active_session.is_some());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn stale_session_is_aborted_before_new_press() {
        let (ctx, _handles) = make_test_context();
        let partials_dropped = Arc::new(AtomicBool::new(false));
        let backpressure_dropped = Arc::new(AtomicBool::new(false));
        let timeout_dropped = Arc::new(AtomicBool::new(false));

        let partials_guard = DropSignal {
            dropped: partials_dropped.clone(),
        };
        let backpressure_guard = DropSignal {
            dropped: backpressure_dropped.clone(),
        };
        let timeout_guard = DropSignal {
            dropped: timeout_dropped.clone(),
        };

        let stale_partials = tokio::spawn(async {
            let _guard = partials_guard;
            tokio::time::sleep(Duration::from_secs(3600)).await;
        });
        let stale_backpressure = tokio::spawn(async {
            let _guard = backpressure_guard;
            tokio::time::sleep(Duration::from_secs(3600)).await;
        });
        let stale_timeout = tokio::spawn(async {
            let _guard = timeout_guard;
            tokio::time::sleep(Duration::from_secs(3600)).await;
        });

        let mut state = PttMutableState {
            active_session: Some(PttSession {
                press_binding: None,
                session_state: PttSessionState::new(
                    "stale-session".to_string(),
                    "stale-channel".to_string(),
                ),
                channel: PttTxSlot::TX1,
                ptt_start_ms: 0,
                partials_task: stale_partials,
                partials_open: None,
                backpressure_task: stale_backpressure,
                timeout_feedback_task: stale_timeout,
                terminal_state: Arc::new(ParkingMutex::new(PttSessionTerminalState::Active)),
            }),
            ..Default::default()
        };

        handle_pressed(&ctx, PttTxSlot::TX4, &mut state, None).await;

        let observed = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if partials_dropped.load(Ordering::SeqCst)
                    && backpressure_dropped.load(Ordering::SeqCst)
                    && timeout_dropped.load(Ordering::SeqCst)
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;

        assert!(
            observed.is_ok(),
            "stale session tasks should be aborted and dropped"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn backend_press_error_does_not_start_session() {
        let config = TestContextConfig {
            backend: Box::new(FailableStubBackend::new(true)),
            ..Default::default()
        };
        let (ctx, _handles) = make_test_context_with_config(config);
        setup_comms_for_jester(&ctx).await;
        let mut state = PttMutableState::default();

        handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;

        assert!(state.active_session.is_none());
    }
}
