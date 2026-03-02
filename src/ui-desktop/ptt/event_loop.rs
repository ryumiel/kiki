//! PTT event loop — receives PTT press/release events and orchestrates audio
//! capture, speech recognition, bridge streaming, and intent dispatch.
//!
//! Extracted from `main.rs` setup() to keep the application entry point focused
//! on Tauri wiring.

use crate::audio::{AudioLane, AudioMixer, AudioSource, SfxBank, SfxId};
use crate::bridge::stream::BridgeClient;
use crate::ux_events::{
    emit_recognition_ux_events, AudioBackpressurePayload, AudioCaptureFailedPayload,
    PttSessionBeginPayload, PttSessionEndPayload, PttSessionState, RecognitionPartialPayload,
    UxEventSink,
};
use crate::SessionOwner;

use naval_aviation_core::{
    contracts::{CONTRACT_VERSION, OverlayPayload, OverlaySeverity},
    speech::{
        actor::{SessionTerminalCause, SpeechHandle},
        ptt_dispatcher::PttDispatcher,
        PttPressOutcome,
    },
    world_model::{ActiveTx, WorldModel},
    CoreRuntime,
};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};
use super::channel::{PttChannelContext, RecipientType};
use super::{PttEvent, PttHandler, PttTxSlot};
use tokio::sync::{broadcast, watch, Mutex as TokioMutex, RwLock};
use tokio::task::JoinHandle;

/// Mutable state carried across the PTT press/release lifecycle.
///
/// `active_session` holds per-session state (created on press, consumed on
/// release). Cross-session fields persist across press/release cycles.
#[derive(Default)]
pub(crate) struct PttMutableState {
    // ── Per-session (atomic: created on press, consumed on release) ──────
    /// The active PTT session, if any. `None` when idle.
    pub(crate) active_session: Option<PttSession>,

    // ── Cross-session (persist across press/release cycles) ─────────────
    // These fields are only mutated by `handle_ptt_pressed` (and the
    // spawned backpressure task for `last_backpressure_feedback_at`).
    // `handle_ptt_released` does not read or write them.
    /// Rate-limits overlay + SFX on repeated PTT errors (30 s window).
    pub(crate) last_error_feedback_at: Option<Instant>,
    /// Cross-session cooldown for backpressure alerts (10 s).
    /// Uses `Arc<Mutex<…>>` because it is cloned into the spawned
    /// backpressure monitor task.
    pub(crate) last_backpressure_feedback_at: Arc<Mutex<Option<Instant>>>,
}

