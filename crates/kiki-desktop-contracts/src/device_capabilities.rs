//! Installation-owned clock publication on one protected Rio attachment.

use serde_json::{json, Value};

pub const FEATURE: &str = "device-capabilities/2";
pub const SAVED_PROGRAMS: &str = "saved-programs/1";
pub const SAVED_SHORTCUTS: &str = "saved-shortcuts/1";
pub const SAVED_CATALOG_REFRESH: &str = "saved-catalog-refresh/1";
pub const SPATIAL: &str = "spatial-observation";
const CLOCK: &str = "read_device_clock";

#[derive(Default)]
pub struct DeviceCapabilities {
    negotiated: bool,
    programs: bool,
    shortcuts: bool,
    refresh: bool,
    local: Option<Value>,
    local_revision: u64,
    attempted_revision: Option<u64>,
    pending: Option<u32>,
    publication: Option<Publication>,
    last_call: u64,
}

struct Publication {
    local_revision: u64,
    provider: String,
    revision: String,
    visible_in: Option<String>,
    clock: bool,
    spatial: bool,
    programs: Vec<String>,
}

pub struct SavedProgramCall {
    pub id: String,
    pub arguments: serde_json::Map<String, Value>,
    pub reply: Value,
}

pub fn clock_publication() -> Value {
    json!({"context": {}, "capabilities": [{
        "id": CLOCK,
        "readOnly": true,
        "tool": {
            "type": "function",
            "name": CLOCK,
            "description": "Read this installation's local wall clock.",
            "parameters": {
                "type": "object", "properties": {}, "required": [], "additionalProperties": false
            }
        }
    }]})
}

/// An absent offset withdraws the local clock. An offset change replaces its
/// display context on the same attachment.
pub fn clock_catalog(offset_seconds: Option<i32>) -> Value {
    let Some(offset) = offset_seconds else {
        return json!({"context":{},"capabilities":[]});
    };
    let mut catalog = clock_publication();
    catalog["context"] = json!({"utc_offset_seconds":offset.to_string()});
    catalog
}

impl DeviceCapabilities {
    pub fn negotiate(&mut self, offered: bool, hello_reply: &Value) {
        *self = Self::default();
        self.negotiated = offered
            && hello_reply["optional_features"]
                .as_array()
                .is_some_and(|list| list.iter().any(|feature| feature == FEATURE));
    }

    pub fn negotiated(&self) -> bool {
        self.negotiated
    }

    pub fn negotiate_saved_commands(&mut self, offered: bool, hello_reply: &Value) {
        let accepted = |name| {
            hello_reply["optional_features"]
                .as_array()
                .is_some_and(|list| list.iter().any(|feature| feature == name))
        };
        self.programs = self.negotiated && offered && accepted(SAVED_PROGRAMS);
        self.shortcuts = self.programs && accepted(SAVED_SHORTCUTS);
        self.refresh = self.programs && accepted(SAVED_CATALOG_REFRESH);
    }

    pub fn saved_programs(&self) -> bool {
        self.programs
    }

    pub fn saved_shortcuts(&self) -> bool {
        self.shortcuts
    }

    pub fn saved_catalog_refresh(&self) -> bool {
        self.refresh
    }

    /// Advance even for an edit to an executor that keeps the same public schema.
    pub fn invalidate_local_catalog(&mut self) {
        self.local_revision += 1;
    }

    pub fn set_local_catalog(&mut self, catalog: &Value) {
        if self.local.as_ref() != Some(catalog) {
            self.invalidate_local_catalog();
            self.local = Some(catalog.clone());
        }
    }

    pub fn needs_publication(&self) -> bool {
        self.negotiated
            && self.local.is_some()
            && self.pending.is_none()
            && self.attempted_revision != Some(self.local_revision)
    }

    pub fn activity_publication(&self) -> Option<(&str, &str)> {
        let publication = self.publication.as_ref()?;
        (publication.local_revision == self.local_revision && self.pending.is_none())
            .then_some((&publication.provider, &publication.revision))
    }

    pub fn accepted_revision(&self) -> Option<&str> {
        self.publication
            .as_ref()
            .filter(|p| p.local_revision == self.local_revision)
            .map(|p| p.revision.as_str())
    }

    pub fn expect_publication(&mut self, request: u32) {
        self.attempted_revision = Some(self.local_revision);
        self.pending = Some(request);
    }

    pub fn expects_publication_reply(&self, frame: &Value) -> bool {
        self.pending.is_some_and(|id| frame["request_id"] == id)
    }

