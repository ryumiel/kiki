//! Native base definition authoring and attachment-private admission evidence.
use crate::error::DesktopCommandError;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::VecDeque;
use tokio::sync::oneshot;

pub(super) const FEATURE: &str = "base-definition/1";
pub(super) const GENERAL_FEATURE: &str = "general-definition/1";
pub(super) const REQUEST: &str = "base_definition_request";
const RETAINED_SOURCES: usize = 64;
const RETAINED_OBSERVATIONS: usize = 64;
const MAX_SNAPSHOT_BYTES: usize = 32768;

#[derive(Clone, Debug)]
pub struct Identity {
    pub incarnation: String,
    pub revision: String,
}

#[derive(Clone, Debug)]
pub struct Definition {
    pub instructions: String,
    pub status_tools: Vec<StatusTool>,
    pub source_snapshot: Option<Value>,
}

#[derive(Clone, Debug, Serialize)]
pub struct StatusTool {
    pub name: String,
    pub description: String,
}

#[derive(Clone, Debug)]
pub enum Operation {
    Status,
    Register(Definition),
    Replace {
        expected: Identity,
        definition: Definition,
    },
    Retire(Identity),
    /// Publish the native General persona with the supplied local preference snapshot.
    General {
        expected: Option<Identity>,
        preferences: Option<Value>,
    },
}

#[derive(Clone, Debug, Serialize)]
pub struct Observation {
    pub conversation_id: String,
    pub turn: u64,
    pub input_id: i32,
    pub incarnation: String,
    pub revision: String,
    pub source_token: String,
    pub source_snapshot: Value,
}

type Reply = oneshot::Sender<Result<Value, DesktopCommandError>>;

struct Source {
    token: String,
    snapshot: Value,
}

pub(super) struct Request {
    retire: bool,
    source: Option<Source>,
}

impl Operation {
    pub(super) fn prepare(self, conversation: &str) -> Result<(Value, Request), &'static str> {
        if let Self::General {
            expected,
            preferences,
        } = self
        {
            return prepare_general(conversation, expected, preferences);
        }
        let (op, expected, definition) = match self {
            Self::Status => ("status", None, None),
            Self::Register(definition) => ("register", None, Some(definition)),
            Self::Replace {
                expected,
                definition,
            } => ("replace", Some(expected), Some(definition)),
            Self::Retire(expected) => ("retire", Some(expected), None),
            Self::General { .. } => unreachable!("handled above"),
        };
        let mut payload = json!({"conversation_id": conversation, "op": op});
        if let Some(Identity {
            incarnation,
            revision,
        }) = expected
        {
            payload["expected_incarnation"] = json!(incarnation);
            payload["expected_revision"] = json!(revision);
        }
        let mut request = Request {
            retire: op == "retire",
            source: None,
        };
        if let Some(definition) = definition {
            let tools: Vec<_> = definition.status_tools.into_iter().map(|tool| {
                json!({"name": tool.name, "description": tool.description, "primitive": "conversation_status"})
            }).collect();
            let mut wire = json!({
                "instructions": definition.instructions, "tools": tools, "output_profile": "provider_audio"
            });
            if let Some(snapshot) = definition.source_snapshot {
                if serde_json::to_vec(&snapshot)
                    .map_or(true, |bytes| bytes.len() > MAX_SNAPSHOT_BYTES)
                {
                    return Err("The base definition source snapshot exceeds the native limit");
                }
                let token = uuid::Uuid::new_v4().simple().to_string();
                wire["source_token"] = json!(token);
                request.source = Some(Source { token, snapshot });
            }
            payload["definition"] = wire;
        }
        Ok((payload, request))
    }
}

fn prepare_general(
    conversation: &str,
    expected: Option<Identity>,
    preferences: Option<Value>,
) -> Result<(Value, Request), &'static str> {
    let mut instructions = String::from(concat!(
        "You are Kiki, a general conversation companion.\n",
        "Keep responses brief and use English for push-to-talk conversation.\n",
        "You cannot act on external systems or access live cockpit state. Do not claim to do so.\n",
        "Use get_kiki_status for explicit Kiki status or an unspecified status.\n",
        "For real-world time or an unspecified time, use the capturing device's clock and identify its source. ",
        "If there is no timestamp, say the capturing device's clock is unavailable.\n",
        "Change activities and set elapsed timers only on explicit request. ",
        "Send a single tool call before speaking.",
    ));
    let preferences = preferences.unwrap_or_else(|| json!({}));
    for (key, label) in [
        ("user_profile", "User profile"),
        ("ai_persona", "AI persona"),
    ] {
        if let Some(text) = preferences[key].as_str().filter(|text| !text.is_empty()) {
            instructions.push_str(&format!("\n\n{label}:\n{text}"));
        }
    }
    if instructions.chars().count() > 8192 || instructions.contains('\0') {
        return Err("The saved General conversation prompts exceed the base definition limits");
    }
    let definition = Definition {
        instructions,
        status_tools: Vec::new(),
        source_snapshot: Some(preferences),
    };
    let op = match expected {
        Some(expected) => Operation::Replace {
            expected,
            definition,
        },
        None => Operation::Register(definition),
    };
    let (mut wire, request) = op.prepare(conversation)?;
    wire["definition"]["tools"] = json!([
        {"name":"get_kiki_status","primitive":"conversation_status","description":"Report Kiki connection, voice operation and Rio activity status."},
        {"name":"list_rio_activities","primitive":"activity_list","description":"Show the selected Rio activity and available DCS Cores."},
        {"name":"start_rio_activity","primitive":"activity_select","description":"Select DCS on explicit request. An optional target is a named Core or host."},
        {"name":"end_rio_activity","primitive":"activity_end","description":"End the selected Rio activity on explicit request. Ending DCS returns the conversation to General."},
        {"name":"read_device_clock","primitive":"device_clock","description":"Read the capturing device's local clock. Use for real-world time and never substitute it for mission time."},
        {"name":"start_real_timer","primitive":"elapsed_timer_start","description":"Set a real elapsed-time timer when the user explicitly asks."},
        {"name":"cancel_real_timer","primitive":"elapsed_timer_cancel","description":"Cancel a previously started elapsed timer by its timer ID."}
    ]);
    Ok((wire, request))
}

