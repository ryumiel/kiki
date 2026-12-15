/// Semantic PTT lifecycle events consumed by the earcon projector.
/// Each variant maps to exactly one SfxId (or silence).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PttFeedbackEvent {
    /// Partial recognition text received — no earcon (silence)
    RecognitionPartial { session_id: String, text: String },
    /// Final dispatch result after PTT release
    DispatchResult { outcome_kind: DispatchOutcomeKind },
    /// Speech session timed out
    Timeout { session_id: Option<String> },
    /// PTT press failed (e.g., Vosk session start error)
    PressError { message: String },
    /// Audio backpressure detected — chunks dropped
    Backpressure { session_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DispatchOutcomeKind {
    Queued,
    Executed,
    Blocked,
    NoMatch,
    Ambiguous,
    Error,
}

impl From<&kiki_speech::ptt_dispatcher::DispatchOutcome> for DispatchOutcomeKind {
    fn from(outcome: &kiki_speech::ptt_dispatcher::DispatchOutcome) -> Self {
        use kiki_speech::ptt_dispatcher::DispatchOutcome;
        match outcome {
            DispatchOutcome::Queued { .. } => DispatchOutcomeKind::Queued,
            DispatchOutcome::Executed { .. } => DispatchOutcomeKind::Executed,
            DispatchOutcome::Blocked { .. } => DispatchOutcomeKind::Blocked,
            DispatchOutcome::NoMatch => DispatchOutcomeKind::NoMatch,
            DispatchOutcome::AmbiguousRecipient { .. } => DispatchOutcomeKind::Ambiguous,
            DispatchOutcome::Error(_) => DispatchOutcomeKind::Error,
        }
    }
}

#[cfg(any(windows, test))]
impl PttFeedbackEvent {
    pub(crate) fn earcon(&self, enabled: bool) -> Option<crate::audio::SfxId> {
        if enabled {
            earcon_sfx_for_event(self)
        } else {
            None
        }
    }
}

/// Maps a PTT feedback event to an optional SfxId for earcon playback.
pub fn earcon_sfx_for_event(event: &PttFeedbackEvent) -> Option<crate::audio::SfxId> {
    use crate::audio::SfxId;
    match event {
        PttFeedbackEvent::RecognitionPartial { .. } => None,
        PttFeedbackEvent::DispatchResult { outcome_kind } => match outcome_kind {
            DispatchOutcomeKind::Queued => None,
            DispatchOutcomeKind::Executed => Some(SfxId::EarconConfirmed),
            DispatchOutcomeKind::Blocked => Some(SfxId::EarconBlocked),
            DispatchOutcomeKind::NoMatch
            | DispatchOutcomeKind::Ambiguous
            | DispatchOutcomeKind::Error => Some(SfxId::EarconWarning),
        },
        PttFeedbackEvent::Timeout { .. } => Some(SfxId::EarconWarning),
        PttFeedbackEvent::PressError { .. } => Some(SfxId::EarconWarning),
        PttFeedbackEvent::Backpressure { .. } => Some(SfxId::EarconWarning),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::SfxId;
    use kiki_speech::ptt_dispatcher::DispatchOutcome;

    #[test]
    fn dispatch_outcome_kind_from_all_variants() {
        assert_eq!(
            DispatchOutcomeKind::from(&DispatchOutcome::Queued {
                intent_id: "TEST".into()
            }),
            DispatchOutcomeKind::Queued
        );
        let executed = DispatchOutcome::Executed {
            intent_id: "TEST".to_string(),
        };
        assert!(matches!(
            DispatchOutcomeKind::from(&executed),
            DispatchOutcomeKind::Executed
        ));

        let blocked = DispatchOutcome::Blocked {
            intent_id: "TEST".to_string(),
            blocked_reason: "reason".to_string(),
        };
        assert!(matches!(
            DispatchOutcomeKind::from(&blocked),
            DispatchOutcomeKind::Blocked
        ));

        assert!(matches!(
            DispatchOutcomeKind::from(&DispatchOutcome::NoMatch),
            DispatchOutcomeKind::NoMatch
        ));

        let ambiguous = DispatchOutcome::AmbiguousRecipient {
            candidates: vec!["A".to_string()],
        };
        assert!(matches!(
            DispatchOutcomeKind::from(&ambiguous),
            DispatchOutcomeKind::Ambiguous
        ));

        let error = DispatchOutcome::Error("fail".to_string());
        assert!(matches!(
            DispatchOutcomeKind::from(&error),
            DispatchOutcomeKind::Error
        ));
    }

    #[test]
    fn recognition_partial_maps_to_none() {
        let event = PttFeedbackEvent::RecognitionPartial {
            session_id: "s1".to_string(),
            text: "hello".to_string(),
        };
        assert_eq!(earcon_sfx_for_event(&event), None);
    }

    #[test]
    fn dispatch_executed_maps_to_earcon_confirmed() {
        let event = PttFeedbackEvent::DispatchResult {
            outcome_kind: DispatchOutcomeKind::Executed,
        };
        assert_eq!(earcon_sfx_for_event(&event), Some(SfxId::EarconConfirmed));
    }

    #[test]
    fn dispatch_blocked_maps_to_earcon_blocked() {
        let event = PttFeedbackEvent::DispatchResult {
            outcome_kind: DispatchOutcomeKind::Blocked,
        };
        assert_eq!(earcon_sfx_for_event(&event), Some(SfxId::EarconBlocked));
    }

    #[test]
    fn timeout_maps_to_earcon_warning() {
        let event = PttFeedbackEvent::Timeout {
            session_id: Some("s1".to_string()),
        };
        assert_eq!(earcon_sfx_for_event(&event), Some(SfxId::EarconWarning));
    }

    #[test]
    fn backpressure_maps_to_earcon_warning() {
        let event = PttFeedbackEvent::Backpressure {
            session_id: "s1".to_string(),
        };
        assert_eq!(earcon_sfx_for_event(&event), Some(SfxId::EarconWarning));
    }

    #[test]
    fn press_error_maps_to_earcon_warning() {
        let event = PttFeedbackEvent::PressError {
            message: "mic failure".to_string(),
        };
        assert_eq!(earcon_sfx_for_event(&event), Some(SfxId::EarconWarning));
    }

    #[test]
    fn dispatch_no_match_maps_to_earcon_warning() {
        let event = PttFeedbackEvent::DispatchResult {
            outcome_kind: DispatchOutcomeKind::NoMatch,
        };
        assert_eq!(earcon_sfx_for_event(&event), Some(SfxId::EarconWarning));
    }

    #[test]
    fn dispatch_ambiguous_maps_to_earcon_warning() {
        let event = PttFeedbackEvent::DispatchResult {
            outcome_kind: DispatchOutcomeKind::Ambiguous,
        };
        assert_eq!(earcon_sfx_for_event(&event), Some(SfxId::EarconWarning));
    }

    #[test]
    fn dispatch_error_maps_to_earcon_warning() {
        let event = PttFeedbackEvent::DispatchResult {
            outcome_kind: DispatchOutcomeKind::Error,
        };
        assert_eq!(earcon_sfx_for_event(&event), Some(SfxId::EarconWarning));
    }
}