    pub fn publication_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn saved_call_definition_changed(
        &self,
        call: &SavedProgramCall,
        conversation: &str,
    ) -> bool {
        self.shortcuts
            && call.reply["conversation_id"] == conversation
            && self.publication.as_ref().is_some_and(|p| {
                call.reply["provider_id"] == p.provider
                    && (p.local_revision != self.local_revision
                        || call.reply["publication_id"] != p.revision)
            })
    }

    pub fn shortcut_call_current(&self, call: &SavedProgramCall, conversation: &str) -> bool {
        self.shortcuts
            && !self.publication_pending()
            && self.publication.as_ref().is_some_and(|publication| {
                publication.local_revision == self.local_revision
                    && publication.visible_in.as_deref() == Some(conversation)
                    && call.reply["conversation_id"] == conversation
                    && call.reply["provider_id"] == publication.provider
                    && call.reply["publication_id"] == publication.revision
                    && publication.programs.contains(&call.id)
            })
    }

    pub fn is_frame(kind: &str) -> bool {
        matches!(
            kind,
            "capability_publish_reply" | "capability_availability" | "capability_invoke"
        )
    }

    /// Consumes a schema-validated frame from this attachment only.
    /// `conversation` comes from the existing ordered shared cursor.
    pub fn receive(
        &mut self,
        frame: &Value,
        conversation: Option<&str>,
        read_clock: impl FnOnce() -> Option<String>,
    ) -> Option<Value> {
        if !self.negotiated {
            return None;
        }
        match frame["type"].as_str() {
            Some("capability_publish_reply") if self.expects_publication_reply(frame) => {
                self.pending = None;
                if frame["result"] == "ok" {
                    let local_revision = self.attempted_revision?;
                    self.publication = frame["provider_id"]
                        .as_str()
                        .zip(frame["publication_id"].as_str())
                        .map(|(provider, revision)| Publication {
                            local_revision,
                            provider: provider.to_owned(),
                            revision: revision.to_owned(),
                            visible_in: None,
                            clock: false,
                            spatial: false,
                            programs: Vec::new(),
                        });
                }
                None
            }
            Some("capability_availability")
                if conversation.is_some() && frame["conversation_id"].as_str() == conversation =>
            {
                if let Some(publication) = &mut self.publication {
                    let capabilities = frame["providers"]
                        .as_array()
                        .and_then(|providers| {
                            providers
                                .iter()
                                .find(|provider| provider["provider_id"] == publication.provider)
                        })
                        .and_then(|provider| provider["capabilities"].as_array());
                    publication.spatial = capabilities.is_some_and(|items| {
                        items
                            .iter()
                            .any(|item| item["id"] == SPATIAL && item["readOnly"] == true)
                    });
                    publication.clock = capabilities.is_some_and(|items| {
                        items
                            .iter()
                            .any(|item| item["id"] == CLOCK && item["readOnly"] == true)
                    });
                    publication.visible_in = conversation
                        .filter(|_| capabilities.is_some())
                        .map(str::to_owned);
                    publication.programs.clear();
                    if self.programs {
                        publication
                            .programs
                            .extend(capabilities.into_iter().flatten().filter_map(|item| {
                                if item["readOnly"] != false
                                    || !item["saved_program"].is_object()
                                    || !self.shortcuts
                                        && item["saved_program"]["success"] == "dispatched"
                                {
                                    return None;
                                }
                                item["id"].as_str().map(str::to_owned)
                            }));
                    }
                }
                None
            }
            Some("capability_invoke") => self.execute(frame, conversation?, read_clock),
            _ => None,
        }
    }

    fn execute(
        &mut self,
        frame: &Value,
        conversation: &str,
        read_clock: impl FnOnce() -> Option<String>,
    ) -> Option<Value> {
        if let Some(publication) = &self.publication {
            let call = frame["call_id"].as_str()?.parse::<u64>().ok()?;
            if self.local.is_some()
                && frame["conversation_id"] == conversation
                && frame["provider_id"] == publication.provider
                && call > self.last_call
                && (publication.local_revision != self.local_revision
                    || frame["publication_id"] != publication.revision)
            {
                self.last_call = call;
                let mut reply = json!({"type":"capability_result","conversation_id":conversation,"call_id":frame["call_id"],
                    "provider_id":frame["provider_id"],"publication_id":frame["publication_id"],"result":"rejected"});
                if self.refresh && frame["read_only"] == false {
                    reply["reason"] = json!("definition_changed_before_execution");
                }
                return Some(reply);
            }
        }
        let mut result = self.claim(frame, conversation, false)?;
        if self.accepted_revision().is_some()
            && frame["capability_id"] == CLOCK
            && frame["read_only"] == true
            && frame["arguments"]
                .as_object()
                .is_some_and(|args| args.is_empty())
        {
            if let Some(time) = read_clock() {
                result["result"] = json!("executed");
                result["output"] = json!({"local_time":time});
            }
        }
        Some(result)
    }

