use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::records::{Records, CANCEL_TIMER, START_TIMER};

use super::{
    conditions::{Conditions, Effect, CANCEL, SET},
    MissionRef, PublicationRef,
};

const MAX_OUTSTANDING_NOTICES: usize = 64;

#[derive(Default)]
pub(super) struct ConditionDelivery {
    policy: Conditions,
    records: Option<Records>,
    scope: Option<Scope>,
    binding: Option<(String, String, String, MissionRef)>,
    sequence: u64,
    pending: VecDeque<(String, String)>,
    in_flight: BTreeMap<u64, (String, String)>,
    retry_after: Option<Instant>,
}

struct Scope {
    publication: PublicationRef,
    id: String,
}

impl ConditionDelivery {
    pub(super) fn enable_records(&mut self, records: Records) {
        self.records = Some(records);
    }

    pub(super) fn owns_records(&self) -> bool {
        self.records.is_some()
    }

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
            if let Some(records) = &mut self.records {
                records.reset();
            }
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

    pub(super) fn retire_scope(&mut self, conversation: &str, message: &Value) {
        if message["conversation_id"] == conversation
            && self.scope.as_ref().is_some_and(|scope| {
                message["retired_scope_id"] == scope.id
                    && message["provider_id"] == scope.publication.provider
                    && message["publication_id"] == scope.publication.publication
            })
        {
            self.scope = None;
            self.policy.observe(None);
            // Preserve unselected notices and policy if a replacement keeps the binding.
            for (_, notice) in std::mem::take(&mut self.in_flight).into_iter().rev() {
                self.pending.push_front(notice);
            }
            self.retry_after = None;
        }
    }

    pub(super) fn allows(&self, publication: &PublicationRef, message: &Value) -> bool {
        self.scope.as_ref().is_some_and(|scope| {
            &scope.publication == publication
                && message["scope_id"] == scope.id
                && message["read_only"] == false
                && message["capability_id"].as_str().is_some_and(|name| {
                    matches!(name, SET | CANCEL)
                        || self.owns_records() && Records::accepts(name)
                        || self.observes_timer(name)
                })
        })
    }

    pub(super) fn observes_timer(&self, capability: &str) -> bool {
        self.records.is_some() && matches!(capability, START_TIMER | CANCEL_TIMER)
    }

    pub(super) fn timer_result(
        &mut self,
        name: &str,
        args: &Value,
        output: &Value,
    ) -> Option<String> {
        if output["outcome"] != "executed"
            && !(name == CANCEL_TIMER && output["status"] == "not_found")
        {
            return None;
        }
        let effect = self.records.as_mut()?.timer_result(name, args, output)?;
        self.apply(vec![effect])
    }

    pub(super) fn timer_elapsed(&mut self, publication: &PublicationRef, id: &str) -> bool {
        if self
            .scope
            .as_ref()
            .is_none_or(|scope| &scope.publication != publication)
            || self.pending.len() + self.in_flight.len() >= MAX_OUTSTANDING_NOTICES
        {
            return false;
        }
        if let Some(effect) = self
            .records
            .as_mut()
            .and_then(|records| records.timer_elapsed(id))
        {
            self.apply(vec![effect]);
        }
        true
    }

    fn observe_records(&mut self, sample: &Value) {
        if let (Some((_, _, _, mission)), Some(records)) = (&self.binding, &mut self.records) {
            let room = self.pending.len() + self.in_flight.len() < MAX_OUTSTANDING_NOTICES;
            if let Some(effect) = records.observe(&mission.mission, sample, room) {
                self.apply(vec![effect]);
            }
        }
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
            let _ = self.apply(effects);
            self.observe_records(sample);
        }
    }

    pub(super) fn invoke(
        &mut self,
        message: &Value,
        sample: &Value,
    ) -> io::Result<(Value, Option<String>)> {
        let capability = message["capability_id"]
            .as_str()
            .ok_or(io::ErrorKind::InvalidData)?;
        let effects = self
            .policy
            .observe(serde_json::from_value(sample.clone()).ok());
        let _ = self.apply(effects);
        self.observe_records(sample);
        if Records::accepts(capability) {
            let Some((_, _, _, mission)) = &self.binding else {
                return Err(io::ErrorKind::InvalidData.into());
            };
            let records = self.records.as_mut().ok_or(io::ErrorKind::InvalidData)?;
            return Ok((
                records.invoke(&mission.mission, sample, capability, &message["arguments"]),
                None,
            ));
        }
        let (result, effects) = self.policy.invoke(capability, &message["arguments"]);
        let discarded = self.apply(effects);
        Ok((result, discarded))
    }

    fn apply(&mut self, effects: Vec<Effect>) -> Option<String> {
        let mut discarded = None;
        for effect in effects {
            match effect {
                Effect::Discard { alert_id } => {
                    self.in_flight.retain(|_, (id, _)| *id != alert_id);
                    self.pending.retain(|(id, _)| *id != alert_id);
                    discarded = Some(alert_id);
                }
                Effect::Announce { alert_id, text } => {
                    if self.pending.len() + self.in_flight.len() < MAX_OUTSTANDING_NOTICES {
                        self.policy.notice_queued(&alert_id);
                        self.pending.push_back((alert_id, text));
                    } else if let Some((_, existing)) = self
                        .pending
                        .iter_mut()
                        .rev()
                        .find(|(id, _)| *id == alert_id)
                    {
                        // Keep only the latest pending recurrence for this alert at capacity.
                        *existing = text;
                    }
                }
            }
        }
        discarded
    }

    pub(super) fn next_frame(&mut self, publication: &PublicationRef) -> Option<Value> {
        let scope = self
            .scope
            .as_ref()
            .filter(|scope| &scope.publication == publication)?;
        if self.retry_after.is_some_and(|at| Instant::now() < at) {
            return None;
        }
        let (alert_id, text) = self.pending.pop_front()?;
        self.sequence += 1;
        let frame = json!({
            "type":"core_relay_notice","provider_id":publication.provider,
            "publication_id":publication.publication,"scope_id":scope.id,
            "sequence":self.sequence.to_string(), "op":"queue",
            "notice_id":alert_id,"text":text.chars().take(4096).collect::<String>(),
        });
        self.in_flight.insert(self.sequence, (alert_id, text));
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
                self.pending.push_back((alert_id, text));
            }
            _ => {}
        }
    }
}

