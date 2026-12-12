//! Activity module registration and invocation on the shared native client.
use super::*;
use std::collections::BTreeMap;

pub use kiki_desktop_contracts::activity::MODULE_FEATURE as FEATURE;
pub(super) const REQUEST: &str = "client_activity_request";
pub(super) const MAX_CALLS: usize = 16;
const CALL_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_RESULT_BYTES: usize = 4096;

pub struct Module {
    pub id: String,
    pub revision: String,
    pub instructions: String,
    /// Read-only device capability descriptors. The worker scopes them to the
    /// module even if the descriptors were built without the scope marker.
    pub capabilities: Vec<Value>,
    pub calls: mpsc::SyncSender<Invocation>,
}

pub struct Invocation {
    pub call_id: String,
    pub capability_id: String,
    pub arguments: Value,
    pub result: oneshot::Sender<Option<Value>>,
}

pub enum Operation {
    TrainingStart {
        expected_revision: Option<String>,
    },
    TrainingEnd {
        expected_revision: Option<String>,
    },
    Install(Module),
    Register,
    Select,
    Start,
    Release,
    End,
    Context {
        revision: u64,
        detail: String,
    },
    PrivateTask {
        capability_id: String,
        arguments: Value,
    },
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Effect {
    Register,
    Selection,
    Start,
    End,
    Context(u64),
    PrivateTask,
}

struct Request {
    effect: Effect,
    reply: OwnedReply<Value>,
}

struct Call {
    result: Option<oneshot::Receiver<Option<Value>>>,
    frame: Value,
    deadline: Instant,
}

#[derive(Default)]
pub(super) struct Owner {
    module: Option<Module>,
    negotiated: bool,
    incarnation: Option<String>,
    activity_revision: Option<String>,
    publication: Option<String>,
    last_call: u64,
    scope_revision: u64,
    replies: BTreeMap<i32, Request>,
    calls: BTreeMap<u64, Call>,
    rejections: BTreeMap<u64, Value>,
}

impl Owner {
    pub(super) fn negotiate(&mut self, shared: bool, hello: &Value) {
        self.negotiated = shared
            && hello["optional_features"]
                .as_array()
                .is_some_and(|features| features.iter().any(|feature| feature == FEATURE));
    }

    pub(super) fn extend_catalog(&self, catalog: &mut Value) {
        if let Some(module) = &self.module {
            if self.negotiated {
                let items = catalog["capabilities"]
                    .as_array_mut()
                    .expect("device catalog");
                items.extend(module.capabilities.iter().cloned());
            }
        }
    }

    pub(super) fn disconnected(&mut self) {
        self.negotiated = false;
        self.publication = None;
        self.reset_conversation();
        self.last_call = 0;
    }

    pub(super) fn reset_conversation(&mut self) {
        self.incarnation = None;
        self.scope_revision = 0;
        self.activity_revision = None;
        self.calls.clear();
        self.rejections.clear();
        for (_, request) in std::mem::take(&mut self.replies) {
            let _ = request
                .reply
                .send(Err(unavailable("Rio activity connection changed")));
        }
    }

    pub(super) fn acknowledge_publication(&mut self, id: &str) {
        if self.publication.as_deref() != Some(id) {
            self.publication = Some(id.to_owned());
            self.incarnation = None;
            self.scope_revision = 0;
            self.activity_revision = None;
        }
    }

    pub(super) fn install(&mut self, mut module: Module) -> bool {
        if !self.negotiated
            || self.incarnation.is_some()
            || !self.replies.is_empty()
            || module
                .capabilities
                .iter()
                .any(|d| !d.is_object() || d["readOnly"] != true)
        {
            return false;
        }
        for descriptor in &mut module.capabilities {
            descriptor["activity_scoped"] = json!(true);
        }
        self.activity_revision = None;
        self.module = Some(module);
        true
    }

