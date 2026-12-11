use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::{
    conditions::{Conditions, Effect, CANCEL, SET},
    MissionRef, PublicationRef,
};

#[derive(Default)]
pub(super) struct ConditionDelivery {
    policy: Conditions,
    scope: Option<Scope>,
    binding: Option<(String, String, String, MissionRef)>,
    sequence: u64,
    pending: VecDeque<Effect>,
    in_flight: BTreeMap<u64, (String, String)>,
    retry_after: Option<Instant>,
}

struct Scope {
    publication: PublicationRef,
    id: String,
}

impl ConditionDelivery {
    pub(super) fn scope(
        &mut self,
        conversation: &str,
        publication: &PublicationRef,
        instance: &str,
        mission: Option<&MissionRef>,
        message: &Value,
    ) {
        if message["conversation_id"] != conversation {
            return;
        }
        if let Some(scope) = &self.scope {
            if message["retired_scope_id"] == scope.id
                && message["provider_id"] == scope.publication.provider
                && message["publication_id"] == scope.publication.publication
            {
                self.scope = None;
                self.policy.observe(None);
                // On same-binding recovery, reoffer unselected notices with the
                // replacement scope. New operation or mission drops them below.
                for (_, (alert_id, text)) in std::mem::take(&mut self.in_flight).into_iter().rev() {
                    self.pending.push_front(Effect::Announce { alert_id, text });
                }
                self.retry_after = None;
                return;
            }
        }
        let (Some(id), Some(operation), Some(activity), Some(mission)) = (
            message["scope_id"].as_str(),
            message["operation_id"].as_str(),
            message["activity_revision"].as_str(),
            mission,
        ) else {
            return;
        };
        if message["provider_id"] != publication.provider
            || message["publication_id"] != publication.publication
        {
            return;
        }
        let same_binding = self.binding.as_ref().is_some_and(
            |(old_op, old_activity, old_instance, old_mission)| {
                old_op == operation
                    && old_activity == activity
                    && old_instance == instance
                    && old_mission.mission == mission.mission
                    && old_mission.generation == mission.generation
                    && old_mission.player_revision == mission.player_revision
            },
        );
        if !same_binding {
            self.policy = Conditions::default();
            self.pending.clear();
            self.in_flight.clear();
        }
        self.binding = Some((
            operation.to_owned(),
            activity.to_owned(),
            instance.to_owned(),
            mission.clone(),
        ));
        self.scope = Some(Scope {
            publication: publication.clone(),
            id: id.to_owned(),
        });
        self.sequence = 0;
    }

    pub(super) fn allows(&self, publication: &PublicationRef, message: &Value) -> bool {
        self.scope.as_ref().is_some_and(|scope| {
            &scope.publication == publication
                && message["scope_id"] == scope.id
                && message["read_only"] == false
                && matches!(message["capability_id"].as_str(), Some(SET | CANCEL))
        })
    }

    pub(super) fn observe(&mut self, publication: &PublicationRef, sample: &Value) {
        if self
            .scope
            .as_ref()
            .is_some_and(|scope| &scope.publication == publication)
        {
            let effects = self
                .policy
                .observe(serde_json::from_value(sample.clone()).ok());
            self.apply(effects);
        }
    }

    pub(super) fn invoke(&mut self, message: &Value, sample: &Value) -> io::Result<Value> {
        let capability = message["capability_id"]
            .as_str()
            .ok_or(io::ErrorKind::InvalidData)?;
        let effects = self
            .policy
            .observe(serde_json::from_value(sample.clone()).ok());
        self.apply(effects);
        let (result, effects) = self.policy.invoke(capability, &message["arguments"]);
        self.apply(effects);
        Ok(result)
    }

    fn apply(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            if let Effect::Discard { alert_id } = &effect {
                self.in_flight.retain(|_, (id, _)| id != alert_id);
                self.pending.retain(|effect| {
                    !matches!(effect, Effect::Announce { alert_id: id, .. } if id == alert_id)
                });
                self.pending.push_front(effect);
            } else {
                self.pending.push_back(effect);
            }
        }
    }

    pub(super) fn next_frame(&mut self, publication: &PublicationRef) -> Option<Value> {
        let scope = self
            .scope
            .as_ref()
            .filter(|scope| &scope.publication == publication)?;
        let next = self.pending.front()?;
        if matches!(next, Effect::Announce { .. })
            && (self.in_flight.len() >= 64
                || self.retry_after.is_some_and(|at| Instant::now() < at))
        {
            return None;
        }
        self.sequence += 1;
        let mut frame = json!({
            "type":"core_relay_notice","provider_id":publication.provider,
            "publication_id":publication.publication,"scope_id":scope.id,
            "sequence":self.sequence.to_string(),
        });
        match self.pending.pop_front()? {
            Effect::Announce { alert_id, text } => {
                frame["op"] = json!("queue");
                frame["notice_id"] = json!(alert_id);
                frame["text"] = json!(text.chars().take(4096).collect::<String>());
                self.in_flight.insert(self.sequence, (alert_id, text));
            }
            Effect::Discard { alert_id } => {
                frame["op"] = json!("discard");
                frame["notice_id"] = json!(alert_id);
            }
        }
        Some(frame)
    }

    pub(super) fn status(&mut self, message: &Value) {
        if self
            .scope
            .as_ref()
            .is_none_or(|scope| message["scope_id"] != scope.id)
        {
            return;
        }
        let Some(sequence) = message["sequence"]
            .as_str()
            .and_then(|value| value.parse().ok())
        else {
            return;
        };
        if self
            .in_flight
            .get(&sequence)
            .is_none_or(|(id, _)| message["notice_id"] != *id)
        {
            return;
        }
        let Some((alert_id, text)) = self.in_flight.remove(&sequence) else {
            return;
        };
        match message["status"].as_str() {
            Some("selected") => self.policy.selected_for_output(&alert_id),
            Some("full") => {
                self.retry_after = Some(Instant::now() + Duration::from_millis(250));
                self.pending.push_back(Effect::Announce { alert_id, text });
            }
            _ => {}
        }
    }
}

pub(super) fn capabilities() -> Value {
    json!([
        {"id":SET,"readOnly":false,"tool":{"type":"function","name":SET,
            "description":"Set a condition alert. Kind is eta, fuel or warning. ETA thresholds are in seconds and fuel thresholds in pounds. An omitted ETA destination uses the current destination. Supply an alert ID to replace an existing alert.",
            "parameters":{"type":"object","properties":{"kind":{"type":"string"},"destination_id":{"type":"string"},
                "threshold":{"type":"number"},"alert_id":{"type":"string"}},
                "required":["kind"],"additionalProperties":false}}},
        {"id":CANCEL,"readOnly":false,"tool":{"type":"function","name":CANCEL,
            "description":"Cancel a condition alert by its ID.",
            "parameters":{"type":"object","properties":{"alert_id":{"type":"string"}},
                "required":["alert_id"],"additionalProperties":false}}}
    ])
}