pub(super) fn capabilities() -> Value {
    json!([
        {"notice_discard_argument":"alert_id","capability":{"id":SET,"readOnly":false,"tool":{"type":"function","name":SET,
            "description":"Set a condition alert. Kind is eta, fuel or warning. ETA thresholds are in seconds and fuel thresholds in pounds. An omitted ETA destination uses the current destination. Supply an alert ID to replace an existing alert.",
            "parameters":{"type":"object","properties":{"kind":{"type":"string"},"destination_id":{"type":"string"},
                "threshold":{"type":"number"},"alert_id":{"type":"string"}},
                "required":["kind"],"additionalProperties":false}}}},
        {"notice_discard_argument":"alert_id","capability":{"id":CANCEL,"readOnly":false,"tool":{"type":"function","name":CANCEL,
            "description":"Cancel a condition alert by its ID.",
            "parameters":{"type":"object","properties":{"alert_id":{"type":"string"}},
                "required":["alert_id"],"additionalProperties":false}}}}
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_one_shot_latches_the_first_qualifying_sample_at_capacity() {
        let publication = PublicationRef {
            provider: "fixture-owner".into(),
            publication: "p1".into(),
        };
        for initial_fuel in [80, 120] {
            let mut delivery = ConditionDelivery {
                scope: Some(Scope {
                    publication: publication.clone(),
                    id: "scope-a".into(),
                }),
                ..ConditionDelivery::default()
            };
            for sample in 0..MAX_OUTSTANDING_NOTICES {
                let _ = delivery.apply(vec![Effect::Announce {
                    alert_id: "other-notice".into(),
                    text: format!("Fixture sample {sample}."),
                }]);
                assert!(delivery.next_frame(&publication).is_some());
            }
            let sample = |fuel| {
                json!({"current_destination_id":null,"omitted_count":0,
                "destinations":[],"fuel_lb":fuel,"warning_states":{},"note_observation":null})
            };
            let (result, discard) = delivery
                .invoke(
                    &json!({
                        "capability_id":SET,"arguments":{"kind":"fuel","threshold":100}
                    }),
                    &sample(initial_fuel),
                )
                .unwrap();
            assert_eq!(result["result"], "ok");
            assert!(discard.is_none());
            delivery.observe(&publication, &sample(80));
            delivery.observe(&publication, &sample(120));
            assert!(delivery.next_frame(&publication).is_none());

            delivery.status(&json!({"scope_id":"scope-a","sequence":"1",
                "notice_id":"other-notice","status":"selected"}));
            delivery.observe(&publication, &sample(120));
            let notice = delivery.next_frame(&publication).unwrap();
            assert_eq!(notice["notice_id"], result["alert_id"]);
            assert_eq!(
                notice["text"],
                "Fuel is 80 pounds, at or below your requested threshold."
            );
            delivery.observe(&publication, &sample(120));
            assert!(delivery.next_frame(&publication).is_none());
        }
    }

    #[test]
    fn recurring_notices_stay_bounded_with_no_playback_status() {
        let publication = PublicationRef {
            provider: "fixture-owner".to_owned(),
            publication: "p1".to_owned(),
        };
        let mut delivery = ConditionDelivery {
            scope: Some(Scope {
                publication: publication.clone(),
                id: "scope-a".to_owned(),
            }),
            ..ConditionDelivery::default()
        };
        let notice = |sample| Effect::Announce {
            alert_id: "fixture-alert".into(),
            text: format!("Fixture sample {sample}."),
        };
        for sample in 0..MAX_OUTSTANDING_NOTICES - 1 {
            let _ = delivery.apply(vec![notice(sample)]);
            assert!(delivery.next_frame(&publication).is_some());
        }
        for sample in 0..1000 {
            let _ = delivery.apply(vec![notice(sample)]);
        }
        assert_eq!(delivery.pending.len(), 1);
        assert_eq!(delivery.in_flight.len(), MAX_OUTSTANDING_NOTICES - 1);
        assert_eq!(delivery.pending[0].1, "Fixture sample 999.");
        let discarded = delivery.apply(vec![Effect::Discard {
            alert_id: "fixture-alert".into(),
        }]);
        assert_eq!(discarded.as_deref(), Some("fixture-alert"));
        assert!(delivery.pending.is_empty());
        assert!(delivery.in_flight.is_empty());
    }
}
