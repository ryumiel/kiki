//! Integration presentation decisions.
use crate::audio::{AudioLane, AudioMixer, SfxBank, SfxId};
use kiki_core::checklists::runner::{
    ChecklistEngine, ChecklistOperationReason as Reason, ChecklistOperationResult,
};
use kiki_core::checklists::ChecklistStatus as Status;
use kiki_core::contracts::{
    ChecklistStatus, OverlayPayload, OverlaySeverity, ToolOutcome, ToolResponse,
};
use kiki_core::overlay::{Overlay, OverlayCard};
use kiki_speech::ptt_dispatcher::DispatchOutcome;
use parking_lot::Mutex;
use std::sync::Arc;
use tokio::sync::broadcast;

#[path = "feedback_policy.rs"]
mod policy;
use policy::{select, Fact};

tokio::task_local! {
    // Only set during a synchronous protected relay call. No state survives a handoff.
    pub(crate) static RELAY_OWNER: bool;
}

pub(crate) enum ResultFact<'a> {
    Action {
        intent: &'a str,
        outcome: ToolOutcome,
        reason: Option<&'a str>,
        trace: Option<&'a str>,
    },
    ChecklistResponse(&'a ToolResponse),
}

pub(crate) struct LiveFeedback {
    overlay: Overlay,
    audio: Option<Arc<dyn Fn(Fact) + Send + Sync>>,
    last_step: Option<(Status, String, Option<String>)>,
    mismatch: Option<(Status, String)>,
}

impl LiveFeedback {
    pub(crate) fn new(tx: broadcast::Sender<OverlayPayload>) -> Self {
        Self {
            overlay: Overlay::with_sender(tx),
            audio: None,
            last_step: None,
            mismatch: None,
        }
    }

    pub(crate) fn listen(&mut self, output: impl Fn(Fact) + Send + Sync + 'static) {
        self.audio = Some(Arc::new(output));
    }

    fn cue(&self, fact: Fact) {
        // Paired input still displays on the DCS host. Only the input owner plays audio.
        if RELAY_OWNER.try_with(|owned| *owned).unwrap_or(true) {
            if let Some(output) = &self.audio {
                output(fact);
            }
        }
    }

    pub(crate) fn publish(&self, event: ResultFact<'_>) {
        let fact = match event {
            ResultFact::Action {
                intent,
                outcome,
                reason,
                trace,
            } => {
                let card = match outcome {
                    ToolOutcome::Queued => OverlayCard::queued("Agent", intent),
                    ToolOutcome::Executed => OverlayCard::executed("Agent", intent),
                    ToolOutcome::Blocked => {
                        OverlayCard::blocked("Agent", intent, reason.unwrap_or_default())
                    }
                };
                self.overlay.render_card(card.with_trace_id(trace));
                Fact::Action(outcome)
            }
            ResultFact::ChecklistResponse(response) => match response.outcome.clone() {
                Some(ToolOutcome::Executed) => Fact::ChecklistChanged,
                Some(outcome) => Fact::Action(outcome),
                None => return,
            },
        };
        self.cue(fact);
    }

    #[cfg(not(debug_assertions))]
    pub(crate) fn catalog_unavailable(&self) {
        self.overlay.render_subtitle(
            "Intent catalog failed to load; COMMS intents unavailable",
            OverlaySeverity::Error,
            None,
        );
    }

    pub(crate) fn reset_checklist(&mut self) {
        self.last_step = None;
        self.mismatch = None;
    }

    pub(crate) fn automatic_checklist(&mut self, engine: &ChecklistEngine, reason: Reason) {
        if reason != Reason::EvidenceMismatch {
            self.mismatch = None;
        }
        if matches!(
            reason,
            Reason::Started | Reason::Advanced | Reason::EvidenceMismatch
        ) {
            self.checklist(engine, reason, None, false);
        }
    }

    pub(crate) fn explicit_checklist(
        &mut self,
        engine: &ChecklistEngine,
        result: &ChecklistOperationResult,
        trace: Option<&str>,
    ) {
        if result.executed {
            self.mismatch = None;
        }
        self.checklist(engine, result.reason, trace, true);
    }

    fn checklist(
        &mut self,
        engine: &ChecklistEngine,
        reason: Reason,
        trace: Option<&str>,
        explicit: bool,
    ) {
        let (Some(status), Some(step)) = (engine.status(), engine.current_step()) else {
            return;
        };
        let next = engine.next_step();
        let fingerprint = (status, step.to_owned(), next.map(str::to_owned));
        if explicit || self.last_step.as_ref() != Some(&fingerprint) {
            let title = engine
                .active_checklist_id()
                .and_then(kiki_core::checklists::find_definition)
                .map(|definition| definition.title)
                .unwrap_or_else(|| "Checklist".to_owned());
            let state = match status {
                Status::Active => ChecklistStatus::Active,
                Status::Completed => ChecklistStatus::Completed,
                Status::Aborted => ChecklistStatus::Aborted,
                Status::Inactive => return,
            };
            self.overlay
                .render_checklist(&title, state, step, next, trace);
            self.last_step = Some(fingerprint);
            // Explicit actions already have a response and its own cue.
            if !explicit {
                self.cue(Fact::ChecklistChanged);
            }
        }
        if reason == Reason::EvidenceMismatch {
            let key = (status, step.to_owned());
            if explicit || self.mismatch.as_ref() != Some(&key) {
                self.overlay.render_subtitle(
                    "Gear indication mismatch — correct it before advancing",
                    OverlaySeverity::Warning,
                    trace,
                );
                self.mismatch = Some(key);
            }
        }
    }
}

pub(crate) fn radio(tx: &broadcast::Sender<OverlayPayload>, msg: &crate::runtime::RadioMessage) {
    Overlay::with_sender(tx.clone()).render_subtitle(
        &format!("[{}] {}", msg.sender, msg.text),
        OverlaySeverity::Info,
        None,
    );
}

#[cfg(test)]
pub(crate) fn record(
    core: &mut crate::runtime::CoreRuntime,
    enabled: bool,
) -> Arc<Mutex<Vec<SfxId>>> {
    let plays = Arc::new(Mutex::new(Vec::new()));
    let sink = plays.clone();
    core.live_feedback
        .listen(move |fact| sink.lock().extend(select(fact, enabled)));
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

#[cfg(test)]
#[test]
fn live_feedback_radio_preserves_sender_and_original_text_once() {
    let (output, mut rx) = broadcast::channel(4);
    radio(
        &output,
        &crate::runtime::RadioMessage {
            sender: "Tower".into(),
            text: "Ready?".into(),
        },
    );
    assert!(matches!(rx.try_recv(), Ok(OverlayPayload::Subtitle {
        text, severity: Some(OverlaySeverity::Info), trace_id: None, ..
    }) if text == "[Tower] Ready?"));
    assert!(rx.try_recv().is_err());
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