pub(super) enum Completion {
    Request(Reply),
    Start {
        fields: Value,
        restore_operation: Option<String>,
        reply: super::Reply,
    },
}

pub(super) struct Pending {
    pub id: i32,
    pub completion: Completion,
    pub request: Request,
}

#[derive(Default)]
pub(super) struct Client {
    pub available: bool,
    pub general: bool,
    pub pending: Option<Pending>,
    incarnation: Option<String>,
    sources: VecDeque<(String, Source)>,
    observations: VecDeque<Observation>,
    last_turn: u64,
}

impl Client {
    pub(super) fn reset(&mut self) {
        *self = Self {
            available: self.available,
            general: self.general,
            ..Self::default()
        };
    }

    pub(super) fn is_author(&self) -> bool {
        self.incarnation.is_some()
    }

    pub(super) fn confirmed(&mut self, request: Request, frame: &Value) {
        if frame["result"] != "ok" {
            return;
        }
        if request.retire {
            self.clear_author();
        }
        if let Some(incarnation) = frame["incarnation"].as_str() {
            if self.incarnation.as_deref() != Some(incarnation) {
                self.clear_author();
                self.incarnation = Some(incarnation.to_owned());
            }
            if let (Some(source), Some(revision)) = (request.source, frame["revision"].as_str()) {
                self.sources.push_back((revision.to_owned(), source));
                if self.sources.len() > RETAINED_SOURCES {
                    self.sources.pop_front();
                }
            }
        }
    }

    fn clear_author(&mut self) {
        self.incarnation = None;
        self.sources.clear();
        self.observations.clear();
        self.last_turn = 0;
    }

    pub(super) fn observe(&mut self, frame: &Value) {
        let (
            Some(token),
            Some(incarnation),
            Some(revision),
            Some(conversation),
            Some(turn),
            Some(input),
        ) = (
            frame["source_token"].as_str(),
            frame["incarnation"].as_str(),
            frame["revision"].as_str(),
            frame["conversation_id"].as_str(),
            frame["turn"].as_str().and_then(|id| id.parse::<u64>().ok()),
            frame["input_id"]
                .as_i64()
                .and_then(|id| i32::try_from(id).ok()),
        )
        else {
            return;
        };
        if self.incarnation.as_deref() != Some(incarnation) || turn <= self.last_turn {
            return;
        }
        let Some((_, source)) = self
            .sources
            .iter()
            .find(|(issued_revision, source)| issued_revision == revision && source.token == token)
        else {
            return;
        };
        self.last_turn = turn;
        self.observations.push_back(Observation {
            conversation_id: conversation.to_owned(),
            turn,
            input_id: input,
            incarnation: incarnation.to_owned(),
            revision: revision.to_owned(),
            source_token: token.to_owned(),
            source_snapshot: source.snapshot.clone(),
        });
        if self.observations.len() > RETAINED_OBSERVATIONS {
            self.observations.pop_front();
        }
    }

    pub(super) fn take_observations(&mut self) -> Vec<Observation> {
        self.observations.drain(..).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admission_uses_the_confirmed_token_and_fences_the_retired_author() {
        let definition = |snapshot| Definition {
            instructions: String::new(),
            status_tools: vec![],
            source_snapshot: Some(json!(snapshot)),
        };
        let mut client = Client::default();
        let (a, request) = Operation::Register(definition("A"))
            .prepare("conversation")
            .unwrap();
        client.confirmed(
            request,
            &json!({"result":"ok", "incarnation":"first", "revision":"a"}),
        );
        let (_, request) = Operation::Replace {
            expected: Identity {
                incarnation: "first".into(),
                revision: "a".into(),
            },
            definition: definition("B"),
        }
        .prepare("conversation")
        .unwrap();
        client.confirmed(
            request,
            &json!({"result":"ok", "incarnation":"first", "revision":"b"}),
        );
        let mut fact = json!({
            "conversation_id":"conversation", "turn":"1", "input_id":1, "incarnation":"first", "revision":"a"
        });
        client.observe(&fact);
        fact["source_token"] = json!("unknown");
        client.observe(&fact);
        assert!(client.take_observations().is_empty());
        fact["source_token"] = a["definition"]["source_token"].clone();
        client.observe(&fact);
        client.observe(&fact);
        let recorded = client.take_observations();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].source_snapshot, "A");
        let (_, retire) = Operation::Retire(Identity {
            incarnation: "first".into(),
            revision: "b".into(),
        })
        .prepare("conversation")
        .unwrap();
        client.confirmed(retire, &json!({"result":"ok"}));
        let (_, replacement) = Operation::Register(definition("C"))
            .prepare("conversation")
            .unwrap();
        client.confirmed(
            replacement,
            &json!({"result":"ok", "incarnation":"second", "revision":"c"}),
        );
        fact["turn"] = json!("2");
        client.observe(&fact);
        assert!(client.take_observations().is_empty());
    }
}
