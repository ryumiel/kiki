//! Integration presentation decisions. Publishers retain their existing visual paths.
use crate::audio::{AudioLane, AudioMixer, SfxBank, SfxId};
use kiki_core::contracts::{OverlaySeverity, ToolOutcome};
use kiki_speech::ptt_dispatcher::DispatchOutcome;
use parking_lot::Mutex;
use std::sync::Arc;

#[path = "feedback_policy.rs"]
mod policy;
use policy::{select, Fact};

tokio::task_local! {
    // Only set during a synchronous protected relay call. No state survives a handoff.
    pub(crate) static RELAY_OWNER: bool;
}

pub(crate) enum ResultFact<'a> {
    Response(&'a str, &'a kiki_core::contracts::ToolResponse),
    Direct(ToolOutcome),
    ChecklistChanged,
}

pub(crate) type Listener = Arc<dyn Fn(ResultFact<'_>) + Send + Sync>;

pub(crate) fn listener(output: impl Fn(Fact) + Send + Sync + 'static) -> Listener {
    Arc::new(move |event| {
        if !RELAY_OWNER.try_with(|owned| *owned).unwrap_or(true) {
            return;
        }
        let fact = match event {
            ResultFact::Response(intent, response) => match response.outcome.clone() {
                Some(ToolOutcome::Executed)
                    if intent.starts_with("CHK.") || intent.starts_with("CHECKLIST.") =>
                {
                    Fact::ChecklistChanged
                }
                Some(outcome) => Fact::Action(outcome),
                None => return,
            },
            ResultFact::Direct(outcome) => Fact::Action(outcome),
            ResultFact::ChecklistChanged => Fact::ChecklistChanged,
        };
        output(fact);
    })
}

#[cfg(test)]
pub(crate) fn record(
    core: &mut crate::runtime::CoreRuntime,
    enabled: bool,
) -> Arc<Mutex<Vec<SfxId>>> {
    let plays = Arc::new(Mutex::new(Vec::new()));
    let sink = plays.clone();
    core.live_feedback = Some(listener(move |fact| {
        sink.lock().extend(select(fact, enabled))
    }));
    plays
}

pub(crate) fn input(mixer: &Mutex<AudioMixer>, bank: &Mutex<SfxBank>, pressed: bool) {
    play(
        mixer,
        bank,
        if pressed { Fact::Started } else { Fact::Ended },
    );
}

pub(crate) fn play(mixer: &Mutex<AudioMixer>, bank: &Mutex<SfxBank>, fact: Fact) {
    let config = crate::settings::get_settings()
        .map(|s| s.vr.earcons)
        .unwrap_or_default();
    if let Some(id) = select(fact, config.enabled) {
        play_sample(mixer, bank, id, config.volume);
    }
}

pub(crate) fn play_warning(mixer: &Mutex<AudioMixer>, bank: &Mutex<SfxBank>, id: SfxId) {
    let config = crate::settings::get_settings()
        .map(|s| s.vr.earcons)
        .unwrap_or_default();
    if config.enabled {
        play_sample(mixer, bank, id, config.volume);
    }
}

fn play_sample(mixer: &Mutex<AudioMixer>, bank: &Mutex<SfxBank>, id: SfxId, volume: f32) {
    let Some(samples) = bank.lock().get(id).map(|samples| {
        samples
            .iter()
            .map(|s| s * volume.clamp(0., 1.))
            .collect::<Vec<_>>()
    }) else {
        return;
    };
    mixer.lock().play_oneshot(AudioLane::Sfx, &samples);
}

pub(crate) async fn subscribe(
    mut rx: tokio::sync::broadcast::Receiver<crate::ptt::feedback_event::PttFeedbackEvent>,
    mut admission: Option<crate::application::HeadlessAdmission>,
    mut output: impl FnMut(SfxId),
) {
    use tokio::sync::broadcast::error::RecvError;
    if let Some(gate) = &mut admission {
        if !gate.wait_until_ready().await {
            return;
        }
    }
    loop {
        match rx.recv().await {
            Ok(event) => {
                if let Some(id) = warning(&event) {
                    if admission.as_ref().is_none_or(|gate| gate.allows_work()) {
                        output(id);
                    }
                }
            }
            Err(RecvError::Lagged(n)) => log::warn!("Missed {n} recognition updates"),
            Err(RecvError::Closed) => break,
        }
    }
}

pub(crate) fn overlay_for_outcome(outcome: &DispatchOutcome) -> (String, OverlaySeverity) {
    match outcome {
        DispatchOutcome::Queued { intent_id }
        | DispatchOutcome::Executed { intent_id }
        | DispatchOutcome::Blocked { intent_id, .. } => {
            (format!("[Matched] {}", intent_id), OverlaySeverity::Info)
        }
        DispatchOutcome::NoMatch => ("[No Match]".to_string(), OverlaySeverity::Warning),
        DispatchOutcome::AmbiguousRecipient { candidates } => {
            let names = candidates.join(", ");
            (
                format!("[Ambiguous] {} \u{2014} say full callsign", names),
                OverlaySeverity::Warning,
            )
        }
        DispatchOutcome::Error(msg) => (format!("[Error] {}", msg), OverlaySeverity::Error),
    }
}

pub(crate) enum Recognition<'a> {
    Partial(&'a str),
    Timeout,
    PressError(&'a str),
    Backpressure(u32),
}

pub(crate) fn recognition(event: Recognition<'_>) -> (String, OverlaySeverity, u64) {
    use OverlaySeverity::*;
    match event {
        Recognition::Partial(text) => (format!("[Recognizing] {text}"), Info, 0),
        Recognition::Timeout => ("[Speech Timeout] Session timed out".into(), Warning, 3000),
        Recognition::PressError(error) => (format!("[Speech Error] {error}"), Error, 5000),
        Recognition::Backpressure(ms) => (
            format!("[Audio Lost] ~{ms}ms dropped — repeat your command"),
            Warning,
            5000,
        ),
    }
}

pub(crate) fn warning(event: &crate::ptt::feedback_event::PttFeedbackEvent) -> Option<SfxId> {
    use crate::ptt::feedback_event::{DispatchOutcomeKind, PttFeedbackEvent};
    match event {
        PttFeedbackEvent::RecognitionPartial { .. }
        | PttFeedbackEvent::DispatchResult {
            outcome_kind:
                DispatchOutcomeKind::Queued
                | DispatchOutcomeKind::Executed
                | DispatchOutcomeKind::Blocked,
        } => None,
        PttFeedbackEvent::DispatchResult { .. }
        | PttFeedbackEvent::Timeout { .. }
        | PttFeedbackEvent::PressError { .. }
        | PttFeedbackEvent::Backpressure { .. } => Some(SfxId::EarconWarning),
    }
}

#[cfg(all(test, feature = "audio-hardware"))]
mod tests {
    use super::*;

    #[test]
    fn live_feedback_drives_one_mixer_buffer_per_selected_cue() {
        let (mixer, _) = AudioMixer::new_test(48_000);
        let mixer = Mutex::new(mixer);
        let bank = Mutex::new(SfxBank::load(&crate::audio::resolve_sfx_dir(), 48_000).unwrap());
        for (fact, id) in [
            (Fact::Started, SfxId::PttPushed),
            (Fact::Ended, SfxId::PttReleased),
            (Fact::Action(ToolOutcome::Executed), SfxId::EarconConfirmed),
            (Fact::Action(ToolOutcome::Blocked), SfxId::EarconBlocked),
            (Fact::ChecklistChanged, SfxId::EarconConfirmed),
        ] {
            assert_eq!(select(fact, true), Some(id));
            play_sample(&mixer, &bank, id, 1.);
            let frames = bank.lock().get(id).unwrap().len();
            let samples = mixer.lock().mix_for_test(frames);
            assert!(samples.iter().any(|s| s.abs() > 0.0001));
            assert!(mixer.lock().mix_for_test(frames).iter().all(|s| *s == 0.));
        }
        assert_eq!(select(Fact::Started, false), None);
        assert_eq!(select(Fact::Ended, false), None);
        assert_eq!(select(Fact::Action(ToolOutcome::Queued), true), None);
    }
}
