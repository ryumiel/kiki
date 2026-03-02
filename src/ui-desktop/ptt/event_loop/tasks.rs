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

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BackpressureMonitorSignal {
    Started,
    AlertEmitted,
    AlertSuppressedCooldown,
}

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
    run_backpressure_monitor_inner(
        audio_capture,
        event_sink,
        overlay_tx,
        sfx_bank,
        audio_mixer,
        session_id,
        last_feedback_at,
        #[cfg(test)]
        None,
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
async fn run_backpressure_monitor_inner(
    audio_capture: Arc<dyn AudioSource>,
    event_sink: Arc<dyn UxEventSink>,
    overlay_tx: broadcast::Sender<OverlayPayload>,
    sfx_bank: Arc<Mutex<SfxBank>>,
    audio_mixer: Arc<Mutex<AudioMixer>>,
    session_id: String,
    last_feedback_at: Arc<Mutex<Option<Instant>>>,
    #[cfg(test)] signal_tx: Option<tokio::sync::mpsc::UnboundedSender<BackpressureMonitorSignal>>,
) {
    const BACKPRESSURE_DROP_THRESHOLD: u32 = 5;
    const POLL_INTERVAL: Duration = Duration::from_millis(200);
    const FEEDBACK_COOLDOWN: Duration = Duration::from_secs(10);

    let mut prev_drops = audio_capture.dropped_drain_chunks();
    let mut prev_drops_16k = audio_capture.dropped_drain_chunks_16k();

    #[cfg(test)]
    if let Some(signal_tx) = &signal_tx {
        let _ = signal_tx.send(BackpressureMonitorSignal::Started);
    }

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
                #[cfg(test)]
                if let Some(signal_tx) = &signal_tx {
                    let _ = signal_tx.send(BackpressureMonitorSignal::AlertSuppressedCooldown);
                }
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

        #[cfg(test)]
        if let Some(signal_tx) = &signal_tx {
            let _ = signal_tx.send(BackpressureMonitorSignal::AlertEmitted);
        }
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
async fn run_backpressure_monitor_with_signals(
    audio_capture: Arc<dyn AudioSource>,
    event_sink: Arc<dyn UxEventSink>,
    overlay_tx: broadcast::Sender<OverlayPayload>,
    sfx_bank: Arc<Mutex<SfxBank>>,
    audio_mixer: Arc<Mutex<AudioMixer>>,
    session_id: String,
    last_feedback_at: Arc<Mutex<Option<Instant>>>,
    signal_tx: tokio::sync::mpsc::UnboundedSender<BackpressureMonitorSignal>,
) {
    run_backpressure_monitor_inner(
        audio_capture,
        event_sink,
        overlay_tx,
        sfx_bank,
        audio_mixer,
        session_id,
        last_feedback_at,
        Some(signal_tx),
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::test_support::{as_ux_sink, make_test_context, MockAudioSource};
    use crate::audio::{AudioMixer, SfxBank};
    use crate::ux_events::CollectingEventSink;
    use parking_lot::Mutex as ParkingMutex;
    use std::sync::atomic::Ordering;
    use std::sync::Arc;
    use tokio::sync::mpsc;

    #[tokio::test(flavor = "current_thread")]
    async fn backpressure_fires_when_threshold_crossed() {
        let (mock_audio, _sender) = MockAudioSource::new();
        let sink = Arc::new(CollectingEventSink::new());
        let (overlay_tx, _rx) = broadcast::channel::<OverlayPayload>(16);
        let sfx_bank = Arc::new(ParkingMutex::new(SfxBank::empty()));
        let audio_mixer = Arc::new(ParkingMutex::new(AudioMixer::new_test(48_000)));
        let last_feedback = Arc::new(ParkingMutex::new(None));
        let (signal_tx, mut signal_rx) = mpsc::unbounded_channel();

        let handle = tokio::spawn(run_backpressure_monitor_with_signals(
            mock_audio.clone(),
            as_ux_sink(sink.clone()),
            overlay_tx,
            sfx_bank,
            audio_mixer,
            "bp-test-session".into(),
            last_feedback,
            signal_tx,
        ));

        let started = tokio::time::timeout(Duration::from_secs(1), signal_rx.recv())
            .await
            .expect("should observe monitor started")
            .expect("signal channel should remain open");
        assert_eq!(started, BackpressureMonitorSignal::Started);

        mock_audio.dropped_chunks.store(10, Ordering::SeqCst);
        mock_audio.dropped_chunks_16k.store(8, Ordering::SeqCst);

        let emitted = tokio::time::timeout(Duration::from_secs(2), signal_rx.recv())
            .await
            .expect("should observe backpressure signal")
            .expect("signal channel should remain open");
        assert_eq!(emitted, BackpressureMonitorSignal::AlertEmitted);

        handle.abort();

        let bp_events: Vec<_> = sink
            .events()
            .into_iter()
            .filter(|(ch, v)| ch == "ux-event" && v["kind"] == "audio_backpressure")
            .collect();
        assert!(!bp_events.is_empty());
        assert_eq!(bp_events[0].1["sessionId"], "bp-test-session");
        assert_eq!(bp_events[0].1["deltaDropped16kChunks"], 8);
        assert_eq!(bp_events[0].1["deltaDroppedMs"], 160);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn backpressure_rate_limits_alerts() {
        let (mock_audio, _sender) = MockAudioSource::new();
        let sink = Arc::new(CollectingEventSink::new());
        let (overlay_tx, _rx) = broadcast::channel::<OverlayPayload>(16);
        let sfx_bank = Arc::new(ParkingMutex::new(SfxBank::empty()));
        let audio_mixer = Arc::new(ParkingMutex::new(AudioMixer::new_test(48_000)));
        let last_feedback = Arc::new(ParkingMutex::new(None));
        let (signal_tx, mut signal_rx) = mpsc::unbounded_channel();

        let handle = tokio::spawn(run_backpressure_monitor_with_signals(
            mock_audio.clone(),
            as_ux_sink(sink.clone()),
            overlay_tx,
            sfx_bank,
            audio_mixer,
            "bp-rate-limit-test".into(),
            last_feedback,
            signal_tx,
        ));

        let started = tokio::time::timeout(Duration::from_secs(1), signal_rx.recv())
            .await
            .expect("should observe monitor started")
            .expect("signal channel should remain open");
        assert_eq!(started, BackpressureMonitorSignal::Started);

        mock_audio.dropped_chunks.store(10, Ordering::SeqCst);
        mock_audio.dropped_chunks_16k.store(10, Ordering::SeqCst);

        let first_emitted = tokio::time::timeout(Duration::from_secs(2), signal_rx.recv())
            .await
            .expect("should observe first backpressure signal")
            .expect("signal channel should remain open");
        assert_eq!(first_emitted, BackpressureMonitorSignal::AlertEmitted);

        mock_audio.dropped_chunks.store(20, Ordering::SeqCst);
        mock_audio.dropped_chunks_16k.store(20, Ordering::SeqCst);

        let second_signal = tokio::time::timeout(Duration::from_secs(2), signal_rx.recv())
            .await
            .expect("should observe second backpressure signal")
            .expect("signal channel should remain open");
        assert_eq!(
            second_signal,
            BackpressureMonitorSignal::AlertSuppressedCooldown
        );

        handle.abort();

        let bp_count = sink
            .events()
            .into_iter()
            .filter(|(ch, v)| ch == "ux-event" && v["kind"] == "audio_backpressure")
            .count();
        assert_eq!(bp_count, 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn timeout_feedback_task_exits_when_channel_closes() {
        let (ctx, handles) = make_test_context();
        let session_id = "close-test".to_string();
        let terminal_state = Arc::new(ParkingMutex::new(PttSessionTerminalState::Active));

        let timeout_task = spawn_timeout_feedback_task(
            ctx.speech_handle.clone(),
            as_ux_sink(handles.event_sink.clone()),
            ctx.overlay_tx.clone(),
            ctx.sfx_bank.clone(),
            ctx.audio_mixer.clone(),
            session_id,
            terminal_state,
        );

        ctx.speech_handle.shutdown().await;
        let completed = tokio::time::timeout(Duration::from_secs(1), timeout_task).await;
        assert!(completed.is_ok(), "timeout task should complete when channel closes");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancelled_backpressure_task_reports_join_error() {
        let (ctx, handles) = make_test_context();
        let task = spawn_backpressure_task(
            ctx.audio_capture.clone(),
            as_ux_sink(handles.event_sink.clone()),
            ctx.overlay_tx.clone(),
            ctx.sfx_bank.clone(),
            ctx.audio_mixer.clone(),
            "cancel-test".to_string(),
            Arc::new(ParkingMutex::new(None)),
        );

        task.abort();
        let result = task.await;
        assert!(result.is_err());
        assert!(result.err().is_some_and(|error| error.is_cancelled()));
    }
}
