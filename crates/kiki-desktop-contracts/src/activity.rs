//! Client state for the independently negotiated activity selection extension.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::shared_conversation::Cursor;

pub const FEATURE: &str = "activity-selection/2";
pub const MODULE_FEATURE: &str = "client-activity/1";

pub fn negotiated(shared: bool, hello: &Value) -> bool {
    shared
        && hello["optional_features"]
            .as_array()
            .is_some_and(|features| features.iter().any(|feature| feature == FEATURE))
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Activity {
    Dcs,
    FlightTraining,
    #[serde(untagged)]
    Module(String),
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ReadyCore {
    Unavailable,
    Available,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum CoreAvailability {
    Offline,
    Unavailable,
    Available,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum TrainingId {
    FlightTraining,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
#[serde(untagged)]
#[serde(deny_unknown_fields)]
pub enum Selection {
    FlightTraining {
        #[cfg_attr(feature = "typegen", ts(inline))]
        activity: TrainingId,
    },
    Module {
        activity: String,
        core_ref: String,
        #[cfg_attr(feature = "typegen", ts(inline))]
        availability: CoreAvailability,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct Core {
    pub activity: String,
    pub core_ref: String,
    pub name: String,
    #[cfg_attr(feature = "typegen", ts(inline))]
    pub availability: ReadyCore,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[cfg_attr(
    feature = "typegen",
    derive(ts_rs::TS),
    ts(rename = "RioActivitySnapshot")
)]
pub struct Snapshot {
    #[serde(serialize_with = "serialize_revision")]
    #[cfg_attr(feature = "typegen", ts(type = "string"))]
    pub activity_revision: u64,
    #[serde(serialize_with = "serialize_revision")]
    #[cfg_attr(feature = "typegen", ts(type = "string"))]
    pub state_revision: u64,
    #[cfg_attr(feature = "typegen", ts(inline))]
    pub selection: Option<Selection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "typegen", ts(optional))]
    pub unavailable_client_activity: Option<String>,
    #[cfg_attr(feature = "typegen", ts(inline))]
    pub cores: Vec<Core>,
}

fn serialize_revision<S: serde::Serializer>(
    revision: &u64,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&revision.to_string())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireSnapshot {
    #[serde(rename = "type")]
    kind: SnapshotKind,
    conversation_id: String,
    activity_revision: String,
    state_revision: String,
    selection: Value,
    unavailable_client_activity: Option<String>,
    cores: Vec<Core>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum SnapshotKind {
    ActivityState,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SnapshotEffect {
    Applied,
    Ignored,
    ListRequired,
}

pub enum Target<'a> {
    CoreRef(&'a str),
    Name(&'a str),
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    List,
    Start {
        activity: Activity,
        activity_revision: String,
        target: Option<OwnedTarget>,
    },
    End {
        activity: Activity,
        activity_revision: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnedTarget {
    CoreRef(String),
    Name(String),
}

impl OwnedTarget {
    pub fn borrowed(&self) -> Target<'_> {
        match self {
            Self::CoreRef(reference) => Target::CoreRef(reference),
            Self::Name(name) => Target::Name(name),
        }
    }
}

/// One client state per protected attachment. The ordered shared cursor owns
/// conversation changes, while this extension owns its independent revisions.
#[derive(Default)]
pub struct ActivityClient {
    enabled: bool,
    conversation: Option<String>,
    snapshot: Option<Snapshot>,
    needs_list: bool,
    list_request: Option<u32>,
    list_state: Option<(u64, u64)>,
}

impl ActivityClient {
    pub fn enabled(&self) -> bool {
        self.enabled
    }
    pub fn from_hello(shared: bool, hello: &Value) -> Self {
        Self {
            enabled: negotiated(shared, hello),
            ..Self::default()
        }
    }

    pub fn sync_conversation(&mut self, cursor: &Cursor) {
        let current = cursor.ready().map(|(id, _)| id);
        if self.conversation.as_deref() != current {
            self.conversation = current.map(str::to_owned);
            self.snapshot = None;
            self.needs_list = false;
            self.list_request = None;
            self.list_state = None;
        }
    }

    pub fn snapshot(&self) -> Option<&Snapshot> {
        self.snapshot.as_ref()
    }

    pub fn owns_revision(&self, displayed: &str) -> bool {
        self.snapshot.as_ref().is_some_and(|current| {
            revision(displayed) == Some(current.activity_revision) && !self.needs_list
        })
    }

    /// After an ambiguous delivery, block mutations until a List snapshot has
    /// established the current selection. A request ID is never a replay key.
    pub fn require_list(&mut self) {
        self.needs_list = self.enabled && self.conversation.is_some();
    }

    /// Record the revision of a correlated List reply. The next state frame
    /// from the same conversation must match it before recovery can finish.
    pub fn receive_list_reply(&mut self, frame: &Value) {
        if frame["type"] != "activity_reply"
            || frame["conversation_id"].as_str() != self.conversation.as_deref()
            || self.list_request.map(u64::from) != frame["request_id"].as_u64()
            || self.list_request.is_none()
        {
            return;
        }
        self.list_request = None;
        self.list_state = None;
        if frame["result"] == "ok" {
            self.list_state = frame["activity_revision"]
                .as_str()
                .and_then(revision)
                .zip(frame["state_revision"].as_str().and_then(revision));
        }
    }

    pub fn receive_state(&mut self, frame: &Value) -> SnapshotEffect {
        let Some(current) = self.conversation.as_deref().filter(|_| self.enabled) else {
            return SnapshotEffect::Ignored;
        };
        if frame["type"] != "activity_state" || frame["conversation_id"] != current {
            return SnapshotEffect::Ignored;
        }
        let expected = self.list_state.take();
        let Some(next) = decode_snapshot(frame, current) else {
            return self.list_required();
        };
        let from_list = expected == Some((next.activity_revision, next.state_revision));
        if let Some(old) = &self.snapshot {
            if next.state_revision < old.state_revision {
                return SnapshotEffect::Ignored;
            }
            if next.state_revision == old.state_revision {
                if next != *old {
                    return self.list_required();
                }
                if from_list && self.needs_list {
                    self.needs_list = false;
                    return SnapshotEffect::Applied;
                }
                return SnapshotEffect::Ignored;
            }
            if next.activity_revision < old.activity_revision
                || (next.activity_revision == old.activity_revision
                    && !same_selection(&old.selection, &next.selection))
            {
                return self.list_required();
            }
        }
        self.snapshot = Some(next);
        if from_list {
            self.needs_list = false;
        }
        SnapshotEffect::Applied
    }

    fn list_required(&mut self) -> SnapshotEffect {
        self.require_list();
        SnapshotEffect::ListRequired
    }

    pub fn list(&mut self, request_id: u32) -> Option<Value> {
        let request = self.request(request_id, "list")?;
        self.require_list();
        self.list_request = Some(request_id);
        self.list_state = None;
        Some(request)
    }

    pub fn awaiting_list(&self) -> bool {
        self.needs_list
    }

    pub fn start(
        &self,
        request_id: u32,
        activity: Activity,
        target: Option<Target<'_>>,
    ) -> Option<Value> {
        let mut request = self.mutation(request_id, "start", activity.clone())?;
        match (activity, target) {
            (_, None) => {}
            (Activity::Dcs | Activity::Module(_), Some(Target::CoreRef(reference)))
                if core_ref(reference) =>
            {
                request["target_core_ref"] = json!(reference);
            }
            (Activity::Dcs | Activity::Module(_), Some(Target::Name(name))) if valid_name(name) => {
                request["target_name"] = json!(name);
            }
            _ => return None,
        }
        Some(request)
    }

    pub fn end(&self, request_id: u32, activity: Activity) -> Option<Value> {
        self.mutation(request_id, "end", activity)
    }

    fn mutation(&self, request_id: u32, op: &str, activity: Activity) -> Option<Value> {
        let snapshot = self.snapshot.as_ref().filter(|_| !self.needs_list)?;
        let mut request = self.request(request_id, op)?;
        request["activity_revision"] = json!(snapshot.activity_revision.to_string());
        request["activity"] = json!(activity);
        Some(request)
    }

    fn request(&self, request_id: u32, op: &str) -> Option<Value> {
        if !self.enabled || !(1..=i32::MAX as u32).contains(&request_id) {
            return None;
        }
        Some(
            json!({"type": "activity_request", "conversation_id": self.conversation.as_ref()?, "request_id": request_id, "op": op}),
        )
    }
}

fn decode_snapshot(frame: &Value, conversation: &str) -> Option<Snapshot> {
    let wire: WireSnapshot = serde_json::from_value(frame.clone()).ok()?;
    let SnapshotKind::ActivityState = wire.kind;
    let selection: Option<Selection> = serde_json::from_value(wire.selection).ok()?;
    if wire.conversation_id != conversation
        || wire.cores.len() > 16
        || wire.cores.iter().enumerate().any(|(i, core)| {
            !valid_name(&core.activity)
                || !core_ref(&core.core_ref)
                || !valid_name(&core.name)
                || wire.cores[..i]
                    .iter()
                    .any(|other| other.core_ref == core.core_ref)
        })
        || matches!(&selection, Some(Selection::Module { core_ref: reference, .. }) if !core_ref(reference))
    {
        return None;
    }
    let activity_revision = revision(&wire.activity_revision)?;
    let state_revision = revision(&wire.state_revision)?;
    (activity_revision <= state_revision).then_some(Snapshot {
        activity_revision,
        state_revision,
        selection,
        unavailable_client_activity: wire.unavailable_client_activity,
        cores: wire.cores,
    })
}

fn same_selection(left: &Option<Selection>, right: &Option<Selection>) -> bool {
    match (left, right) {
        (
            Some(Selection::Module {
                core_ref: old,
                activity: a,
                ..
            }),
            Some(Selection::Module {
                core_ref: new,
                activity: b,
                ..
            }),
        ) => old == new && a == b,
        _ => left == right,
    }
}

fn core_ref(text: &str) -> bool {
    text.len() == 32
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && !name.contains('\0') && name.chars().count() <= 128
}

fn revision(text: &str) -> Option<u64> {
    if text.is_empty()
        || text.len() > 19
        || (text.len() > 1 && text.starts_with('0'))
        || !text.bytes().all(|ch| ch.is_ascii_digit())
    {
        return None;
    }
    text.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared_conversation::FrameKind;

    const CONVERSATION: &str = "0123456789abcdef0123456789abcdef";
    const RESTARTED: &str = "3210456789abcdef0123456789abcdef";

    fn connected() -> (ActivityClient, Cursor) {
        let mut cursor = Cursor::default();
        cursor.accept(FrameKind::Snapshot, CONVERSATION, 0).unwrap();
        cursor.accept(FrameKind::Ready, CONVERSATION, 0).unwrap();
        let mut client = ActivityClient::from_hello(true, &json!({"optional_features": [FEATURE]}));
        client.sync_conversation(&cursor);
        (client, cursor)
    }

    fn frame() -> Value {
        let fixtures: Value = serde_json::from_str(include_str!(
            "../../../contracts/fixtures/rio-shared-conversation-v1.json"
        ))
        .unwrap();
        fixtures["wire_cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["id"] == "activity_snapshot")
            .unwrap()["message"]
            .clone()
    }

    #[test]
    fn activity_revisions_are_idempotent_and_conversation_scoped() {
        let (mut client, mut cursor) = connected();
        let mut state = frame();
        assert_eq!(client.receive_state(&state), SnapshotEffect::Applied);
        assert_eq!(client.receive_state(&state), SnapshotEffect::Ignored);
        assert_eq!(
            client.end(42, Activity::Dcs).unwrap()["activity_revision"],
            "1"
        );
        state["state_revision"] = json!("2");
        assert_eq!(client.receive_state(&state), SnapshotEffect::Ignored);
        cursor.accept(FrameKind::Restart, RESTARTED, 1).unwrap();
        client.sync_conversation(&cursor);
        state["state_revision"] = json!("100");
        assert_eq!(client.receive_state(&state), SnapshotEffect::Ignored);
        assert!(client.snapshot().is_none());
        assert!(client.end(43, Activity::Dcs).is_none());
    }

    #[test]
    fn activity_recovery_requires_correlated_list_and_does_not_repeat_mutation() {
        let (mut client, _) = connected();
        let state = frame();
        assert_eq!(client.receive_state(&state), SnapshotEffect::Applied);
        assert!(client.end(42, Activity::Dcs).is_some());
        client.require_list();
        assert!(client.end(43, Activity::Dcs).is_none());
        let list = client.list(44).unwrap();
        assert_eq!(list["op"], "list");
        assert!(list.get("activity_revision").is_none());
        let mut reply = json!({"type":"activity_reply","request_id":43,"conversation_id":CONVERSATION,
            "state_revision":"3","activity_revision":"1","result":"ok"});
        client.receive_list_reply(&reply);
        assert_eq!(client.receive_state(&state), SnapshotEffect::Ignored);
        assert!(client.end(45, Activity::Dcs).is_none());
        reply["request_id"] = json!(44);
        client.receive_list_reply(&reply);
        assert_eq!(client.receive_state(&state), SnapshotEffect::Applied);
        assert_eq!(client.end(45, Activity::Dcs).unwrap()["request_id"], 45);
    }

    #[test]
    fn conflicting_duplicate_and_legacy_peer_cannot_mutate_activity() {
        let (mut client, cursor) = connected();
        let mut state = frame();
        assert_eq!(client.receive_state(&state), SnapshotEffect::Applied);
        state["selection"] = Value::Null;
        assert_eq!(client.receive_state(&state), SnapshotEffect::ListRequired);
        assert!(client.snapshot().unwrap().selection.is_some());
        assert!(client.start(1, Activity::FlightTraining, None).is_none());
        let mut legacy =
            ActivityClient::from_hello(true, &json!({"optional_features":["dcs-core-relay/2"]}));
        legacy.sync_conversation(&cursor);
        assert!(legacy.list(1).is_none());
        assert_eq!(legacy.receive_state(&state), SnapshotEffect::Ignored);
    }
}
