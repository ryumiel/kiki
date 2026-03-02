//! PTT event loop — receives PTT press/release events and orchestrates audio
//! capture, speech recognition, bridge streaming, and intent dispatch.

mod context;
mod feedback;
mod press;
mod release;
mod session;
mod tasks;

use crate::audio::{AudioMixer, AudioSource, SfxBank};
use crate::bridge::stream::BridgeClient;
use crate::ux_events::UxEventSink;
use crate::SessionOwner;

use naval_aviation_core::{
    contracts::OverlayPayload,
    speech::{actor::SpeechHandle, ptt_dispatcher::PttDispatcher},
    world_model::{ActiveTx, WorldModel},
    CoreRuntime,
};

use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::{broadcast, watch, Mutex as TokioMutex, RwLock};

#[cfg(not(test))]
use session::PttMutableState;
#[cfg(test)]
pub(crate) use session::{PttMutableState, PttSession, PttSessionTerminalState};

use super::{PttEvent, PttHandler, PttTxSlot};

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

async fn handle_ptt_pressed(
    ctx: &PttEventLoopContext,
    channel: PttTxSlot,
    state: &mut PttMutableState,
) {
    press::handle_pressed(ctx, channel, state).await;
}

async fn handle_ptt_released(
    ctx: &PttEventLoopContext,
    dispatcher: &PttDispatcher,
    channel: PttTxSlot,
    state: &mut PttMutableState,
) {
    release::handle_released(ctx, dispatcher, channel, state).await;
}

#[allow(dead_code)]
async fn run_backpressure_monitor(
    audio_capture: Arc<dyn AudioSource>,
    event_sink: Arc<dyn UxEventSink>,
    overlay_tx: broadcast::Sender<OverlayPayload>,
    sfx_bank: Arc<Mutex<SfxBank>>,
    audio_mixer: Arc<Mutex<AudioMixer>>,
    session_id: String,
    last_feedback_at: Arc<Mutex<Option<Instant>>>,
) {
    tasks::run_backpressure_monitor(
        audio_capture,
        event_sink,
        overlay_tx,
        sfx_bank,
        audio_mixer,
        session_id,
        last_feedback_at,
    )
    .await;
}

#[allow(dead_code)]
pub(crate) fn overlay_for_outcome(
    outcome: &naval_aviation_core::speech::ptt_dispatcher::DispatchOutcome,
) -> (String, naval_aviation_core::contracts::OverlaySeverity) {
    feedback::overlay_for_outcome(outcome)
}

fn utc_timestamp_ms() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn utc_timestamp_epoch_ms() -> u64 {
    chrono::Utc::now().timestamp_millis() as u64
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

    #[test]
    fn test_recognition_partial_emits_subtitle() {
        let (overlay_tx, mut overlay_rx) = broadcast::channel::<OverlayPayload>(8);
        let session_id = "sess-partial-001".to_string();
        let text = "request refuel".to_string();

        let _ = overlay_tx.send(OverlayPayload::Subtitle {
            version: CONTRACT_VERSION.to_string(),
            text: format!("[Recognizing] {}", text),
            severity: Some(OverlaySeverity::Info),
            trace_id: Some(session_id.clone()),
        });

        let received = overlay_rx.try_recv().expect("overlay must be sent");
        match received {
            OverlayPayload::Subtitle {
                text: t,
                severity,
                trace_id,
                ..
            } => {
                assert_eq!(t, "[Recognizing] request refuel");
                assert!(matches!(severity, Some(OverlaySeverity::Info)));
                assert_eq!(trace_id.as_deref(), Some("sess-partial-001"));
            }
            _ => panic!("expected Subtitle payload"),
        }
    }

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
            OverlayPayload::Subtitle {
                text,
                severity,
                trace_id,
                ..
            } => {
                assert_eq!(text, "[Matched] COMMS.TANKER_REQUEST_REFUEL");
                assert!(matches!(severity, Some(OverlaySeverity::Info)));
                assert_eq!(trace_id.as_deref(), Some("sess-final-001"));
            }
            _ => panic!("expected Subtitle payload"),
        }
    }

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
