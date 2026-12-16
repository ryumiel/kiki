//! One local radio handoff on this connection. TX4 never creates an attempt.
use super::{Peer, PttEventLoopContext};
use crate::audio::SfxId;
use kiki_core::contracts::{OverlayPayload, OverlaySeverity, CONTRACT_VERSION};
use serde_json::Value;
use tokio::time::{Duration, Instant};

const SHORT: Duration = Duration::from_secs(5);
const SILENCE: Duration = Duration::from_secs(45);

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(super) enum Notice {
    Processing,
    Delayed,
    Failed,
    Unconfirmed,
    Finished,
}

enum Stage {
    Admission {
        start: Option<u64>,
    },
    Sending {
        end_started: bool,
    },
    Response {
        end: u64,
        sent: Instant,
        active: bool,
        notified: bool,
    },
    Terminal(Notice),
}

pub(super) struct Attempt {
    pub(super) key: uuid::Uuid,
    operation: String,
    utterance: u32,
    progress: Instant,
    stage: Stage,
    visible: bool,
    wait_mixer: Option<std::sync::Arc<parking_lot::Mutex<crate::audio::AudioMixer>>>,
}

impl Attempt {
    pub(super) fn new(operation: String, utterance: u32, now: Instant) -> Self {
        Self {
            key: uuid::Uuid::new_v4(),
            operation,
            utterance,
            progress: now,
            stage: Stage::Admission { start: None },
            visible: true,
            wait_mixer: None,
        }
    }

    pub(super) fn expire_grant(&mut self, now: Instant) -> bool {
        if matches!(self.stage, Stage::Admission { .. })
            && now.duration_since(self.progress) >= SHORT
        {
            self.stage = Stage::Terminal(Notice::Failed);
            return true;
        }
        false
    }

    pub(super) fn check_send_deadline(&self) -> std::io::Result<()> {
        if matches!(self.stage, Stage::Admission { .. } | Stage::Sending { .. })
            && self.progress.elapsed() >= SHORT
        {
            // Leave retirement to the event loop after releasing the write fences.
            return Err(std::io::ErrorKind::WouldBlock.into());
        }
        Ok(())
    }

