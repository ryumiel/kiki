use crate::audio::AudioSource;
use crate::session_events::SessionEventCoordinator;
use crate::ux_events::{AudioBackpressurePayload, UxEventSink};

use super::super::feedback_event::PttFeedbackEvent;

use crate::live_feedback::{recognition, Recognition};
use kiki_core::contracts::{OverlayPayload, CONTRACT_VERSION};
use kiki_speech::actor::{SessionTerminalCause, SpeechHandle};

use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;

use super::feedback::emit_timeout_feedback;
use super::session::PttSessionTerminalState;
use super::session::{try_mark_timeout, TimeoutTransitionOutcome};

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BackpressureMonitorSignal {
    Started,
    AlertEmitted,
    AlertSuppressedCooldown,
}

pub(super) struct PartialPublication {
    pub(super) open: Option<Arc<Mutex<bool>>>,
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(super) epoch: Option<(Arc<crate::audio::capture::direct_input::Epochs>, u64)>,
    #[cfg(all(test, any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(super) before_partial: Option<PartialBarrier>,
}

#[cfg(all(test, any(windows, target_os = "macos"), feature = "audio-hardware"))]
pub(crate) struct PartialBarrier {
    pub(crate) entered: tokio::sync::oneshot::Sender<String>,
    pub(crate) resume: tokio::sync::oneshot::Receiver<()>,
    pub(crate) handled: tokio::sync::oneshot::Sender<bool>,
}

impl PartialPublication {
    fn publish(&self, emit: impl FnOnce()) -> bool {
        let open = self.open.as_ref().map(|open| open.lock());
        if open.as_ref().is_some_and(|open| !**open) {
            return false;
        }
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        if let Some((epochs, id)) = &self.epoch {
            return epochs
                .with_write_permit(&[*id], |retired| (!retired).then(emit))
                .is_some();
        }
        emit();
        true
    }
}

pub(super) fn spawn_partials_task(
    speech_handle: Arc<SpeechHandle>,
    publication: PartialPublication,
    session_event_coordinator: Arc<SessionEventCoordinator>,
    overlay_tx: broadcast::Sender<OverlayPayload>,
    feedback_tx: broadcast::Sender<PttFeedbackEvent>,
    session_id: String,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        #[cfg(all(test, any(windows, target_os = "macos"), feature = "audio-hardware"))]
        let mut publication = publication;
        let mut partial_rx = speech_handle.subscribe_partials();
        while let Ok(()) = partial_rx.changed().await {
            let text_opt = partial_rx.borrow_and_update().clone();
            if let Some(text) = text_opt {
                #[cfg(all(test, any(windows, target_os = "macos"), feature = "audio-hardware"))]
                let handled = if let Some(barrier) = publication.before_partial.take() {
                    let _ = barrier.entered.send(text.clone());
                    let _ = barrier.resume.await;
                    Some(barrier.handled)
                } else {
                    None
                };
                let sent = publication.publish(|| {
                    session_event_coordinator
                        .emit_voice_session_partial(session_id.clone(), text.clone());
                    let (caption, severity, _) = recognition(Recognition::Partial(&text));
                    let _ = overlay_tx.send(OverlayPayload::Subtitle {
                        version: CONTRACT_VERSION.to_string(),
                        text: caption,
                        severity: Some(severity),
                        trace_id: Some(session_id.clone()),
                    });
                    let _ = feedback_tx.send(PttFeedbackEvent::RecognitionPartial {
                        session_id: session_id.clone(),
                        text,
                    });
                });
                #[cfg(all(test, any(windows, target_os = "macos"), feature = "audio-hardware"))]
                if let Some(handled) = handled {
                    let _ = handled.send(sent);
                }
                if !sent {
                    break;
                }
            }
        }
    })
}

