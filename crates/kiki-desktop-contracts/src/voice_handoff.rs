use serde::Serialize;
use serde_json::Value;

pub const FEATURE: &str = "voice-handoff/1";
pub const SELECT: &str = "conversation_voice_select";
pub const REPLY: &str = "conversation_voice_select_reply";
pub const STATE: &str = "conversation_voice_state";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum VoiceRole {
    Owner,
    Observer,
    Paused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoiceState {
    pub revision: u64,
    pub role: VoiceRole,
}

pub fn negotiated(shared: bool, hello: &Value) -> bool {
    shared
        && hello["optional_features"]
            .as_array()
            .is_some_and(|features| features.iter().any(|id| id == FEATURE))
}

pub fn failure(frame: &Value) -> &'static str {
    match frame["result"].as_str() {
        Some("busy_input") => "Finish speaking before moving voice",
        Some("busy_reply") => "Wait for Rio's reply to finish before moving voice",
        Some("busy_transition") => "Wait for Rio voice to become idle, then try again",
        Some("incompatible") => "Update the device currently carrying Rio voice",
        _ => "Rio did not confirm the voice selection",
    }
}

pub fn role(frame: &Value, conversation: &str, previous: Option<VoiceState>) -> Option<VoiceState> {
    if frame["conversation_id"] != conversation {
        return None;
    }
    let revision = frame["voice_revision"].as_str()?.parse().ok()?;
    let role = match frame["role"].as_str()? {
        "owner" => VoiceRole::Owner,
        "observer" => VoiceRole::Observer,
        "paused" => VoiceRole::Paused,
        _ => return None,
    };
    let next = VoiceState { revision, role };
    if previous
        .is_some_and(|old| revision < old.revision || (revision == old.revision && next != old))
    {
        return None;
    }
    Some(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn role_revision_is_scoped_to_the_displayed_conversation() {
        let mut frame = json!({"conversation_id": "first", "role": "owner", "voice_revision": "4"});
        let owner = role(&frame, "first", None).expect("first role");
        assert_eq!(owner.role, VoiceRole::Owner);
        assert!(role(&frame, "next", Some(owner)).is_none());
        frame["conversation_id"] = json!("next");
        assert_eq!(role(&frame, "next", Some(owner)), Some(owner));
        frame["role"] = json!("observer");
        assert!(role(&frame, "next", Some(owner)).is_none());
        frame["voice_revision"] = json!("5");
        assert_eq!(
            role(&frame, "next", Some(owner)).unwrap().role,
            VoiceRole::Observer
        );
    }
}
