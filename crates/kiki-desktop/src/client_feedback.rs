//! One private exchange at a time. Recovery never holds or replays report text.
use super::{unavailable, OwnedReply, Worker};
use kiki_desktop_contracts::feedback::{FeedbackDraft, FeedbackRecord, FeedbackReply};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

pub(super) const FEATURE: &str = "feedback-outbox/1";

// Integration's PTT and authorized observer use distinct paired sockets.
// Keep only local turn identifiers and validated private receipts, even when
// the webview is closed. Never enqueue report inputs or issue a network call.
struct VoiceEvent {
    host: [u8; 32],
    key: (String, i32),
    receipt: Option<Value>,
}

#[derive(Clone, Default)]
pub(crate) struct VoiceInbox(std::sync::Arc<parking_lot::Mutex<VecDeque<VoiceEvent>>>);

impl VoiceInbox {
    pub(crate) fn sink(
        &self,
        host: [u8; 32],
    ) -> kiki_runtime::protected_rio_transport::FeedbackSink {
        let inbox = self.clone();
        std::sync::Arc::new(move |op, id, result| {
            let mut queue = inbox.0.lock();
            if queue.len() >= 32 {
                queue.pop_front();
            }
            queue.push_back(VoiceEvent {
                host,
                key: (op.to_owned(), id),
                receipt: result.cloned(),
            });
        })
    }
}

struct Exchange {
    delivered: Arc<AtomicBool>,
    id: i32,
    epoch: String,
    kind: &'static str,
    record: Option<String>,
    conversation: Option<String>,
    voice: Option<(String, i32)>,
    reply: OwnedReply<FeedbackReply>,
}

#[derive(Default)]
pub(super) struct Client {
    pub(super) inbox: VoiceInbox,
    pub(super) host: Option<[u8; 32]>,
    pub(super) available: bool,
    pub(super) clarification: Option<String>,
    intent: Option<String>,
    typed: bool,
    // A completed but inconclusive status check permits a distinct form.
    // Keep the original key for status only. A form awaiting delivery goes first.
    checked_text: Option<String>,
    last_saved: Option<String>,
    delivery: Option<Arc<AtomicBool>>,
    pending: Option<Exchange>,
    recent: VecDeque<(String, i32)>,
    next_voice: Option<(String, i32)>,
    voice: Option<String>,
    voice_record: Option<String>,
}

impl Client {
    pub(super) fn attach(&mut self, host: Option<[u8; 32]>) {
        if host.is_none() || self.host != host {
            *self = Self {
                inbox: self.inbox.clone(),
                host,
                ..Default::default()
            };
        }
    }

    fn collect_voice(&mut self) {
        let events = std::mem::take(&mut *self.inbox.0.lock());
        for event in events {
            if self.host != Some(event.host) {
                continue;
            }
            if let Some(frame) = event.receipt {
                self.voice_result(&event.key, &frame);
            } else {
                self.started(&event.key.0, event.key.1);
            }
        }
    }

    pub(super) fn disconnect(&mut self) {
        self.pending = None;
        self.available = false;
        self.clarification = None;
        self.voice = None;
        self.voice_record = None;
    }

    pub(super) fn started(&mut self, op: &str, utterance: i32) {
        self.voice = None;
        self.voice_record = None;
        self.next_voice = None;
        self.recent.push_back((op.into(), utterance));
        if self.recent.len() > 16 {
            self.recent.pop_front();
        }
    }

    fn awaiting_receipt(&self) -> bool {
        self.intent.is_some()
            || self
                .delivery
                .as_ref()
                .is_some_and(|delivered| !delivered.load(Ordering::Acquire))
    }

    fn view(&self, epoch: String, label: String) -> FeedbackReply {
        FeedbackReply {
            connection: epoch,
            host: label,
            result: if self.available {
                "ready"
            } else {
                "unsupported"
            }
            .into(),
            uncertain: self.available && (self.awaiting_receipt() || self.checked_text.is_some()),
            form_available: self.available && !self.awaiting_receipt() && self.pending.is_none(),
            voice: self.voice.clone(),
            voice_record: self.voice_record.clone(),
            status_check: self.available && self.last_saved.is_some(),
            voice_check: self.available && !self.recent.is_empty(),
            ..Default::default()
        }
    }

    fn voice_target(&self) -> Option<&(String, i32)> {
        self.next_voice
            .as_ref()
            .filter(|key| self.recent.contains(key))
            .or_else(|| self.recent.back())
    }

    // Traverse newest to oldest without disturbing admission order for eviction.
    fn advance_voice(&mut self, key: &(String, i32)) {
        if self.voice_target() != Some(key) {
            return;
        }
        self.next_voice = self
            .recent
            .iter()
            .position(|entry| entry == key)
            .and_then(|position| position.checked_sub(1))
            .and_then(|position| self.recent.get(position).cloned());
    }

    fn voice_result(&mut self, key: &(String, i32), frame: &Value) {
        if !self.recent.contains(key) {
            return;
        }
        self.voice = text(frame, "result");
        self.voice_record = text(frame, "record_id");
        if self.voice.as_deref() == Some("ignored") {
            self.recent.retain(|entry| entry != key);
        }
    }
}

