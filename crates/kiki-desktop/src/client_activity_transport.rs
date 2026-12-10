//! Activity module registration and invocation on the shared native client.
use super::*;
use std::collections::BTreeMap;

pub const FEATURE: &str = "client-activity/1";
pub(super) const REQUEST: &str = "client_activity_request";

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
    pub capability_id: String,
    pub arguments: Value,
    pub result: oneshot::Sender<Option<Value>>,
}

pub enum Operation {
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

struct Request {
    operation: &'static str,
    reply: OwnedReply<Value>,
}

struct Call {
    result: oneshot::Receiver<Option<Value>>,
    frame: Value,
}

#[derive(Default)]
pub(super) struct Owner {
    module: Option<Module>,
    negotiated: bool,
    incarnation: Option<String>,
    activity_revision: Option<String>,
    last_call: u64,
    scope_revision: u64,
    replies: BTreeMap<i32, Request>,
    calls: BTreeMap<u64, Call>,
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
        self.reset_conversation();
        self.last_call = 0;
    }

    pub(super) fn reset_conversation(&mut self) {
        self.incarnation = None;
        self.scope_revision = 0;
        self.activity_revision = None;
        self.calls.clear();
        for (_, request) in std::mem::take(&mut self.replies) {
            let _ = request
                .reply
                .send(Err(unavailable("Rio activity connection changed")));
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
        &mut self,
        conversation: &str,
        operation: Operation,
        publication: Option<&str>,
    ) -> Option<(&'static str, Value)> {
        let module = self.module.as_ref()?;
        if !self.negotiated {
            return None;
        }
        let mut fields = json!({
            "conversation_id": conversation, "activity_id": module.id,
            "definition_revision": module.revision,
        });
        let op = match operation {
            Operation::Install(_) => return None,
            Operation::Register => {
                fields["publication_id"] = json!(publication?);
                fields["instructions"] = json!(module.instructions);
                fields["capability_ids"] = json!(module
                    .capabilities
                    .iter()
                    .map(|d| &d["id"])
                    .collect::<Vec<_>>());
                "register"
            }
            Operation::Select | Operation::Start | Operation::Release => {
                fields["activity_revision"] = json!(self.activity_revision.as_ref()?);
                match operation {
                    Operation::Select => "select",
                    Operation::Start => "start",
                    _ => "release",
                }
            }
            Operation::End => {
                fields["incarnation"] = json!(self.incarnation.take()?);
                "end"
            }
            Operation::Context { revision, detail } => {
                fields["incarnation"] = json!(self.incarnation.as_ref()?);
                if revision < self.scope_revision {
                    return None;
                }
                self.scope_revision = revision;
                fields["scope_revision"] = json!(revision.to_string());
                fields["detail"] = json!(detail);
                "context"
            }
            Operation::PrivateTask {
                capability_id,
                arguments,
            } => {
                fields["incarnation"] = json!(self.incarnation.as_ref()?);
                fields["capability_id"] = json!(capability_id);
                fields["arguments"] = arguments;
                "private_task"
            }
        };
        fields["op"] = json!(op);
        Some((op, fields))
    }

    pub(super) fn expect(&mut self, id: i32, operation: &'static str, reply: OwnedReply<Value>) {
        self.replies.insert(id, Request { operation, reply });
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
        if request.operation == "start" && message["result"] == "ok" {
            self.incarnation = message["incarnation"].as_str().map(str::to_owned);
            self.scope_revision = 0;
        } else if request.operation == "register" && message["result"] == "ok" {
            self.incarnation = None;
        }
        let _ = request.reply.send(Ok(message));
    }

    pub(super) fn invoke(
        &mut self,
        message: &Value,
        conversation: Option<&str>,
        publication: Option<(&str, &str)>,
    ) -> Option<Value> {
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
            return Some(rejected);
        }
        let (send, result) = oneshot::channel();
        if module
            .calls
            .try_send(Invocation {
                capability_id: capability.to_owned(),
                arguments: message["arguments"].clone(),
                result: send,
            })
            .is_err()
        {
            return Some(rejected);
        }
        self.calls.insert(
            id,
            Call {
                result,
                frame: rejected,
            },
        );
        None
    }

    pub(super) fn settled(&mut self) -> Vec<Value> {
        let mut frames = Vec::new();
        self.calls.retain(|_, call| {
            match call.result.try_recv() {
                Err(oneshot::error::TryRecvError::Empty) => return true,
                Ok(Some(output)) if output.is_object() => {
                    call.frame["result"] = json!("executed");
                    call.frame["output"] = output;
                }
                _ => {}
            }
            frames.push(std::mem::take(&mut call.frame));
            false
        });
        frames
    }
}
