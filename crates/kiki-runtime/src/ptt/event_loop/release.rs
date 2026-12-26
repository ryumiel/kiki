use crate::session_events::VoiceSessionEndPayload;

use super::super::feedback_event::{DispatchOutcomeKind, PttFeedbackEvent};

use kiki_api::world_model::ActiveTx;
use kiki_core::contracts::{OverlayPayload, CONTRACT_VERSION};
use kiki_speech::ptt_dispatcher::PttDispatcher;
use kiki_speech::{ptt_dispatcher::DispatchOutcome, RecognitionResult};

use std::time::Duration;
use tokio::time::Instant;

use super::context::resolve_release_radio_context;
use super::session::{
    abort_all_session_tasks, derive_end_event_payload, mark_released, PttMutableState,
};
use super::{utc_timestamp_epoch_ms, utc_timestamp_ms, PttEventLoopContext, PttTxSlot};
use crate::live_feedback::overlay_for_outcome;

fn session_id_from_result(result: &RecognitionResult) -> Option<String> {
    match result {
        RecognitionResult::Dispatched { session_id, .. }
        | RecognitionResult::DispatchedWithParameter { session_id, .. }
        | RecognitionResult::DispatchedStructured { session_id, .. } => session_id.clone(),
        RecognitionResult::Fallback | RecognitionResult::Error(_) => None,
    }
}

fn raw_transcript_from_result(result: &RecognitionResult) -> String {
    match result {
        RecognitionResult::Dispatched { raw_transcript, .. } => raw_transcript.clone(),
        RecognitionResult::DispatchedWithParameter { parameter, .. } => parameter.clone(),
        RecognitionResult::DispatchedStructured { command, .. } => command.raw_text.clone(),
        RecognitionResult::Fallback | RecognitionResult::Error(_) => String::new(),
    }
}