fn text(frame: &Value, key: &str) -> Option<String> {
    frame[key].as_str().map(str::to_owned)
}

fn intent() -> Option<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).ok()?;
    Some(uuid::Uuid::from_bytes(bytes).simple().to_string())
}

impl Worker {
    pub(super) fn retire_feedback_text(&mut self) {
        self.feedback.clarification = None;
        let Some(exchange) = self
            .feedback
            .pending
            .as_ref()
            .filter(|e| e.conversation.is_some())
        else {
            return;
        };
        let id = exchange.id;
        // Only withdraw a complete unsent line. A dispatched turn needs its receipt.
        if let Some(index) = self
            .writer
            .iter()
            .position(|line| line.request_id == Some(id) && line.sent == 0)
        {
            if let Some(line) = self.writer.remove(index) {
                self.control_bytes -= line.bytes.len();
            }
            self.pending.remove(&id);
            self.feedback.intent = None;
            if let Some(exchange) = self.feedback.pending.take() {
                let _ = exchange.reply.send(Err(unavailable(
                    "The conversation restarted. Review your message.",
                )));
            }
        }
    }

    pub(super) fn issue_feedback(
        &mut self,
        epoch: String,
        delivered: Arc<AtomicBool>,
        action: FeedbackDraft,
        reply: OwnedReply<FeedbackReply>,
    ) {
        if reply.is_closed() {
            return;
        }
        if !self.snapshot.owns_authorized_attachment(&epoch) || self.shared_cursor.ready().is_none()
        {
            let _ = reply.send(Err(unavailable("The Rio connection changed")));
            return;
        }
        let client = &mut self.feedback;
        if client.available {
            client.collect_voice();
        }
        if matches!(action, FeedbackDraft::Inspect) || !client.available {
            let mut view = client.view(epoch, self.endpoint.label());
            if let Some((id, _)) = self.shared_cursor.ready() {
                view.conversation = id.to_owned();
            }
            let _ = reply.send(Ok(view));
            return;
        }
        if client.pending.is_some() {
            let _ = reply.send(Err(unavailable("Wait for the current Feedback request.")));
            return;
        }
        let conversation = if let FeedbackDraft::Text { conversation, .. } = &action {
            if !self
                .shared_cursor
                .ready()
                .is_some_and(|(id, _)| id == conversation)
            {
                let _ = reply.send(Err(unavailable(
                    "The conversation changed. Review your message.",
                )));
                return;
            }
            Some(conversation.clone())
        } else {
            None
        };
        let mut record = None;
        let intent_id = match action {
            FeedbackDraft::Text { .. } => client.clarification.clone().or_else(intent),
            FeedbackDraft::Submit { .. } => intent(),
            _ => None,
        };
        if matches!(
            action,
            FeedbackDraft::Text { .. } | FeedbackDraft::Submit { .. }
        ) && intent_id.is_none()
        {
            let _ = reply.send(Err(unavailable("Cannot create a Feedback request ID.")));
            return;
        }
        let mut voice = None;
        let mut resume_text = false;
        let (kind, fields) = match action {
            FeedbackDraft::Inspect => unreachable!(),
            FeedbackDraft::List { cursor } => {
                let mut fields = json!({"limit": 25});
                if let Some(cursor) = cursor {
                    fields["cursor"] = json!(cursor);
                }
                ("feedback_list", fields)
            }
            FeedbackDraft::Read { record_id } => {
                record = Some(record_id.clone());
                ("feedback_read", json!({"record_id": record_id}))
            }
            FeedbackDraft::Status => {
                resume_text = !client.awaiting_receipt() && client.checked_text.is_some();
                let target = if resume_text {
                    client.checked_text.as_ref()
                } else {
                    client.intent.as_ref().or(client.last_saved.as_ref())
                };
                let Some(id) = target else {
                    let _ = reply.send(Err(unavailable("Inspect the Outbox for earlier reports.")));
                    return;
                };
                ("feedback_status", json!({"intent_id":id}))
            }
            FeedbackDraft::VoiceStatus => {
                let Some((op, utterance)) = client.voice_target() else {
                    let _ = reply.send(Err(unavailable("No recent voice request.")));
                    return;
                };
                voice = Some((op.clone(), *utterance));
                (
                    "feedback_status",
                    json!({"operation_id":op,"utterance_id":utterance}),
                )
            }
            FeedbackDraft::Text { text, .. } => (
                "feedback_submit",
                json!({"intent_id":intent_id, "text":text}),
            ),
            FeedbackDraft::Submit {
                title,
                observation,
                expected,
                steps,
                corrects,
            } => {
                let mut fields =
                    json!({"intent_id":intent_id, "title":title, "observation":observation});
                for (key, value) in [
                    ("expected", expected),
                    ("steps", steps),
                    ("corrects", corrects),
                ] {
                    if let Some(value) = value {
                        fields[key] = json!(value);
                    }
                }
                ("feedback_submit", fields)
            }
        };
        let submission = intent_id;
        if submission.is_some()
            && (client.awaiting_receipt()
                || conversation.is_some() && client.checked_text.is_some())
        {
            let _ = reply.send(Err(unavailable("Check the previous submission first.")));
            return;
        }
        match self.issue(kind, fields, None) {
            Ok(id) => {
                if resume_text {
                    self.feedback.intent = self.feedback.checked_text.take();
                    self.feedback.typed = true;
                    self.feedback.last_saved = None;
                    self.feedback.delivery = None;
                }
                if submission.is_some() {
                    self.feedback.typed = conversation.is_some();
                    self.feedback.last_saved = None;
                    self.feedback.delivery = None;
                    self.feedback.intent = submission;
                    self.feedback.clarification = None;
                }
                self.feedback.pending = Some(Exchange {
                    delivered,
                    id,
                    epoch,
                    kind,
                    record,
                    conversation,
                    voice,
                    reply,
                });
            }
            Err(()) => {
                let _ = reply.send(Err(unavailable(
                    "Could not send Feedback. Check required fields and byte limits.",
                )));
            }
        }
    }