pub(crate) fn spawn_backpressure_task(
    audio_capture: Arc<dyn AudioSource>,
    event_sink: Arc<dyn UxEventSink>,
    overlay_tx: broadcast::Sender<OverlayPayload>,
    feedback_tx: broadcast::Sender<PttFeedbackEvent>,
    session_id: String,
    last_feedback_at: Arc<Mutex<Option<Instant>>>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        run_backpressure_monitor(
            audio_capture,
            event_sink,
            overlay_tx,
            feedback_tx,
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
    feedback_tx: broadcast::Sender<PttFeedbackEvent>,
    session_id: String,
    terminal_state: Arc<Mutex<PttSessionTerminalState>>,
    #[cfg(test)] mut allow_timeout_watcher: Option<tokio::sync::watch::Receiver<bool>>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut terminal_rx = speech_handle.subscribe_session_terminal_events();
        while let Ok(()) = terminal_rx.changed().await {
            let event_opt = terminal_rx.borrow().clone();
            let Some(event) = event_opt else {
                continue;
            };
            if event.session_id != session_id
                || event.terminal_cause != SessionTerminalCause::Timeout
            {
                continue;
            }

            #[cfg(test)]
            if let Some(allow) = &mut allow_timeout_watcher {
                let _ = allow.wait_for(|allowed| *allowed).await;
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
                &feedback_tx,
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
    feedback_tx: broadcast::Sender<PttFeedbackEvent>,
    session_id: String,
    last_feedback_at: Arc<Mutex<Option<Instant>>>,
) {
    run_backpressure_monitor_inner(
        audio_capture,
        event_sink,
        overlay_tx,
        feedback_tx,
        session_id,
        last_feedback_at,
        #[cfg(test)]
        None,
    )
    .await;
}

async fn run_backpressure_monitor_inner(
    audio_capture: Arc<dyn AudioSource>,
    event_sink: Arc<dyn UxEventSink>,
    overlay_tx: broadcast::Sender<OverlayPayload>,
    feedback_tx: broadcast::Sender<PttFeedbackEvent>,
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

        let (msg, severity, duration) = recognition(Recognition::Backpressure(lost_ms));
        let _ = overlay_tx.send(OverlayPayload::Subtitle {
            version: CONTRACT_VERSION.to_string(),
            text: msg.clone(),
            severity: Some(severity),
            trace_id: Some(session_id.clone()),
        });

        event_sink.emit_overlay(&msg, Some(duration));

        let _ = feedback_tx.send(PttFeedbackEvent::Backpressure {
            session_id: session_id.clone(),
        });

        #[cfg(test)]
        if let Some(signal_tx) = &signal_tx {
            let _ = signal_tx.send(BackpressureMonitorSignal::AlertEmitted);
        }
    }
}

#[cfg(test)]
async fn run_backpressure_monitor_with_signals(
    audio_capture: Arc<dyn AudioSource>,
    event_sink: Arc<dyn UxEventSink>,
    overlay_tx: broadcast::Sender<OverlayPayload>,
    feedback_tx: broadcast::Sender<PttFeedbackEvent>,
    session_id: String,
    last_feedback_at: Arc<Mutex<Option<Instant>>>,
    signal_tx: tokio::sync::mpsc::UnboundedSender<BackpressureMonitorSignal>,
) {
    run_backpressure_monitor_inner(
        audio_capture,
        event_sink,
        overlay_tx,
        feedback_tx,
        session_id,
        last_feedback_at,
        Some(signal_tx),
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{as_ux_sink, make_test_context, MockAudioSource};
    use super::*;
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
        let (feedback_tx, _) = broadcast::channel(16);
        let last_feedback = Arc::new(ParkingMutex::new(None));
        let (signal_tx, mut signal_rx) = mpsc::unbounded_channel();

        let handle = tokio::spawn(run_backpressure_monitor_with_signals(
            mock_audio.clone(),
            as_ux_sink(sink.clone()),
            overlay_tx,
            feedback_tx,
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
        assert_eq!(bp_events[0].1["session_id"], "bp-test-session");
        assert_eq!(bp_events[0].1["delta_dropped_16k_chunks"], 8);
        assert_eq!(bp_events[0].1["delta_dropped_ms"], 160);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn backpressure_rate_limits_alerts() {
        let (mock_audio, _sender) = MockAudioSource::new();
        let sink = Arc::new(CollectingEventSink::new());
        let (overlay_tx, _rx) = broadcast::channel::<OverlayPayload>(16);
        let (feedback_tx, _) = broadcast::channel(16);
        let last_feedback = Arc::new(ParkingMutex::new(None));
        let (signal_tx, mut signal_rx) = mpsc::unbounded_channel();

        let handle = tokio::spawn(run_backpressure_monitor_with_signals(
            mock_audio.clone(),
            as_ux_sink(sink.clone()),
            overlay_tx,
            feedback_tx,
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
            ctx.feedback_tx.clone(),
            session_id,
            terminal_state,
            None,
        );

        ctx.speech_handle.shutdown().await;
        let completed = tokio::time::timeout(Duration::from_secs(1), timeout_task).await;
        assert!(
            completed.is_ok(),
            "timeout task should complete when channel closes"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancelled_backpressure_task_reports_join_error() {
        let (ctx, handles) = make_test_context();
        let task = spawn_backpressure_task(
            ctx.audio_capture.clone(),
            as_ux_sink(handles.event_sink.clone()),
            ctx.overlay_tx.clone(),
            ctx.feedback_tx.clone(),
            "cancel-test".to_string(),
            Arc::new(ParkingMutex::new(None)),
        );

        task.abort();
        let result = task.await;
        assert!(result.is_err());
        assert!(result.err().is_some_and(|error| error.is_cancelled()));
    }
}
