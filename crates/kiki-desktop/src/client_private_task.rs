use crate::error::DesktopCommandError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::oneshot;

pub(super) const FEATURE: &str = "session-private-model/1";
pub(super) const REQUEST: &str = "session_private_task_request";
pub(super) const REPLY: &str = "session_private_task_reply";

/// Scope captured before a source operation. Reconnection requires a new scope.
#[derive(PartialEq, Eq)]
pub struct Owner {
    pub(crate) epoch: String,
    pub(crate) conversation: String,
}

/// Sequences increase for tasks admitted on the same owner and conversation.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Operation {
    Submit {
        sequence: i32,
        instructions: String,
        input: String,
        deadline_ms: u32,
    },
    Status {
        sequence: i32,
    },
    Cancel {
        sequence: i32,
    },
}

impl Operation {
    pub(super) fn sequence(&self) -> i32 {
        match self {
            Self::Submit { sequence, .. }
            | Self::Status { sequence }
            | Self::Cancel { sequence } => *sequence,
        }
    }

    pub(super) fn payload(&self, conversation: &str) -> Value {
        let mut payload = json!(self);
        payload["conversation_id"] = json!(conversation);
        payload
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pending,
    Completed,
    Cancelled,
    Timeout,
    Failed,
    Busy,
    Unsupported,
    Expired,
    Unknown,
    Conflict,
    Stale,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dispatch {
    Unclaimed,
    Claimed,
}

/// A private status or terminal record for the requested sequence.
#[derive(Debug, Serialize, Deserialize)]
pub struct TaskReply {
    pub sequence: i32,
    pub status: Status,
    pub dispatch: Option<Dispatch>,
    pub text: Option<String>,
}

pub(super) struct Pending {
    pub id: i32,
    pub sequence: i32,
    pub epoch: String,
    pub reply: oneshot::Sender<Result<TaskReply, DesktopCommandError>>,
}

#[derive(Default)]
pub(super) struct Client {
    pub available: bool,
    pub pending: Option<Pending>,
}
