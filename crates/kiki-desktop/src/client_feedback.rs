//! One private exchange at a time. Recovery never holds or replays report text.
use super::{unavailable, OwnedReply, Worker};
use kiki_desktop_contracts::feedback::{FeedbackDraft, FeedbackRecord, FeedbackReply};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;

pub(super) const FEATURE: &str = "feedback-outbox/1";

struct Exchange {
    id: i32,
    epoch: String,
    kind: &'static str,
    record: Option<String>,
    voice: Option<(String, i32)>,
    reply: OwnedReply<FeedbackReply>,
}

#[derive(Default)]
pub(super) struct Client {
    pub(super) host: Option<[u8; 32]>,
    pub(super) available: bool,
    pub(super) clarification: Option<String>,
    intent: Option<String>,
    pending: Option<Exchange>,
    recent: VecDeque<(String, i32)>,
    voice: Option<String>,
    voice_record: Option<String>,
}

impl Client {
    pub(super) fn attach(&mut self, host: Option<[u8; 32]>) {
        if host.is_none() || self.host != host {
            *self = Self {
                host,
                ..Default::default()
            };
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
        self.recent.push_back((op.into(), utterance));
        if self.recent.len() > 16 {
            self.recent.pop_front();
        }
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
            uncertain: self.available && self.intent.is_some(),
            voice: self.voice.clone(),
            voice_record: self.voice_record.clone(),
            voice_check: self.available && !self.recent.is_empty(),
            ..Default::default()
        }
    }

    fn voice_result(&mut self, key: &(String, i32), frame: &Value) {
        if !self.recent.contains(key) {
            return;
        }
        self.voice = text(frame, "result");
        self.voice_record = text(frame, "record_id");
        if matches!(self.voice.as_deref(), Some("saved" | "ignored")) {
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
    pub(super) fn issue_feedback(
        &mut self,
        epoch: String,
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
        if matches!(action, FeedbackDraft::Inspect) || !client.available {
            let _ = reply.send(Ok(client.view(epoch, self.endpoint.label())));
            return;
        }
        if client.pending.is_some() {
            let _ = reply.send(Err(unavailable("Wait for the current Feedback request.")));
            return;
        }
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
                let Some(id) = &client.intent else {
                    let _ = reply.send(Err(unavailable("Inspect the Outbox for earlier reports.")));
                    return;
                };
                ("feedback_status", json!({"intent_id":id}))
            }
            FeedbackDraft::VoiceStatus => {
                let Some((op, utterance)) = client.recent.back() else {
                    let _ = reply.send(Err(unavailable("No recent voice request.")));
                    return;
                };
                voice = Some((op.clone(), *utterance));
                (
                    "feedback_status",
                    json!({"operation_id":op,"utterance_id":utterance}),
                )
            }
            FeedbackDraft::Text { text } => (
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
        if submission.is_some() && client.intent.is_some() {
            let _ = reply.send(Err(unavailable("Check the previous submission first.")));
            return;
        }
        match self.issue(kind, fields, None) {
            Ok(id) => {
                if submission.is_some() {
                    self.feedback.intent = submission;
                    self.feedback.clarification = None;
                }
                self.feedback.pending = Some(Exchange {
                    id,
                    epoch,
                    kind,
                    record,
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
        if let Some(key) = exchange.voice {
            self.feedback.voice_result(&key, &frame);
        } else if matches!(exchange.kind, "feedback_submit" | "feedback_status") {
            match result.as_str() {
                "needs_observation" => self.feedback.clarification = self.feedback.intent.take(),
                "pending" => (),
                "error" if exchange.kind == "feedback_status" => (),
                _ => self.feedback.intent = None,
            }
        }
        let mut view = self.feedback.view(exchange.epoch, self.endpoint.label());
        view.result = result;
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