/// Per-session state created on a successful PTT press and consumed atomically
/// on release. Groups the correlation state and background tasks that belong
/// to a single PTT session.
///
/// Created in `handle_ptt_pressed` on `PttPressOutcome::SessionStarted`.
/// Consumed in `handle_ptt_released` via `state.active_session.take()`.
#[derive(Debug)]
pub(crate) struct PttSession {
    /// Session ID + channel name for begin/end event correlation.
    pub(crate) session_state: PttSessionState,
    /// The TX slot that was pressed. Not currently read, but captures
    /// press-time metadata for future channel-consistency assertions.
    #[allow(dead_code)]
    pub(crate) channel: PttTxSlot,
    /// Epoch timestamp when PTT was pressed (ms). Not currently read,
    /// but available for future latency calculations from press time.
    #[allow(dead_code)]
    pub(crate) ptt_start_ms: u64,
    /// Background task forwarding partial transcripts to the frontend.
    pub(crate) partials_task: JoinHandle<()>,
    /// Background task polling audio drop counters for backpressure detection.
    pub(crate) backpressure_task: JoinHandle<()>,
    /// Background task listening for authoritative speech terminal signals.
    pub(crate) timeout_feedback_task: JoinHandle<()>,
    /// Per-session terminal state machine (exactly-once semantics).
    pub(crate) terminal_state: Arc<Mutex<PttSessionTerminalState>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PttSessionTerminalState {
    /// Session is active and has not yet reached a terminal outcome.
    Active,
    /// Session timed out in speech actor and timeout feedback has been emitted.
    TimedOutFinalized,
    /// Session finalized via normal/manual release path.
    ReleasedFinalized,
    /// Session finalized due to an internal release-path error.
    ErrorFinalized,
}

/// Bundles all the Arc-cloned handles that the PTT event loop captures.
pub(crate) struct PttEventLoopContext {
    pub ptt_handler: Arc<PttHandler>,
    pub bridge_client: Arc<TokioMutex<BridgeClient>>,
    pub audio_capture: Arc<dyn AudioSource>,
    pub audio_mixer: Arc<Mutex<AudioMixer>>,
    pub sfx_bank: Arc<Mutex<SfxBank>>,
    pub event_sink: Arc<dyn UxEventSink>,
    pub world_model: Arc<RwLock<WorldModel>>,
    pub core_runtime: Arc<RwLock<CoreRuntime>>,
    pub active_tx_tx: watch::Sender<ActiveTx>,
    pub speech_handle: Arc<SpeechHandle>,
    pub session_owner: Arc<Mutex<SessionOwner>>,
    pub overlay_tx: broadcast::Sender<OverlayPayload>,
}

/// Run the PTT event loop. This function never returns under normal operation;
/// it loops forever, processing PTT press/release events from the joystick
/// listener.
pub(crate) async fn run_ptt_event_loop(ctx: PttEventLoopContext) {
    let ptt_events = ctx.ptt_handler.get_event_rx();
    let dispatcher = PttDispatcher::new(ctx.core_runtime.clone(), ctx.world_model.clone(), "cli");
    let mut state = PttMutableState::default();

    loop {
        let (event, drained_count, recv_wait) = {
            let mut rx = ptt_events.lock().await;
            let recv_started_at = Instant::now();
            let first_event = rx.recv().await;
            let recv_wait = recv_started_at.elapsed();

            let Some(mut event) = first_event else {
                break;
            };

            let mut drained = 0u32;
            while let Ok(next) = rx.try_recv() {
                event = next;
                drained = drained.saturating_add(1);
            }

            (event, drained, recv_wait)
        };

        if drained_count > 0 {
            log::warn!(
                "[{}] PTT EventLoop: coalesced {} stale events, processing final {:?}",
                utc_timestamp_ms(),
                drained_count,
                event
            );
        }

        log::info!(
            "[{}] PTT EventLoop: received {:?} (recv_wait_ms={}, queue_event_age_ms=unknown)",
            utc_timestamp_ms(),
            event,
            recv_wait.as_millis()
        );

        match event {
            PttEvent::Pressed(channel) => {
                handle_ptt_pressed(&ctx, channel, &mut state).await;
            }
            PttEvent::Released(channel) => {
                handle_ptt_released(&ctx, &dispatcher, channel, &mut state).await;
            }
        }
    }
}

// ── Press handling ──────────────────────────────────────────────────────────

async fn handle_ptt_pressed(
    ctx: &PttEventLoopContext,
    channel: PttTxSlot,
    state: &mut PttMutableState,
) {
    // Abort any stale session from a previous press (guard against rapid
    // press/press without intervening release).
    if let Some(stale) = state.active_session.take() {
        stale.partials_task.abort();
        stale.backpressure_task.abort();
        stale.timeout_feedback_task.abort();
    }
    // Guard: skip if a test session owns the pipeline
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

    if !ctx.audio_capture.is_running() {
        match ctx.audio_capture.start(None) {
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
                    serde_json::to_value(AudioCaptureFailedPayload::new(error.to_string())).unwrap(),
                );
                return;
            }
        }
    }

    // Drain stale audio chunks before capturing preroll
    log::debug!(
        "[{}] PTT Pressed: draining pending chunks...",
        utc_timestamp_ms()
    );
    ctx.audio_capture.drain_pending_chunks();
    log::debug!(
        "[{}] PTT Pressed: drain complete, capturing preroll",
        utc_timestamp_ms()
    );
    let preroll_samples = ctx.audio_capture.on_ptt_press();
    let ptt_start_ms = utc_timestamp_epoch_ms();
    let preroll: Vec<u8> = preroll_samples
        .iter()
        .flat_map(|s| s.to_le_bytes())
        .collect();
    if let Some(ptt_sfx) = ctx.sfx_bank.lock().get(SfxId::PttPushed) {
        ctx.audio_mixer
            .lock()
            .play_oneshot(AudioLane::Sfx, ptt_sfx);
    }
    log::info!(
        "[{}] PTT Pressed: on_ptt_press captured preroll_samples={}",
        utc_timestamp_ms(),
        preroll_samples.len()
    );

    let previous_active_tx = *ctx.active_tx_tx.borrow();
    let next_active_tx = active_tx_for_slot(channel);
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

    // Resolve context for ALL TX slots (Vosk-first)
    let (bridge_context, radio_ctx): (
        PttChannelContext,
        Option<naval_aviation_core::world_model::RadioContext>,
    ) = match channel {
        PttTxSlot::TX1 | PttTxSlot::TX2 | PttTxSlot::TX3 => {
            let radio_index = match channel {
                PttTxSlot::TX1 => 0usize,
                PttTxSlot::TX2 => 1,
                PttTxSlot::TX3 => 2,
                _ => unreachable!(),
            };
            let rctx = {
                let model: tokio::sync::RwLockReadGuard<'_, WorldModel> =
                    ctx.world_model.read().await;
                model.resolve_radio_context(radio_index)
            };
            let bridge_ctx = PttChannelContext {
                channel,
                radio_name: rctx.radio_name.clone(),
                frequency_mhz: rctx.frequency_mhz,
                recipient: rctx.recipient.clone(),
                recipient_category: rctx.recipient_category.clone(),
                recipient_type: if rctx.is_intercom { RecipientType::Ics } else { RecipientType::Radio },
            };
            (bridge_ctx, Some(rctx))
        }
        PttTxSlot::TX4 => {
            use naval_aviation_core::world_model::RadioContext;
            let sys_ctx = RadioContext {
                radio_index: 0,
                radio_name: None,
                frequency_mhz: None,
                player_callsign: None,
                recipient: Some("Jarvis".to_string()),
                recipient_category: Some("System".to_string()),
                recipients_on_frequency: vec![("Jarvis".to_string(), "System".to_string())],
                is_intercom: false,
            };
            (create_stub_channel_context(channel), Some(sys_ctx))
        }
    };
    let has_listener = match (&bridge_context.recipient_type, &radio_ctx) {
        (RecipientType::Radio | RecipientType::Ics, Some(rctx)) => rctx.has_listener(),
        _ => has_listener_stub(&bridge_context),
    };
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
        ctx.event_sink.emit_overlay(
            "No listener on this frequency",
            Some(3000),
        );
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

    // Start Vosk session for all channels that have a radio context.
    if let Some(ref rctx) = radio_ctx {
        let press_outcome = ctx.speech_handle.press(rctx.clone()).await;
        match press_outcome {
            PttPressOutcome::SessionStarted { recipient_class, session_id } => {
                log::info!(
                    "[{}] Vosk session started class={recipient_class} session_id={session_id}",
                    utc_timestamp_ms()
                );
                // Emit ptt_session_begin and store transient session state.
                let channel_name = bridge_context
                    .radio_name
                    .clone()
                    .unwrap_or_else(|| format!("{channel:?}"));
                ctx.event_sink.emit_ux_event(
                    "ptt-session",
                    serde_json::to_value(PttSessionBeginPayload::new(&session_id, &channel_name, ptt_start_ms)).unwrap(),
                );
                let session_state = PttSessionState::new(
                    session_id.clone(),
                    channel_name,
                );
                let terminal_state = Arc::new(Mutex::new(PttSessionTerminalState::Active));
                // Spawn background task that forwards partial transcripts to the frontend.
                let mut partial_rx = ctx.speech_handle.subscribe_partials();
                let event_sink = ctx.event_sink.clone();
                let session_id_for_task = session_id.clone();
                let overlay_tx_for_partials = ctx.overlay_tx.clone();
                let partials_task = tokio::spawn(async move {
                    while let Ok(()) = partial_rx.changed().await {
                        let text_opt = partial_rx.borrow().clone();
                        if let Some(text) = text_opt {
                            let payload = RecognitionPartialPayload::new(
                                session_id_for_task.clone(),
                                text.clone(),
                            );
                            event_sink.emit_ux_event("recognition-partial", serde_json::to_value(&payload).unwrap());
                            let _ = overlay_tx_for_partials.send(OverlayPayload::Subtitle {
                                version: CONTRACT_VERSION.to_string(),
                                text: format!("[Recognizing] {}", text),
                                severity: Some(OverlaySeverity::Info),
                                trace_id: Some(session_id_for_task.clone()),
                            });
                        }
                    }
                    // watch channel closed — session ended
                });

                // Spawn backpressure monitor — polls drop counters every 200 ms.
                let backpressure_task = {
                    let audio_capture = ctx.audio_capture.clone();
                    let event_sink = ctx.event_sink.clone();
                    let overlay_tx = ctx.overlay_tx.clone();
                    let sfx_bank = ctx.sfx_bank.clone();
                    let audio_mixer = ctx.audio_mixer.clone();
                    let session_id_for_bp = session_id.clone();
                    let last_bp_feedback = state.last_backpressure_feedback_at.clone();

                    tokio::spawn(async move {
                        run_backpressure_monitor(
                            audio_capture,
                            event_sink,
                            overlay_tx,
                            sfx_bank,
                            audio_mixer,
                            session_id_for_bp,
                            last_bp_feedback,
                        )
                        .await;
                        // If the monitor exits unexpectedly (should only exit via abort),
                        // log it so we notice in diagnostics.
                        log::error!("[audio-backpressure] monitor task exited unexpectedly");
                    })
                };

                // Spawn timeout terminal monitor — listens for authoritative timeout
                // signal from the speech actor and emits immediate timeout UX.
                let timeout_feedback_task = {
                    let mut terminal_rx = ctx.speech_handle.subscribe_session_terminal_events();
                    let event_sink = ctx.event_sink.clone();
                    let overlay_tx = ctx.overlay_tx.clone();
                    let sfx_bank = ctx.sfx_bank.clone();
                    let audio_mixer = ctx.audio_mixer.clone();
                    let session_id_for_timeout = session_id.clone();
                    let terminal_state_for_timeout = terminal_state.clone();

                    tokio::spawn(async move {
                        while let Ok(()) = terminal_rx.changed().await {
                            let event_opt = terminal_rx.borrow().clone();
                            let Some(event) = event_opt else {
                                continue;
                            };
                            if event.session_id != session_id_for_timeout
                                || event.terminal_cause != SessionTerminalCause::Timeout
                            {
                                continue;
                            }

                            let should_emit = {
                                let mut state = terminal_state_for_timeout.lock();
                                if *state == PttSessionTerminalState::Active {
                                    *state = PttSessionTerminalState::TimedOutFinalized;
                                    true
                                } else {
                                    false
                                }
                            };

                            if !should_emit {
                                continue;
                            }

                            let propagation_delay = Instant::now()
                                .saturating_duration_since(event.occurred_at);
                            if propagation_delay > Duration::from_millis(150) {
                                log::warn!(
                                    "[ptt-timeout] delayed timeout UX propagation: {}ms session={}",
                                    propagation_delay.as_millis(),
                                    session_id_for_timeout
                                );
                            }

                            emit_timeout_feedback(
                                event_sink.as_ref(),
                                &overlay_tx,
                                &sfx_bank,
                                &audio_mixer,
                                Some(session_id_for_timeout.clone()),
                            );
                            break;
                        }
                    })
                };

                state.active_session = Some(PttSession {
                    session_state,
                    channel,
                    ptt_start_ms,
                    partials_task,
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

                // Rate-limit overlay + SFX to avoid VR spam
                let now = Instant::now();
                let should_feedback = state.last_error_feedback_at
                    .is_none_or(|t| now.duration_since(t) > Duration::from_secs(30));

                if should_feedback {
                    state.last_error_feedback_at = Some(now);

                    let msg = format!("[Speech Error] {e}");

                    // VR overlay (broadcast channel)
                    let _ = ctx.overlay_tx.send(OverlayPayload::Subtitle {
                        version: CONTRACT_VERSION.to_string(),
                        text: msg.clone(),
                        severity: Some(OverlaySeverity::Error),
                        trace_id: None,
                    });

                    // Desktop overlay (Tauri frontend)
                    ctx.event_sink.emit_overlay(&msg, Some(5_000));

                    // Audible error tone
                    if let Some(sfx) = ctx.sfx_bank.lock().get(SfxId::Error) {
                        ctx.audio_mixer.lock().play_oneshot(AudioLane::Sfx, sfx);
                    }
                }
            }
        }
    }

    // Feed preroll samples to Vosk so early speech is not lost
    if radio_ctx.is_some() && !preroll_samples.is_empty() {
        let _ = ctx.speech_handle.push_audio_chunk_24k(&preroll_samples);
    }

    // Start audio capture producer (feeds Vosk via chunk_observer)
    {
        let mut client = ctx.bridge_client.lock().await;
        client.start_capture();
    }

    // Background WS connect (non-blocking, optional for agent fallback path)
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
        log::info!(
            "[Bridge] Not connected — initiating background connection to ws://localhost:8080/audio"
        );
        let bridge_for_ws = ctx.bridge_client.clone();
        tokio::spawn(async move {
            match BridgeClient::connect_ws("ws://localhost:8080/audio").await {
                Ok((control_tx, audio_tx, writer_handle)) => {
                    let mut client = bridge_for_ws.lock().await;
                    if client.is_connected_and_alive() {
                        writer_handle.abort();
                    } else {
                        client.install_writer(control_tx, audio_tx, writer_handle);
                    }
                }
                Err(e) => log::warn!("[Bridge] Background WS connect failed: {e}"),
            }
        });
    }

    // Optionally send WS start command if already connected (non-blocking)
    {
        let mut client = ctx.bridge_client.lock().await;
        if client.is_connected_and_alive() {
            match client.prepare_start_audio_streaming(
                Some(bridge_context),
                preroll,
                ptt_start_ms,
            ) {
                Ok((control_tx, command)) => {
                    if let Err(error) = control_tx.try_send(command) {
                        client.mark_disconnected();
                        log::warn!(
                            "[{}] BridgeClient: start_audio_streaming send failed: {}",
                            utc_timestamp_ms(),
                            error
                        );
                    } else {
                        log::info!(
                            "[{}] PTT Pressed: WS streaming started",
                            utc_timestamp_ms()
                        );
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

// ── Release handling ────────────────────────────────────────────────────────

async fn handle_ptt_released(
    ctx: &PttEventLoopContext,
    dispatcher: &PttDispatcher,
    channel: PttTxSlot,
    state: &mut PttMutableState,
) {
    let release_start = Instant::now();

    // Abort tasks immediately (tokio abort is cooperative but prompt); handles
    // remain in the session until `.take()` at session-end.
    if let Some(ref session) = state.active_session {
        session.partials_task.abort();
        session.backpressure_task.abort();
        session.timeout_feedback_task.abort();
    }
    // Capture release timestamp early for accuracy; emission is deferred
    // until after recognition/dispatch UX events so the frontend sees the
    // correct ordering (recognition events before session-end).
    let ptt_end_ms = utc_timestamp_epoch_ms();
    log::info!(
        "[{}] PTT Released: begin channel={:?}",
        utc_timestamp_ms(),
        channel
    );

    if let Some(sfx) = ctx.sfx_bank.lock().get(SfxId::PttReleased) {
        ctx.audio_mixer
            .lock()
            .play_oneshot(AudioLane::Sfx, sfx);
    }

    let remaining_samples = {
        let mut client = ctx.bridge_client.lock().await;
        let samples = client.stop_capture();
        client.send_final_frame(&samples);
        samples
    };

    if !remaining_samples.is_empty() {
        let _ = ctx.speech_handle.push_audio_chunk_24k(&remaining_samples);
    }

    let t0 = release_start.elapsed(); // after release overhead

    // Guard: if no session was started (e.g. audio capture failed on press),
    // skip recognition/dispatch but still clear ActiveTx.
    if state.active_session.is_none() {
        log::warn!(
            "[{}] PTT Released: no active session — skipping release/dispatch",
            utc_timestamp_ms()
        );
        // Clear ActiveTx so the UI returns to idle state.
        let previous_active_tx = *ctx.active_tx_tx.borrow();
        if let Err(error) = ctx.active_tx_tx.send(ActiveTx::None) {
            log::warn!(
                "[{}] ActiveTx update failed {:?} -> {:?}: {}",
                utc_timestamp_ms(),
                previous_active_tx,
                ActiveTx::None,
                error
            );
        } else {
            log::info!(
                "[{}] ActiveTx: {:?} -> {:?}",
                utc_timestamp_ms(),
                previous_active_tx,
                ActiveTx::None
            );
        }
        return;
    }

    // Resolve release context for all TX slots
    let release_ctx = match channel {
        PttTxSlot::TX1 | PttTxSlot::TX2 | PttTxSlot::TX3 => {
            let radio_index = match channel {
                PttTxSlot::TX1 => 0usize,
                PttTxSlot::TX2 => 1,
                PttTxSlot::TX3 => 2,
                _ => unreachable!(),
            };
            let model: tokio::sync::RwLockReadGuard<'_, WorldModel> =
                ctx.world_model.read().await;
            let rctx = model.resolve_radio_context(radio_index);
            drop(model);
            Some(rctx)
        }
        PttTxSlot::TX4 => {
            // SystemAgent: skip Vosk recognition
            None
        }
    };

    if let Some(ref rctx) = release_ctx {
        log::info!(
            "[{}] PTT Released: context resolved channel={:?} freq={}",
            utc_timestamp_ms(),
            channel,
            rctx.frequency_mhz
                .map(|f| format!("{:.3}", f))
                .unwrap_or_else(|| "none".to_string())
        );
    }

    // Track release-to-completion latency for the radio voice pipeline.
    // TX4 (SystemAgent) sessions skip this — no voice pipeline.
    let mut release_had_error = false;
    let total_release_ms = if let Some(radio_ctx) = release_ctx {
        // Report drain-thread chunk drops to the speech actor before release
        // so it is included in SessionMetrics.dropped_capture_chunks.
        let capture_drops = ctx.audio_capture.dropped_drain_chunks();
        let capture_drops_16k = ctx.audio_capture.dropped_drain_chunks_16k();
        ctx.speech_handle.set_capture_drops(capture_drops, capture_drops_16k);

        let result = ctx.speech_handle.release().await;
        release_had_error = matches!(result, naval_aviation_core::speech::RecognitionResult::Error(_));
        let t1 = release_start.elapsed(); // after vosk finalize

        let outcome = dispatcher.dispatch(&result, &radio_ctx).await;
        let t2 = release_start.elapsed(); // after dispatch
        log::info!(
            "[{}] PTT dispatch outcome: {:?}",
            utc_timestamp_ms(),
            outcome
        );

        emit_recognition_ux_events(ctx.event_sink.as_ref(), &result, &outcome, &radio_ctx);

        // Emit session-end Subtitle overlay for VR display.
        use naval_aviation_core::speech::RecognitionResult;
        let session_id_for_overlay = match &result {
            RecognitionResult::Dispatched { session_id, .. }
            | RecognitionResult::DispatchedWithParameter { session_id, .. }
            | RecognitionResult::DispatchedStructured { session_id, .. } => {
                session_id.clone()
            }
            RecognitionResult::Fallback | RecognitionResult::Error(_) => None,
        };
        let (overlay_text, overlay_severity) = overlay_for_outcome(&outcome);
        let _ = ctx.overlay_tx.send(OverlayPayload::Subtitle {
            version: CONTRACT_VERSION.to_string(),
            text: overlay_text,
            severity: Some(overlay_severity),
            trace_id: session_id_for_overlay,
        });
        let t3 = release_start.elapsed(); // after ux emit

        // Compute differential sub-hop durations
        let release_overhead_ms = t0.as_millis();
        let vosk_ms = (t1 - t0).as_millis();
        let dispatch_ms = (t2 - t1).as_millis();
        let ux_ms = (t3 - t2).as_millis();
        let total_ms = t3.as_millis() as u64;

        // Session ID for log line
        let log_session_id = state.active_session
            .as_ref()
            .map(|s| s.session_state.session_id.as_str())
            .unwrap_or("unknown");

        // Primary developer diagnostic log — differential sub-hop breakdown
        log::info!(
            "[speech::latency] session={} total={}ms \
             release_overhead={}ms vosk_finalize={}ms dispatch={}ms ux_emit={}ms",
            log_session_id, total_ms,
            release_overhead_ms, vosk_ms, dispatch_ms, ux_ms,
        );

        // Budget check (tiered logging)
        use naval_aviation_core::speech::metrics::{LATENCY_BUDGET_MS, LATENCY_CRITICAL_MS};
        if total_ms > LATENCY_CRITICAL_MS {
            log::error!(
                "[speech::latency] CRITICAL: session={} release latency {}ms exceeds {}ms",
                log_session_id, total_ms, LATENCY_CRITICAL_MS
            );
        } else if total_ms > LATENCY_BUDGET_MS {
            log::warn!(
                "[speech::latency] session={} release latency {}ms exceeds {}ms budget",
                log_session_id, total_ms, LATENCY_BUDGET_MS
            );
        }

        Some(total_ms)
    } else {
        None // TX4/SystemAgent: no voice pipeline, no latency measurement
    };

    // Emit ptt_session_end AFTER recognition/dispatch events so frontend
    // sees the correct ordering (session-end is the final event).
    let timed_out = state
        .active_session
        .as_ref()
        .is_some_and(|s| *s.terminal_state.lock() == PttSessionTerminalState::TimedOutFinalized);

    if let Some(ref session) = state.active_session {
        let mut terminal_state = session.terminal_state.lock();
        if *terminal_state == PttSessionTerminalState::Active {
            *terminal_state = if release_had_error {
                PttSessionTerminalState::ErrorFinalized
            } else {
                PttSessionTerminalState::ReleasedFinalized
            };
        }
    }

    if let Some(session) = state.active_session.take() {
        let mut payload = PttSessionEndPayload::new(
            &session.session_state.session_id,
            &session.session_state.channel,
            ptt_end_ms,
            timed_out,
            Some(ctx.audio_capture.dropped_drain_chunks()),
            Some(ctx.audio_capture.dropped_drain_chunks_16k()),
        );
        if let Some(ms) = total_release_ms {
            payload = payload.with_latency(ms);
        }
        ctx.event_sink.emit_ux_event(
            "ptt-session",
            serde_json::to_value(payload).unwrap(),
        );
    }

    let previous_active_tx = *ctx.active_tx_tx.borrow();
    if let Err(error) = ctx.active_tx_tx.send(ActiveTx::None) {
        log::warn!(
            "[{}] ActiveTx update failed {:?} -> {:?}: {}",
            utc_timestamp_ms(),
            previous_active_tx,
            ActiveTx::None,
            error
        );
    } else {
        log::info!(
            "[{}] ActiveTx: {:?} -> {:?}",
            utc_timestamp_ms(),
            previous_active_tx,
            ActiveTx::None
        );
    }

    log::info!(
        "[{}] BridgeClient: stop_capture + final_frame complete",
        utc_timestamp_ms()
    );
}

// ── Backpressure monitor ────────────────────────────────────────────────────

/// Polls audio drop counters and emits backpressure feedback when the drop
/// rate exceeds the threshold. Extracted as a standalone function for testability.
async fn run_backpressure_monitor(
    audio_capture: Arc<dyn AudioSource>,
    event_sink: Arc<dyn UxEventSink>,
    overlay_tx: broadcast::Sender<OverlayPayload>,
    sfx_bank: Arc<Mutex<SfxBank>>,
    audio_mixer: Arc<Mutex<AudioMixer>>,
    session_id: String,
    last_feedback_at: Arc<Mutex<Option<Instant>>>,
) {
    /// Minimum chunk-drop delta per poll interval that triggers feedback.
    const BACKPRESSURE_DROP_THRESHOLD: u32 = 5;
    /// Polling interval for drop counter checks.
    const POLL_INTERVAL: Duration = Duration::from_millis(200);
    /// Cooldown between backpressure alerts.
    const FEEDBACK_COOLDOWN: Duration = Duration::from_secs(10);

    let mut prev_drops = audio_capture.dropped_drain_chunks();
    let mut prev_drops_16k = audio_capture.dropped_drain_chunks_16k();

    loop {
        tokio::time::sleep(POLL_INTERVAL).await;

        let cur_drops = audio_capture.dropped_drain_chunks();
        let cur_drops_16k = audio_capture.dropped_drain_chunks_16k();
        let delta = cur_drops.saturating_sub(prev_drops);
        let delta_16k = cur_drops_16k.saturating_sub(prev_drops_16k);
        prev_drops = cur_drops;
        prev_drops_16k = cur_drops_16k;

        // Trigger on worst-case delta across both channels — either channel
        // dropping chunks indicates system-wide backpressure.
        let max_delta = delta.max(delta_16k);
        if max_delta < BACKPRESSURE_DROP_THRESHOLD {
            continue;
        }

        // Check rate-limit (no .await — parking_lot::Mutex is appropriate)
        let now = Instant::now();
        {
            let mut last = last_feedback_at.lock();
            if last.is_some_and(|t| now.duration_since(t) < FEEDBACK_COOLDOWN) {
                continue;
            }
            *last = Some(now);
        }

        // Use 16 kHz delta for pilot-facing ms: this channel feeds Vosk,
        // so its drops directly affect voice command recognition quality.
        let lost_ms = delta_16k * 20;
        log::warn!(
            "[audio-backpressure] {} chunks dropped in last 200ms \
             (24k={delta}, 16k={delta_16k}, ~{lost_ms}ms lost) session={}",
            max_delta,
            session_id,
        );

        // 1. UX event for frontend (delta-primary, cumulative-secondary)
        let payload = AudioBackpressurePayload::new(
            session_id.clone(),
            delta,
            delta_16k,
            cur_drops,
            cur_drops_16k,
        );
        event_sink.emit_ux_event(
            "ux-event",
            serde_json::to_value(&payload)
                .expect("AudioBackpressurePayload must serialize"),
        );

        // 2. VR overlay (Warning severity — session still active)
        //    Pilot-friendly: milliseconds + clear action, no jargon.
        let msg = format!(
            "[Audio Lost] ~{}ms dropped — repeat your command",
            lost_ms,
        );
        let _ = overlay_tx.send(OverlayPayload::Subtitle {
            version: CONTRACT_VERSION.to_string(),
            text: msg.clone(),
            severity: Some(OverlaySeverity::Warning),
            trace_id: Some(session_id.clone()),
        });

        // 3. Desktop overlay
        event_sink.emit_overlay(&msg, Some(5_000));

        // 4. Error SFX
        if let Some(sfx) = sfx_bank.lock().get(SfxId::Error) {
            audio_mixer.lock().play_oneshot(AudioLane::Sfx, sfx);
        }
    }
}

fn emit_timeout_feedback(
    event_sink: &dyn UxEventSink,
    overlay_tx: &broadcast::Sender<OverlayPayload>,
    sfx_bank: &Arc<Mutex<SfxBank>>,
    audio_mixer: &Arc<Mutex<AudioMixer>>,
    trace_id: Option<String>,
) {
    let msg = "[Speech Timeout] Session timed out";
    let _ = overlay_tx.send(OverlayPayload::Subtitle {
        version: CONTRACT_VERSION.to_string(),
        text: msg.to_string(),
        severity: Some(OverlaySeverity::Warning),
        trace_id,
    });
    event_sink.emit_overlay(msg, Some(3_000));
    if let Some(sfx) = sfx_bank.lock().get(SfxId::Error) {
        audio_mixer.lock().play_oneshot(AudioLane::Sfx, sfx);
    }
}

// ── Helpers ─────────────────────────────────────────────────────────────────

/// Map a `DispatchOutcome` to the `(overlay_text, overlay_severity)` pair
/// used for the session-end Subtitle overlay.
///
/// Extracted from `handle_ptt_released` so tests can assert on the
/// production mapping rather than duplicating it.
pub(crate) fn overlay_for_outcome(
    outcome: &naval_aviation_core::speech::ptt_dispatcher::DispatchOutcome,
) -> (String, naval_aviation_core::contracts::OverlaySeverity) {
    use naval_aviation_core::contracts::OverlaySeverity;
    use naval_aviation_core::speech::ptt_dispatcher::DispatchOutcome;
    match outcome {
        DispatchOutcome::Dispatched { intent_id } => (
            format!("[Matched] {}", intent_id),
            OverlaySeverity::Info,
        ),
        DispatchOutcome::Blocked { intent_id, .. } => (
            format!("[Matched] {}", intent_id),
            OverlaySeverity::Info,
        ),
        DispatchOutcome::NoMatch | DispatchOutcome::AmbiguousRecipient { .. } => (
            "[No Match]".to_string(),
            OverlaySeverity::Warning,
        ),
        DispatchOutcome::Error(msg) => (
            format!("[Error] {}", msg),
            OverlaySeverity::Error,
        ),
    }
}

fn create_stub_channel_context(channel: PttTxSlot) -> PttChannelContext {
    match channel {
        PttTxSlot::TX4 => PttChannelContext {
            channel,
            radio_name: None,
            frequency_mhz: None,
            recipient: None,
            recipient_category: None,
            recipient_type: RecipientType::SystemAgent,
        },
        _ => PttChannelContext {
            channel,
            radio_name: None,
            frequency_mhz: None,
            recipient: None,
            recipient_category: None,
            recipient_type: RecipientType::Radio,
        },
    }
}

fn has_listener_stub(context: &PttChannelContext) -> bool {
    match context.recipient_type {
        RecipientType::SystemAgent => true,
        RecipientType::Radio | RecipientType::Ics => context.recipient.is_some(),
    }
}

fn utc_timestamp_ms() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn utc_timestamp_epoch_ms() -> u64 {
    chrono::Utc::now().timestamp_millis() as u64
}

fn active_tx_for_slot(channel: PttTxSlot) -> ActiveTx {
    match channel {
        PttTxSlot::TX1 => ActiveTx::Radio(0),
        PttTxSlot::TX2 => ActiveTx::Radio(1),
        PttTxSlot::TX3 => ActiveTx::Radio(2),
        PttTxSlot::TX4 => ActiveTx::None,
    }
}

#[cfg(test)]
#[path = "event_loop_tests.rs"]
mod event_loop_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use naval_aviation_core::contracts::{CONTRACT_VERSION, OverlayPayload, OverlaySeverity};
    use naval_aviation_core::speech::ptt_dispatcher::DispatchOutcome;
    use naval_aviation_core::speech::RecognitionResult;
    use tokio::sync::broadcast;

    // ── 4.3.1: recognition partial emits Subtitle overlay ───────────────────

    /// Verify that the partial overlay send produces a Subtitle payload with
    /// the correct text format and severity.
    #[test]
    fn test_recognition_partial_emits_subtitle() {
        let (overlay_tx, mut overlay_rx) = broadcast::channel::<OverlayPayload>(8);
        let session_id = "sess-partial-001".to_string();
        let text = "request refuel".to_string();

        // Replicate the send logic from the partials task in handle_ptt_pressed.
        let _ = overlay_tx.send(OverlayPayload::Subtitle {
            version: CONTRACT_VERSION.to_string(),
            text: format!("[Recognizing] {}", text),
            severity: Some(OverlaySeverity::Info),
            trace_id: Some(session_id.clone()),
        });

        let received = overlay_rx.try_recv().expect("overlay must be sent");
        match received {
            OverlayPayload::Subtitle { text: t, severity, trace_id, .. } => {
                assert_eq!(t, "[Recognizing] request refuel");
                assert!(matches!(severity, Some(OverlaySeverity::Info)));
                assert_eq!(trace_id.as_deref(), Some("sess-partial-001"));
            }
            _ => panic!("expected Subtitle payload"),
        }
    }

    // ── 4.3.3: recognition final (session-end) emits Subtitle overlay ────────

    /// Successful dispatch emits [Matched] <intent> with Info severity.
    #[test]
    fn test_recognition_final_emits_subtitle_on_match() {
        let (overlay_tx, mut overlay_rx) = broadcast::channel::<OverlayPayload>(8);
        let result = RecognitionResult::Dispatched {
            intent_id: "COMMS.TANKER_REQUEST_REFUEL".to_string(),
            raw_transcript: "request refuel".to_string(),
            session_id: Some("sess-final-001".to_string()),
        };
        let outcome = DispatchOutcome::Dispatched {
            intent_id: "COMMS.TANKER_REQUEST_REFUEL".to_string(),
        };

        let session_id_for_overlay = match &result {
            RecognitionResult::Dispatched { session_id, .. }
            | RecognitionResult::DispatchedWithParameter { session_id, .. }
            | RecognitionResult::DispatchedStructured { session_id, .. } => session_id.clone(),
            RecognitionResult::Fallback | RecognitionResult::Error(_) => None,
        };
        let (overlay_text, overlay_severity) = overlay_for_outcome(&outcome);
        let _ = overlay_tx.send(OverlayPayload::Subtitle {
            version: CONTRACT_VERSION.to_string(),
            text: overlay_text,
            severity: Some(overlay_severity),
            trace_id: session_id_for_overlay,
        });

        let received = overlay_rx.try_recv().expect("overlay must be sent");
        match received {
            OverlayPayload::Subtitle { text, severity, trace_id, .. } => {
                assert_eq!(text, "[Matched] COMMS.TANKER_REQUEST_REFUEL");
                assert!(matches!(severity, Some(OverlaySeverity::Info)));
                assert_eq!(trace_id.as_deref(), Some("sess-final-001"));
            }
            _ => panic!("expected Subtitle payload"),
        }
    }

    /// No match emits [No Match] with Warning severity.
    #[test]
    fn test_recognition_final_emits_subtitle_on_no_match() {
        let (overlay_tx, mut overlay_rx) = broadcast::channel::<OverlayPayload>(8);
        let outcome = DispatchOutcome::NoMatch;

        let (overlay_text, overlay_severity) = overlay_for_outcome(&outcome);
        let _ = overlay_tx.send(OverlayPayload::Subtitle {
            version: CONTRACT_VERSION.to_string(),
            text: overlay_text,
            severity: Some(overlay_severity),
            trace_id: None,
        });

        let received = overlay_rx.try_recv().expect("overlay must be sent");
        match received {
            OverlayPayload::Subtitle { text, severity, .. } => {
                assert_eq!(text, "[No Match]");
                assert!(matches!(severity, Some(OverlaySeverity::Warning)));
            }
            _ => panic!("expected Subtitle payload"),
        }
    }

    /// Error emits [Error] <msg> with Error severity.
    #[test]
    fn test_recognition_final_emits_subtitle_on_error() {
        let (overlay_tx, mut overlay_rx) = broadcast::channel::<OverlayPayload>(8);
        let outcome = DispatchOutcome::Error("mic failure".to_string());

        let (overlay_text, overlay_severity) = overlay_for_outcome(&outcome);
        let _ = overlay_tx.send(OverlayPayload::Subtitle {
            version: CONTRACT_VERSION.to_string(),
            text: overlay_text,
            severity: Some(overlay_severity),
            trace_id: None,
        });

        let received = overlay_rx.try_recv().expect("overlay must be sent");
        match received {
            OverlayPayload::Subtitle { text, severity, .. } => {
                assert_eq!(text, "[Error] mic failure");
                assert!(matches!(severity, Some(OverlaySeverity::Error)));
            }
            _ => panic!("expected Subtitle payload"),
        }
    }
}