    pub(super) fn written(&mut self, frame: &Value, complete: bool, now: Instant) {
        if frame["operation_id"] != self.operation || frame["utterance_id"] != self.utterance {
            return;
        }
        match (&mut self.stage, frame["type"].as_str()) {
            (Stage::Admission { start }, Some("utterance_start")) if complete => {
                *start = frame["request_id"].as_u64();
            }
            (Stage::Sending { end_started }, Some("input_audio" | "utterance_end")) => {
                self.progress = now;
                if frame["type"] == "utterance_end" {
                    *end_started = true;
                    if complete {
                        self.stage = Stage::Response {
                            end: frame["request_id"].as_u64().expect("outbound request"),
                            sent: now,
                            active: false,
                            notified: false,
                        };
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn cancel_tone(&mut self) {
        if let Some(mixer) = self.wait_mixer.take() {
            mixer.lock().set_wait_tone(None);
        }
    }

    pub(super) fn received(&mut self, msg: &Value, first_audio: bool, now: Instant) {
        if matches!(self.stage, Stage::Terminal(_)) {
            return;
        }
        let same = msg["operation_id"] == self.operation;
        if msg["type"] == "input_aborted"
            && same
            && msg["utterance_id"] == self.utterance
            && !matches!(self.stage, Stage::Response { active: true, .. })
        {
            self.cancel_tone();
            self.stage = Stage::Terminal(Notice::Failed);
            return;
        }
        let request = msg["request_id"].as_u64();
        let ok = msg["result"] == "ok";
        match &mut self.stage {
            Stage::Admission { start: Some(id) }
                if msg["type"] == "reply" && request == Some(*id) =>
            {
                if !ok {
                    self.stage = Stage::Terminal(Notice::Failed);
                } else if same {
                    self.progress = now;
                    self.stage = Stage::Sending { end_started: false };
                }
            }
            Stage::Response { end, active, .. }
                if !*active && msg["type"] == "reply" && request == Some(*end) =>
            {
                if !ok {
                    // A stale request or a changed operation does not prove
                    // whether the provider already acted on the audio.
                    self.stage = Stage::Terminal(
                        if same
                            && matches!(
                                (msg["result"].as_str(), msg["reason"].as_str()),
                                (Some("busy" | "invalid" | "capacity"), _)
                                    | (
                                        Some("not_ready"),
                                        Some(
                                            "definition_required"
                                                | "provider_input_failed"
                                                | "provider_unavailable"
                                                | "media_not_ready"
                                        )
                                    )
                            )
                        {
                            Notice::Failed
                        } else {
                            Notice::Unconfirmed
                        },
                    );
                } else if same && msg["reason"] == "output_active" {
                    *active = true;
                    self.progress = now;
                }
            }
            // v3 serializes generation after the matching end reply. A status
            // has no request id. Only accept the cursor advanced by this input.
            Stage::Response { active: true, .. } if same && first_audio => {
                self.stage = Stage::Terminal(Notice::Finished);
            }
            Stage::Response { active: true, .. }
                if same
                    && msg["type"] == "status"
                    && msg["next_utterance_id"] == u64::from(self.utterance) + 1
                    && msg["input_active"] == false
                    && msg["output_active"] == false =>
            {
                self.stage = Stage::Terminal(match msg["reason"].as_str() {
                    Some("response_completed") => Notice::Finished,
                    // Rio retired the response, but a Core action may have run.
                    Some("context_changed") if msg["mode"] == "dcs" => Notice::Unconfirmed,
                    _ => return,
                });
            }
            _ => {}
        }
        if matches!(self.stage, Stage::Terminal(_)) {
            self.cancel_tone();
        }
    }

    fn lost(&self) -> Notice {
        match self.stage {
            Stage::Sending { end_started: true } | Stage::Response { .. } => Notice::Unconfirmed,
            _ => Notice::Failed,
        }
    }

    fn poll(&mut self, now: Instant, connected: bool) -> Option<Notice> {
        let elapsed = now.duration_since(self.progress);
        match &mut self.stage {
            Stage::Terminal(result) => Some(*result),
            _ if !connected => Some(self.lost()),
            Stage::Response { .. } if elapsed >= SILENCE => Some(Notice::Unconfirmed),
            Stage::Response { sent, notified, .. }
                if !*notified && now.duration_since(*sent) >= SHORT =>
            {
                *notified = true;
                Some(Notice::Delayed)
            }
            Stage::Admission { .. } | Stage::Sending { .. } if elapsed >= SHORT => {
                Some(self.lost())
            }
            _ => None,
        }
    }
}

impl Peer {
    pub(super) fn delivery_notice(&mut self, now: Instant) -> Option<Notice> {
        let attempt = self.delivery.as_mut()?;
        if !attempt.visible && matches!(attempt.stage, Stage::Response { .. } | Stage::Terminal(_))
        {
            self.delivery = None;
            return None;
        }
        let sending = matches!(
            attempt.stage,
            Stage::Admission { .. } | Stage::Sending { .. }
        );
        let owns = self.lease.as_ref().is_some_and(|lease| {
            lease.operation == attempt.operation && lease.utterance == attempt.utterance
        });
        let connected = !self.closed
            && self.attachment.operation() == Some(attempt.operation.as_str())
            && (!sending || owns);
        let notice = attempt.poll(now, connected)?;
        let visible = attempt.visible;
        if notice != Notice::Delayed {
            attempt.cancel_tone();
            self.delivery = None;
            if sending && owns && !self.closed {
                // A held late grant must still pass through the discarded
                // capture so v3 can abort it without releasing any audio.
                let lease = self.lease.take().expect("matching fallback lease");
                self.attachment.cancel(&lease.last_press);
                self.attachment
                    .retire_queued(&lease.operation, lease.utterance);
                // Never retire an unrelated control frame in front of our input.
                if self
                    .partial
                    .as_ref()
                    .is_some_and(|p| lease.owns_frame(&p.frame))
                    || self.retire_replaced_protected_write().is_err()
                {
                    self.close();
                }
            }
        }
        visible.then_some(notice)
    }

    pub(super) fn present_delivery(&mut self, ctx: &PttEventLoopContext) {
        let Some(key) = self.delivery.as_ref().map(|a| a.key) else {
            return;
        };
        if let Some(notice) = self.delivery_notice(Instant::now()) {
            if let Some(attempt) = &mut self.delivery {
                attempt.wait_mixer = Some(ctx.audio_mixer.clone());
            }
            present(ctx, notice, Some(key));
        }
    }

    // Rio assigns increasing output IDs within one operation. A local
    // device error cannot change whether an authenticated first frame arrived.
    pub(super) fn observe_first_audio(&mut self, message: &Value) {
        if message["type"] != "output_audio"
            || message["start_sample"] != 0
            || message["operation_id"].as_str() != self.attachment.operation()
            || self.attachment.has_output()
        {
            return;
        }
        let Some(id) = message["output_id"]
            .as_u64()
            .filter(|id| *id > self.last_output_id)
        else {
            return;
        };
        if let Some(attempt) = &mut self.delivery {
            // The attachment validates again before handing PCM to the sink.
            // Cancel the delayed cue before the callback can consume speech.
            if super::validate_server(message).is_err() {
                return;
            }
            attempt.received(message, true, Instant::now());
        }
        self.last_output_id = id;
    }

    pub(super) fn supersede_delivery(&mut self, ctx: &PttEventLoopContext) {
        if let Some(attempt) = &mut self.delivery {
            if attempt.visible {
                attempt.visible = false;
                attempt.cancel_tone();
                present(ctx, Notice::Finished, Some(attempt.key));
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Cue {
    Wait,
    Warning,
}

impl Notice {
    fn presentation(self, enabled: bool) -> (&'static str, OverlaySeverity, Option<Cue>) {
        use OverlaySeverity::{Info, Warning};
        match self {
            Self::Processing => ("Processing…", Info, None),
            Self::Delayed => ("Still processing…", Info, enabled.then_some(Cue::Wait)),
            Self::Failed => (
                "Could not deliver the request.",
                Warning,
                enabled.then_some(Cue::Warning),
            ),
            Self::Unconfirmed => (
                "Could not confirm whether the request was processed.",
                Warning,
                enabled.then_some(Cue::Warning),
            ),
            Self::Finished => ("", Info, None),
        }
    }
}

pub(super) fn present(ctx: &PttEventLoopContext, notice: Notice, key: Option<uuid::Uuid>) {
    if notice == Notice::Finished {
        render(ctx, notice, key, false, 0.);
        return;
    }
    let config = crate::settings::get_settings()
        .map(|s| s.vr.earcons)
        .unwrap_or_default();
    render(ctx, notice, key, config.enabled, config.volume);
}

pub(super) fn render(
    ctx: &PttEventLoopContext,
    notice: Notice,
    key: Option<uuid::Uuid>,
    enabled: bool,
    volume: f32,
) {
    let (text, severity, cue) = notice.presentation(enabled);
    ctx.audio_mixer
        .lock()
        .set_wait_tone((cue == Some(Cue::Wait)).then_some(volume));
    if cue == Some(Cue::Warning) {
        crate::live_feedback::play_warning(&ctx.audio_mixer, &ctx.sfx_bank, SfxId::EarconWarning);
    }
    // Never emit an ordinary empty subtitle. Only the scoped wait can be cleared.
    if notice == Notice::Finished && key.is_none() {
        return;
    }
    let _ = ctx.overlay_tx.send(OverlayPayload::Subtitle {
        version: CONTRACT_VERSION.into(),
        text: text.into(),
        severity: Some(severity),
        trace_id: key.map(|key| format!("rio-wait:{key}")),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn frame(kind: &str, id: u32) -> Value {
        json!({"type":kind,"operation_id":"op","utterance_id":7,"request_id":id})
    }

    fn reply(request: u32, reason: &str) -> Value {
        json!({"type":"reply","request_id":request,"operation_id":"op","result":"ok","reason":reason})
    }

    fn admitted(now: Instant) -> Attempt {
        let mut a = Attempt::new("op".into(), 7, now);
        a.written(&frame("utterance_start", 10), true, now);
        a.received(&reply(10, "input_admitted"), false, now);
        a
    }

    fn sent(now: Instant) -> Attempt {
        let mut a = admitted(now);
        a.written(&frame("utterance_end", 11), true, now);
        a
    }

    const EPS: Duration = Duration::from_millis(1);

    #[test]
    fn admission_and_stalls_use_only_real_progress() {
        let t = Instant::now();
        for delta in [SHORT - EPS, SHORT, SHORT + EPS] {
            let mut a = Attempt::new("op".into(), 7, t);
            a.written(&frame("utterance_start", 10), true, t + SHORT - EPS);
            let expected = (delta >= SHORT).then_some(Notice::Failed);
            assert_eq!(a.poll(t + delta, true), expected);
            let mut a = admitted(t);
            for second in [4, 8, 12] {
                let now = t + Duration::from_secs(second);
                assert_eq!(a.poll(now, true), None);
                a.written(&frame("input_audio", 0), false, now);
            }
            assert_eq!(a.poll(t + Duration::from_secs(12) + delta, true), expected);
            let mut a = admitted(t);
            a.written(&frame("utterance_end", 11), false, t);
            assert_eq!(
                a.poll(t + delta, true),
                (delta >= SHORT).then_some(Notice::Unconfirmed)
            );
        }
    }

    #[test]
    fn first_active_moves_only_silence_deadline() {
        let t = Instant::now();
        let active = reply(11, "output_active");
        for delta in [SILENCE - EPS, SILENCE, SILENCE + EPS] {
            let mut a = sent(t);
            let ack = t + Duration::from_secs(3);
            a.received(&active, false, ack);
            assert_eq!(a.poll(t + SHORT - EPS, true), None);
            assert_eq!(a.poll(t + SHORT, true), Some(Notice::Delayed));
            assert_eq!(a.poll(t + SHORT + EPS, true), None);
            a.received(&active, false, t + Duration::from_secs(40));
            a.received(&json!({"type":"heartbeat"}), false, t + SILENCE);
            assert_eq!(
                a.poll(ack + delta, true),
                (delta >= SILENCE).then_some(Notice::Unconfirmed)
            );
        }
        let mut a = sent(t);
        a.received(&reply(10, "output_active"), false, t + SHORT);
        assert_eq!(a.poll(t + SHORT + EPS, true), Some(Notice::Delayed));
        assert_eq!(a.poll(t + SILENCE, true), Some(Notice::Unconfirmed));
    }

    #[test]
    fn first_audio_or_silent_completion_stops_both_clocks() {
        let t = Instant::now();
        for audio in [true, false] {
            for delta in [SHORT - EPS, Duration::from_secs(8)] {
                let mut a = sent(t);
                a.received(&reply(11, "output_active"), false, t);
                let mut msg = json!({"type":"status","reason":"response_completed",
                    "operation_id":"op","input_active":false,"output_active":false,"next_utterance_id":9});
                a.received(&msg, false, t);
                msg["next_utterance_id"] = json!(8);
                if audio {
                    msg = frame("output_audio", 0);
                }
                let mut other = msg.clone();
                other["operation_id"] = json!("other");
                a.received(&other, audio, t);
                assert_eq!(
                    a.poll(t + delta, true),
                    (delta >= SHORT).then_some(Notice::Delayed)
                );
                a.received(&msg, audio, t + delta);
                assert_eq!(a.poll(t + SILENCE, true), Some(Notice::Finished));
            }
        }
    }

    #[test]
    fn context_retirement_requires_the_acknowledged_idle_turn_before_first_audio() {
        let t = Instant::now();
        let retired = json!({"type":"status","mode":"dcs","reason":"context_changed",
            "operation_id":"op","next_utterance_id":8,"input_active":false,"output_active":false});
        let mut a = sent(t);
        a.received(&retired, false, t);
        assert_eq!(a.poll(t, true), None);
        a.received(&reply(11, "output_active"), false, t);
        for (field, value) in [
            ("operation_id", json!("other")),
            ("next_utterance_id", json!(7)),
            ("next_utterance_id", json!(9)),
            ("input_active", json!(true)),
            ("output_active", json!(true)),
            ("mode", json!("general")),
        ] {
            let mut unrelated = retired.clone();
            unrelated[field] = value;
            a.received(&unrelated, false, t);
            assert_eq!(a.poll(t, true), None);
        }
        a.received(&frame("output_audio", 0), true, t);
        a.received(&retired, false, t);
        assert_eq!(a.poll(t, true), Some(Notice::Finished));

        let mut next = sent(t);
        next.utterance = 8;
        next.received(&reply(11, "output_active"), false, t);
        next.received(&retired, false, t);
        assert_eq!(next.poll(t + SHORT, true), Some(Notice::Delayed));
    }

    #[test]
    fn provider_loss_does_not_prove_rejection() {
        let t = Instant::now();
        for (reason, expected) in [
            ("provider_input_failed", Notice::Failed),
            ("provider_lost", Notice::Unconfirmed),
        ] {
            let mut a = sent(t);
            let mut message = reply(11, reason);
            message["result"] = json!("not_ready");
            a.received(&message, false, t);
            assert_eq!(a.poll(t, true), Some(expected));
        }
    }

    #[test]
    fn warnings_share_one_cue_and_muting_keeps_the_message() {
        for (notice, cue) in [
            (Notice::Failed, Cue::Warning),
            (Notice::Unconfirmed, Cue::Warning),
            (Notice::Delayed, Cue::Wait),
        ] {
            let (text, _, actual) = notice.presentation(true);
            assert_eq!(actual, Some(cue));
            let (muted, _, silent) = notice.presentation(false);
            assert_eq!(text, muted);
            assert_eq!(silent, None);
        }
        assert_ne!(
            Notice::Failed.presentation(true).0,
            Notice::Unconfirmed.presentation(true).0
        );
    }
}