    /// Use the same publication, visibility and monotonic call fences as the clock.
    pub fn receive_spatial(
        &mut self,
        frame: &Value,
        conversation: &str,
        read: impl FnOnce() -> Value,
    ) -> Option<Value> {
        if !self.negotiated
            || frame["type"] != "capability_invoke"
            || frame["capability_id"] != SPATIAL
            || self.accepted_revision().is_none()
        {
            return None;
        }
        let mut result = self.claim(frame, conversation, false)?;
        if frame["read_only"] == true
            && frame["arguments"].as_object().is_some_and(|a| {
                a.len() == 2
                    && a.get("operation_id")
                        .and_then(Value::as_str)
                        .is_some_and(|id| !id.is_empty())
                    && a.get("utterance_id")
                        .and_then(Value::as_u64)
                        .is_some_and(|id| (1..=u32::MAX as u64).contains(&id))
            })
        {
            result["result"] = json!("executed");
            result["output"] = read();
        }
        Some(result)
    }

    pub fn claim_saved_program(
        &mut self,
        frame: &Value,
        conversation: &str,
    ) -> Option<SavedProgramCall> {
        if self.accepted_revision().is_none()
            || !self.programs
            || frame["type"] != "capability_invoke"
            || frame["read_only"] != false
        {
            return None;
        }
        let id = frame["capability_id"].as_str()?.to_owned();
        let arguments = frame["arguments"].as_object()?.clone();
        let reply = self.claim(frame, conversation, true)?;
        Some(SavedProgramCall {
            id,
            arguments,
            reply,
        })
    }

