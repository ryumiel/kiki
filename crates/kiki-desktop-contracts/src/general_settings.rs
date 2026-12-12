//! Connection-private General settings. Each verified socket owns its own inbox.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};

pub const FEATURE: &str = "general-settings/1";
pub const GET: &str = "general_settings_get";
pub const PUT: &str = "general_settings_put";
pub const REPLY: &str = "general_settings_reply";

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS), ts(rename = "GeneralTarget"))]
pub struct Target {
    pub rio: String,
    pub connection: String,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS), ts(rename = "GeneralSettings"))]
pub struct Settings {
    user_profile: String,
    ai_persona: String,
    response_detail: Detail,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS), ts(rename = "GeneralDetail"))]
enum Detail {
    Brief,
    Detailed,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS), ts(rename = "GeneralUpdate"))]
pub struct Update {
    expected_revision: String,
    settings: Settings,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "lowercase")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS), ts(rename = "GeneralReply"))]
pub enum Reply {
    Ok {
        revision: String,
        settings: Settings,
    },
    Conflict,
    Invalid,
    Forbidden,
    Unavailable,
}

fn valid_revision(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

impl Settings {
    fn valid(&self) -> bool {
        [&self.user_profile, &self.ai_persona]
            .iter()
            .all(|s| s.len() <= 2048 && !s.contains('\0'))
    }
}

struct Request {
    update: Option<Update>,
    result: oneshot::Sender<Reply>,
}

#[derive(Clone)]
pub struct Editor {
    pub target: Target,
    tx: mpsc::Sender<Request>,
}

impl Editor {
    pub async fn request(&self, target: &Target, update: Option<Update>) -> Option<Reply> {
        if target != &self.target {
            return None;
        }
        if update
            .as_ref()
            .is_some_and(|u| !valid_revision(&u.expected_revision) || !u.settings.valid())
        {
            return Some(Reply::Invalid);
        }
        let (result, receive) = oneshot::channel();
        self.tx.try_send(Request { update, result }).ok()?;
        receive.await.ok()
    }
}

pub struct Channel {
    pub editor: Editor,
    rx: mpsc::Receiver<Request>,
    pending: Option<(u32, Request)>,
}

impl Channel {
    pub fn negotiated(rio: Option<String>, hello: &Value) -> Option<Self> {
        if !hello["optional_features"]
            .as_array()?
            .iter()
            .any(|f| f == FEATURE)
        {
            return None;
        }
        let target = Target {
            rio: rio?,
            connection: uuid::Uuid::new_v4().to_string(),
        };
        let (tx, rx) = mpsc::channel(1);
        Some(Self {
            editor: Editor { target, tx },
            rx,
            pending: None,
        })
    }

    /// Allocate from the transport's own request counter only when there is work.
    pub fn dispatch(&mut self, send: impl FnOnce(&'static str, Value) -> Option<u32>) {
        if self
            .pending
            .as_ref()
            .is_some_and(|(_, req)| !req.result.is_closed())
        {
            return;
        }
        self.pending = None;
        let Ok(req) = self.rx.try_recv() else { return };
        if req.result.is_closed() {
            return;
        }
        let (kind, payload) = match &req.update {
            Some(update) => (PUT, json!(update)),
            None => (GET, json!({})),
        };
        if let Some(id) = send(kind, payload) {
            self.pending = Some((id, req));
        }
    }

    pub fn expire(&mut self, id: u32) {
        if self
            .pending
            .as_ref()
            .is_some_and(|(request, _)| *request == id)
        {
            self.pending = None;
        }
    }

    pub fn receive(&mut self, frame: &Value) -> Option<u32> {
        let (id, _) = self.pending.as_ref()?;
        if frame["type"] != REPLY || frame["request_id"] != *id {
            return None;
        }
        let (id, req) = self.pending.take()?;
        if let Ok(reply) = serde_json::from_value::<Reply>(frame.clone()) {
            let valid = match &reply {
                Reply::Ok { revision, settings } => {
                    valid_revision(revision)
                        && settings.valid()
                        && req.update.as_ref().is_none_or(|u| {
                            u.settings == *settings && u.expected_revision != *revision
                        })
                }
                _ => true,
            };
            if valid {
                let _ = req.result.send(reply);
            }
        }
        Some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        future::Future,
        task::{Context, Poll, Waker},
    };

    fn channel() -> Channel {
        Channel::negotiated(
            Some("paired".into()),
            &json!({"optional_features":[FEATURE]}),
        )
        .unwrap()
    }

    fn update() -> Update {
        Update {
            expected_revision: "a".repeat(32),
            settings: Settings {
                user_profile: "profile".into(),
                ai_persona: "persona".into(),
                response_detail: Detail::Detailed,
            },
        }
    }

    #[test]
    fn general_requires_both_negotiation_and_the_current_paired_socket() {
        assert!(Channel::negotiated(None, &json!({"optional_features":[FEATURE]})).is_none());
        assert!(Channel::negotiated(Some("paired".into()), &json!({})).is_none());
        let old = channel();
        let mut current = channel();
        let editor = current.editor.clone();
        let mut cx = Context::from_waker(Waker::noop());
        let mut stale = std::pin::pin!(editor.request(&old.editor.target, Some(update())));
        assert!(matches!(stale.as_mut().poll(&mut cx), Poll::Ready(None)));
        let mut invalid = update();
        invalid.settings.user_profile = "한".repeat(683);
        let mut rejected = std::pin::pin!(editor.request(&editor.target, Some(invalid)));
        assert!(matches!(
            rejected.as_mut().poll(&mut cx),
            Poll::Ready(Some(Reply::Invalid))
        ));
        current.dispatch(|_, _| panic!("retired or invalid update sent"));
    }

    #[test]
    fn general_expiry_never_replays_or_accepts_an_old_save_reply() {
        let mut channel = channel();
        let editor = channel.editor.clone();
        let mut cx = Context::from_waker(Waker::noop());
        let mut write = std::pin::pin!(editor.request(&editor.target, Some(update())));
        assert!(write.as_mut().poll(&mut cx).is_pending());
        channel.dispatch(|kind, payload| {
            assert_eq!(kind, PUT);
            assert_eq!(payload, json!(update()));
            Some(1)
        });
        channel.expire(1);
        assert!(matches!(write.as_mut().poll(&mut cx), Poll::Ready(None)));
        let mut read = std::pin::pin!(editor.request(&editor.target, None));
        assert!(read.as_mut().poll(&mut cx).is_pending());
        channel.dispatch(|kind, _| {
            assert_eq!(kind, GET);
            Some(2)
        });
        let mut frame = json!({"type":REPLY,"request_id":1,"result":"ok","revision":"b".repeat(32),"settings":update().settings});
        assert_eq!(channel.receive(&frame), None);
        assert!(read.as_mut().poll(&mut cx).is_pending());
        frame["request_id"] = json!(2);
        assert_eq!(channel.receive(&frame), Some(2));
        assert!(matches!(
            read.as_mut().poll(&mut cx),
            Poll::Ready(Some(Reply::Ok { .. }))
        ));
        channel.dispatch(|_, _| panic!("unexpected replay"));
    }
}
