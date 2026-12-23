#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
use crate::supervisor::process::VoiceStatusUpdate;

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const MAX_FRAME_SAMPLES: usize = 480;

fn encode_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk[0];
        let b = chunk.get(1).copied().unwrap_or(0);
        let c = chunk.get(2).copied().unwrap_or(0);
        out.push(BASE64[(a >> 2) as usize] as char);
        out.push(BASE64[(((a & 3) << 4) | (b >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            BASE64[(((b & 15) << 2) | (c >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            BASE64[(c & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

pub(crate) fn encode_pcm(samples: &[i16]) -> String {
    encode_bytes(
        &samples
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect::<Vec<_>>(),
    )
}

pub(crate) fn decode_pcm(encoded: &str) -> Option<Vec<i16>> {
    if encoded.is_empty()
        || !encoded.len().is_multiple_of(4)
        || encoded.len() > 4 * (MAX_FRAME_SAMPLES * 2).div_ceil(3)
    {
        return None;
    }
    let mut bytes = Vec::new();
    for chunk in encoded.as_bytes().as_chunks::<4>().0.iter() {
        let value = |b| BASE64.iter().position(|&x| x == b).map(|v| v as u8);
        let a = value(chunk[0])?;
        let b = value(chunk[1])?;
        bytes.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = value(chunk[2])?;
            bytes.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                bytes.push((c << 6) | value(chunk[3])?);
            }
        } else if chunk[3] != b'=' {
            return None;
        }
    }
    if bytes.is_empty()
        || !bytes.len().is_multiple_of(2)
        || bytes.len() > MAX_FRAME_SAMPLES * 2
        || encode_bytes(&bytes) != encoded
    {
        return None;
    }
    Some(
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoder_enforces_wire_frame_sample_limit() {
        let frame = vec![123_i16; MAX_FRAME_SAMPLES];
        assert_eq!(decode_pcm(&encode_pcm(&frame)), Some(frame));
        assert_eq!(
            decode_pcm(&encode_pcm(&vec![123_i16; MAX_FRAME_SAMPLES + 1])),
            None
        );
    }
    #[test]
    fn pcm_base64_is_canonical_and_rejects_malformed_frames() {
        assert_eq!(encode_pcm(&[1, -2, 32767]), "AQD+//9/");
        assert_eq!(decode_pcm("AQD+//9/"), Some(vec![1, -2, 32767]));
        for invalid in ["", "AQ=", "AQ==", "AQD_/38=", "AQD+/3/="] {
            assert_eq!(decode_pcm(invalid), None, "{invalid}");
        }
    }
}

use serde_json::{json, Value};

pub(crate) const MAX_UTTERANCE_SAMPLES: usize = 480_000;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Press {
    pub control: String,
    pub context: Value,
    pub edge: u64,
    pub generation: u64,
    pub operation: String,
}

struct Capture {
    press: Press,
    operation: String,
    id: u32,
    request: u32,
    samples: Vec<i16>,
    sent: usize,
    down: bool,
    admitted: bool,
    discarded: bool,
}

struct Interruption {
    operation: String,
    output: u32,
    played_samples: Option<u64>,
    request: Option<(u32, u32)>,
}

impl Interruption {
    fn belongs_to(&self, capture: &Capture) -> bool {
        self.operation == capture.operation && self.request == Some((capture.id, capture.request))
    }
}

#[cfg(any(
    test,
    all(any(windows, target_os = "macos"), feature = "audio-hardware")
))]
#[derive(Clone, Debug, PartialEq, Eq)]
enum EndTarget {
    Operation(String),
    PendingStart(u32),
    Idle,
}

/// Owns v3 operation and utterance state. Authoritative status enables capture.
pub(crate) struct Attachment {
    generation: u64,
    operation: Option<String>,
    cursor: u32,
    next_request: u32,
    pending: Option<Capture>,
    starting: bool,
    start_request: Option<u32>,
    #[cfg(any(
        test,
        all(any(windows, target_os = "macos"), feature = "audio-hardware")
    ))]
    assigned_start_operation: Option<String>,
    ending: bool,
    outgoing: Vec<Value>,
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    prepared_end: Option<u64>,
    output: Option<Output>,
    interruption: Option<Interruption>,
    retired: std::collections::HashSet<(String, u32)>,
    #[cfg(test)]
    end_after_reconnect: bool,
    #[cfg(any(
        test,
        all(any(windows, target_os = "macos"), feature = "audio-hardware")
    ))]
    end_target: Option<EndTarget>,
}

fn keep_during_operation_reset(message: &Value) -> bool {
    matches!(
        message["type"].as_str(),
        Some(
            "conversation_restart"
                | "activity_request"
                | kiki_desktop_contracts::general_settings::GET
                | kiki_desktop_contracts::general_settings::PUT
                | "capability_publish_v2"
                | "capability_result"
                | "core_relay_publish_v2"
                | "core_relay_withdraw"
                | "core_relay_timer_elapsed"
                | "core_relay_observation_validity"
                | "world_snapshot"
                | "world_delta"
                | "core_relay_notice"
                | "core_relay_result"
        )
    ) || (message["type"] == "media_ready" && message["ready"] == false)
}