    fn claim(&mut self, frame: &Value, conversation: &str, saved: bool) -> Option<Value> {
        let publication = self.publication.as_ref()?;
        let call = frame["call_id"].as_str()?.parse::<u64>().ok()?;
        let visible = publication.visible_in.as_deref() == Some(conversation);
        if self.local.as_ref().is_some_and(|catalog| {
            !catalog["capabilities"].as_array().is_some_and(|items| {
                items
                    .iter()
                    .any(|item| item["id"] == frame["capability_id"] && item["readOnly"] == !saved)
            })
        }) {
            return None;
        }
        if !visible
            || frame["conversation_id"] != conversation
            || frame["provider_id"] != publication.provider
            || frame["publication_id"] != publication.revision
            || call <= self.last_call
            || !saved
                && !(if frame["capability_id"] == SPATIAL {
                    publication.spatial
                } else {
                    publication.clock
                })
            || saved
                && !publication
                    .programs
                    .iter()
                    .any(|id| frame["capability_id"] == id.as_str())
        {
            return None;
        }
        self.last_call = call;
        Some(json!({
            "type": "capability_result", "conversation_id": conversation, "call_id": frame["call_id"],
            "provider_id": publication.provider, "publication_id": publication.revision, "result": "rejected"
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spatial_is_bound_to_a_visible_publication_and_rejects_replays() {
        let mut peer = DeviceCapabilities::default();
        peer.negotiate(true, &json!({"optional_features":[FEATURE]}));
        let items = json!([{"id":SPATIAL,"readOnly":true}]);
        peer.set_local_catalog(&json!({"capabilities":items}));
        peer.expect_publication(1);
        peer.receive(&json!({"type":"capability_publish_reply","request_id":1,"result":"ok","provider_id":"p","publication_id":"v"}),Some("c"),||None);
        let mut call = json!({"type":"capability_invoke","conversation_id":"c","provider_id":"p","publication_id":"v","capability_id":SPATIAL,"read_only":true,"call_id":"1","arguments":{"operation_id":"op","utterance_id":1}});
        assert!(peer.receive_spatial(&call, "c", || panic!()).is_none());
        peer.receive(&json!({"type":"capability_availability","conversation_id":"c","providers":[{"provider_id":"p","capabilities":items}]}),Some("c"),||None);
        assert!(peer.receive_spatial(&call, "other", || panic!()).is_none());
        assert_eq!(
            peer.receive_spatial(&call, "c", || json!({"state":"last_seen"}))
                .unwrap()["output"]["state"],
            "last_seen"
        );
        assert!(peer.receive_spatial(&call, "c", || panic!()).is_none());
        call["call_id"] = json!("2");
        call["read_only"] = json!(false);
        assert_eq!(
            peer.receive_spatial(&call, "c", || panic!()).unwrap()["result"],
            "rejected"
        );
    }

    #[test]
    fn saved_programs_require_negotiation_visible_registration_and_fresh_call() {
        let hello = json!({"optional_features": [FEATURE, SAVED_PROGRAMS]});
        let mut peer = DeviceCapabilities::default();
        peer.negotiate(true, &hello);
        peer.negotiate_saved_commands(false, &hello);
        peer.expect_publication(3);
        let reply = json!({
            "type": "capability_publish_reply", "request_id": 3, "result": "ok",
            "provider_id": "a", "publication_id": "p"
        });
        let availability = json!({
            "type": "capability_availability", "conversation_id": "c",
            "providers": [{"provider_id": "a", "capabilities": [
                {"id": "flight_log", "readOnly": false, "saved_program": {}}
            ]}]
        });
        let never = || panic!("program invoked the clock");
        peer.receive(&reply, Some("c"), never);
        peer.receive(&availability, Some("c"), never);
        let mut call = json!({
            "type": "capability_invoke", "conversation_id": "c", "provider_id": "a",
            "publication_id": "p", "call_id": "1", "capability_id": "flight_log",
            "arguments": {"title": "Test Flight"}, "read_only": false
        });
        assert!(peer.claim_saved_program(&call, "c").is_none());
        peer.negotiate_saved_commands(true, &hello);
        peer.receive(&availability, Some("c"), never);
        assert!(peer.claim_saved_program(&call, "other").is_none());
        call["publication_id"] = json!("retired");
        assert!(peer.claim_saved_program(&call, "c").is_none());
        call["publication_id"] = json!("p");
        let accepted = peer.claim_saved_program(&call, "c").unwrap();
        assert_eq!(accepted.id, "flight_log");
        assert_eq!(accepted.arguments["title"], "Test Flight");
        assert_eq!(accepted.reply["call_id"], "1");
        assert!(peer.claim_saved_program(&call, "c").is_none());
        let mut withdrawn = availability;
        withdrawn["providers"] = json!([]);
        peer.receive(&withdrawn, Some("c"), never);
        call["call_id"] = json!("2");
        assert!(peer.claim_saved_program(&call, "c").is_none());
    }

    #[test]
    fn shortcuts_require_the_feature_and_cannot_replay_a_claim() {
        for shortcuts in [false, true] {
            let mut features = vec![FEATURE, SAVED_PROGRAMS];
            if shortcuts {
                features.push(SAVED_SHORTCUTS);
            }
            let hello = json!({ "optional_features": features });
            let mut peer = DeviceCapabilities::default();
            peer.negotiate(true, &hello);
            peer.negotiate_saved_commands(true, &hello);
            assert_eq!(peer.saved_shortcuts(), shortcuts);
            peer.expect_publication(3);
            let never = || panic!("shortcut invoked the clock");
            peer.receive(
                &json!({
                    "type": "capability_publish_reply", "request_id": 3, "result": "ok",
                    "provider_id": "a", "publication_id": "p"
                }),
                Some("c"),
                never,
            );
            peer.receive(&json!({
                "type": "capability_availability", "conversation_id": "c",
                "providers": [{"provider_id": "a", "capabilities": [
                    {"id": "cue", "readOnly": false, "saved_program": {"success": "dispatched"}},
                    {"id": "log", "readOnly": false, "saved_program": {"success": "completed"}}
                ]}]
            }), Some("c"), never);
            let mut invoke = json!({
                "type": "capability_invoke", "conversation_id": "c", "provider_id": "a",
                "publication_id": "p", "call_id": "1", "capability_id": "cue",
                "arguments": {}, "read_only": false
            });
            let claimed = peer.claim_saved_program(&invoke, "c");
            assert_eq!(claimed.is_some(), shortcuts);
            if let Some(claimed) = claimed {
                assert!(peer.shortcut_call_current(&claimed, "c"));
                assert!(!peer.shortcut_call_current(&claimed, "other"));
                assert!(!DeviceCapabilities::default().shortcut_call_current(&claimed, "c"));
            }
            assert!(peer.claim_saved_program(&invoke, "c").is_none());
            invoke["call_id"] = json!("2");
            invoke["capability_id"] = json!("log");
            assert!(peer.claim_saved_program(&invoke, "c").is_some());
        }
    }

    #[test]
    fn rejected_replacement_preserves_current_clock_and_program_authority() {
        let hello = json!({"optional_features": [FEATURE, SAVED_PROGRAMS, SAVED_SHORTCUTS]});
        let mut peer = DeviceCapabilities::default();
        peer.negotiate(true, &hello);
        peer.negotiate_saved_commands(true, &hello);
        peer.expect_publication(3);
        let clock = || Some("2026-12-03T10:00:00+09:00".to_owned());
        peer.receive(
            &json!({
                "type": "capability_publish_reply", "request_id": 3, "result": "ok",
                "provider_id": "a", "publication_id": "p"
            }),
            Some("c"),
            clock,
        );
        peer.receive(
            &json!({
                "type": "capability_availability", "conversation_id": "c",
                "providers": [{"provider_id": "a", "capabilities": [
                    {"id": CLOCK, "readOnly": true},
                    {"id": "log", "readOnly": false, "saved_program": {"success": "completed"}}
                ]}]
            }),
            Some("c"),
            clock,
        );
        peer.expect_publication(4);
        peer.receive(
            &json!({
                "type": "capability_publish_reply", "request_id": 4, "result": "invalid",
            }),
            Some("c"),
            clock,
        );
        let mut invoke = json!({
            "type": "capability_invoke", "conversation_id": "c", "provider_id": "a",
            "publication_id": "p", "call_id": "1", "capability_id": CLOCK,
            "arguments": {}, "read_only": true
        });
        assert_eq!(
            peer.receive(&invoke, Some("c"), clock).unwrap()["result"],
            "executed"
        );
        invoke["call_id"] = json!("2");
        invoke["capability_id"] = json!("log");
        invoke["read_only"] = json!(false);
        assert!(peer.claim_saved_program(&invoke, "c").is_some());
    }

    #[test]
    fn clock_requires_current_attachment_publication_and_consumes_each_call_once() {
        let hello = json!({"optional_features": [FEATURE]});
        let mut peer = DeviceCapabilities::default();
        peer.negotiate(false, &hello);
        assert!(!peer.negotiated());
        peer.negotiate(true, &hello);
        peer.expect_publication(3);
        let mut reply = json!({
            "type": "capability_publish_reply", "request_id": 2, "result": "ok",
            "provider_id": "a", "publication_id": "p"
        });
        let never = || panic!("invalid call sampled the clock");
        peer.receive(&reply, Some("c"), never);
        assert!(!peer.expects_publication_reply(&reply));
        reply["request_id"] = json!(3);
        peer.receive(&reply, Some("c"), never);
        let mut call = json!({
            "type": "capability_invoke", "conversation_id": "c", "provider_id": "a",
            "publication_id": "p", "call_id": "1", "capability_id": CLOCK,
            "arguments": {}, "read_only": true
        });
        assert!(peer.receive(&call, Some("c"), never).is_none());
        let availability = json!({
            "type": "capability_availability", "conversation_id": "c",
            "providers": [{"provider_id": "a", "capabilities": [{"id": CLOCK, "readOnly": true}]}]
        });
        peer.receive(&availability, None, never);
        assert!(peer.receive(&call, Some("c"), never).is_none());
        peer.receive(&availability, Some("c"), never);
        call["publication_id"] = json!("old");
        assert!(peer.receive(&call, Some("c"), never).is_none());
        call["publication_id"] = json!("p");
        assert!(peer.receive(&call, Some("other"), never).is_none());
        let result = peer
            .receive(&call, Some("c"), || {
                Some("2026-12-02T14:12:08+09:00".into())
            })
            .unwrap();
        assert_eq!(result["call_id"], "1");
        assert_eq!(result["publication_id"], "p");
        assert_eq!(result["output"]["local_time"], "2026-12-02T14:12:08+09:00");
        assert!(peer.receive(&call, Some("c"), never).is_none());
        call["call_id"] = json!("2");
        call["read_only"] = json!(false);
        assert_eq!(
            peer.receive(&call, Some("c"), never).unwrap()["result"],
            "rejected"
        );
        call["call_id"] = json!("3");
        call["conversation_id"] = json!("new");
        assert!(peer.receive(&call, Some("new"), never).is_none());
        let mut empty = availability;
        empty["providers"] = json!([]);
        peer.receive(&empty, Some("c"), never);
        call["conversation_id"] = json!("c");
        assert!(peer.receive(&call, Some("c"), never).is_none());
        let mut successor = DeviceCapabilities::default();
        successor.negotiate(true, &hello);
        assert!(successor.receive(&call, Some("c"), never).is_none());
    }
}