    pub(super) fn request(
        &self,
        conversation: &str,
        operation: Operation,
        publication: Option<&str>,
    ) -> Option<(Effect, Value)> {
        let module = self.module.as_ref()?;
        if !self.negotiated
            || self
                .replies
                .values()
                .any(|r| r.effect != Effect::PrivateTask)
        {
            return None;
        }
        let mut fields = json!({
            "conversation_id": conversation, "activity_id": module.id,
            "definition_revision": module.revision,
        });
        let (op, effect) = match operation {
            Operation::Install(_)
            | Operation::TrainingStart { .. }
            | Operation::TrainingEnd { .. } => return None,
            Operation::Register => {
                fields["publication_id"] = json!(publication?);
                fields["instructions"] = json!(module.instructions);
                fields["capability_ids"] = json!(module
                    .capabilities
                    .iter()
                    .map(|d| &d["id"])
                    .collect::<Vec<_>>());
                ("register", Effect::Register)
            }
            Operation::Select | Operation::Start | Operation::Release => {
                fields["activity_revision"] = json!(self.activity_revision.as_ref()?);
                match operation {
                    Operation::Select => ("select", Effect::Selection),
                    Operation::Start => ("start", Effect::Start),
                    _ => ("release", Effect::Selection),
                }
            }
            Operation::End => {
                fields["incarnation"] = json!(self.incarnation.as_ref()?);
                ("end", Effect::End)
            }
            Operation::Context { revision, detail } => {
                fields["incarnation"] = json!(self.incarnation.as_ref()?);
                if revision == 0 || revision < self.scope_revision {
                    return None;
                }
                fields["scope_revision"] = json!(revision.to_string());
                fields["detail"] = json!(detail);
                ("context", Effect::Context(revision))
            }
            Operation::PrivateTask {
                capability_id,
                arguments,
            } => {
                fields["incarnation"] = json!(self.incarnation.as_ref()?);
                fields["capability_id"] = json!(capability_id);
                fields["arguments"] = arguments;
                ("private_task", Effect::PrivateTask)
            }
        };
        fields["op"] = json!(op);
        Some((effect, fields))
    }

    pub(super) fn expect(&mut self, id: i32, effect: Effect, reply: OwnedReply<Value>) {
        self.replies.insert(id, Request { effect, reply });
    }

    pub(super) fn receive(&mut self, id: i32, message: Value, conversation: Option<&str>) {
        let Some(request) = self.replies.remove(&id) else {
            return;
        };
        if conversation.is_none() || message["conversation_id"].as_str() != conversation {
            let _ = request
                .reply
                .send(Err(unavailable("Rio activity conversation changed")));
            return;
        }
        self.activity_revision = message["activity_revision"].as_str().map(str::to_owned);
        if message["result"] == "ok" {
            match request.effect {
                Effect::Start => {
                    self.incarnation = message["incarnation"].as_str().map(str::to_owned);
                    self.scope_revision = 0;
                }
                Effect::Register | Effect::End => self.incarnation = None,
                Effect::Context(revision) => self.scope_revision = revision,
                Effect::Selection | Effect::PrivateTask => {}
            }
        }
        let _ = request.reply.send(Ok(message));
    }

    pub(super) fn invoke(
        &mut self,
        message: &Value,
        conversation: Option<&str>,
        publication: Option<(&str, &str)>,
    ) -> Option<(u64, Value)> {
        let (owner, revision) = publication?;
        let module = self.module.as_ref()?;
        let id = message["call_id"].as_str()?.parse::<u64>().ok()?;
        if id <= self.last_call
            || message["provider_id"] != owner
            || conversation.is_none()
            || message["conversation_id"].as_str() != conversation
        {
            return None;
        }
        self.last_call = id;
        let rejected = json!({
            "type": "capability_result", "result": "rejected",
            "conversation_id": conversation, "call_id": message["call_id"],
            "provider_id": owner, "publication_id": message["publication_id"],
        });
        let capability = message["capability_id"].as_str()?;
        if !self.negotiated
            || message["publication_id"] != revision
            || self.calls.len() >= MAX_CALLS
            || self.replies.values().any(|r| {
                matches!(
                    r.effect,
                    Effect::End | Effect::Register | Effect::Context(_)
                )
            })
            || message["definition_revision"] != module.revision
            || message["scope_revision"]
                .as_str()
                .and_then(|v| v.parse::<u64>().ok())
                != Some(self.scope_revision)
            || message["read_only"] != true
            || self.incarnation.is_none()
            || message["activity_incarnation"].as_str() != self.incarnation.as_deref()
            || !module.capabilities.iter().any(|d| d["id"] == capability)
        {
            return Some((id, rejected));
        }
        let (send, result) = oneshot::channel();
        if module
            .calls
            .try_send(Invocation {
                call_id: id.to_string(),
                capability_id: capability.to_owned(),
                arguments: message["arguments"].clone(),
                result: send,
            })
            .is_err()
        {
            return Some((id, rejected));
        }
        self.calls.insert(
            id,
            Call {
                result: Some(result),
                frame: rejected,
                deadline: Instant::now() + CALL_TIMEOUT,
            },
        );
        None
    }

    // Reserve one extra burst of MAX_CALLS even when all module slots are busy.
    // On overflow keep older results and let Rio time out the newest rejection.
    // Its ID remains consumed, so a replay cannot dispatch it after recovery.
    pub(super) fn defer_rejection(&mut self, id: u64, frame: Value) {
        if self.rejections.len() < MAX_CALLS {
            self.rejections.insert(id, frame);
        }
    }

