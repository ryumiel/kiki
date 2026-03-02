use crate::audio::{AudioLane, AudioMixer, SfxBank, SfxId};
use crate::ux_events::UxEventSink;

use naval_aviation_core::contracts::{CONTRACT_VERSION, OverlayPayload, OverlaySeverity};
use naval_aviation_core::speech::ptt_dispatcher::DispatchOutcome;

use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

pub(crate) fn emit_timeout_feedback(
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

pub(crate) fn overlay_for_outcome(outcome: &DispatchOutcome) -> (String, OverlaySeverity) {
    match outcome {
        DispatchOutcome::Dispatched { intent_id } => {
            (format!("[Matched] {}", intent_id), OverlaySeverity::Info)
        }
        DispatchOutcome::Blocked { intent_id, .. } => {
            (format!("[Matched] {}", intent_id), OverlaySeverity::Info)
        }
        DispatchOutcome::NoMatch | DispatchOutcome::AmbiguousRecipient { .. } => {
            ("[No Match]".to_string(), OverlaySeverity::Warning)
        }
        DispatchOutcome::Error(msg) => {
            (format!("[Error] {}", msg), OverlaySeverity::Error)
        }
    }
}

pub(crate) fn emit_press_error_feedback_with_cooldown(
    event_sink: &dyn UxEventSink,
    overlay_tx: &broadcast::Sender<OverlayPayload>,
    sfx_bank: &Arc<Mutex<SfxBank>>,
    audio_mixer: &Arc<Mutex<AudioMixer>>,
    last_error_feedback_at: &mut Option<Instant>,
    error: &str,
) {
    let now = Instant::now();
    let should_feedback = last_error_feedback_at
        .is_none_or(|t| now.duration_since(t) > Duration::from_secs(30));

    if !should_feedback {
        return;
    }

    *last_error_feedback_at = Some(now);
    let msg = format!("[Speech Error] {error}");

    let _ = overlay_tx.send(OverlayPayload::Subtitle {
        version: CONTRACT_VERSION.to_string(),
        text: msg.clone(),
        severity: Some(OverlaySeverity::Error),
        trace_id: None,
    });

    event_sink.emit_overlay(&msg, Some(5_000));

    if let Some(sfx) = sfx_bank.lock().get(SfxId::Error) {
        audio_mixer.lock().play_oneshot(AudioLane::Sfx, sfx);
    }
}