impl Attachment {
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn operation(&self) -> Option<&str> {
        self.operation.as_deref()
    }
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn accepts_start(&self) -> bool {
        self.operation.is_none() && !self.starting && !self.ending
    }
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn pending_admission(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|capture| !capture.admitted && !capture.discarded)
    }
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn is_pending_grant(&self, message: &Value) -> bool {
        self.pending.as_ref().is_some_and(|pending| {
            !pending.admitted
                && !pending.discarded
                && pending.request != 0
                && message["type"] == "reply"
                && message["result"] == "ok"
                && message["request_id"] == pending.request
                && message["operation_id"] == pending.operation
                && !self.outgoing.iter().any(|frame| {
                    frame["type"] == "utterance_start" && frame["request_id"] == pending.request
                })
        })
    }
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn after_handshake(generation: u64) -> Self {
        let mut attachment = Self::new(generation);
        attachment.next_request = 3;
        attachment
    }
    pub(crate) fn new(generation: u64) -> Self {
        Self {
            generation,
            operation: None,
            cursor: 1,
            next_request: 1,
            pending: None,
            starting: false,
            start_request: None,
            #[cfg(any(
                test,
                all(any(windows, target_os = "macos"), feature = "audio-hardware")
            ))]
            assigned_start_operation: None,
            ending: false,
            outgoing: Vec::new(),
            #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
            prepared_end: None,
            output: None,
            interruption: None,
            retired: std::collections::HashSet::new(),
            #[cfg(test)]
            end_after_reconnect: false,
            #[cfg(any(
                test,
                all(any(windows, target_os = "macos"), feature = "audio-hardware")
            ))]
            end_target: None,
        }
    }
    fn request(&mut self) -> u32 {
        let id = self.next_request;
        self.next_request += 1;
        id
    }
    #[cfg(test)]
    pub(crate) fn start(&mut self) {
        self.start_with_prompts(None);
    }
    #[cfg(any(
        test,
        all(any(windows, target_os = "macos"), feature = "audio-hardware")
    ))]
    pub(crate) fn start_with_prompts(&mut self, prompts: Option<Value>) -> bool {
        self.start_with_prompt_field("prompts", prompts)
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn start_with_prompt_sets(&mut self, sets: Value) -> bool {
        self.start_with_prompt_field("prompt_sets", Some(sets))
    }

    #[cfg(any(
        test,
        all(any(windows, target_os = "macos"), feature = "audio-hardware")
    ))]
    fn start_with_prompt_field(&mut self, field: &str, prompts: Option<Value>) -> bool {
        if self.operation.is_some() || self.starting || self.ending {
            return false;
        }
        if let Some(p) = prompts.as_ref().filter(|_| field == "prompts") {
            let Some(fields) = p.as_object() else {
                return false;
            };
            if fields.iter().any(|(k, v)| {
                !matches!(k.as_str(), "user_profile" | "ai_persona")
                    || v.as_str().is_none_or(|s| s.len() > 2048)
            }) {
                return false;
            }
        }
        self.starting = true;
        let id = self.request();
        self.start_request = Some(id);
        let mut message = json!({"type":"start","request_id":id});
        if let Some(prompts) = prompts {
            message[field] = prompts;
        }
        self.outgoing.push(message);
        true
    }
    pub(crate) fn status(&mut self, operation: Option<String>, cursor: Option<u32>) {
        if self.ending && operation.is_some() {
            return;
        }
        if self.starting && operation.is_none() && !self.ending {
            return;
        }
        let same_operation = self.operation == operation;
        if !same_operation {
            self.pending = None;
            self.outgoing.retain(keep_during_operation_reset);
            self.interruption = None;
        }
        self.operation = operation;
        let authoritative_cursor = cursor.unwrap_or(1);
        self.cursor = if same_operation {
            self.cursor.max(authoritative_cursor)
        } else {
            authoritative_cursor
        };
        self.starting = false;
        self.start_request = None;
        #[cfg(any(
            test,
            all(any(windows, target_os = "macos"), feature = "audio-hardware")
        ))]
        {
            self.assigned_start_operation = None;
            self.end_target = None;
        }
        self.ending = false;
    }
    pub(crate) fn press(&mut self, press: Press) -> bool {
        if self.ending
            || self.operation.as_deref() != Some(press.operation.as_str())
            || self.generation != press.generation
        {
            return false;
        }
        if let Some(p) = &mut self.pending {
            if !p.admitted
                && !p.down
                && !p.discarded
                && p.press.control == press.control
                && p.press.context == press.context
                && p.press.context.get("recipient_class").is_none()
            {
                p.press = press;
                p.down = true;
                return true;
            }
            return false;
        }
        let fallback = press.context.get("recipient_class").is_some();
        let waiting = self.output.is_some() && !fallback;
        let discard = self.output.is_some() && fallback;
        let id = self.cursor;
        self.cursor += 1;
        self.pending = Some(Capture {
            press,
            operation: self.operation.clone().unwrap(),
            id,
            request: 0,
            samples: Vec::new(),
            sent: 0,
            down: true,
            admitted: false,
            discarded: discard,
        });
        if !waiting {
            self.send_pending_start();
        }
        true
    }
    fn send_pending_start(&mut self) {
        if self.pending.as_ref().is_none_or(|p| p.request != 0) {
            return;
        }
        let request = self.request();
        let p = self.pending.as_mut().unwrap();
        p.request = request;
        let interruption = self
            .interruption
            .as_mut()
            .filter(|report| {
                report.operation == p.operation
                    && report.request.is_none()
                    && p.press.context.get("recipient_class").is_none()
            })
            .map(|report| {
                report.request = Some((p.id, request));
                match report.played_samples {
                    Some(samples) => json!({"kind":"position_estimated", "output_id":report.output, "played_samples":samples}),
                    None => json!({"kind":"position_unavailable", "output_id":report.output}),
                }
            })
            .unwrap_or_else(|| json!({"kind":"none"}));
        self.outgoing.push(json!({"type":"utterance_start","request_id":request,"operation_id":p.operation,"utterance_id":p.id,"interruption":interruption,"context":p.press.context}));
    }

    fn start_is_queued(&self, request: u32) -> bool {
        self.outgoing
            .iter()
            .any(|m| m["type"] == "utterance_start" && m["request_id"] == request)
    }
    pub(crate) fn capture(&mut self, press: &Press, samples: &[i16]) {
        let Some(p) = &mut self.pending else {
            return;
        };
        if &p.press != press || !p.down || p.discarded {
            return;
        }
        if p.samples.len().saturating_add(samples.len()) > MAX_UTTERANCE_SAMPLES {
            p.discarded = true;
            p.samples.clear();
            if p.admitted {
                self.abort();
            }
            return;
        }
        p.samples.extend_from_slice(samples);
        if p.admitted {
            self.flush();
        }
    }
    pub(crate) fn release(&mut self, press: &Press) {
        let Some(p) = &mut self.pending else {
            return;
        };
        if &p.press != press || !p.down {
            return;
        }
        p.down = false;
        if p.admitted {
            self.finish();
        }
    }
    pub(crate) fn cancel(&mut self, press: &Press) {
        let Some(p) = self.pending.as_ref().filter(|p| &p.press == press) else {
            return;
        };
        let (operation, id, request, admitted) = (p.operation.clone(), p.id, p.request, p.admitted);
        let unsent = self.start_is_queued(request);
        if unsent {
            if let Some(report) = self
                .interruption
                .as_mut()
                .filter(|report| report.belongs_to(p))
            {
                report.request = None;
            }
        }
        self.outgoing.retain(|m| {
            !(m["operation_id"] == operation
                && m["utterance_id"] == id
                && matches!(
                    m["type"].as_str(),
                    Some("utterance_start" | "input_audio" | "utterance_end")
                ))
        });
        if unsent || request == 0 {
            self.pending = None;
        } else if admitted {
            self.abort();
        } else if let Some(p) = &mut self.pending {
            p.discarded = true;
            p.samples.clear();
            p.down = false;
        }
    }
    #[cfg(any(
        test,
        all(any(windows, target_os = "macos"), feature = "audio-hardware")
    ))]
    fn promote_end_target_from_reply(&mut self, message: &Value) {
        let Some(EndTarget::PendingStart(request)) = self.end_target else {
            return;
        };
        if message["type"] == "reply"
            && message["request_id"].as_u64() == Some(request as u64)
            && message["result"] == "ok"
        {
            if let Some(operation) = message["operation_id"].as_str() {
                self.end_target = Some(EndTarget::Operation(operation.to_string()));
            }
        }
    }
    pub(crate) fn reply(&mut self, request: u32, ok: bool) {
        if self.start_request == Some(request) {
            self.start_request = None;
            if !ok {
                self.starting = false;
            }
            return;
        }
        let Some(p) = &mut self.pending else {
            return;
        };
        if p.request != request {
            return;
        }
        if self
            .interruption
            .as_ref()
            .is_some_and(|report| report.belongs_to(p))
        {
            // Once Rio receives a report, even a rejection can follow correction.
            // Do not attach that report to another request.
            self.interruption = None;
        }
        if !ok {
            self.pending = None;
            return;
        }
        p.admitted = true;
        if p.discarded {
            self.abort();
            return;
        }
        self.flush();
        if self.pending.as_ref().is_some_and(|p| !p.down) {
            self.finish();
        }
    }
    fn flush(&mut self) {
        let p = self.pending.as_mut().unwrap();
        for chunk in p.samples[p.sent..].chunks(MAX_FRAME_SAMPLES) {
            self.outgoing.push(json!({"type":"input_audio","operation_id":p.operation,"utterance_id":p.id,"start_sample":p.sent,"pcm_base64":encode_pcm(chunk)}));
            p.sent += chunk.len();
        }
    }
    fn finish(&mut self) {
        let p = self.pending.take().unwrap();
        let request = self.request();
        self.outgoing.push(json!({"type":"utterance_end","request_id":request,"operation_id":p.operation,"utterance_id":p.id,"final_samples":p.sent}));
    }
    fn abort(&mut self) {
        let p = self.pending.take().unwrap();
        let request = self.request();
        self.outgoing.push(json!({"type":"input_abort","request_id":request,"operation_id":p.operation,"utterance_id":p.id}));
    }
    #[cfg(any(
        test,
        all(any(windows, target_os = "macos"), feature = "audio-hardware")
    ))]
    pub(crate) fn end(&mut self, sink: &dyn super::AudioPlaybackSink) {
        if self.ending {
            return;
        }
        self.end_target = Some(self.current_target());
        self.ending = true;
        if let Some(o) = &mut self.output {
            o.report_interruption = false;
        }
        self.retire_output(sink);
        self.outgoing.retain(|m| {
            !matches!(
                m["type"].as_str(),
                Some("utterance_start" | "input_audio" | "utterance_end" | "playback")
            )
        });
        self.pending = None;
        self.interruption = None;
        let request = self.request();
        let target = match &self.end_target {
            Some(EndTarget::Operation(op)) => Some(op.clone()),
            _ => None,
        };
        self.outgoing
            .push(json!({"type":"end","request_id":request,"operation_id":target}));
        self.operation = None;
    }
    #[cfg(any(
        test,
        all(any(windows, target_os = "macos"), feature = "audio-hardware")
    ))]
    fn current_target(&self) -> EndTarget {
        if let Some(op) = &self.operation {
            EndTarget::Operation(op.clone())
        } else if let Some(op) = &self.assigned_start_operation {
            EndTarget::Operation(op.clone())
        } else if let Some(request) = self.start_request {
            EndTarget::PendingStart(request)
        } else {
            EndTarget::Idle
        }
    }
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn take_unsettled_end(&mut self) -> Option<String> {
        match self.end_target.take() {
            Some(EndTarget::Operation(operation)) if self.ending => Some(operation),
            _ => None,
        }
    }

    #[cfg(any(
        test,
        all(any(windows, target_os = "macos"), feature = "audio-hardware")
    ))]
    pub(crate) fn settle_reconnected_end(
        &mut self,
        sink: &dyn super::AudioPlaybackSink,
        target: &str,
    ) {
        if self.operation.as_deref() == Some(target) {
            self.end(sink);
            // This frame spends the recovery attempt. A later disconnect can
            // only carry an End requested explicitly on its own attachment.
            self.end_target = None;
        }
    }
    pub(crate) fn detach(&mut self, sink: &dyn super::AudioPlaybackSink) {
        self.ending = true;
        if let Some(o) = &mut self.output {
            o.report_interruption = false;
        }
        self.retire_output(sink);
        self.pending = None;
        self.operation = None;
        self.outgoing.clear();
        self.interruption = None;
        self.generation += 1;
        self.starting = false;
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn retire_runtime_media(&mut self, sink: &dyn super::AudioPlaybackSink) {
        let mut pending = std::mem::take(&mut self.outgoing);
        pending.retain(|message| {
            matches!(
                message["type"].as_str(),
                Some(
                    "core_relay_publish_v2"
                        | "core_relay_timer_elapsed"
                        | "core_relay_observation_validity"
                        | "core_relay_notice"
                        | "core_relay_result"
                        | "core_relay_withdraw"
                        | kiki_desktop_contracts::general_settings::GET
                        | kiki_desktop_contracts::general_settings::PUT
                        | "capability_publish_v2"
                        | "capability_result"
                )
            )
        });
        self.detach(sink);
        self.status(None, None);
        self.outgoing = pending;
    }
    #[cfg(test)]
    pub(super) fn recover(&mut self, operation: Option<String>, cursor: Option<u32>) {
        self.pending = None;
        self.outgoing.clear();
        self.operation = operation;
        self.cursor = cursor.unwrap_or(1);
        self.starting = false;
        self.start_request = None;
        self.assigned_start_operation = None;
        self.ending = false;
    }
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn pending_identity(&self) -> Option<(String, u32)> {
        self.pending.as_ref().map(|p| (p.operation.clone(), p.id))
    }
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn outgoing_front(&self) -> Option<&Value> {
        self.outgoing.first()
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn queue_conversation_restart(&mut self, conversation: &str) -> Option<u32> {
        if self.next_request > i32::MAX as u32 {
            return None;
        }
        let id = self.request();
        self.outgoing.push(json!({
            "type":"conversation_restart", "request_id": id, "conversation_id": conversation
        }));
        Some(id)
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn queue_voice_selection(
        &mut self,
        conversation: &str,
        revision: u64,
    ) -> Option<u32> {
        let request = self.reserve_capability_request()?;
        self.outgoing.push(json!({
            "type": kiki_desktop_contracts::voice_handoff::SELECT,
            "request_id": request, "conversation_id": conversation,
            "voice_revision": revision.to_string(),
        }));
        Some(request)
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn queue_voice_readiness(&mut self, ready: bool) -> Option<u32> {
        let request = self.reserve_capability_request()?;
        self.outgoing
            .push(json!({"type": "media_ready", "request_id": request, "ready": ready}));
        Some(request)
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn cancel_queued_voice_readiness(&mut self, id: u32) -> bool {
        let before = self.outgoing.len();
        self.outgoing
            .retain(|message| message["type"] != "media_ready" || message["request_id"] != id);
        self.outgoing.len() != before
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn demote_shared_voice(&mut self, sink: &dyn super::AudioPlaybackSink) {
        if let Some(output) = &mut self.output {
            output.report_interruption = false;
        }
        self.retire_output(sink);
        self.operation = None;
        self.starting = false;
        self.pending = None;
        self.interruption = None;
        self.outgoing.retain(|message| {
            matches!(
                message["type"].as_str(),
                Some(
                    "conversation_restart"
                        | "activity_request"
                        | "conversation_voice_select"
                        | kiki_desktop_contracts::general_settings::GET
                        | kiki_desktop_contracts::general_settings::PUT
                        | "capability_publish_v2"
                        | "capability_result"
                        | "core_relay_publish_v2"
                        | "core_relay_withdraw"
                        | "core_relay_timer_elapsed"
                        | "core_relay_observation_validity"
                        | "world_snapshot"
                        | "world_delta"
                        | "core_relay_notice"
                        | "core_relay_result"
                )
            )
        });
        self.status(None, None);
        self.cursor = 1;
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn reserve_capability_request(&mut self) -> Option<u32> {
        (self.next_request <= i32::MAX as u32).then(|| self.request())
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn queue_device_frame(&mut self, result: Value) -> bool {
        if self
            .outgoing
            .iter()
            .filter(|message| {
                matches!(
                    message["type"].as_str(),
                    Some("capability_publish_v2" | "capability_result")
                )
            })
            .count()
            >= 16
        {
            return false;
        }
        self.outgoing.push(result);
        true
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn queue_core_relay(&mut self, frame: Value) -> bool {
        if matches!(
            frame["type"].as_str(),
            Some("core_relay_withdraw" | "core_relay_publish_v2")
        ) {
            // If a protected write already started, the existing front-frame
            // replacement guard retires the stream before sending a new owner.
            self.outgoing.retain(|item| {
                !matches!(
                    item["type"].as_str(),
                    Some("world_delta" | "world_snapshot")
                )
            });
        }
        if !self.can_queue_core_relay() {
            return false;
        }
        self.outgoing.push(frame);
        true
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn can_queue_core_relay(&self) -> bool {
        // Keep room for a validity stamp and a Delta in front of an end.
        let count = self.queued_core_relay_frames();
        count < 16 && (count < 14 || !self.awaiting_completion())
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn awaiting_completion(&self) -> bool {
        self.outgoing.iter().any(Self::is_completion)
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn is_completion(frame: &Value) -> bool {
        frame["type"] == "utterance_end" && frame["final_samples"].as_u64().is_some_and(|n| n > 0)
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn needs_completion(&self, frame: &Value) -> bool {
        Self::is_completion(frame) && frame["request_id"].as_u64() != self.prepared_end
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn prepare_completion(&mut self, frames: Vec<Value>, more: bool) {
        let end = &self.outgoing[0];
        debug_assert!(Self::is_completion(end));
        debug_assert!(frames.len() <= 2);
        if !more {
            self.prepared_end = end["request_id"].as_u64();
        }
        self.outgoing.splice(..0, frames);
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn can_queue_core_observation(&self) -> bool {
        // Reserve space for results and publication control during a data burst.
        self.queued_core_relay_frames() < 8 && !self.awaiting_completion()
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    fn queued_core_relay_frames(&self) -> usize {
        self.outgoing
            .iter()
            .filter(|message| {
                matches!(
                    message["type"].as_str(),
                    Some(
                        "core_relay_publish_v2"
                            | "core_relay_withdraw"
                            | "core_relay_timer_elapsed"
                            | "core_relay_observation_validity"
                            | "world_snapshot"
                            | "world_delta"
                            | "core_relay_notice"
                            | "core_relay_result"
                    )
                )
            })
            .count()
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn queue_activity(&mut self, frame: Value) {
        self.outgoing.push(frame);
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn cancel_queued_activity(&mut self, id: u32) {
        self.outgoing
            .retain(|message| message["type"] != "activity_request" || message["request_id"] != id);
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn cancel_queued_restart(&mut self, id: u32) {
        self.outgoing.retain(|message| {
            message["type"] != "conversation_restart" || message["request_id"] != id
        });
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn cancel_queued_voice_selection(&mut self, id: u32) {
        self.outgoing.retain(|message| {
            message["type"] != kiki_desktop_contracts::voice_handoff::SELECT
                || message["request_id"] != id
        });
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn shared_conversation_restarted(&mut self, sink: &dyn super::AudioPlaybackSink) {
        if let Some(output) = &mut self.output {
            output.report_interruption = false;
        }
        self.retire_output(sink);
        self.starting = false;
        self.pending = None;
        self.interruption = None;
        self.outgoing.retain(keep_during_operation_reset);
        self.status(None, None);
        self.cursor = 1;
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn acknowledge_write(&mut self) {
        self.outgoing.remove(0);
    }
    #[cfg(test)]
    pub(crate) fn pop_outgoing(&mut self) -> Option<Value> {
        if self.outgoing.is_empty() {
            None
        } else {
            Some(self.outgoing.remove(0))
        }
    }
    #[cfg(any(
        test,
        all(any(windows, target_os = "macos"), feature = "audio-hardware")
    ))]
    pub(crate) fn retire_queued(&mut self, operation: &str, id: u32) {
        let end = self.outgoing.iter().any(|m| {
            m["operation_id"] == operation
                && m["utterance_id"] == id
                && m["type"] == "utterance_end"
        });
        self.outgoing.retain(|m| {
            !(m["operation_id"] == operation
                && m["utterance_id"] == id
                && matches!(m["type"].as_str(), Some("input_audio" | "utterance_end")))
        });
        if end {
            let request = self.request();
            self.outgoing.push(json!({"type":"input_abort", "request_id":request, "operation_id":operation, "utterance_id":id}));
        }
    }
    #[cfg(test)]
    pub(crate) fn take_outgoing(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.outgoing)
    }
}

#[cfg(test)]
mod admission_tests {
    use super::*;
    fn press(control: &str) -> Press {
        Press {
            control: control.into(),
            edge: 1,
            generation: 1,
            operation: "0123456789abcdef0123456789abcdef".into(),
            context: json!({"ptt_channel":{"channel":"TX4","radio_name":null,"frequency_mhz":null,"recipient":null,"recipient_type":"SystemAgent","recipient_category":null}}),
        }
    }
    fn open() -> Attachment {
        let mut a = Attachment::new(1);
        a.status(Some("0123456789abcdef0123456789abcdef".into()), Some(1));
        a
    }
    #[test]
    fn cancelled_outstanding_start_aborts_only_the_matching_late_grant() {
        let mut a = open();
        let p = press("one");
        assert!(a.press(p.clone()));
        let start = a.take_outgoing();
        let request = start[0]["request_id"].as_u64().unwrap() as u32;
        a.capture(&p, &[1, 2]);
        a.cancel(&p);
        a.reply(request + 1, true);
        assert!(a.take_outgoing().is_empty());
        a.reply(request, true);
        let result = a.take_outgoing();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0]["type"], "input_abort");
        a.reply(request, true);
        assert!(a.take_outgoing().is_empty());
    }
    #[tokio::test]
    async fn cancelled_start_ignores_wrong_operation_on_framed_reply() {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut peer = Framed::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (mut server, _) = listener.accept().await.unwrap();
        let sink = super::output_tests::Sink::default();
        let mut a = open();
        let p = press("one");
        assert!(a.press(p.clone()));
        let request = a.take_outgoing()[0]["request_id"].as_u64().unwrap();
        a.cancel(&p);
        for op in ["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", p.operation.as_str()] {
            let reply = json!({"type":"reply","request_id":request,"result":"ok","operation_id":op,"reason":"accepted"});
            let mut bytes = serde_json::to_vec(&reply).unwrap();
            bytes.push(b'\n');
            server.write_all(&bytes).await.unwrap();
            peer.read_owned(&mut a, &sink).await.unwrap();
            let outgoing = a.take_outgoing();
            if op != p.operation {
                assert!(outgoing.is_empty());
            } else {
                assert_eq!(outgoing.len(), 1);
                assert_eq!(outgoing[0]["type"], "input_abort");
                assert_eq!(outgoing[0]["operation_id"], op);
            }
        }
    }
    #[test]
    fn cancellation_fences_only_own_capture_and_allows_continuation() {
        let mut a = open();
        let p = press("one");
        let other = press("other");
        assert!(a.press(p.clone()));
        a.cancel(&other);
        assert_eq!(a.take_outgoing().len(), 1);
        a.reply(1, true);
        a.capture(&p, &[5]);
        a.cancel(&p);
        let aborted = a.take_outgoing();
        assert_eq!(aborted.len(), 1);
        assert_eq!(aborted[0]["type"], "input_abort");
        assert!(a.press(other.clone()));
        let next = a.take_outgoing();
        let request = next[0]["request_id"].as_u64().unwrap() as u32;
        a.reply(request, true);
        a.capture(&other, &[6]);
        a.release(&other);
        let output = a.take_outgoing();
        assert_eq!(
            output
                .iter()
                .map(|m| m["type"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["input_audio", "utterance_end"]
        );
    }

    #[test]
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    fn world_model_completion_reserves_space_and_retries_once() {
        let mut a = open();
        for (edge, count) in [(1, 1), (2, 1), (3, 0)] {
            let mut p = press("one");
            p.edge = edge;
            assert!(a.press(p.clone()));
            let start = a.pop_outgoing().unwrap();
            a.reply(start["request_id"].as_u64().unwrap() as u32, true);
            a.capture(&p, &vec![1; count]);
            a.release(&p);
            if count == 0 {
                assert!(!a.needs_completion(a.outgoing_front().unwrap()));
                break;
            }
            assert_eq!(a.pop_outgoing().unwrap()["type"], "input_audio");
            assert!(a.needs_completion(a.outgoing_front().unwrap()));
            assert!(!a.can_queue_core_observation());
            for id in 0..14 {
                assert!(a.queue_core_relay(json!({"type":"core_relay_result","id":id})));
            }
            assert!(!a.can_queue_core_relay());
            a.prepare_completion(
                vec![
                    json!({"type":"core_relay_observation_validity"}),
                    json!({"type":"world_delta"}),
                ],
                false,
            );
            assert_eq!(a.queued_core_relay_frames(), 16);
            assert_eq!(
                a.pop_outgoing().unwrap()["type"],
                "core_relay_observation_validity"
            );
            assert_eq!(a.pop_outgoing().unwrap()["type"], "world_delta");
            assert!(!a.needs_completion(a.outgoing_front().unwrap()));
            assert!(!a.can_queue_core_observation());
            assert_eq!(a.pop_outgoing().unwrap()["type"], "utterance_end");
            assert_eq!(a.take_outgoing().len(), 14);
        }
    }

    #[test]
    fn retirement_between_frames_fences_unsent_media_and_end() {
        let mut a = open();
        let p = press("one");
        assert!(a.press(p.clone()));
        let start = a.pop_outgoing().unwrap();
        let id = start["utterance_id"].as_u64().unwrap() as u32;
        a.reply(start["request_id"].as_u64().unwrap() as u32, true);
        a.capture(&p, &vec![7; MAX_FRAME_SAMPLES + 1]);
        a.release(&p);
        assert_eq!(a.pop_outgoing().unwrap()["type"], "input_audio");
        a.retire_queued(&p.operation, id);
        let remaining = a.take_outgoing();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0]["type"], "input_abort");
        assert_eq!(remaining[0]["operation_id"], p.operation);
        assert_eq!(remaining[0]["utterance_id"], id);
    }

    #[test]
    fn cancellation_of_unsent_start_does_not_abort() {
        let mut a = open();
        let p = press("one");
        assert!(a.press(p.clone()));
        a.cancel(&p);
        assert!(a.take_outgoing().is_empty());
        assert!(a.press(p));
    }
    #[test]
    fn matching_repress_flushes_once_after_grant_and_excludes_other_controls() {
        let mut a = open();
        let first = press("first");
        assert!(a.press(first.clone()));
        let start = a.take_outgoing();
        let request = start[0]["request_id"].as_u64().unwrap() as u32;
        a.capture(&first, &[1, 2]);
        a.release(&first);
        assert!(!a.press(press("other")));
        let mut repress = first.clone();
        repress.edge = 2;
        assert!(a.press(repress.clone()));
        a.capture(&first, &[99]);
        a.capture(&repress, &[3]);
        assert!(a.take_outgoing().is_empty());
        a.reply(request, true);
        let media = a.take_outgoing();
        assert_eq!(media.len(), 1);
        assert_eq!(media[0]["start_sample"], 0);
        assert_eq!(
            decode_pcm(media[0]["pcm_base64"].as_str().unwrap()),
            Some(vec![1, 2, 3])
        );
        a.release(&first);
        assert!(a.take_outgoing().is_empty());
        a.release(&repress);
        let end = a.take_outgoing();
        assert_eq!(end[0]["final_samples"], 3);
    }
    #[test]
    fn overflowing_pending_capture_aborts_late_grant() {
        let mut a = open();
        let p = press("one");
        assert!(a.press(p.clone()));
        let request = a.take_outgoing()[0]["request_id"].as_u64().unwrap() as u32;
        a.capture(&p, &vec![0; MAX_UTTERANCE_SAMPLES + 1]);
        a.release(&p);
        assert!(a.take_outgoing().is_empty());
        a.reply(request, true);
        let wire = a.take_outgoing();
        assert_eq!(wire.len(), 1);
        assert_eq!(wire[0]["type"], "input_abort");
    }
}

async fn retired_socket(
    retirement: Option<crate::supervisor::RioLaunchRetirement>,
) -> std::io::Error {
    if let Some(mut retirement) = retirement {
        retirement.retired().await;
        std::io::Error::new(
            std::io::ErrorKind::NotConnected,
            "supervised Rio launch has retired",
        )
    } else {
        std::future::pending().await
    }
}

pub(crate) struct Framed {
    reader: tokio::io::BufReader<tokio::net::tcp::OwnedReadHalf>,
    writer: tokio::net::tcp::OwnedWriteHalf,
    incoming: Vec<u8>,
    retirement: Option<crate::supervisor::RioLaunchRetirement>,
}
impl Framed {
    pub(crate) async fn connect(addr: std::net::SocketAddr) -> std::io::Result<Self> {
        let stream = tokio::net::TcpStream::connect(addr).await?;
        Ok(Self::from_stream(stream))
    }
    pub(crate) fn from_stream(stream: tokio::net::TcpStream) -> Self {
        let (reader, writer) = stream.into_split();
        Self {
            reader: tokio::io::BufReader::new(reader),
            writer,
            incoming: Vec::new(),
            retirement: None,
        }
    }
    #[cfg(all(
        any(windows, target_os = "macos"),
        any(test, feature = "audio-hardware")
    ))]
    pub(crate) fn from_owned_stream(
        stream: tokio::net::TcpStream,
        retirement: crate::supervisor::RioLaunchRetirement,
    ) -> Self {
        let mut framed = Self::from_stream(stream);
        framed.retirement = Some(retirement);
        framed
    }
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn retirement(&self) -> Option<crate::supervisor::RioLaunchRetirement> {
        self.retirement.clone()
    }
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn is_retired(&self) -> bool {
        self.retirement
            .as_ref()
            .is_some_and(|launch| launch.while_active(|| Ok(())).is_err())
    }
    pub(crate) async fn send(&mut self, value: &Value) -> std::io::Result<()> {
        use tokio::io::AsyncWriteExt;
        let bytes = Self::encode_line(value)?;
        let Some(retirement) = &self.retirement else {
            return self.writer.write_all(&bytes).await;
        };
        let mut remaining = bytes.as_slice();
        while !remaining.is_empty() {
            tokio::select! {
                biased;
                error = retired_socket(Some(retirement.clone())) => return Err(error),
                ready = self.writer.writable() => ready?,
            }
            match retirement.while_active(|| self.writer.try_write(remaining)) {
                Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
                Ok(written) => remaining = &remaining[written..],
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    pub(crate) fn encode_line(value: &Value) -> std::io::Result<Vec<u8>> {
        let mut bytes = serde_json::to_vec(value).map_err(std::io::Error::other)?;
        bytes.push(b'\n');
        if bytes.len() > 65_536 {
            return Err(std::io::Error::other("line too large"));
        }
        Ok(bytes)
    }
    pub(crate) async fn read(&mut self) -> std::io::Result<Value> {
        tokio::select! {
            biased;
            error = retired_socket(self.retirement.clone()) => Err(error),
            result = Self::read_line(&mut self.reader, &mut self.incoming) => result,
        }
    }

    async fn read_line(
        reader: &mut tokio::io::BufReader<tokio::net::tcp::OwnedReadHalf>,
        incoming: &mut Vec<u8>,
    ) -> std::io::Result<Value> {
        use tokio::io::AsyncBufReadExt;
        loop {
            let available = reader.fill_buf().await?;
            if available.is_empty() {
                return Err(std::io::Error::other("truncated frame"));
            }
            let end = available.iter().position(|b| *b == b'\n');
            let count = end.map_or(available.len(), |i| i + 1);
            if incoming.len() + count > 65_536 {
                return Err(std::io::Error::other("line too large"));
            }
            incoming.extend_from_slice(&available[..count]);
            reader.consume(count);
            if end.is_some() {
                break;
            }
        }
        let line = std::mem::take(incoming);
        serde_json::from_slice(&line).map_err(std::io::Error::other)
    }
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) async fn writable(&self) -> std::io::Result<()> {
        tokio::select! {
            biased;
            error = retired_socket(self.retirement.clone()) => Err(error),
            ready = self.writer.writable() => ready,
        }
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) async fn read_or_write_ready(&mut self) -> std::io::Result<Option<Value>> {
        tokio::select! {
            biased;
            error = retired_socket(self.retirement.clone()) => Err(error),
            message = Self::read_line(&mut self.reader, &mut self.incoming) => message.map(Some),
            ready = self.writer.writable() => ready.map(|()| None),
        }
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn try_write(&self, bytes: &[u8]) -> std::io::Result<usize> {
        let write = || self.writer.try_write(bytes);
        match &self.retirement {
            Some(launch) => launch.while_active(write),
            None => write(),
        }
    }
    #[cfg(test)]
    pub(super) async fn flush(
        &mut self,
        attachment: &mut Attachment,
        sink: &dyn super::AudioPlaybackSink,
    ) -> std::io::Result<()> {
        let (_tx, mut rx) = tokio::sync::mpsc::channel(1);
        while !attachment.outgoing.is_empty() {
            owner_write_next(&mut self.writer, attachment, sink, &mut rx).await?;
        }
        Ok(())
    }
    #[cfg(test)]
    pub(super) async fn read_owned(
        &mut self,
        attachment: &mut Attachment,
        sink: &dyn super::AudioPlaybackSink,
    ) -> std::io::Result<Value> {
        let message = match self.read().await {
            Ok(value) => value,
            Err(error) => {
                attachment.detach(sink);
                return Err(error);
            }
        };
        if let Err(error) = attachment.receive(sink, attachment.generation, &message) {
            return Err(std::io::Error::other(error));
        }
        Ok(message)
    }
}

#[cfg(test)]
mod transport_tests {
    use super::*;
    use std::io::BufRead;
    use std::process::{Command, Stdio};
    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    #[tokio::test]
    async fn lost_start_and_end_replies_settle_from_reconnect_status() {
        use tokio::io::AsyncBufReadExt;
        let executable = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/debug/kiki-rio-820-fixture.exe");
        if !executable.exists() {
            eprintln!("SKIP: deterministic Go fixture executable absent");
            return;
        }
        let mut child = Child(
            Command::new(executable)
                .args(["-isolated", "-listen", "127.0.0.1:0"])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut line = String::new();
        std::io::BufReader::new(child.0.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let addr = line
            .trim()
            .strip_prefix("Kiki Rio v3 listening on ")
            .unwrap()
            .parse()
            .unwrap();
        let sink = super::output_tests::Sink::default();
        let mut a = Attachment::new(1);
        let mut peer = Framed::connect(addr).await.unwrap();
        peer.send(&json!({"type":"hello","request_id":1,"version":3}))
            .await
            .unwrap();
        assert_eq!(peer.read().await.unwrap()["type"], "hello_reply");
        assert_eq!(peer.read().await.unwrap()["type"], "status");
        peer.send(&json!({"type":"media_ready","request_id":2,"ready":true}))
            .await
            .unwrap();
        assert_eq!(peer.read().await.unwrap()["result"], "ok");
        assert_eq!(peer.read().await.unwrap()["type"], "status");
        a.next_request = 3;
        a.start();
        peer.flush(&mut a, &sink).await.unwrap();
        assert!(!peer.reader.fill_buf().await.unwrap().is_empty());
        a.detach(&sink);
        drop(peer); // Start reply was never decoded or delivered to Attachment.
        let mut peer = Framed::connect(addr).await.unwrap();
        peer.send(&json!({"type":"hello","request_id":3,"version":3}))
            .await
            .unwrap();
        let status = loop {
            let frame = peer.read().await.unwrap();
            if frame["type"] == "status" {
                break frame;
            }
        };
        let operation = status["operation_id"].as_str().unwrap().to_string();
        a.recover(
            Some(operation),
            status["next_utterance_id"].as_u64().map(|n| n as u32),
        );
        assert!(a.take_outgoing().is_empty());
        a.end(&sink);
        peer.flush(&mut a, &sink).await.unwrap();
        assert!(!peer.reader.fill_buf().await.unwrap().is_empty());
        a.detach(&sink);
        drop(peer); // End reply was never decoded or delivered to Attachment.
        let mut peer = Framed::connect(addr).await.unwrap();
        peer.send(&json!({"type":"hello","request_id":4,"version":3}))
            .await
            .unwrap();
        let status = loop {
            let frame = peer.read().await.unwrap();
            if frame["type"] == "status" {
                break frame;
            }
        };
        assert!(status["operation_id"].is_null());
        a.recover(None, None);
        assert!(a.take_outgoing().is_empty());
        assert!(!a.press(Press {
            control: "tx".into(),
            edge: 1,
            generation: 1,
            operation: "0123456789abcdef0123456789abcdef".into(),
            context: json!({"recipient_class":"Tower"})
        }));
    }
    #[tokio::test]
    async fn scripted_late_grant_after_end_emits_no_media_or_abort() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = Framed::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let mut server = Framed::from_stream(stream);
        let sink = super::output_tests::Sink::default();
        let mut a = Attachment::new(1);
        let op = "0123456789abcdef0123456789abcdef";
        a.status(Some(op.into()), Some(1));
        let p = Press {
            control: "tx".into(),
            edge: 1,
            generation: 1,
            operation: "0123456789abcdef0123456789abcdef".into(),
            context: json!({"ptt_channel":{"channel":"TX4","radio_name":null,"frequency_mhz":null,"recipient":null,"recipient_type":"SystemAgent","recipient_category":null}}),
        };
        assert!(a.press(p.clone()));
        a.capture(&p, &[1, 2]);
        a.release(&p);
        client.flush(&mut a, &sink).await.unwrap();
        let start = server.read().await.unwrap();
        a.end(&sink);
        client.flush(&mut a, &sink).await.unwrap();
        assert_eq!(server.read().await.unwrap()["type"], "end");
        let grant = json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":op,"reason":"accepted"});
        server.send(&grant).await.unwrap();
        let reply = client.read().await.unwrap();
        a.receive(&sink, 1, &reply).unwrap();
        client.flush(&mut a, &sink).await.unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(25), server.read())
                .await
                .is_err()
        );
        server.send(&grant).await.unwrap();
        let duplicate = client.read().await.unwrap();
        a.receive(&sink, 1, &duplicate).unwrap();
        assert!(a.take_outgoing().is_empty());
    }
    #[tokio::test]
    async fn scripted_peer_waits_for_retirement_and_delayed_grant() {
        use crate::runtime::{AudioAbortReason, AudioTerminal, AudioTerminalSnapshot};
        use std::time::Duration;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = Framed::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let mut server = Framed::from_stream(stream);
        let sink = super::output_tests::Sink::default();
        let op = "0123456789abcdef0123456789abcdef";
        let mut a = Attachment::new(1);
        a.status(Some(op.into()), Some(1));
        assert!(a.output_audio(&sink, 1, op, 3, 0, &[7]));
        let p = Press {
            control: "tx".into(),
            edge: 1,
            generation: 1,
            operation: "0123456789abcdef0123456789abcdef".into(),
            context: json!({"ptt_channel":{"channel":"TX4","radio_name":null,"frequency_mhz":null,"recipient":null,"recipient_type":"SystemAgent","recipient_category":null}}),
        };
        assert!(a.press(p.clone()));
        a.capture(&p, &[11, 12]);
        a.release(&p);
        assert!(!a.retire_output(&sink));
        client.flush(&mut a, &sink).await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(25), server.read())
                .await
                .is_err()
        );
        *sink.terminal.lock().unwrap() = Some(AudioTerminalSnapshot {
            outcome: AudioTerminal::Aborted(AudioAbortReason::Interrupted),
            checkpoint: None,
        });
        assert!(a.retire_output(&sink));
        client.flush(&mut a, &sink).await.unwrap();
        let start = server.read().await.unwrap();
        assert_eq!(
            start["interruption"],
            json!({"kind":"position_unavailable","output_id":3})
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(25), server.read())
                .await
                .is_err()
        );
        server
            .send(&json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":op,"reason":"accepted"}))
            .await
            .unwrap();
        let grant = client.read().await.unwrap();
        a.reply(grant["request_id"].as_u64().unwrap() as u32, true);
        client.flush(&mut a, &sink).await.unwrap();
        let audio = server.read().await.unwrap();
        assert_eq!(audio["start_sample"], 0);
        assert_eq!(
            decode_pcm(audio["pcm_base64"].as_str().unwrap()),
            Some(vec![11, 12])
        );
        assert_eq!(server.read().await.unwrap()["final_samples"], 2);
    }
    #[tokio::test]
    async fn deterministic_go_peer_accepts_buffered_input() {
        let executable = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/debug/kiki-rio-820-fixture.exe");
        if !executable.exists() {
            eprintln!("SKIP: deterministic Go fixture executable absent");
            return;
        }
        let mut child = Child(
            Command::new(executable)
                .args(["-isolated", "-listen", "127.0.0.1:0"])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut line = String::new();
        std::io::BufReader::new(child.0.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let addr = line
            .trim()
            .strip_prefix("Kiki Rio v3 listening on ")
            .unwrap()
            .parse()
            .unwrap();
        let mut peer = Framed::connect(addr).await.unwrap();
        peer.send(&json!({"type":"hello","request_id":1,"version":3}))
            .await
            .unwrap();
        assert_eq!(peer.read().await.unwrap()["type"], "hello_reply");
        assert_eq!(peer.read().await.unwrap()["type"], "status");
        peer.send(&json!({"type":"media_ready","request_id":2,"ready":true}))
            .await
            .unwrap();
        assert_eq!(peer.read().await.unwrap()["result"], "ok");
        assert_eq!(peer.read().await.unwrap()["type"], "status");
        let mut a = Attachment::new(1);
        let sink = super::output_tests::Sink::default();
        a.next_request = 3;
        a.start();
        peer.flush(&mut a, &sink).await.unwrap();
        assert_eq!(peer.read().await.unwrap()["result"], "ok");
        let status = peer.read_owned(&mut a, &sink).await.unwrap();
        assert_eq!(status["type"], "status");
        let p = Press {
            control: "tx".into(),
            edge: 1,
            generation: 1,
            operation: a.operation.clone().unwrap(),
            context: json!({"recipient_class":"Tower"}),
        };
        assert!(a.press(p.clone()));
        a.capture(&p, &[1, 2, 3]);
        a.release(&p);
        peer.flush(&mut a, &sink).await.unwrap();
        let reply = peer.read().await.unwrap();
        assert_eq!(reply["result"], "ok");
        a.receive(&sink, 1, &reply).unwrap();
        peer.flush(&mut a, &sink).await.unwrap();
        assert_eq!(peer.read().await.unwrap()["type"], "status");
        assert_eq!(peer.read().await.unwrap()["result"], "ok");
        assert_eq!(peer.read().await.unwrap()["type"], "status");
        let output = peer.read().await.unwrap();
        assert_eq!(output["type"], "output_audio");
        a.receive(&sink, 1, &output).unwrap();
        let done = loop {
            let frame = peer.read().await.unwrap();
            if frame["type"] == "output_done" {
                break frame;
            }
            assert_eq!(frame["type"], "output_audio");
            a.receive(&sink, 1, &frame).unwrap();
        };
        a.receive(&sink, 1, &done).unwrap();
        let fallback = Press {
            control: "fallback".into(),
            edge: 1,
            generation: 1,
            operation: a.operation.clone().unwrap(),
            context: json!({"recipient_class":"Tower"}),
        };
        assert!(a.press(fallback.clone()));
        a.capture(&fallback, &[55]);
        a.release(&fallback);
        peer.flush(&mut a, &sink).await.unwrap();
        let busy = peer.read().await.unwrap();
        assert_eq!(busy["result"], "busy");
        a.receive(&sink, 1, &busy).unwrap();
        assert!(a.take_outgoing().is_empty());
        *sink.terminal.lock().unwrap() = Some(crate::runtime::AudioTerminalSnapshot {
            outcome: crate::runtime::AudioTerminal::Drained,
            checkpoint: done["final_samples"].as_u64(),
        });
        assert!(a.observe_drain(
            &sink,
            &DeviceDrain {
                generation: 1,
                operation: done["operation_id"].as_str().unwrap().into(),
                output_id: done["output_id"].as_u64().unwrap() as u32,
                owner: 7
            }
        ));
        peer.flush(&mut a, &sink).await.unwrap();
        assert_eq!(peer.read().await.unwrap()["type"], "status");
        assert!(a.take_outgoing().is_empty());
        a.end_target = Some(EndTarget::Operation(a.operation.clone().unwrap()));
        a.end_after_reconnect = true;
        a.detach(&sink);
        drop(peer);
        let mut peer = Framed::connect(addr).await.unwrap();
        peer.send(&json!({"type":"hello","request_id":1,"version":3}))
            .await
            .unwrap();
        peer.settle_reconnect(&mut a, &sink).await.unwrap();
        assert_eq!(a.outgoing.len(), 1);
        assert_eq!(a.outgoing[0]["type"], "end");
        peer.flush(&mut a, &sink).await.unwrap();
        let ended = peer.read().await.unwrap();
        assert_eq!(ended["result"], "ok");
        let idle = peer.read().await.unwrap();
        assert!(idle["operation_id"].is_null());
        a.receive(&sink, a.generation, &idle).unwrap();
        assert!(!a.press(Press {
            control: "tx".into(),
            edge: 1,
            generation: 1,
            operation: "0123456789abcdef0123456789abcdef".into(),
            context: json!({"recipient_class":"Tower"})
        }));
    }
}

#[cfg(any(
    test,
    all(any(windows, target_os = "macos"), feature = "audio-hardware")
))]
#[derive(Clone, Debug)]
pub(crate) struct DeviceDrain {
    pub generation: u64,
    pub operation: String,
    pub output_id: u32,
    pub owner: u64,
}

struct Output {
    generation: u64,
    operation: String,
    id: u32,
    owner: u64,
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    route: Option<u64>,
    interruption_route: Option<u64>,
    next_sample: usize,
    done: bool,
    retiring: bool,
    report_interruption: bool,
}
impl Attachment {
    pub(super) fn output_audio(
        &mut self,
        sink: &dyn super::AudioPlaybackSink,
        generation: u64,
        operation: &str,
        id: u32,
        start: usize,
        samples: &[i16],
    ) -> bool {
        if generation != self.generation
            || self.operation.as_deref() != Some(operation)
            || samples.is_empty()
            || samples.len() > MAX_FRAME_SAMPLES
            || self.retired.contains(&(operation.to_string(), id))
        {
            return false;
        }
        if self.output.is_none() {
            if start != 0 {
                return false;
            }
            let Ok(owner) = sink.begin() else {
                return false;
            };
            self.output = Some(Output {
                generation,
                operation: operation.into(),
                id,
                owner,
                #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
                route: sink
                    .route()
                    .filter(|route| route.healthy)
                    .map(|route| route.id),
                interruption_route: trusted_output_route(sink),
                next_sample: 0,
                done: false,
                retiring: false,
                report_interruption: true,
            });
        }
        let o = self.output.as_mut().unwrap();
        if o.generation != generation
            || o.operation != operation
            || o.id != id
            || o.retiring
            || o.done
            || o.next_sample != start
        {
            return false;
        }
        let bytes: Vec<_> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        if sink.write_samples(o.owner, &bytes).is_err() {
            sink.abort(o.owner, super::AudioAbortReason::DeviceReset);
            o.retiring = true;
            return false;
        }
        o.next_sample += samples.len();
        true
    }
    pub(super) fn output_done(
        &mut self,
        sink: &dyn super::AudioPlaybackSink,
        generation: u64,
        operation: &str,
        id: u32,
        total: usize,
    ) -> bool {
        let Some(o) = self.output.as_mut() else {
            return false;
        };
        if o.generation != generation
            || o.operation != operation
            || o.id != id
            || o.next_sample != total
            || o.done
            || o.retiring
        {
            return false;
        }
        if sink.finish(o.owner).is_err() {
            sink.abort(o.owner, super::AudioAbortReason::DeviceReset);
            o.retiring = true;
            o.interruption_route = None;
            self.retire_output(sink);
            return false;
        }
        o.done = true;
        true
    }
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn settle_retiring_output(&mut self, sink: &dyn super::AudioPlaybackSink) {
        if self.output.as_ref().is_some_and(|output| output.retiring) {
            self.retire_output(sink);
        }
    }
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn has_output(&self) -> bool {
        self.output.is_some()
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn interrupt_output(&mut self, sink: &dyn super::AudioPlaybackSink) {
        self.retire_output(sink);
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn drain_ticket(&self) -> Option<(DeviceDrain, u64)> {
        let output = self.output.as_ref()?;
        if output.done && !output.retiring {
            Some((
                DeviceDrain {
                    generation: output.generation,
                    operation: output.operation.clone(),
                    output_id: output.id,
                    owner: output.owner,
                },
                output.route?,
            ))
        } else {
            None
        }
    }
    pub(super) fn retire_output(&mut self, sink: &dyn super::AudioPlaybackSink) -> bool {
        let Some(o) = self.output.as_mut() else {
            return true;
        };
        if !o.retiring {
            sink.abort(o.owner, super::AudioAbortReason::Interrupted);
            o.retiring = true;
        }
        let Some(terminal) = sink.terminal_snapshot(o.owner) else {
            return false;
        };
        if !matches!(
            terminal.outcome,
            super::AudioTerminal::Aborted(_) | super::AudioTerminal::Drained
        ) {
            return false;
        }
        let output = self.output.take().unwrap();
        sink.release(output.owner);
        self.retired.insert((output.operation.clone(), output.id));
        if !self.ending && output.report_interruption {
            let played_samples = terminal.checkpoint.filter(|n| {
                *n <= output.next_sample as u64
                    && output.interruption_route.is_some()
                    && output.interruption_route == trusted_output_route(sink)
            });
            self.interruption = Some(Interruption {
                operation: output.operation,
                output: output.id,
                played_samples,
                request: None,
            });
        }
        if !self.ending {
            if self
                .pending
                .as_ref()
                .is_some_and(|p| p.request == 0 && p.discarded)
            {
                self.pending = None;
            } else {
                self.send_pending_start();
            }
        }
        true
    }

    fn abort_output(&mut self, sink: &dyn super::AudioPlaybackSink, operation: &str, id: u32) {
        if let Some(report) = self
            .interruption
            .take_if(|report| report.operation == operation && report.output == id)
        {
            if let Some(pending) = self.pending.as_ref().filter(|pending| {
                report.belongs_to(pending) && self.start_is_queued(pending.request)
            }) {
                // The ordered reader does not deliver an abort while a line is partial.
                let press = pending.press.clone();
                self.cancel(&press);
            }
        }
        if let Some(output) = self
            .output
            .as_mut()
            .filter(|output| output.operation == operation && output.id == id)
        {
            output.report_interruption = false;
            if !output.retiring {
                output.retiring = true;
                sink.abort(output.owner, super::AudioAbortReason::Incomplete);
            }
        }
    }
    #[cfg(test)]
    pub(crate) fn observe_drain(
        &mut self,
        sink: &dyn super::AudioPlaybackSink,
        fact: &DeviceDrain,
    ) -> bool {
        let Some(output) = self.output.as_ref() else {
            return false;
        };
        let Some(snapshot) = sink.terminal_snapshot(output.owner) else {
            return false;
        };
        snapshot.outcome == super::AudioTerminal::Drained
            && self.complete_drain(
                sink,
                fact,
                snapshot.checkpoint.unwrap_or(output.next_sample as u64),
            )
    }

    #[cfg(any(
        test,
        all(any(windows, target_os = "macos"), feature = "audio-hardware")
    ))]
    pub(crate) fn complete_drain(
        &mut self,
        sink: &dyn super::AudioPlaybackSink,
        fact: &DeviceDrain,
        source_samples: u64,
    ) -> bool {
        let Some(o) = self.output.as_ref() else {
            return false;
        };
        if !o.done
            || fact.generation != o.generation
            || fact.operation != o.operation
            || fact.output_id != o.id
            || fact.owner != o.owner
            || source_samples != o.next_sample as u64
        {
            return false;
        }
        if o.retiring {
            return self.retire_output(sink);
        }
        let o = self.output.take().unwrap();
        sink.release(o.owner);
        self.retired.insert((o.operation.clone(), o.id));
        if o.generation == self.generation
            && self.operation.as_deref() == Some(o.operation.as_str())
            && !self.ending
        {
            self.outgoing.push(json!({"type":"playback","operation_id":o.operation,"output_id":o.id,"played_samples":source_samples,"state":"complete"}));
        }
        if !self.ending {
            self.send_pending_start();
        }
        true
    }
}

fn trusted_output_route(sink: &dyn super::AudioPlaybackSink) -> Option<u64> {
    sink.route()
        .filter(|route| route.healthy && route.trusted)
        .map(|route| route.id)
}

#[cfg(test)]
pub(crate) mod output_tests {
    use super::*;
    use crate::runtime::{
        AudioAbortReason, AudioPlaybackSink, AudioTerminal, AudioTerminalSnapshot,
    };
    use std::sync::Mutex;
    #[derive(Default)]
    pub(crate) struct Sink {
        pub(crate) terminal: Mutex<Option<AudioTerminalSnapshot>>,
        pub(crate) bytes: Mutex<Vec<u8>>,
        next_owner: std::sync::atomic::AtomicU64,
        pub(super) releases: std::sync::atomic::AtomicU64,
        finish_fails: bool,
    }
    impl AudioPlaybackSink for Sink {
        fn route(&self) -> Option<crate::runtime::AudioRoute> {
            Some(crate::runtime::AudioRoute {
                id: 1,
                healthy: true,
                trusted: true,
            })
        }
        fn begin(&self) -> Result<u64, crate::error::PlaybackError> {
            Ok(7 + self
                .next_owner
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst))
        }
        fn write_samples(&self, _: u64, bytes: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
            self.bytes.lock().unwrap().extend_from_slice(bytes);
            Ok(())
        }
        fn finish(&self, owner: u64) -> Result<(), crate::error::PlaybackError> {
            if self.finish_fails {
                return Err(crate::error::PlaybackError::OwnerNotOpen { owner });
            }
            Ok(())
        }
        fn abort(&self, _: u64, reason: AudioAbortReason) {
            if self.finish_fails {
                *self.terminal.lock().unwrap() = Some(AudioTerminalSnapshot {
                    outcome: AudioTerminal::Aborted(reason),
                    checkpoint: None,
                });
            }
        }
        fn terminal(&self, _: u64) -> Option<AudioTerminal> {
            self.terminal.lock().unwrap().map(|s| s.outcome)
        }
        fn terminal_snapshot(&self, _: u64) -> Option<AudioTerminalSnapshot> {
            *self.terminal.lock().unwrap()
        }
        fn release(&self, _: u64) {
            self.releases
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        fn progress(&self) -> u64 {
            0
        }
        fn pending(&self) -> u64 {
            0
        }
        fn has_output(&self, _: u64) -> bool {
            true
        }
    }
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    #[test]
    fn world_model_retirement_discards_only_unsent_observations() {
        let mut a = Attachment::new(42);
        for kind in ["world_snapshot", "core_relay_result", "world_delta"] {
            assert!(a.queue_core_relay(json!({"type":kind})));
        }
        a.retire_runtime_media(&Sink::default());
        assert_eq!(a.take_outgoing(), vec![json!({"type":"core_relay_result"})]);
        for control in ["core_relay_publish_v2", "core_relay_withdraw"] {
            for kind in [
                "world_snapshot",
                "core_relay_result",
                "world_delta",
                control,
            ] {
                assert!(a.queue_core_relay(json!({"type":kind})));
            }
            assert_eq!(
                a.take_outgoing(),
                vec![json!({"type":"core_relay_result"}), json!({"type":control})]
            );
        }
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    #[test]
    fn scoped_notices_share_capacity_and_survive_media_demotion() {
        let mut a = Attachment::new(42);
        let sink = Sink::default();
        let notice = |id| json!({"type":"core_relay_notice","sequence":id});
        for id in 1..=16 {
            assert!(a.queue_core_relay(notice(id)));
        }
        assert!(!a.queue_core_relay(notice(17)));
        a.demote_shared_voice(&sink);
        assert!(!a.queue_core_relay(notice(17)));
        a.retire_runtime_media(&sink);
        assert_eq!(a.take_outgoing(), (1..=16).map(notice).collect::<Vec<_>>());
    }

    #[test]
    fn retirement_fences_stale_output_before_interruption() {
        let mut a = Attachment::new(42);
        let op = "0123456789abcdef0123456789abcdef";
        a.status(Some(op.into()), Some(1));
        let sink = Sink::default();
        assert!(a.output_audio(&sink, 42, op, 4, 0, &[1, 2]));
        assert!(!a.output_audio(&sink, 41, op, 4, 2, &[3]));
        let direct = Press {
            control: "tx".into(),
            edge: 1,
            generation: 42,
            operation: "0123456789abcdef0123456789abcdef".into(),
            context: json!({"ptt_channel":{"channel":"TX4","radio_name":null,"frequency_mhz":null,"recipient":null,"recipient_type":"SystemAgent","recipient_category":null}}),
        };
        assert!(a.press(direct.clone()));
        a.capture(&direct, &[5]);
        assert!(a.take_outgoing().is_empty());
        assert!(!a.retire_output(&sink));
        assert!(!a.output_audio(&sink, 42, op, 4, 2, &[3]));
        *sink.terminal.lock().unwrap() = Some(AudioTerminalSnapshot {
            outcome: AudioTerminal::Aborted(AudioAbortReason::Interrupted),
            checkpoint: Some(1),
        });
        assert!(a.retire_output(&sink));
        assert!(!a.output_audio(&sink, 42, op, 4, 0, &[9]));
        assert_eq!(
            a.take_outgoing()[0]["interruption"],
            json!({"kind":"position_estimated","output_id":4,"played_samples":1})
        );
    }
    #[test]
    fn end_fences_queued_media_and_reconnect_never_replays() {
        let mut a = Attachment::new(1);
        let sink = Sink::default();
        a.start();
        a.end(&sink);
        let frames = a.take_outgoing();
        assert_eq!(frames.len(), 2);
        assert!(frames[1]["operation_id"].is_null());
        a.status(Some("0123456789abcdef0123456789abcdef".into()), Some(1));
        assert!(a.operation.is_none());
        a.status(None, None);
        assert!(a.operation.is_none());
        a.recover(Some("0123456789abcdef0123456789abcdef".into()), Some(9));
        let p = Press {
            control: "tx".into(),
            edge: 1,
            generation: 1,
            operation: "0123456789abcdef0123456789abcdef".into(),
            context: json!({"recipient_class":"Tower"}),
        };
        assert!(a.press(p.clone()));
        a.capture(&p, &[1]);
        a.detach(&sink);
        assert!(a.take_outgoing().is_empty());
        a.recover(Some("0123456789abcdef0123456789abcdef".into()), Some(10));
        assert!(a.take_outgoing().is_empty());
        let mut p = p;
        p.generation = a.generation;
        assert!(a.press(p));
        assert_eq!(a.take_outgoing()[0]["utterance_id"], 10);
    }
    #[test]
    fn failed_output_finish_releases_owner_without_playback_credit() {
        let mut attachment = Attachment::new(1);
        let operation = "0123456789abcdef0123456789abcdef";
        attachment.status(Some(operation.into()), Some(1));
        let sink = Sink {
            finish_fails: true,
            ..Sink::default()
        };
        assert!(attachment.output_audio(&sink, 1, operation, 1, 0, &[1]));
        assert!(!attachment.output_done(&sink, 1, operation, 1, 1));
        assert!(attachment.output.is_none());
        assert!(attachment.take_outgoing().is_empty());
        assert_eq!(sink.releases.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(attachment.press(Press {
            control: "tx".into(),
            edge: 1,
            generation: 1,
            operation: operation.into(),
            context: json!({"ptt_channel":{
                "channel":"TX4","radio_name":null,"frequency_mhz":null,
                "recipient":null,"recipient_type":"SystemAgent","recipient_category":null
            }}),
        }));
        assert_eq!(
            attachment.take_outgoing()[0]["interruption"],
            json!({"kind":"position_unavailable","output_id":1})
        );
        assert!(!attachment.output_audio(&sink, 1, operation, 1, 0, &[1]));
        assert!(attachment.output_audio(&sink, 1, operation, 2, 0, &[1]));
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    #[test]
    fn explicit_start_status_requires_the_sent_request_and_specific_outcome() {
        use crate::supervisor::process::RioVoiceState;
        let mut attachment = Attachment::new(1);
        attachment.start();
        let mut response = json!({
            "type":"reply","request_id":1,"result":"ok","reason":"operation_started",
            "operation_id":"0123456789abcdef0123456789abcdef",
        });
        assert_eq!(attachment.voice_status_update(&response), None);
        attachment.take_outgoing();
        assert_eq!(
            attachment.voice_status_update(&response),
            Some(VoiceStatusUpdate::Report(RioVoiceState::Ready))
        );
        response["operation_id"] = Value::Null;
        assert_eq!(attachment.voice_status_update(&response), None);
        response["result"] = json!("not_ready");
        response["reason"] = json!("provider_unavailable");
        assert_eq!(
            attachment.voice_status_update(&response),
            Some(VoiceStatusUpdate::Report(
                RioVoiceState::ProviderUnavailable
            ))
        );
        for (reason, state) in [
            ("openai_auth_required", RioVoiceState::OpenAiAuthRequired),
            ("grok_key_required", RioVoiceState::GrokKeyRequired),
        ] {
            response["reason"] = json!(reason);
            assert!(validate_server(&response).is_ok());
            assert_eq!(
                attachment.voice_status_update(&response),
                Some(VoiceStatusUpdate::Report(state))
            );
            response["request_id"] = json!(2);
            assert_eq!(attachment.voice_status_update(&response), None);
            response["request_id"] = json!(1);
            response["operation_id"] = json!("0123456789abcdef0123456789abcdef");
            assert_eq!(attachment.voice_status_update(&response), None);
            response["operation_id"] = Value::Null;
            assert_eq!(
                attachment.voice_status_update(&json!({
                    "type":"status","provider":"unavailable","operation_id":null,"reason":reason
                })),
                None
            );
        }
        response["reason"] = json!("context_changed");
        assert_eq!(
            attachment.voice_status_update(&response),
            Some(VoiceStatusUpdate::Clear)
        );
        response["reason"] = json!("provider_unavailable");
        response["request_id"] = json!(2);
        assert_eq!(attachment.voice_status_update(&response), None);
    }

    #[test]
    fn output_done_is_not_device_drain() {
        let mut a = Attachment::new(1);
        let op = "0123456789abcdef0123456789abcdef";
        a.status(Some(op.into()), Some(1));
        let sink = Sink::default();
        assert!(a.output_audio(&sink, 1, op, 1, 0, &[8]));
        assert!(a.output_done(&sink, 1, op, 1, 1));
        assert!(!a.observe_drain(
            &sink,
            &DeviceDrain {
                generation: 1,
                operation: op.into(),
                output_id: 1,
                owner: 7
            }
        ));
        *sink.terminal.lock().unwrap() = Some(AudioTerminalSnapshot {
            outcome: AudioTerminal::Drained,
            checkpoint: Some(1),
        });
        assert!(a.observe_drain(
            &sink,
            &DeviceDrain {
                generation: 1,
                operation: op.into(),
                output_id: 1,
                owner: 7
            }
        ));
        assert_eq!(a.take_outgoing()[0]["state"], "complete");
    }
}
impl Attachment {
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn voice_status_update(&self, message: &Value) -> Option<VoiceStatusUpdate> {
        use crate::supervisor::process::RioVoiceState;
        if message["type"] == "status"
            && message["operation_id"].is_null()
            && message["provider"] == "unavailable"
        {
            return match message["reason"].as_str()? {
                "operation_ended" | "context_changed" => Some(VoiceStatusUpdate::Clear),
                "connected" | "media_updated" => Some(VoiceStatusUpdate::ClearReady),
                "provider_lost" | "provider_unavailable" => Some(VoiceStatusUpdate::Report(
                    RioVoiceState::ProviderUnavailable,
                )),
                _ => None,
            };
        }
        let request = self.start_request?;
        if self.ending
            || message["type"] != "reply"
            || message["request_id"].as_u64() != Some(u64::from(request))
            || self
                .outgoing
                .iter()
                .any(|frame| frame["request_id"] == request)
        {
            return None;
        }
        match (message["result"].as_str()?, message["reason"].as_str()?) {
            ("ok", "operation_started") if message["operation_id"].is_string() => {
                Some(VoiceStatusUpdate::Report(RioVoiceState::Ready))
            }
            ("not_ready", "provider_unavailable" | "provider_lost")
                if message["operation_id"].is_null() =>
            {
                Some(VoiceStatusUpdate::Report(
                    RioVoiceState::ProviderUnavailable,
                ))
            }
            ("not_ready", "openai_auth_required") if message["operation_id"].is_null() => {
                Some(VoiceStatusUpdate::Report(RioVoiceState::OpenAiAuthRequired))
            }
            ("not_ready", "grok_key_required") if message["operation_id"].is_null() => {
                Some(VoiceStatusUpdate::Report(RioVoiceState::GrokKeyRequired))
            }
            ("not_ready", "media_not_ready") if message["operation_id"].is_null() => {
                Some(VoiceStatusUpdate::Report(RioVoiceState::WaitingForAudio))
            }
            ("not_ready", "context_changed") if message["operation_id"].is_null() => {
                Some(VoiceStatusUpdate::Clear)
            }
            _ => None,
        }
    }

    pub(crate) fn receive(
        &mut self,
        sink: &dyn super::AudioPlaybackSink,
        generation: u64,
        message: &Value,
    ) -> Result<(), &'static str> {
        if generation != self.generation {
            return Ok(());
        }
        if let Err(error) = validate_server(message) {
            self.detach(sink);
            return Err(error);
        }
        let kind = message["type"].as_str().ok_or("missing type")?;
        let number = |key: &str| {
            message[key]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or("invalid number")
        };
        match kind {
            "reply" => {
                #[cfg(any(
                    test,
                    all(any(windows, target_os = "macos"), feature = "audio-hardware")
                ))]
                self.promote_end_target_from_reply(message);
                let request = number("request_id")?;
                let ok = message["result"].as_str().ok_or("missing result")? == "ok";
                if let Some(pending) = self.pending.as_ref().filter(|p| p.request == request) {
                    let unsent = self.start_is_queued(request);
                    if unsent
                        || (ok && message["operation_id"].as_str() != Some(&pending.operation))
                    {
                        return Ok(());
                    }
                }
                #[cfg(any(
                    test,
                    all(any(windows, target_os = "macos"), feature = "audio-hardware")
                ))]
                if self.start_request == Some(request) {
                    self.assigned_start_operation = if ok {
                        message["operation_id"].as_str().map(str::to_string)
                    } else {
                        None
                    };
                }
                self.reply(request, ok);
            }
            "status" => {
                let operation = if message["operation_id"].is_null() {
                    None
                } else {
                    Some(
                        message["operation_id"]
                            .as_str()
                            .ok_or("invalid operation")?
                            .to_string(),
                    )
                };
                let cursor = if operation.is_some() {
                    Some(number("next_utterance_id")?)
                } else {
                    None
                };
                if self.operation != operation && self.output.is_some() {
                    if let Some(output) = &mut self.output {
                        output.report_interruption = false;
                    }
                    self.retire_output(sink);
                }
                self.status(operation, cursor);
            }
            "output_audio" => {
                let operation = message["operation_id"]
                    .as_str()
                    .ok_or("invalid operation")?;
                let id = number("output_id")?;
                let start = number("start_sample")? as usize;
                let samples = decode_pcm(message["pcm_base64"].as_str().ok_or("invalid audio")?)
                    .ok_or("invalid audio")?;
                self.output_audio(sink, generation, operation, id, start, &samples);
            }
            "output_done" => {
                let operation = message["operation_id"]
                    .as_str()
                    .ok_or("invalid operation")?;
                self.output_done(
                    sink,
                    generation,
                    operation,
                    number("output_id")?,
                    number("final_samples")? as usize,
                );
            }
            "output_abort" => {
                let operation = message["operation_id"]
                    .as_str()
                    .ok_or("invalid operation")?;
                self.abort_output(sink, operation, number("output_id")?);
            }
            "input_aborted" => {
                let op = message["operation_id"].as_str().unwrap();
                let id = number("utterance_id")?;
                if self
                    .pending
                    .as_ref()
                    .is_some_and(|p| p.operation == op && p.id == id)
                {
                    self.pending = None;
                }
                self.outgoing.retain(|m| {
                    !(m["operation_id"] == op
                        && m["utterance_id"] == id
                        && matches!(
                            m["type"].as_str(),
                            Some("input_audio" | "utterance_end" | "input_abort")
                        ))
                });
            }
            "hello_reply" | "transcript" | "heartbeat" => {}
            _ => return Err("unknown message"),
        }
        Ok(())
    }
}

#[cfg(test)]
#[derive(Debug, PartialEq, Eq)]
pub(super) enum WriteOutcome {
    Sent,
    EndQueued,
    ReconnectForEnd,
    Empty,
}

/// A single owner advances one frame at a time and gives End priority at every write boundary.
#[cfg(test)]
pub(super) async fn owner_write_next<W: tokio::io::AsyncWrite + Unpin>(
    writer: &mut W,
    attachment: &mut Attachment,
    sink: &dyn super::AudioPlaybackSink,
    end_rx: &mut tokio::sync::mpsc::Receiver<()>,
) -> std::io::Result<WriteOutcome> {
    use tokio::io::AsyncWriteExt;
    if attachment.outgoing.is_empty() {
        if end_rx.try_recv().is_ok() {
            attachment.end(sink);
            return Ok(WriteOutcome::EndQueued);
        }
        return Ok(WriteOutcome::Empty);
    }
    let message = attachment.outgoing.remove(0);
    let mut bytes = serde_json::to_vec(&message).map_err(std::io::Error::other)?;
    bytes.push(b'\n');
    if bytes.len() > 65_536 {
        return Err(std::io::Error::other("line too large"));
    }
    let mut written = 0;
    let mut control_open = true;
    while written < bytes.len() {
        tokio::select! {
            biased;
            command = end_rx.recv(), if control_open => {
                if command.is_none() { control_open = false; continue; }
                if attachment.ending { continue; }
                if written == 0 {
                    attachment.end(sink);
                    return Ok(WriteOutcome::EndQueued);
                }
                let target = attachment.current_target();
                attachment.end_after_reconnect = true;
                attachment.end_target = Some(target);
                attachment.detach(sink);
                writer.shutdown().await?;
                return Ok(WriteOutcome::ReconnectForEnd);
            }
            result = writer.write(&bytes[written..]) => {
                let count = match result {
                    Ok(n) if n > 0 => n,
                    result => {
                        if attachment.ending || message["type"] == "end" || attachment.outgoing.iter().any(|m| m["type"] == "end") { attachment.end_after_reconnect = true; }
                        attachment.detach(sink);
                        let _ = writer.shutdown().await;
                        return Err(result.err().unwrap_or_else(|| std::io::Error::new(std::io::ErrorKind::WriteZero, "voice frame")));
                    }
                };
                written += count;
            }
        }
    }
    Ok(WriteOutcome::Sent)
}

#[cfg(test)]
impl Framed {
    /// Settle reconnect only from the first authoritative status; never replay old frames.
    pub(crate) async fn settle_reconnect(
        &mut self,
        attachment: &mut Attachment,
        sink: &dyn super::AudioPlaybackSink,
    ) -> std::io::Result<()> {
        loop {
            let message = match self.read().await {
                Ok(m) => m,
                Err(error) => {
                    attachment.detach(sink);
                    return Err(error);
                }
            };
            if validate_server(&message).is_err() {
                attachment.detach(sink);
                return Err(std::io::Error::other("invalid server frame"));
            }
            if message["type"] == "reply" {
                attachment.promote_end_target_from_reply(&message);
                continue;
            }
            if message["type"] != "status" {
                continue;
            }
            let operation = if message["operation_id"].is_null() {
                None
            } else {
                Some(
                    message["operation_id"]
                        .as_str()
                        .ok_or_else(|| std::io::Error::other("invalid operation"))?
                        .to_string(),
                )
            };
            let cursor = if operation.is_some() {
                Some(
                    message["next_utterance_id"]
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| std::io::Error::other("invalid cursor"))?,
                )
            } else {
                None
            };
            let target = attachment.end_target.clone();
            let pending_end = std::mem::take(&mut attachment.end_after_reconnect);
            attachment.recover(operation.clone(), cursor);
            if pending_end {
                if let Some(EndTarget::Operation(target)) = target {
                    attachment.settle_reconnected_end(sink, &target);
                }
            }
            return Ok(());
        }
    }
}
#[cfg(test)]
mod owner_tests {
    use super::*;
    use tokio::io::AsyncReadExt;
    #[tokio::test]
    async fn end_interrupts_partial_frame_and_is_settled_after_reconnect() {
        let (mut writer, mut reader) = tokio::io::duplex(1);
        let (end_tx, mut end_rx) = tokio::sync::mpsc::channel(1);
        let task = tokio::spawn(async move {
            let sink = super::output_tests::Sink::default();
            let mut a = Attachment::new(1);
            a.status(Some("0123456789abcdef0123456789abcdef".into()), Some(1));
            assert!(a.press(Press {
                control: "tx".into(),
                edge: 1,
                generation: 1,
                operation: "0123456789abcdef0123456789abcdef".into(),
                context: json!({"recipient_class":"Tower"})
            }));
            let outcome = owner_write_next(&mut writer, &mut a, &sink, &mut end_rx)
                .await
                .unwrap();
            (outcome, a)
        });
        let mut first = [0_u8; 1];
        reader.read_exact(&mut first).await.unwrap();
        end_tx.send(()).await.unwrap();
        let (outcome, mut a) = task.await.unwrap();
        assert_eq!(outcome, WriteOutcome::ReconnectForEnd);
        let mut rest = Vec::new();
        reader.read_to_end(&mut rest).await.unwrap();
        assert!(a.end_after_reconnect);
        assert!(a.take_outgoing().is_empty());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = Framed::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let mut server = Framed::from_stream(stream);
        server
            .send(&json!({"type":"reply","request_id":77,"result":"ok","operation_id":null,"reason":"accepted"}))
            .await
            .unwrap();
        server.send(&json!({"type":"status","provider":"ready","core":"not_applicable","operation_id":"0123456789abcdef0123456789abcdef","next_utterance_id":2,"input_active":false,"output_active":false,"mode":"general","reason":"connected"})).await.unwrap();
        let sink = super::output_tests::Sink::default();
        client.settle_reconnect(&mut a, &sink).await.unwrap();
        let frames = a.take_outgoing();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["type"], "end");
        assert_eq!(
            frames[0]["operation_id"],
            "0123456789abcdef0123456789abcdef"
        );
    }
    #[tokio::test]
    async fn end_before_write_fences_media_without_closing_stream() {
        let (mut writer, mut reader) = tokio::io::duplex(16);
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let sink = super::output_tests::Sink::default();
        let mut a = Attachment::new(1);
        a.status(Some("0123456789abcdef0123456789abcdef".into()), Some(1));
        assert!(a.press(Press {
            control: "tx".into(),
            edge: 1,
            generation: 1,
            operation: "0123456789abcdef0123456789abcdef".into(),
            context: json!({"recipient_class":"Tower"})
        }));
        tx.send(()).await.unwrap();
        assert_eq!(
            owner_write_next(&mut writer, &mut a, &sink, &mut rx)
                .await
                .unwrap(),
            WriteOutcome::EndQueued
        );
        assert_eq!(a.take_outgoing()[0]["type"], "end");
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), reader.read_u8())
                .await
                .is_err()
        );
    }
    #[test]
    fn prompts_are_snapshotted_only_for_first_start() {
        let mut a = Attachment::new(1);
        let mut prompts = json!({"user_profile":"pilot"});
        assert!(a.start_with_prompts(Some(prompts.clone())));
        prompts["user_profile"] = json!("changed");
        assert!(!a.start_with_prompts(Some(prompts)));
        let frames = a.take_outgoing();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["prompts"]["user_profile"], "pilot");
    }
}
#[cfg(test)]
mod review_regressions {
    use super::*;
    #[tokio::test]
    async fn end_for_a_never_closes_replacement_b() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = Framed::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let mut server = Framed::from_stream(stream);
        let sink = super::output_tests::Sink::default();
        let mut a = Attachment::new(1);
        a.status(Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()), Some(1));
        a.end_target = Some(EndTarget::Operation(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        ));
        a.end_after_reconnect = true;
        a.detach(&sink);
        server.send(&json!({"type":"status","provider":"ready","core":"not_applicable","operation_id":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","next_utterance_id":1,"input_active":false,"output_active":false,"reason":"connected","mode":"general"})).await.unwrap();
        client.settle_reconnect(&mut a, &sink).await.unwrap();
        assert!(a.take_outgoing().is_empty());
        assert_eq!(
            a.operation.as_deref(),
            Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
        );
    }
    #[test]
    fn server_validation_rejects_each_bad_dimension_and_missing_null() {
        let valid = json!({"type":"status","provider":"ready","core":"not_applicable","operation_id":null,"input_active":false,"output_active":false,"reason":"connected","mode":"general"});
        assert!(validate_server(&valid).is_ok());
        for (key, value) in [
            ("provider", json!("bogus")),
            ("operation_id", json!("ABC")),
            ("input_active", json!(true)),
            ("reason", json!("")),
        ] {
            let mut invalid = valid.clone();
            invalid[key] = value;
            assert!(validate_server(&invalid).is_err(), "{key}");
        }
        let mut missing = valid.clone();
        missing.as_object_mut().unwrap().remove("operation_id");
        assert!(validate_server(&missing).is_err());
        let mut invalid = valid.clone();
        invalid["next_utterance_id"] = json!(1);
        assert!(validate_server(&invalid).is_err());
    }
    #[test]
    fn retune_is_busy_and_combined_limit_is_inclusive() {
        let mut a = Attachment::new(1);
        let op = "0123456789abcdef0123456789abcdef";
        a.status(Some(op.into()), Some(1));
        let p = Press {
            control: "tx".into(),
            edge: 1,
            generation: 1,
            operation: op.into(),
            context: json!({"ptt_channel":{"channel":"TX1","radio_name":null,"frequency_mhz":251.0,"recipient":null,"recipient_type":"Radio","recipient_category":null}}),
        };
        assert!(a.press(p.clone()));
        let request = a.take_outgoing()[0]["request_id"].as_u64().unwrap() as u32;
        a.capture(&p, &vec![1; 240_000]);
        a.release(&p);
        let mut changed = p.clone();
        changed.edge = 2;
        changed.context["ptt_channel"]["frequency_mhz"] = json!(252.0);
        assert!(!a.press(changed));
        let mut same = p;
        same.edge = 3;
        assert!(a.press(same.clone()));
        a.capture(&same, &vec![2; 240_000]);
        a.release(&same);
        a.reply(request, true);
        let frames = a.take_outgoing();
        assert_eq!(frames.last().unwrap()["final_samples"], 480_000);
        assert_eq!(
            frames.iter().filter(|v| v["type"] == "input_audio").count(),
            1000
        );
    }
    #[test]
    fn input_abort_retires_capture_and_queued_media() {
        let sink = super::output_tests::Sink::default();
        let mut a = Attachment::new(1);
        let op = "0123456789abcdef0123456789abcdef";
        a.status(Some(op.into()), Some(1));
        let p = Press {
            control: "tx".into(),
            edge: 1,
            generation: 1,
            operation: op.into(),
            context: json!({"recipient_class":"Tower"}),
        };
        assert!(a.press(p.clone()));
        let start = a.take_outgoing();
        a.capture(&p, &[1]);
        a.reply(start[0]["request_id"].as_u64().unwrap() as u32, true);
        a.receive(&sink, 1, &json!({"type":"input_aborted","operation_id":op,"utterance_id":1,"reason":"invalid_input"})).unwrap();
        assert!(a.pending.is_none());
        assert!(a.take_outgoing().is_empty());
    }
    #[test]
    fn stale_press_generation_and_operation_cannot_capture() {
        let mut a = Attachment::new(2);
        let op = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        a.status(Some(op.into()), Some(1));
        let mut p = Press {
            control: "tx".into(),
            edge: 1,
            generation: 1,
            operation: op.into(),
            context: json!({"recipient_class":"Tower"}),
        };
        assert!(!a.press(p.clone()));
        p.generation = 2;
        p.operation = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into();
        assert!(!a.press(p));
    }
    #[test]
    fn operation_change_retires_old_owner_before_new_owner() {
        use crate::runtime::{AudioAbortReason, AudioTerminal, AudioTerminalSnapshot};
        use std::sync::atomic::Ordering;
        let sink = super::output_tests::Sink::default();
        let mut a = Attachment::new(1);
        let old = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let new = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        a.status(Some(old.into()), Some(1));
        assert!(a.output_audio(&sink, 1, old, 1, 0, &[1]));
        a.receive(&sink, 1, &json!({"type":"status","provider":"ready","core":"not_applicable","operation_id":new,"next_utterance_id":1,"input_active":false,"output_active":false,"reason":"connected","mode":"general"})).unwrap();
        assert!(!a.output_audio(&sink, 1, old, 1, 1, &[2]));
        assert!(!a.output_audio(&sink, 1, new, 1, 0, &[2]));
        *sink.terminal.lock().unwrap() = Some(AudioTerminalSnapshot {
            outcome: AudioTerminal::Aborted(AudioAbortReason::Interrupted),
            checkpoint: None,
        });
        assert!(a.retire_output(&sink));
        assert_eq!(sink.releases.load(Ordering::SeqCst), 1);
        assert!(a.output_audio(&sink, 1, new, 1, 0, &[3]));
        assert_eq!(a.output.as_ref().unwrap().owner, 8);
    }
    #[test]
    fn terminal_marker_alone_cannot_satisfy_drain_identity() {
        use crate::runtime::{AudioTerminal, AudioTerminalSnapshot};
        let sink = super::output_tests::Sink::default();
        let mut a = Attachment::new(1);
        let op = "0123456789abcdef0123456789abcdef";
        a.status(Some(op.into()), Some(1));
        assert!(a.output_audio(&sink, 1, op, 1, 0, &[1]));
        assert!(a.output_done(&sink, 1, op, 1, 1));
        *sink.terminal.lock().unwrap() = Some(AudioTerminalSnapshot {
            outcome: AudioTerminal::Drained,
            checkpoint: Some(1),
        });
        assert!(!a.observe_drain(
            &sink,
            &DeviceDrain {
                generation: 1,
                operation: op.into(),
                output_id: 1,
                owner: 8
            }
        ));
        assert!(a.take_outgoing().is_empty());
    }
    #[tokio::test]
    async fn malformed_read_detaches_and_clears_queued_media() {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = Framed::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (mut server, _) = listener.accept().await.unwrap();
        let sink = super::output_tests::Sink::default();
        let mut a = Attachment::new(1);
        a.status(Some("0123456789abcdef0123456789abcdef".into()), Some(1));
        a.outgoing.push(json!({"type":"input_audio"}));
        server.write_all(b"{invalid}\n").await.unwrap();
        assert!(client.read_owned(&mut a, &sink).await.is_err());
        assert_eq!(a.generation, 2);
        assert!(a.operation.is_none());
        assert!(a.take_outgoing().is_empty());
    }
    #[tokio::test]
    async fn write_failure_detaches_and_preserves_end_target() {
        let (mut writer, reader) = tokio::io::duplex(8);
        drop(reader);
        let (_tx, mut rx) = tokio::sync::mpsc::channel(1);
        let sink = super::output_tests::Sink::default();
        let mut a = Attachment::new(1);
        a.status(Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()), Some(1));
        a.end(&sink);
        assert!(owner_write_next(&mut writer, &mut a, &sink, &mut rx)
            .await
            .is_err());
        assert!(a.end_after_reconnect);
        assert_eq!(
            a.end_target,
            Some(EndTarget::Operation(
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()
            ))
        );
        assert!(a.take_outgoing().is_empty());
    }
    #[test]
    fn old_status_does_not_rewind_allocated_cursor() {
        let mut a = Attachment::new(1);
        let op = "0123456789abcdef0123456789abcdef";
        a.status(Some(op.into()), Some(1));
        let p = Press {
            control: "tx".into(),
            edge: 1,
            generation: 1,
            operation: "0123456789abcdef0123456789abcdef".into(),
            context: json!({"recipient_class":"Tower"}),
        };
        assert!(a.press(p));
        a.status(Some(op.into()), Some(1));
        assert_eq!(a.cursor, 2);
    }
    #[test]
    fn end_discards_late_grant_without_abort() {
        let sink = super::output_tests::Sink::default();
        let mut a = Attachment::new(1);
        a.status(Some("0123456789abcdef0123456789abcdef".into()), Some(1));
        assert!(a.press(Press {
            control: "tx".into(),
            edge: 1,
            generation: 1,
            operation: "0123456789abcdef0123456789abcdef".into(),
            context: json!({"recipient_class":"Tower"})
        }));
        let request = a.take_outgoing()[0]["request_id"].as_u64().unwrap() as u32;
        a.end(&sink);
        a.take_outgoing();
        a.reply(request, true);
        assert!(a.take_outgoing().is_empty());
    }
}
pub(crate) fn validate_server(m: &Value) -> Result<(), &'static str> {
    let obj = m.as_object().ok_or("not object")?;
    let kind = m["type"].as_str().ok_or("missing type")?;
    let fields = |required: &[&str], optional: &[&str]| -> bool {
        required.iter().all(|k| obj.contains_key(*k))
            && obj
                .keys()
                .all(|k| required.contains(&k.as_str()) || optional.contains(&k.as_str()))
    };
    let number = |k: &str, minimum: u64| {
        m[k].as_u64()
            .is_some_and(|n| (minimum..=2_147_483_647).contains(&n))
    };
    let text = |k: &str| {
        m[k].as_str()
            .is_some_and(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
    };
    let op = |k: &str| {
        m[k].as_str().is_some_and(|s| {
            s.len() == 32
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
    };
    let nullable_op = |k: &str| obj.contains_key(k) && (m[k].is_null() || op(k));
    let mode = || matches!(m["mode"].as_str(), Some("dcs" | "general" | "training"));
    let valid = match kind {
        "hello_reply" => {
            fields(
                &["type", "request_id", "version", "result", "mode", "reason"],
                &[],
            ) && number("request_id", 1)
                && m["version"] == 3
                && matches!(m["result"].as_str(), Some("ok" | "invalid" | "busy"))
                && mode()
                && text("reason")
        }
        "reply" => {
            fields(
                &["type", "request_id", "result", "operation_id", "reason"],
                &[],
            ) && number("request_id", 1)
                && matches!(
                    m["result"].as_str(),
                    Some(
                        "ok" | "busy"
                            | "not_ready"
                            | "stale"
                            | "invalid"
                            | "not_retained"
                            | "capacity"
                    )
                )
                && nullable_op("operation_id")
                && text("reason")
        }
        "status" => {
            fields(
                &[
                    "type",
                    "provider",
                    "core",
                    "operation_id",
                    "input_active",
                    "output_active",
                    "reason",
                    "mode",
                ],
                &["next_utterance_id"],
            ) && matches!(
                m["provider"].as_str(),
                Some("unavailable" | "connecting" | "ready")
            ) && matches!(
                m["core"].as_str(),
                Some("unavailable" | "ready" | "not_applicable")
            ) && mode()
                && ((m["mode"] == "dcs" && m["core"] != "not_applicable")
                    || (m["mode"] != "dcs" && m["core"] == "not_applicable"))
                && nullable_op("operation_id")
                && m["input_active"].is_boolean()
                && m["output_active"].is_boolean()
                && text("reason")
                && if m["operation_id"].is_null() {
                    m["input_active"] == false
                        && m["output_active"] == false
                        && !obj.contains_key("next_utterance_id")
                } else {
                    number("next_utterance_id", 1)
                }
        }
        "output_audio" => {
            fields(
                &[
                    "type",
                    "operation_id",
                    "output_id",
                    "start_sample",
                    "pcm_base64",
                ],
                &[],
            ) && op("operation_id")
                && number("output_id", 1)
                && number("start_sample", 0)
                && m["pcm_base64"].as_str().and_then(decode_pcm).is_some()
        }
        "output_done" => {
            fields(&["type", "operation_id", "output_id", "final_samples"], &[])
                && op("operation_id")
                && number("output_id", 1)
                && number("final_samples", 0)
        }
        "output_abort" => {
            fields(&["type", "operation_id", "output_id", "reason"], &[])
                && op("operation_id")
                && number("output_id", 1)
                && text("reason")
        }
        "input_aborted" => {
            fields(&["type", "operation_id", "utterance_id", "reason"], &[])
                && op("operation_id")
                && number("utterance_id", 1)
                && text("reason")
        }
        "transcript" => {
            fields(
                &["type", "operation_id", "speaker", "text", "final"],
                &["role"],
            ) && op("operation_id")
                && matches!(m["speaker"].as_str(), Some("pilot" | "rio"))
                && m["text"]
                    .as_str()
                    .is_some_and(|s| s.chars().count() <= 4096)
                && m["final"].is_boolean()
                && (!obj.contains_key("role")
                    || (m["speaker"] == "rio"
                        && matches!(m["role"].as_str(), Some("tower" | "instructor"))))
        }
        "heartbeat" => fields(&["type"], &[]),
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err("invalid server frame")
    }
}
#[cfg(test)]
mod second_review {
    use super::*;
    use crate::runtime::{AudioTerminal, AudioTerminalSnapshot};
    #[test]
    fn transcript_and_heartbeat_validate_and_detach_on_isolated_faults() {
        let sink = super::output_tests::Sink::default();
        let base = json!({"type":"transcript","operation_id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","speaker":"rio","text":"🚀".repeat(4096),"final":true,"role":"tower"});
        let mut valid = Attachment::new(1);
        assert!(valid.receive(&sink, 1, &base).is_ok());
        assert!(valid
            .receive(&sink, 1, &json!({"type":"heartbeat"}))
            .is_ok());
        let mut pilot_valid = base.clone();
        pilot_valid["speaker"] = json!("pilot");
        pilot_valid.as_object_mut().unwrap().remove("role");
        assert!(valid.receive(&sink, 1, &pilot_valid).is_ok());
        assert_eq!(valid.generation, 1);
        for (field, bad) in [
            ("operation_id", json!("bad")),
            ("speaker", json!("unknown")),
            ("text", json!("🚀".repeat(4097))),
            ("final", json!("yes")),
            ("role", json!("other")),
        ] {
            let mut invalid = base.clone();
            invalid[field] = bad;
            let mut a = Attachment::new(1);
            assert!(a.receive(&sink, 1, &invalid).is_err(), "{field}");
            assert_eq!(a.generation, 2);
        }
        let mut missing = base.clone();
        missing.as_object_mut().unwrap().remove("text");
        let mut a = Attachment::new(1);
        assert!(a.receive(&sink, 1, &missing).is_err());
        assert_eq!(a.generation, 2);
        let mut extra = base.clone();
        extra["extra"] = json!(true);
        let mut a = Attachment::new(1);
        assert!(a.receive(&sink, 1, &extra).is_err());
        assert_eq!(a.generation, 2);
        let mut pilot = base.clone();
        pilot["speaker"] = json!("pilot");
        let mut a = Attachment::new(1);
        assert!(a.receive(&sink, 1, &pilot).is_err());
        let mut a = Attachment::new(1);
        assert!(a
            .receive(&sink, 1, &json!({"type":"heartbeat","extra":1}))
            .is_err());
    }
    #[test]
    fn already_drained_old_owner_is_released_without_stale_completion() {
        let sink = super::output_tests::Sink::default();
        let mut a = Attachment::new(1);
        let old = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        a.status(Some(old.into()), Some(1));
        assert!(a.output_audio(&sink, 1, old, 1, 0, &[1]));
        assert!(a.output_done(&sink, 1, old, 1, 1));
        *sink.terminal.lock().unwrap() = Some(AudioTerminalSnapshot {
            outcome: AudioTerminal::Drained,
            checkpoint: Some(1),
        });
        a.receive(&sink, 1, &json!({"type":"status","provider":"ready","core":"not_applicable","operation_id":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","next_utterance_id":1,"input_active":false,"output_active":false,"reason":"connected","mode":"general"})).unwrap();
        assert!(a.output.is_none());
        assert!(!a.observe_drain(
            &sink,
            &DeviceDrain {
                generation: 1,
                operation: old.into(),
                output_id: 1,
                owner: 7
            }
        ));
        assert!(a.take_outgoing().is_empty());
    }
    #[test]
    fn delayed_old_device_drain_never_reports_for_replacement() {
        let sink = super::output_tests::Sink::default();
        let mut a = Attachment::new(1);
        let old = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        a.status(Some(old.into()), Some(1));
        assert!(a.output_audio(&sink, 1, old, 1, 0, &[1]));
        assert!(a.output_done(&sink, 1, old, 1, 1));
        a.receive(&sink, 1, &json!({"type":"status","provider":"ready","core":"not_applicable","operation_id":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","next_utterance_id":1,"input_active":false,"output_active":false,"reason":"connected","mode":"general"})).unwrap();
        *sink.terminal.lock().unwrap() = Some(AudioTerminalSnapshot {
            outcome: AudioTerminal::Drained,
            checkpoint: Some(1),
        });
        assert!(a.observe_drain(
            &sink,
            &DeviceDrain {
                generation: 1,
                operation: old.into(),
                output_id: 1,
                owner: 7
            }
        ));
        assert!(a.take_outgoing().is_empty());
    }
    #[tokio::test]
    async fn failed_prior_frame_preserves_existing_operation_end_target() {
        let sink = super::output_tests::Sink::default();
        let mut a = Attachment::new(1);
        let op = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        a.status(Some(op.into()), Some(1));
        a.outgoing.push(json!({"type":"heartbeat"}));
        a.end(&sink);
        let (mut writer, reader) = tokio::io::duplex(8);
        drop(reader);
        let (_tx, mut rx) = tokio::sync::mpsc::channel(1);
        assert!(owner_write_next(&mut writer, &mut a, &sink, &mut rx)
            .await
            .is_err());
        assert!(a.end_after_reconnect);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = Framed::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let mut server = Framed::from_stream(stream);
        server.send(&json!({"type":"status","provider":"ready","core":"not_applicable","operation_id":op,"next_utterance_id":1,"input_active":false,"output_active":false,"reason":"connected","mode":"general"})).await.unwrap();
        client.settle_reconnect(&mut a, &sink).await.unwrap();
        assert_eq!(a.outgoing.len(), 1);
        assert_eq!(a.outgoing[0]["operation_id"], op);
    }
    #[tokio::test]
    async fn assigned_start_reply_and_write_before_end_recover_exact_target() {
        let sink = super::output_tests::Sink::default();
        let mut a = Attachment::new(1);
        assert!(a.start_with_prompts(None));
        let start_request = a.outgoing[0]["request_id"].as_u64().unwrap();
        a.receive(&sink, 1, &json!({"type":"reply","request_id":start_request,"result":"ok","operation_id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","reason":"operation_started"})).unwrap();
        assert!(a.operation.is_none());
        a.end(&sink);
        assert_eq!(
            a.end_target,
            Some(EndTarget::Operation(
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()
            ))
        );
        let (mut writer, reader) = tokio::io::duplex(8);
        drop(reader);
        let (_tx, mut rx) = tokio::sync::mpsc::channel(1);
        assert!(owner_write_next(&mut writer, &mut a, &sink, &mut rx)
            .await
            .is_err());
        assert!(a.end_after_reconnect);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = Framed::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let mut server = Framed::from_stream(stream);
        server.send(&json!({"type":"status","provider":"ready","core":"not_applicable","operation_id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","next_utterance_id":1,"input_active":false,"output_active":false,"reason":"connected","mode":"general"})).await.unwrap();
        client.settle_reconnect(&mut a, &sink).await.unwrap();
        assert_eq!(a.outgoing.len(), 1);
        assert_eq!(
            a.outgoing[0]["operation_id"],
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        );
    }
}

#[cfg(test)]
mod review_queued_end_orders {
    use super::*;
    use std::time::Duration;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    async fn pair(listener: &tokio::net::TcpListener) -> (Framed, Framed) {
        let client = Framed::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (accepted, _) = listener.accept().await.unwrap();
        (client, Framed::from_stream(accepted))
    }

    async fn recover_after_end_before_start_reply(operation: &str) -> (Attachment, Framed, Framed) {
        let sink = super::output_tests::Sink::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (mut old_client, mut old_peer) = pair(&listener).await;
        let mut attachment = Attachment::new(1);
        assert!(attachment.start_with_prompts(None));
        old_client.flush(&mut attachment, &sink).await.unwrap();
        let start = old_peer.read().await.unwrap();
        assert_eq!(start["type"], "start");

        attachment.outgoing.push(json!({"type":"heartbeat"}));
        attachment.end(&sink);
        assert_eq!(attachment.outgoing[0]["type"], "heartbeat");
        assert_eq!(attachment.outgoing[1]["type"], "end");
        assert!(attachment.outgoing[1]["operation_id"].is_null());

        old_peer
            .send(&json!({
                "type":"reply", "request_id":start["request_id"], "result":"ok",
                "operation_id":A, "reason":"operation_started"
            }))
            .await
            .unwrap();
        old_client.read_owned(&mut attachment, &sink).await.unwrap();
        assert_eq!(attachment.assigned_start_operation.as_deref(), Some(A));
        assert!(
            attachment.operation.is_none(),
            "reply does not admit audio without status"
        );
        drop((old_client, old_peer));

        let (mut failed_writer, failed_reader) = tokio::io::duplex(1);
        drop(failed_reader);
        let (_sender, mut end_receiver) = tokio::sync::mpsc::channel(1);
        let failure = owner_write_next(
            &mut failed_writer,
            &mut attachment,
            &sink,
            &mut end_receiver,
        )
        .await;
        assert!(
            failure.is_err(),
            "injected old write must fail deterministically"
        );
        assert_eq!(failure.unwrap_err().kind(), std::io::ErrorKind::BrokenPipe);
        assert_eq!(attachment.generation, 2);
        assert!(attachment.end_after_reconnect);

        let (mut new_client, mut new_peer) = pair(&listener).await;
        new_client
            .send(&json!({"type":"hello","request_id":1,"version":3}))
            .await
            .unwrap();
        assert_eq!(new_peer.read().await.unwrap()["type"], "hello");
        new_peer
            .send(&json!({"type":"hello_reply","request_id":1,"version":3,
            "result":"ok","mode":"general","reason":"version_accepted"}))
            .await
            .unwrap();
        new_peer
            .send(
                &json!({"type":"status","provider":"ready","core":"not_applicable",
            "operation_id":operation,"next_utterance_id":1,"input_active":false,
            "output_active":false,"reason":"connected","mode":"general"}),
            )
            .await
            .unwrap();
        tokio::time::timeout(
            Duration::from_secs(2),
            new_client.settle_reconnect(&mut attachment, &sink),
        )
        .await
        .unwrap()
        .unwrap();
        (attachment, new_client, new_peer)
    }

    #[tokio::test]
    async fn queued_end_survives_assign_a_then_write_failure_and_authoritative_a() {
        let (mut attachment, mut client, mut peer) = recover_after_end_before_start_reply(A).await;
        let emitted: Vec<_> = attachment
            .outgoing
            .iter()
            .map(|frame| (frame["type"].clone(), frame["operation_id"].clone()))
            .collect();
        assert_eq!(
            emitted,
            vec![(json!("end"), json!(A))],
            "End was lost after reconnecting to A; recovered operation={:?}, ending={}",
            attachment.operation,
            attachment.ending
        );
        let sink = super::output_tests::Sink::default();
        client.flush(&mut attachment, &sink).await.unwrap();
        let frame = tokio::time::timeout(Duration::from_secs(2), peer.read())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(frame["type"], "end");
        assert_eq!(frame["operation_id"], A);
        assert!(attachment.outgoing.is_empty());
        assert!(tokio::time::timeout(Duration::from_millis(25), peer.read())
            .await
            .is_err());
    }

    #[tokio::test]
    async fn control_queued_end_for_a_does_not_end_replacement_b() {
        let (mut attachment, mut new_client, mut new_peer) =
            recover_after_end_before_start_reply(B).await;
        assert_eq!(attachment.operation.as_deref(), Some(B));
        assert!(!attachment.ending);
        assert!(attachment.outgoing.is_empty());
        let sink = super::output_tests::Sink::default();
        new_client.flush(&mut attachment, &sink).await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(25), new_peer.read())
                .await
                .is_err()
        );
    }
}
#[cfg(test)]
mod immutable_end_target_tests {
    use super::*;
    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    fn reply(id: u32, result: &str, op: Value) -> Value {
        json!({"type":"reply","request_id":id,"result":result,"operation_id":op,"reason":"operation_started"})
    }
    fn status(op: Value) -> Value {
        let mut m = json!({"type":"status","provider":"ready","core":"not_applicable","operation_id":op,"input_active":false,"output_active":false,"reason":"connected","mode":"general"});
        if !m["operation_id"].is_null() {
            m["next_utterance_id"] = json!(1);
        }
        m
    }
    #[test]
    fn only_matching_success_with_operation_promotes_and_known_target_is_immutable() {
        let sink = super::output_tests::Sink::default();
        let mut a = Attachment::new(1);
        a.start();
        let request = a.outgoing[0]["request_id"].as_u64().unwrap() as u32;
        a.take_outgoing();
        a.end(&sink);
        a.take_outgoing();
        a.receive(&sink, 1, &reply(request + 1, "ok", json!(B)))
            .unwrap();
        assert_eq!(a.end_target, Some(EndTarget::PendingStart(request)));
        a.receive(&sink, 1, &reply(request, "busy", Value::Null))
            .unwrap();
        assert_eq!(a.end_target, Some(EndTarget::PendingStart(request)));
        a.receive(&sink, 1, &reply(request, "ok", Value::Null))
            .unwrap();
        assert_eq!(a.end_target, Some(EndTarget::PendingStart(request)));
        a.receive(&sink, 1, &reply(request, "ok", json!(A)))
            .unwrap();
        assert_eq!(a.end_target, Some(EndTarget::Operation(A.into())));
        a.receive(&sink, 1, &reply(request, "ok", json!(B)))
            .unwrap();
        assert_eq!(a.end_target, Some(EndTarget::Operation(A.into())));
        assert!(a.operation.is_none());
        assert!(a.take_outgoing().is_empty());
    }
    #[tokio::test]
    async fn reply_before_reconnect_status_survives_another_read_error_and_duplicate() {
        let sink = super::output_tests::Sink::default();
        let mut a = Attachment::new(1);
        a.start();
        let request = a.outgoing[0]["request_id"].as_u64().unwrap() as u32;
        a.take_outgoing();
        a.end(&sink);
        a.take_outgoing();
        a.end_after_reconnect = true;
        a.detach(&sink);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut first = Framed::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let mut peer = Framed::from_stream(stream);
        peer.send(&reply(request, "ok", json!(A))).await.unwrap();
        drop(peer);
        assert!(first.settle_reconnect(&mut a, &sink).await.is_err());
        assert_eq!(a.end_target, Some(EndTarget::Operation(A.into())));
        assert!(a.end_after_reconnect);
        let mut next = Framed::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let mut peer = Framed::from_stream(stream);
        peer.send(&reply(request, "ok", json!(B))).await.unwrap();
        peer.send(&status(json!(A))).await.unwrap();
        next.settle_reconnect(&mut a, &sink).await.unwrap();
        assert_eq!(a.outgoing.len(), 1);
        assert_eq!(a.outgoing[0]["type"], "end");
        assert_eq!(a.outgoing[0]["operation_id"], A);
        next.flush(&mut a, &sink).await.unwrap();
        assert_eq!(peer.read().await.unwrap()["operation_id"], A);
        assert!(a.take_outgoing().is_empty());
    }
    #[tokio::test]
    async fn idle_or_unknown_target_does_not_send_end() {
        for (target, state) in [
            (EndTarget::Operation(A.into()), Value::Null),
            (EndTarget::PendingStart(12), json!(A)),
        ] {
            let sink = super::output_tests::Sink::default();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut client = Framed::connect(listener.local_addr().unwrap())
                .await
                .unwrap();
            let (stream, _) = listener.accept().await.unwrap();
            let mut peer = Framed::from_stream(stream);
            let mut a = Attachment::new(1);
            a.end_target = Some(target);
            a.end_after_reconnect = true;
            peer.send(&status(state)).await.unwrap();
            client.settle_reconnect(&mut a, &sink).await.unwrap();
            assert!(a.take_outgoing().is_empty());
        }
    }
}
