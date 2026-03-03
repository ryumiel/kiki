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
        DispatchOutcome::NoMatch => {
            ("[No Match]".to_string(), OverlaySeverity::Warning)
        }
        DispatchOutcome::AmbiguousRecipient { candidates } => {
            let names = candidates.join(", ");
            (
                format!("[Ambiguous] {} \u{2014} say full callsign", names),
                OverlaySeverity::Warning,
            )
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::AudioMixer;
    use crate::ux_events::CollectingEventSink;
    use naval_aviation_core::speech::ptt_dispatcher::DispatchOutcome;
    use std::time::Duration;
    use tokio::sync::broadcast;

    #[test]
    fn maps_dispatched_outcome_to_matched_info() {
        let outcome = DispatchOutcome::Dispatched {
            intent_id: "COMMS.TANKER_REQUEST_REFUEL".to_string(),
        };
        let (text, severity) = overlay_for_outcome(&outcome);
        assert_eq!(text, "[Matched] COMMS.TANKER_REQUEST_REFUEL");
        assert!(matches!(severity, OverlaySeverity::Info));
    }

    #[test]
    fn maps_no_match_to_warning() {
        let (text, severity) = overlay_for_outcome(&DispatchOutcome::NoMatch);
        assert_eq!(text, "[No Match]");
        assert!(matches!(severity, OverlaySeverity::Warning));
    }

    #[test]
    fn maps_ambiguous_recipient_to_ambiguous_overlay() {
        let outcome = DispatchOutcome::AmbiguousRecipient {
            candidates: vec!["Arco 1-1".to_string(), "Arco 1-2".to_string()],
        };
        let (text, severity) = overlay_for_outcome(&outcome);
        assert!(text.starts_with("[Ambiguous]"));
        assert!(text.contains("Arco 1-1"));
        assert!(text.contains("Arco 1-2"));
        assert!(text.contains("say full callsign"));
        assert!(matches!(severity, OverlaySeverity::Warning));
    }

    #[test]
    fn no_match_still_returns_no_match_after_ambiguous_separation() {
        let (text, severity) = overlay_for_outcome(&DispatchOutcome::NoMatch);
        assert_eq!(text, "[No Match]");
        assert!(matches!(severity, OverlaySeverity::Warning));
    }

    #[test]
    fn maps_error_to_error_overlay() {
        let (text, severity) = overlay_for_outcome(&DispatchOutcome::Error("mic failure".to_string()));
        assert_eq!(text, "[Error] mic failure");
        assert!(matches!(severity, OverlaySeverity::Error));
    }

    #[test]
    fn suppresses_second_press_error_within_cooldown() {
        let sink = CollectingEventSink::new();
        let (overlay_tx, _overlay_rx) = broadcast::channel(8);
        let sfx_bank = Arc::new(Mutex::new(SfxBank::empty()));
        let audio_mixer = Arc::new(Mutex::new(AudioMixer::new_test(48_000)));
        let mut last_error_feedback_at = None;

        emit_press_error_feedback_with_cooldown(
            &sink,
            &overlay_tx,
            &sfx_bank,
            &audio_mixer,
            &mut last_error_feedback_at,
            "first",
        );
        let first_count = sink.events().len();
        assert!(first_count > 0);

        emit_press_error_feedback_with_cooldown(
            &sink,
            &overlay_tx,
            &sfx_bank,
            &audio_mixer,
            &mut last_error_feedback_at,
            "second",
        );
        assert_eq!(sink.events().len(), first_count);

        last_error_feedback_at = Some(Instant::now() - Duration::from_secs(31));
        emit_press_error_feedback_with_cooldown(
            &sink,
            &overlay_tx,
            &sfx_bank,
            &audio_mixer,
            &mut last_error_feedback_at,
            "third",
        );
        assert!(sink.events().len() > first_count);
    }
}
