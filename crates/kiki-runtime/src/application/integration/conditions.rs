//! Observation-driven condition policy owned by the Integration activity.
use std::collections::BTreeMap;

use kiki_core::mission_context::PilotAlertObservation;
use serde::Deserialize;
use serde_json::{json, Value};

pub(super) const SET: &str = "set_condition_alert";
pub(super) const CANCEL: &str = "cancel_condition_alert";
const MAX_ACTIVE_ALERTS: usize = 64;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Effect {
    Announce { alert_id: String, text: String },
    Discard { alert_id: String },
}

#[derive(Default)]
pub(super) struct Conditions {
    observation: Option<PilotAlertObservation>,
    alerts: BTreeMap<String, Condition>,
}

enum Condition {
    Eta { destination: String, seconds: f64 },
    Fuel { pounds: f64 },
    Warning { known: BTreeMap<String, bool> },
    Latched { text: String },
    Completed,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetArguments {
    kind: String,
    #[serde(default, deserialize_with = "present")]
    destination_id: Option<String>,
    #[serde(default, deserialize_with = "present")]
    threshold: Option<f64>,
    #[serde(default, deserialize_with = "present")]
    alert_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CancelArguments {
    alert_id: String,
}

fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

impl Conditions {
    pub(super) fn observe(&mut self, observation: Option<PilotAlertObservation>) -> Vec<Effect> {
        let mut effects = Vec::new();
        if let Some(sample) = &observation {
            for (id, condition) in &mut self.alerts {
                if let Some(effect) = condition.evaluate(id, sample) {
                    effects.push(effect);
                }
            }
        }
        self.observation = observation;
        effects
    }

    pub(super) fn invoke(&mut self, capability: &str, arguments: &Value) -> (Value, Vec<Effect>) {
        let mut effects = Vec::new();
        let result = match capability {
            SET => self.set(arguments, &mut effects),
            CANCEL => self.cancel(arguments, &mut effects),
            _ => json!({"result":"invalid"}),
        };
        (result, effects)
    }

    pub(super) fn notice_queued(&mut self, alert_id: &str) {
        if let Some(condition @ Condition::Latched { .. }) = self.alerts.get_mut(alert_id) {
            *condition = Condition::Completed;
        }
    }

    pub(super) fn selected_for_output(&mut self, alert_id: &str) {
        if matches!(self.alerts.get(alert_id), Some(Condition::Completed)) {
            self.alerts.remove(alert_id);
        }
    }

    fn set(&mut self, arguments: &Value, effects: &mut Vec<Effect>) -> Value {
        let Ok(args) = serde_json::from_value::<SetArguments>(arguments.clone()) else {
            return json!({"result":"invalid"});
        };
        if args.alert_id.as_ref().is_some_and(|id| !identifier(id)) {
            return json!({"result":"invalid"});
        }
        let Some(sample) = &self.observation else {
            return json!({"result":"unavailable"});
        };
        let mut condition = match Condition::from_arguments(&args, sample) {
            Ok(condition) => condition,
            Err(result) => return result,
        };
        let id = match args.alert_id {
            Some(id) if self.alerts.contains_key(&id) => {
                effects.push(Effect::Discard {
                    alert_id: id.clone(),
                });
                id
            }
            Some(_) => return json!({"result":"not_found"}),
            None if self.alerts.len() >= MAX_ACTIVE_ALERTS => return json!({"result":"capacity"}),
            None => uuid::Uuid::new_v4().simple().to_string(),
        };
        if let Some(effect) = condition.evaluate(&id, sample) {
            effects.push(effect);
        }
        self.alerts.insert(id.clone(), condition);
        json!({"result":"ok","alert_id":id})
    }

    fn cancel(&mut self, arguments: &Value, effects: &mut Vec<Effect>) -> Value {
        let Ok(args) = serde_json::from_value::<CancelArguments>(arguments.clone()) else {
            return json!({"result":"invalid"});
        };
        if args.alert_id.is_empty() {
            return json!({"result":"invalid"});
        }
        if self.alerts.remove(&args.alert_id).is_none() {
            return json!({"result":"not_found"});
        }
        effects.push(Effect::Discard {
            alert_id: args.alert_id.clone(),
        });
        json!({"result":"ok","alert_id":args.alert_id})
    }
}

fn identifier(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128
}

impl Condition {
    fn from_arguments(args: &SetArguments, sample: &PilotAlertObservation) -> Result<Self, Value> {
        let threshold = args
            .threshold
            .filter(|value| value.is_finite() && *value >= 0.0);
        match (
            args.kind.as_str(),
            args.destination_id.as_deref(),
            threshold,
        ) {
            ("eta", requested, Some(seconds)) => {
                let destination = requested
                    .or(sample.current_destination_id.as_deref())
                    .filter(|id| identifier(id))
                    .ok_or_else(|| json!({"result":"invalid"}))?;
                Ok(Self::Eta {
                    destination: resolve_destination(sample, destination)?,
                    seconds,
                })
            }
            ("fuel", None, Some(pounds)) => Ok(Self::Fuel { pounds }),
            ("warning", None, None) if args.threshold.is_none() => Ok(Self::Warning {
                known: BTreeMap::new(),
            }),
            _ => Err(json!({"result":"invalid"})),
        }
    }

    fn evaluate(&mut self, alert_id: &str, sample: &PilotAlertObservation) -> Option<Effect> {
        let text = match self {
            Self::Eta {
                destination,
                seconds,
            } => {
                let target = sample
                    .destinations
                    .iter()
                    .find(|item| item.id == *destination)?;
                let minutes = target
                    .eta_minutes
                    .filter(|value| *value >= 0.0 && *value * 60.0 <= *seconds)?;
                let label = if target.label.is_empty() {
                    &target.id
                } else {
                    &target.label
                };
                format!("Estimated time to {label} is about {minutes:.1} minutes.")
            }
            Self::Fuel { pounds } => {
                let fuel = sample
                    .fuel_lb
                    .filter(|value| *value >= 0.0 && *value <= *pounds)?;
                format!("Fuel is {fuel:.0} pounds, at or below your requested threshold.")
            }
            Self::Warning { known } => {
                let mut activated = Vec::new();
                for (name, active) in sample.warning_states.as_ref()? {
                    if known.insert(name.clone(), *active) == Some(false) && *active {
                        activated.push(name.as_str());
                    }
                }
                if activated.is_empty() {
                    return None;
                }
                format!("New warning: {}.", activated.join(", "))
            }
            Self::Latched { text } => text.clone(),
            Self::Completed => return None,
        };
        if matches!(self, Self::Eta { .. } | Self::Fuel { .. }) {
            *self = Self::Latched { text: text.clone() };
        }
        Some(Effect::Announce {
            alert_id: alert_id.to_owned(),
            text,
        })
    }
}

fn resolve_destination(sample: &PilotAlertObservation, destination: &str) -> Result<String, Value> {
    if let Some(exact) = sample
        .destinations
        .iter()
        .find(|item| item.id == destination)
    {
        return Ok(exact.id.clone());
    }
    // Match the compatibility path's Unicode simple case folding.
    let pattern = format!(r"\A{}\z", regex::escape(destination.trim()));
    let label = regex::RegexBuilder::new(&pattern)
        .case_insensitive(true)
        .build()
        .map_err(|_| json!({"result":"invalid"}))?;
    let matches: Vec<_> = sample
        .destinations
        .iter()
        .filter(|item| {
            !item.id.is_empty() && !item.label.is_empty() && label.is_match(item.label.trim())
        })
        .collect();
    match matches.as_slice() {
        [item] => Ok(item.id.clone()),
        [] => Err(json!({"result":"unknown_destination","omitted_count":sample.omitted_count})),
        _ => {
            let alternatives: Vec<_> = matches
                .iter()
                .map(|item| json!({"id":item.id,"label":item.label}))
                .collect();
            Err(json!({"result":"ambiguous_destination","alternatives":alternatives}))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destination_labels_use_unicode_simple_case_folding() {
        use kiki_core::mission_context::PilotAlertDestination;
        let sample = PilotAlertObservation {
            destinations: [("marker-a", "Straße"), ("marker-b", "Strasse")]
                .into_iter()
                .map(|(id, label)| PilotAlertDestination {
                    id: id.to_owned(),
                    label: label.to_owned(),
                    eta_minutes: None,
                })
                .collect(),
            ..Default::default()
        };
        assert_eq!(
            resolve_destination(&sample, " STRASSE ").unwrap(),
            "marker-b"
        );
        assert_eq!(resolve_destination(&sample, "STRAẞE").unwrap(), "marker-a");
    }

    #[test]
    fn warning_observations_preserve_partial_baselines_and_recurrence() {
        let mut policy = Conditions::default();
        let sample = |states| PilotAlertObservation {
            warning_states: states,
            ..Default::default()
        };
        let inactive = BTreeMap::from([("Fixture buzzer".into(), false)]);
        let active = BTreeMap::from([("Fixture buzzer".into(), true)]);
        assert!(policy
            .observe(Some(sample(Some(inactive.clone()))))
            .is_empty());
        let (registration, notices) = policy.invoke(SET, &json!({"kind":"warning"}));
        let id = registration["alert_id"].as_str().unwrap();
        assert!(notices.is_empty());
        assert!(policy.observe(None).is_empty());
        assert!(policy.observe(Some(sample(None))).is_empty());
        assert_eq!(
            policy.observe(Some(sample(Some(active.clone())))),
            [Effect::Announce {
                alert_id: id.to_owned(),
                text: "New warning: Fixture buzzer.".into()
            }]
        );
        assert!(policy
            .observe(Some(sample(Some(active.clone()))))
            .is_empty());
        assert!(policy.observe(Some(sample(Some(inactive)))).is_empty());
        assert_eq!(policy.observe(Some(sample(Some(active)))).len(), 1);
        let (result, effects) = policy.invoke(CANCEL, &json!({"alert_id":id}));
        assert_eq!(result["result"], "ok");
        assert_eq!(
            effects,
            [Effect::Discard {
                alert_id: id.to_owned()
            }]
        );
    }
}