    pub(super) fn receive_feedback(&mut self, frame: Value) {
        if !self.feedback.available || self.shared_cursor.ready().is_none() {
            return;
        }
        if frame["type"] == "feedback_voice_result" {
            if self.snapshot.authorized_conversation_scope().is_some() {
                if let (Some(op), Some(id)) =
                    (text(&frame, "operation_id"), frame["utterance_id"].as_i64())
                {
                    self.feedback.voice_result(&(op, id as i32), &frame);
                }
            }
            return;
        }
        let Some(exchange) = &self.feedback.pending else {
            return;
        };
        if frame["request_id"] != exchange.id
            || frame["type"] != format!("{}_reply", exchange.kind)
            || !self.snapshot.owns_authorized_attachment(&exchange.epoch)
            || !self
                .pending
                .get(&exchange.id)
                .is_some_and(|request| request.kind == exchange.kind)
            || (frame["result"] == "ok"
                && exchange.record.is_some()
                && text(&frame, "record_id") != exchange.record)
        {
            return;
        }
        let exchange = self.feedback.pending.take().unwrap();
        self.pending.remove(&exchange.id);
        let result = text(&frame, "result").unwrap_or_default();
        let voice_lookup = exchange.voice.is_some();
        if let Some(key) = exchange.voice {
            self.feedback.advance_voice(&key);
            self.feedback.voice_result(&key, &frame);
        } else if matches!(exchange.kind, "feedback_submit" | "feedback_status") {
            match result.as_str() {
                "needs_observation"
                    if self
                        .shared_cursor
                        .ready()
                        .is_some_and(|(id, _)| Some(id) == exchange.conversation.as_deref()) =>
                {
                    self.feedback.clarification = self.feedback.intent.take()
                }
                "saved" | "committed_local" => {
                    // An epoch change can still prevent the receipt reaching the webview.
                    self.feedback.delivery = Some(exchange.delivered);
                    if let Some(id) = self.feedback.intent.take() {
                        self.feedback.last_saved = Some(id);
                    }
                }
                "pending" => (),
                "error"
                    if exchange.kind == "feedback_status"
                        && frame["reason"] == "unavailable"
                        && self.feedback.typed
                        && self.feedback.awaiting_receipt() =>
                {
                    self.feedback.checked_text = self
                        .feedback
                        .intent
                        .take()
                        .or_else(|| self.feedback.last_saved.take());
                    self.feedback.delivery = None;
                }
                // Rio sealed this intent before staging a Primary candidate.
                "error" if exchange.kind == "feedback_status" && frame["reason"] == "not_found" => {
                    self.feedback.intent = None;
                }
                "error"
                    if exchange.kind == "feedback_status" || frame["reason"] == "unavailable" =>
                {
                    // The durable result may still arrive. Preserve the status key.
                }
                _ => self.feedback.intent = None,
            }
        }
        let mut view = self.feedback.view(exchange.epoch, self.endpoint.label());
        if matches!(result.as_str(), "saved" | "committed_local") && !voice_lookup {
            view.uncertain = self.feedback.checked_text.is_some();
            view.form_available = true;
        }
        view.result = result;
        view.sync_status = text(&frame, "sync_status");
        view.reason = text(&frame, "reason");
        view.record_id = text(&frame, "record_id");
        view.markdown = text(&frame, "markdown");
        view.sha256 = view
            .markdown
            .as_ref()
            .map(|original| format!("{:x}", Sha256::digest(original.as_bytes())));
        view.next_cursor = text(&frame, "next_cursor");
        if let Some(items) = frame["items"].as_array() {
            view.items = items
                .iter()
                .map(|item| FeedbackRecord {
                    record_id: text(item, "record_id").unwrap_or_default(),
                    title: text(item, "title").unwrap_or_default(),
                    created_at: text(item, "created_at").unwrap_or_default(),
                })
                .collect();
        }
        let _ = exchange.reply.send(Ok(view));
    }
}
