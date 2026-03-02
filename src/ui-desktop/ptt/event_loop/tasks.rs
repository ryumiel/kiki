use crate::audio::{AudioLane, AudioMixer, AudioSource, SfxBank, SfxId};
use crate::ux_events::{AudioBackpressurePayload, RecognitionPartialPayload, UxEventSink};

use naval_aviation_core::contracts::{CONTRACT_VERSION, OverlayPayload, OverlaySeverity};
use naval_aviation_core::speech::actor::{SessionTerminalCause, SpeechHandle};

use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;

use super::feedback::emit_timeout_feedback;
use super::session::{try_mark_timeout, TimeoutTransitionOutcome};
use super::session::PttSessionTerminalState;

pub(crate) fn spawn_partials_task(
    speech_handle: Arc<SpeechHandle>,
    event_sink: Arc<dyn UxEventSink>,
    overlay_tx: broadcast::Sender<OverlayPayload>,
    session_id: String,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut partial_rx = speech_handle.subscribe_partials();
        while let Ok(()) = partial_rx.changed().await {
            let text_opt = partial_rx.borrow().clone();
            if let Some(text) = text_opt {
                let payload: RecognitionPartialPayload =
                    RecognitionPartialPayload::new(session_id.clone(), text.clone());
                event_sink.emit_ux_event("recognition-partial", serde_json::to_value(&payload).unwrap());
                let _ = overlay_tx.send(OverlayPayload::Subtitle {
                    version: CONTRACT_VERSION.to_string(),
                    text: format!("[Recognizing] {}", text),
                    severity: Some(OverlaySeverity::Info),
                    trace_id: Some(session_id.clone()),
                });
            }
        }
    })
}

pub(crate) fn spawn_backpressure_task(
    audio_capture: Arc<dyn AudioSource>,
    event_sink: Arc<dyn UxEventSink>,
    overlay_tx: broadcast::Sender<OverlayPayload>,
    sfx_bank: Arc<Mutex<SfxBank>>,
    audio_mixer: Arc<Mutex<AudioMixer>>,
    session_id: String,
    last_feedback_at: Arc<Mutex<Option<Instant>>>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        run_backpressure_monitor(
            audio_capture,
            event_sink,
            overlay_tx,
            sfx_bank,
            audio_mixer,
            session_id,
            last_feedback_at,
        )
        .await;
        log::error!("[audio-backpressure] monitor task exited unexpectedly");
    })
}

pub(crate) fn spawn_timeout_feedback_task(
    speech_handle: Arc<SpeechHandle>,
    event_sink: Arc<dyn UxEventSink>,
    overlay_tx: broadcast::Sender<OverlayPayload>,
    sfx_bank: Arc<Mutex<SfxBank>>,
    audio_mixer: Arc<Mutex<AudioMixer>>,
    session_id: String,
    terminal_state: Arc<Mutex<PttSessionTerminalState>>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut terminal_rx = speech_handle.subscribe_session_terminal_events();
        while let Ok(()) = terminal_rx.changed().await {
            let event_opt = terminal_rx.borrow().clone();
            let Some(event) = event_opt else {
                continue;
            };
            if event.session_id != session_id || event.terminal_cause != SessionTerminalCause::Timeout {
                continue;
            }

            let should_emit = matches!(
                try_mark_timeout(&terminal_state),
                TimeoutTransitionOutcome::MarkedTimedOut
            );
            if !should_emit {
                continue;
            }

            let propagation_delay = Instant::now().saturating_duration_since(event.occurred_at);
            if propagation_delay > Duration::from_millis(150) {
                log::warn!(
                    "[ptt-timeout] delayed timeout UX propagation: {}ms session={}",
                    propagation_delay.as_millis(),
                    session_id
                );
            }

            emit_timeout_feedback(
                event_sink.as_ref(),
                &overlay_tx,
                &sfx_bank,
                &audio_mixer,
                Some(session_id.clone()),
            );
            break;
        }
    })
}

pub(crate) async fn run_backpressure_monitor(
    audio_capture: Arc<dyn AudioSource>,
    event_sink: Arc<dyn UxEventSink>,
    overlay_tx: broadcast::Sender<OverlayPayload>,
    sfx_bank: Arc<Mutex<SfxBank>>,
    audio_mixer: Arc<Mutex<AudioMixer>>,
    session_id: String,
    last_feedback_at: Arc<Mutex<Option<Instant>>>,
) {
    const BACKPRESSURE_DROP_THRESHOLD: u32 = 5;
    const POLL_INTERVAL: Duration = Duration::from_millis(200);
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

        let max_delta = delta.max(delta_16k);
        if max_delta < BACKPRESSURE_DROP_THRESHOLD {
            continue;
        }

        let now = Instant::now();
        {
            let mut last = last_feedback_at.lock();
            if last.is_some_and(|t| now.duration_since(t) < FEEDBACK_COOLDOWN) {
                continue;
            }
            *last = Some(now);
        }

        let lost_ms = delta_16k * 20;
        log::warn!(
            "[audio-backpressure] {} chunks dropped in last 200ms (24k={delta}, 16k={delta_16k}, ~{lost_ms}ms lost) session={}",
            max_delta,
            session_id,
        );

        let payload = AudioBackpressurePayload::new(
            session_id.clone(),
            delta,
            delta_16k,
            cur_drops,
            cur_drops_16k,
        );
        event_sink.emit_ux_event(
            "ux-event",
            serde_json::to_value(&payload).expect("AudioBackpressurePayload must serialize"),
        );

        let msg = format!("[Audio Lost] ~{}ms dropped — repeat your command", lost_ms);
        let _ = overlay_tx.send(OverlayPayload::Subtitle {
            version: CONTRACT_VERSION.to_string(),
            text: msg.clone(),
            severity: Some(OverlaySeverity::Warning),
            trace_id: Some(session_id.clone()),
        });

        event_sink.emit_overlay(&msg, Some(5_000));

        if let Some(sfx) = sfx_bank.lock().get(SfxId::Error) {
            audio_mixer.lock().play_oneshot(AudioLane::Sfx, sfx);
        }
    }
}
