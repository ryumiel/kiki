use crate::audio::{AudioLane, SfxId};
use crate::ux_events::emit_recognition_ux_events;

use super::super::feedback_event::{DispatchOutcomeKind, PttFeedbackEvent};

use kiki_api::world_model::ActiveTx;
use kiki_core::contracts::{OverlayPayload, CONTRACT_VERSION};
use kiki_speech::ptt_dispatcher::PttDispatcher;
use kiki_speech::RecognitionResult;

use std::time::Instant;

use super::context::resolve_release_radio_context;
use super::feedback::overlay_for_outcome;
use super::session::{
    abort_all_session_tasks, derive_end_event_payload, mark_released, PttMutableState,
};
use super::{utc_timestamp_epoch_ms, utc_timestamp_ms, PttEventLoopContext, PttTxSlot};

pub(crate) async fn handle_released(
    ctx: &PttEventLoopContext,
    dispatcher: &PttDispatcher,
    channel: PttTxSlot,
    state: &mut PttMutableState,
) {
    let release_start = Instant::now();

    if let Some(ref session) = state.active_session {
        abort_all_session_tasks(session);
    }

    let ptt_end_ms = utc_timestamp_epoch_ms();
    log::info!(
        "[{}] PTT Released: begin channel={:?}",
        utc_timestamp_ms(),
        channel
    );

    if let Some(sfx) = ctx.sfx_bank.lock().get(SfxId::PttReleased) {
        ctx.audio_mixer.lock().play_oneshot(AudioLane::Sfx, sfx);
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

    let t0 = release_start.elapsed();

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
        return;
    }

    let release_ctx = resolve_release_radio_context(channel, ctx.world_model.as_ref()).await;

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

    let mut release_had_error = false;
    let total_release_ms = if let Some(radio_ctx) = release_ctx {
        let capture_drops = ctx.audio_capture.dropped_drain_chunks();
        let capture_drops_16k = ctx.audio_capture.dropped_drain_chunks_16k();
        ctx.speech_handle
            .set_capture_drops(capture_drops, capture_drops_16k);

        let result = ctx.speech_handle.release().await;
        release_had_error = matches!(result, RecognitionResult::Error(_));
        let t1 = release_start.elapsed();

        let outcome = dispatcher.dispatch(&result, &radio_ctx).await;
        let t2 = release_start.elapsed();
        log::info!(
            "[{}] PTT dispatch outcome: {:?}",
            utc_timestamp_ms(),
            outcome
        );

        emit_recognition_ux_events(ctx.event_sink.as_ref(), &result, &outcome, &radio_ctx);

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

        Some(total_ms)
    } else {
        None
    };

    if let Some(ref session) = state.active_session {
        let _ = mark_released(&session.terminal_state, release_had_error);
    }

    if let Some(session) = state.active_session.take() {
        let payload =
            derive_end_event_payload(&session, ptt_end_ms, &ctx.audio_capture, total_release_ms);
        ctx.event_sink
            .emit_ux_event("ptt-session", serde_json::to_value(payload).unwrap());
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

#[cfg(test)]
mod tests {
    use super::super::press::handle_pressed;
    use super::super::test_support::{make_dispatcher, make_test_context, setup_comms_for_jester};
    use super::*;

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

        handle_pressed(&ctx, PttTxSlot::TX1, &mut state).await;
        handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;
        handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;

        let end_events = handles
            .event_sink
            .events()
            .into_iter()
            .filter(|(ch, payload)| {
                ch == "ptt-session"
                    && payload.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_end")
            })
            .count();
        assert_eq!(end_events, 1);
    }
}