    // Keep a ready result until the shared writer accepts it. A full control
    // queue must not disconnect media or discard the original call identity.
    pub(super) fn next_result(&mut self) -> Option<(u64, Value)> {
        let now = Instant::now();
        for (&id, call) in &mut self.calls {
            if let Some(reply) = &mut call.result {
                match reply.try_recv() {
                    Err(oneshot::error::TryRecvError::Empty) if now < call.deadline => continue,
                    Ok(Some(output))
                        if output.is_object()
                            && serde_json::to_vec(&output)
                                .is_ok_and(|bytes| bytes.len() <= MAX_RESULT_BYTES) =>
                    {
                        call.frame["result"] = json!("executed");
                        call.frame["output"] = output;
                    }
                    Ok(None) => {}
                    _ => {
                        call.frame["result"] = json!("unknown");
                        call.frame["reason"] = json!("completion_unconfirmed");
                    }
                }
                call.result = None;
            }
            return Some((id, call.frame.clone()));
        }
        self.rejections
            .first_key_value()
            .map(|(&id, frame)| (id, frame.clone()))
    }

    pub(super) fn retire_result(&mut self, id: u64) {
        self.calls.remove(&id);
        self.rejections.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn started_owner() -> (Owner, mpsc::Receiver<Invocation>) {
        let (calls, receiver) = mpsc::sync_channel(1);
        let owner = Owner {
            negotiated: true,
            module: Some(Module {
                id: "activity".into(),
                revision: "definition".into(),
                instructions: "report status".into(),
                capabilities: vec![json!({"id":"status", "readOnly":true})],
                calls,
            }),
            incarnation: Some("incarnation".into()),
            ..Owner::default()
        };
        (owner, receiver)
    }

    fn call(owner: &mut Owner, id: usize) -> Option<Value> {
        owner.invoke(&json!({
            "conversation_id":"conversation","provider_id":"owner","publication_id":"publication",
            "activity_incarnation":"incarnation","definition_revision":"definition","scope_revision":"0",
            "call_id":id.to_string(),"capability_id":"status","read_only":true,"arguments":{}
        }), Some("conversation"), Some(("owner", "publication"))).map(|(_,frame)| frame)
    }

    #[test]
    fn lifecycle_changes_only_after_a_successful_reply() {
        let (mut owner, _receiver) = started_owner();
        let context_update = Operation::Context {
            revision: 1,
            detail: "fresh".into(),
        };
        assert!(owner
            .request("conversation", context_update, None)
            .is_some());
        assert_eq!(owner.scope_revision, 0);
        let (effect, _) = owner.request("conversation", Operation::End, None).unwrap();
        assert_eq!(owner.incarnation.as_deref(), Some("incarnation"));
        let (send, _receive) = oneshot::channel();
        owner.expect(1, effect, send);
        assert_eq!(call(&mut owner, 1).unwrap()["result"], "rejected");
        owner.receive(
            1,
            json!({"conversation_id":"conversation","result":"stale"}),
            Some("conversation"),
        );
        assert!(owner
            .request("conversation", Operation::End, None)
            .is_some());
    }

    #[test]
    fn unanswered_invocations_hold_only_bounded_native_slots() {
        let (mut owner, receiver) = started_owner();
        let mut held = Vec::new();
        for id in 1..=MAX_CALLS {
            assert!(call(&mut owner, id).is_none());
            held.push(receiver.try_recv().unwrap());
        }
        assert_eq!(
            call(&mut owner, MAX_CALLS + 1).unwrap()["result"],
            "rejected"
        );
        assert!(owner.next_result().is_none());
        for call in owner.calls.values_mut() {
            call.deadline = Instant::now();
        }
        for _ in 0..MAX_CALLS {
            let (id, expired) = owner.next_result().unwrap();
            assert_eq!(expired["result"], "unknown");
            owner.retire_result(id);
        }
        assert!(owner.next_result().is_none());
        assert!(call(&mut owner, MAX_CALLS + 2).is_none());
        assert_eq!(held.len(), MAX_CALLS);
    }
    #[test]
    fn replacement_retires_the_incarnation_but_keeps_admitted_result_identity() {
        let (mut owner, receiver) = started_owner();
        owner.publication = Some("publication".into());
        assert!(call(&mut owner, 1).is_none());
        let invocation = receiver.try_recv().unwrap();
        owner.acknowledge_publication("successor");
        assert!(owner.incarnation.is_none());
        assert!(call(&mut owner, 2).is_some());
        invocation
            .result
            .send(Some(json!({"detail": "x".repeat(MAX_RESULT_BYTES)})))
            .unwrap();
        let (id, result) = owner.next_result().unwrap();
        assert_eq!(result["result"], "unknown");
        assert_eq!(result["publication_id"], "publication");
        assert_eq!(owner.next_result().unwrap(), (id, result));
        owner.retire_result(id);
        assert!(owner.next_result().is_none());
    }
}