fn emit_voice_session_channel_events(
    ctx: &PttEventLoopContext,
    result: &RecognitionResult,
    outcome: &DispatchOutcome,
    radio_ctx: &kiki_api::world_model::RadioContext,
    fallback_session_id: Option<&str>,
) {
    let session_id = session_id_from_result(result)
        .or_else(|| fallback_session_id.map(ToString::to_string))
        .unwrap_or_default();
    let session_class = radio_ctx.recipient_category.as_deref().unwrap_or("unknown");

    match outcome {
        DispatchOutcome::Queued { intent_id }
        | DispatchOutcome::Executed { intent_id }
        | DispatchOutcome::Blocked { intent_id, .. } => {
            let trace_id = session_id_from_result(result);
            let recipient_class = match result {
                RecognitionResult::DispatchedStructured { resolved_class, .. } => {
                    resolved_class.to_string()
                }
                _ => session_class.to_owned(),
            };
            ctx.session_event_coordinator.emit_voice_session_final(
                session_id,
                raw_transcript_from_result(result),
                recipient_class,
                Some(intent_id.clone()),
                trace_id.clone(),
            );
            if let Some(trace_id) = trace_id.as_deref() {
                ctx.session_event_coordinator
                    .flush_action_outcomes(trace_id);
            }
        }
        DispatchOutcome::NoMatch => {
            ctx.session_event_coordinator.emit_voice_session_fallback(
                session_id,
                session_class.to_owned(),
                "no_match",
            );
        }
        DispatchOutcome::AmbiguousRecipient { candidates } => {
            ctx.session_event_coordinator.emit_voice_session_ambiguous(
                session_id,
                session_class.to_owned(),
                candidates.clone(),
            );
        }
        DispatchOutcome::Error(message) => {
            ctx.session_event_coordinator.emit_voice_session_fallback(
                session_id,
                session_class.to_owned(),
                message,
            );
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct ReleaseTiming {
    pub(super) start: Instant,
    ptt_end_ms: u64,
    drained: Option<Duration>,
}

impl ReleaseTiming {
    pub(super) fn now() -> Self {
        Self {
            start: Instant::now(),
            ptt_end_ms: utc_timestamp_epoch_ms(),
            drained: None,
        }
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(super) async fn finalize(
        mut self,
        recognition: impl std::future::Future<Output = RecognitionResult>,
    ) -> (RecognitionResult, Self) {
        self.drained = Some(self.start.elapsed());
        (recognition.await, self)
    }
}

pub(crate) async fn handle_released(
    ctx: &PttEventLoopContext,
    dispatcher: &PttDispatcher,
    channel: PttTxSlot,
    state: &mut PttMutableState,
) {
    handle_released_at(ctx, dispatcher, channel, state, ReleaseTiming::now()).await;
}

pub(super) async fn handle_released_at(
    ctx: &PttEventLoopContext,
    dispatcher: &PttDispatcher,
    channel: PttTxSlot,
    state: &mut PttMutableState,
    timing: ReleaseTiming,
) -> Option<u128> {
    let release_start = timing.start;

    if state.claimed_channel().is_some_and(|slot| slot != channel) {
        return None;
    }
    state.headless_press_admitted = false;
    let capture_only = state.capture_only.take();
    if let Some(ref session) = state.active_session {
        abort_all_session_tasks(session);
    }

    let ptt_end_ms = timing.ptt_end_ms;
    log::info!(
        "[{}] PTT Released: begin channel={:?}",
        utc_timestamp_ms(),
        channel
    );

    crate::live_feedback::input(&ctx.audio_mixer, &ctx.sfx_bank, false);

    state.stop_local_capture().await;
    if state.active_session.is_some() || capture_only.is_some() {
        let remaining_samples = ctx.audio_capture.on_ptt_release();
        if !remaining_samples.is_empty() {
            let _ = ctx.speech_handle.push_audio_chunk_24k(&remaining_samples);
        }
    }

    // Tagged input already drained its audio before requesting recognition.
    let t0 = timing.drained.unwrap_or_else(|| release_start.elapsed());

    if state.active_session.is_none() {
        log::warn!(
            "[{}] PTT Released: no active session — skipping release/dispatch",
            utc_timestamp_ms()
        );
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
        return None;
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    let tagged_radio = state.tagged_radio.take();
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    let committed = tagged_radio
        .as_ref()
        .and_then(|press| press.committed.clone());
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    let release_ctx = match &committed {
        Some(radio) => Some((radio.radio().clone(), radio.flight_units())),
        None => resolve_release_radio_context(channel, ctx.world_model.as_ref()).await,
    };
    #[cfg(not(all(any(windows, target_os = "macos"), feature = "audio-hardware")))]
    let release_ctx = resolve_release_radio_context(channel, ctx.world_model.as_ref()).await;

    if let Some((rctx, _)) = &release_ctx {
        log::info!(
            "[{}] PTT Released: context resolved channel={:?} freq={}",
            utc_timestamp_ms(),
            channel,
            rctx.frequency_mhz
                .map(|f| format!("{:.3}", f))
                .unwrap_or_else(|| "none".to_string())
        );
    }

    let mut release_had_error = false;
    let (total_release_ms, finalize_ms) = if let Some((radio_ctx, flight_units)) = release_ctx {
        let active_session_id = state
            .active_session
            .as_ref()
            .map(|session| session.session_state.session_id.clone());
        let capture_drops = ctx.audio_capture.dropped_drain_chunks();
        let capture_drops_16k = ctx.audio_capture.dropped_drain_chunks_16k();
        ctx.speech_handle
            .set_capture_drops(capture_drops, capture_drops_16k);

        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        let ready = state.tagged_release.take();
        #[cfg(not(all(any(windows, target_os = "macos"), feature = "audio-hardware")))]
        let ready = None;
        let (result, rio_fallback) = match ready {
            Some(ready) => ready,
            None => (ctx.speech_handle.release().await, false),
        };
        release_had_error = matches!(result, RecognitionResult::Error(_));
        let t1 = release_start.elapsed();

        let dispatch = dispatcher.dispatch_with_flight_units(&result, &radio_ctx, &flight_units);
        let dispatch = async {
            match state
                .active_session
                .as_ref()
                .and_then(|s| s.press_binding.clone())
            {
                Some(binding) => {
                    crate::runtime::PTT_FLIGHT_BINDING
                        .scope(binding, dispatch)
                        .await
                }
                None => dispatch.await,
            }
        };
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        let dispatch = async {
            match committed {
                Some(radio) => {
                    crate::runtime::PTT_COMMITTED_RADIO
                        .scope(radio, dispatch)
                        .await
                }
                None => dispatch.await,
            }
        };
        let outcome = dispatch.await;
        let t2 = release_start.elapsed();
        log::info!(
            "[{}] PTT dispatch outcome: {:?}",
            utc_timestamp_ms(),
            outcome
        );

        if !rio_fallback {
            emit_voice_session_channel_events(
                ctx,
                &result,
                &outcome,
                &radio_ctx,
                active_session_id.as_deref(),
            );
            let session_id_for_overlay = match &result {
                RecognitionResult::Dispatched { session_id, .. }
                | RecognitionResult::DispatchedWithParameter { session_id, .. }
                | RecognitionResult::DispatchedStructured { session_id, .. } => session_id.clone(),
                RecognitionResult::Fallback | RecognitionResult::Error(_) => None,
            };
            let (overlay_text, overlay_severity) = overlay_for_outcome(&outcome);
            let _ = ctx.overlay_tx.send(OverlayPayload::Subtitle {
                version: CONTRACT_VERSION.to_string(),
                text: overlay_text,
                severity: Some(overlay_severity),
                trace_id: session_id_for_overlay,
            });

            let _ = ctx.feedback_tx.send(PttFeedbackEvent::DispatchResult {
                outcome_kind: DispatchOutcomeKind::from(&outcome),
            });
        }
        let t3 = release_start.elapsed();
        let release_overhead_ms = t0.as_millis();
        let vosk_ms = (t1 - t0).as_millis();
        let dispatch_ms = (t2 - t1).as_millis();
        let ux_ms = (t3 - t2).as_millis();
        let total_ms = t3.as_millis() as u64;

        let log_session_id = state
            .active_session
            .as_ref()
            .map(|s| s.session_state.session_id.as_str())
            .unwrap_or("unknown");

        log::info!(
            "[speech::latency] session={} total={}ms release_overhead={}ms vosk_finalize={}ms dispatch={}ms ux_emit={}ms",
            log_session_id, total_ms, release_overhead_ms, vosk_ms, dispatch_ms, ux_ms,
        );

        use kiki_speech::metrics::{LATENCY_BUDGET_MS, LATENCY_CRITICAL_MS};
        if total_ms > LATENCY_CRITICAL_MS {
            log::error!(
                "[speech::latency] CRITICAL: session={} release latency {}ms exceeds {}ms",
                log_session_id,
                total_ms,
                LATENCY_CRITICAL_MS
            );
        } else if total_ms > LATENCY_BUDGET_MS {
            log::warn!(
                "[speech::latency] session={} release latency {}ms exceeds {}ms budget",
                log_session_id,
                total_ms,
                LATENCY_BUDGET_MS
            );
        }

        (Some(total_ms), Some(vosk_ms))
    } else {
        (None, None)
    };

    if let Some(ref session) = state.active_session {
        let _ = mark_released(&session.terminal_state, release_had_error);
    }

    if let Some(session) = state.active_session.take() {
        emit_session_end(ctx, &session, ptt_end_ms, total_release_ms);
        state.retire_session(session);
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

    log::info!("[{}] PTT capture stopped", utc_timestamp_ms());
    finalize_ms
}

pub(super) fn emit_session_end(
    ctx: &PttEventLoopContext,
    session: &super::session::PttSession,
    ptt_end_ms: u64,
    total_release_ms: Option<u64>,
) {
    let payload =
        derive_end_event_payload(session, ptt_end_ms, &ctx.audio_capture, total_release_ms);
    ctx.session_event_coordinator
        .emit_voice_session_end(VoiceSessionEndPayload::new(
            payload.session_id,
            payload.channel,
            payload.ptt_end_ms,
            payload.timed_out,
            payload.dropped_chunks,
            payload.dropped_16k_chunks,
            payload.release_to_completion_ms,
            payload.latency_budget_exceeded,
        ));
}

#[cfg(test)]
mod tests {
    use super::super::press::handle_pressed;
    use super::super::test_support::{make_dispatcher, make_test_context, setup_comms_for_jester};
    use super::*;
    use kiki_core::contracts::{ToolOutcome, ToolRequest, ToolResponse};
    use std::sync::Arc;
    use tokio::sync::RwLock;

    struct FakeExecutor {
        outcome: Option<ToolOutcome>,
        executed: bool,
    }

    impl kiki_speech::dispatch::IntentExecutor for FakeExecutor {
        fn execute(
            &mut self,
            _: &kiki_core::world_model_types::ToolValidationContext,
            request: ToolRequest,
            _: Option<kiki_core::routing::CommAudience>,
        ) -> ToolResponse {
            ToolResponse {
                version: CONTRACT_VERSION.into(),
                outcome: self.outcome.clone(),
                executed: self.executed,
                blocked_reason: (!self.executed
                    || matches!(self.outcome, Some(ToolOutcome::Blocked)))
                .then(|| "NOT_READY".into()),
                trace_id: request.trace_id,
                timestamp: None,
                suggestions: None,
            }
        }
    }

    fn recognition(trace: Option<&str>) -> RecognitionResult {
        RecognitionResult::Dispatched {
            intent_id: "TEST".into(),
            raw_transcript: "test".into(),
            session_id: trace.map(str::to_owned),
        }
    }

    #[tokio::test]
    async fn repeated_untraced_dispatches_keep_each_result_and_never_flush_a_fallback_trace() {
        use DispatchOutcomeKind::{Blocked, Executed, Queued};
        let (ctx, handles) = make_test_context();
        let (radio, _) = resolve_release_radio_context(PttTxSlot::TX1, &ctx.world_model)
            .await
            .unwrap();
        let executor = Arc::new(RwLock::new(FakeExecutor {
            outcome: None,
            executed: false,
        }));
        let dispatcher = PttDispatcher::new(executor.clone(), ctx.world_model.clone(), "test");
        ctx.session_event_coordinator
            .queue_action_completed("fallback", "TEST");
        let result = recognition(None);
        for (outcome, executed, expected) in [
            (Some(ToolOutcome::Queued), true, Queued),
            (Some(ToolOutcome::Executed), true, Executed),
            (Some(ToolOutcome::Blocked), false, Blocked),
            (Some(ToolOutcome::Blocked), true, Blocked),
            (None, true, Executed),
            (None, false, Blocked),
        ] {
            *executor.write().await = FakeExecutor { outcome, executed };
            let dispatch = dispatcher.dispatch(&result, &radio).await;
            if expected == Blocked {
                assert_eq!(
                    dispatch,
                    DispatchOutcome::Blocked {
                        intent_id: "TEST".into(),
                        blocked_reason: "NOT_READY".into()
                    }
                );
            }
            let outcome_kind = DispatchOutcomeKind::from(&dispatch);
            assert_eq!(outcome_kind, expected);
            let event = PttFeedbackEvent::DispatchResult { outcome_kind };
            assert_eq!(crate::live_feedback::warning(&event), None);
            emit_voice_session_channel_events(&ctx, &result, &dispatch, &radio, Some("fallback"));
        }
        let events = handles.event_sink.events();
        assert_eq!(events.len(), 6);
        for (channel, payload) in events {
            assert_eq!(channel, "voice-session");
            assert_eq!(payload["kind"], "recognition_final");
            assert_eq!(payload["recipient_class"], "unknown");
            assert_eq!(payload["intent_id"], "TEST");
            assert!(payload["trace_id"].is_null());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn recognition_flushes_only_existing_core_evidence_for_its_trace() {
        let (ctx, handles) = make_test_context();
        setup_comms_for_jester(&ctx).await;
        let (radio, _) = resolve_release_radio_context(PttTxSlot::TX1, &ctx.world_model)
            .await
            .unwrap();
        let coordinator = &ctx.session_event_coordinator;
        coordinator.queue_action_completed("other", "TEST");
        coordinator.queue_action_queued("q", "TEST");
        coordinator.queue_action_completed("e", "TEST");
        coordinator.queue_action_blocked("b", "TEST", "NOT_READY");
        for (trace, dispatch, kind) in [
            (
                "q",
                DispatchOutcome::Queued {
                    intent_id: "TEST".into(),
                },
                "tool_queued",
            ),
            (
                "e",
                DispatchOutcome::Executed {
                    intent_id: "TEST".into(),
                },
                "tool_completed",
            ),
            (
                "b",
                DispatchOutcome::Blocked {
                    intent_id: "TEST".into(),
                    blocked_reason: "NOT_READY".into(),
                },
                "tool_blocked",
            ),
        ] {
            coordinator.register_voice_trace(trace, trace);
            emit_voice_session_channel_events(
                &ctx,
                &recognition(Some(trace)),
                &dispatch,
                &radio,
                None,
            );
            let events = handles.event_sink.events();
            let pair = &events[events.len() - 2..];
            assert_eq!(pair[0].0, "voice-session");
            assert_eq!(pair[0].1["kind"], "recognition_final");
            assert_eq!(pair[0].1["recipient_class"], "Jester");
            assert_eq!(pair[1].0, "action-outcome");
            assert_eq!(pair[1].1["kind"], kind);
            for (_, payload) in pair {
                assert_eq!(payload["intent_id"], "TEST");
                assert_eq!(payload["trace_id"], trace);
                assert_eq!(payload["session_id"], trace);
            }
        }
        emit_voice_session_channel_events(
            &ctx,
            &recognition(Some("alone")),
            &DispatchOutcome::Queued {
                intent_id: "TEST".into(),
            },
            &radio,
            None,
        );
        tokio::time::advance(std::time::Duration::from_secs(3600)).await;
        let events = handles.event_sink.events();
        assert_eq!(events.len(), 7);
        assert_eq!(events[6].1["kind"], "recognition_final");
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    #[tokio::test(start_paused = true)]
    async fn tagged_release_counts_drain_and_finalization_once() {
        let (ctx, handles) = make_test_context();
        setup_comms_for_jester(&ctx).await;
        let dispatcher = make_dispatcher(&ctx);
        let mut state = PttMutableState::default();
        let mut timing = ReleaseTiming::now();
        timing.ptt_end_ms = 12345;
        // Both edges arrived before the held radio press was admitted.
        super::super::press::handle_pressed_at(&ctx, PttTxSlot::TX1, &mut state, None, Some(12300))
            .await;
        tokio::time::advance(Duration::from_millis(15)).await;
        let (result, timing) = timing
            .finalize(async {
                tokio::time::advance(Duration::from_millis(190)).await;
                RecognitionResult::Fallback
            })
            .await;
        state.tagged_release = Some((result, false));
        let finalize_ms =
            handle_released_at(&ctx, &dispatcher, PttTxSlot::TX1, &mut state, timing).await;

        assert_eq!(finalize_ms, Some(190));
        let events = handles.event_sink.events();
        let (_, begin) = events
            .iter()
            .find(|(_, payload)| payload["kind"] == "ptt_session_begin")
            .unwrap();
        assert_eq!(begin["ptt_start_ms"], 12300);
        let (_, end) = events
            .iter()
            .find(|(_, payload)| payload["kind"] == "ptt_session_end")
            .unwrap();
        assert_eq!(end["ptt_end_ms"], 12345);
        assert_eq!(end["release_to_completion_ms"], 205);
        assert_eq!(end["latency_budget_exceeded"], true);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn release_without_prior_press_is_noop() {
        let (ctx, _handles) = make_test_context();
        let dispatcher = make_dispatcher(&ctx);
        let mut state = PttMutableState::default();

        handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;

        assert_eq!(*ctx.active_tx_tx.borrow(), ActiveTx::None);
        assert!(state.active_session.is_none());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn repeated_release_emits_single_session_end() {
        let (ctx, handles) = make_test_context();
        setup_comms_for_jester(&ctx).await;
        let dispatcher = make_dispatcher(&ctx);
        let mut state = PttMutableState::default();

        handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
        handle_released(&ctx, &dispatcher, PttTxSlot::TX2, &mut state).await;
        assert_eq!(
            *ctx.session_owner.lock(),
            crate::SessionOwner::Ptt(PttTxSlot::TX1)
        );
        handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;
        assert_eq!(*ctx.session_owner.lock(), crate::SessionOwner::Idle);
        handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;

        let end_events = handles
            .event_sink
            .events()
            .into_iter()
            .filter(|(ch, payload)| {
                ch == "voice-session"
                    && payload.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_end")
            })
            .count();
        assert_eq!(end_events, 1);
    }
}
