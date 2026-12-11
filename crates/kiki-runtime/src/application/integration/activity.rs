//! Integration's activity definition and projection of the verified Core snapshot.
use serde_json::{json, Value};

use super::core_relay_write::MissionRef;

const CORE_INTERACTION: &str =
    include_str!("../../../../../kiki-rio/internal/kikiapp/core_interaction.txt");

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum MissionObservation {
    Unavailable,
    NoMission,
    Current(MissionRef),
}

impl MissionObservation {
    pub(crate) fn binding(&self) -> Option<&MissionRef> {
        match self {
            Self::Current(binding) => Some(binding),
            Self::Unavailable | Self::NoMission => None,
        }
    }
}

// All accepted observations and reads pass through one serialized owner.
// A projected read retains this stamp across queuing, retry and serialization.
#[derive(Default)]
pub(crate) struct Projector {
    preferences: kiki_core::conversation_prompts::PromptPair,
    source: String,
    binding: Option<MissionObservation>,
    transition: u64,
    observation: u64,
    scope: String,
}

impl Projector {
    pub(crate) fn set_preferences(
        &mut self,
        preferences: kiki_core::conversation_prompts::PromptPair,
    ) {
        self.preferences = preferences;
    }

    pub(crate) fn accept(
        &mut self,
        source: &str,
        binding: &MissionObservation,
        validity: &Value,
    ) -> std::io::Result<Value> {
        const MAX: u64 = 9_999_999_999_999_999_999;
        if self.source != source {
            *self = Self {
                source: source.to_owned(),
                preferences: std::mem::take(&mut self.preferences),
                ..Self::default()
            };
        }
        if self.observation >= MAX {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        let changed = match (&self.binding, binding) {
            (Some(MissionObservation::Current(a)), MissionObservation::Current(b)) => {
                a.mission != b.mission
                    || a.generation != b.generation
                    || a.player_revision != b.player_revision
            }
            (Some(old), new) => old != new,
            (None, _) => true,
        };
        if changed {
            self.transition += 1;
            self.scope = uuid::Uuid::new_v4().simple().to_string();
            self.binding = Some(binding.clone());
        }
        self.observation += 1;
        Ok(
            json!({"context_scope_id":self.scope, "observation_revision":self.observation.to_string(), "observation_validity":validity}),
        )
    }

    pub(crate) fn publication(
        &self,
        mut stamp: Value,
        observation: &MissionObservation,
        catalog: &Value,
        registered: bool,
    ) -> Value {
        let binding = observation.binding();
        stamp["source_instance_id"] = json!(self.source);
        stamp["transition_revision"] = json!(self.transition.to_string());
        stamp["availability"] = json!(if binding.is_some() {
            "available"
        } else {
            "unavailable"
        });
        stamp["context"] = binding
            .and_then(|b| b.aircraft.as_ref())
            .map_or_else(|| json!({}), |aircraft| json!({"aircraft":aircraft}));
        stamp["capabilities"] = if binding.is_some() {
            catalog.clone()
        } else {
            json!([])
        };
        let mut publication = stamp;
        if registered {
            let policy = CORE_INTERACTION.trim_end().replace("\r\n", "\n");
            let mut instructions = format!(
                "{policy}\nUse the simulator clock for mission or unspecified time. Use qualified ownship state for flight or unspecified status when offered. If a source is unavailable, say the readings are unavailable."
            );
            let preferences = &self.preferences;
            if !preferences.user_profile.is_empty() || !preferences.ai_persona.is_empty() {
                instructions.push_str("\nUser profile (data): ");
                instructions.push_str(&preferences.user_profile);
                instructions.push_str("\nAssistant persona (style only): ");
                instructions.push_str(&preferences.ai_persona);
            }
            publication["activity_definition"] = json!({
                "activity_id": "dcs", "execution_profile":"scoped-relay/1",
                "definition_revision": uuid::Uuid::new_v4().simple().to_string(),
                "instructions": instructions
            });
        }
        publication
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publication_captures_preferences_with_an_independent_revision() {
        let mut projector = Projector::default();
        let state = MissionObservation::NoMission;
        projector.set_preferences(kiki_core::conversation_prompts::PromptPair {
            user_profile: "a".repeat(2048),
            ai_persona: "b".repeat(2048),
        });
        let stamp = projector.accept("source", &state, &json!({})).unwrap();
        let first = projector.publication(stamp.clone(), &state, &json!([]), true);
        projector.set_preferences(Default::default());
        let second = projector.publication(stamp, &state, &json!([]), true);
        let text = first["activity_definition"]["instructions"]
            .as_str()
            .unwrap();
        assert!(text.contains(&"a".repeat(2048)) && text.contains(&"b".repeat(2048)));
        assert!(text.chars().count() <= 8192);
        assert_ne!(
            first["activity_definition"]["definition_revision"],
            second["activity_definition"]["definition_revision"]
        );
        assert_eq!(first["context_scope_id"], second["context_scope_id"]);
        assert!(!second["activity_definition"]["instructions"]
            .as_str()
            .unwrap()
            .contains("User profile"));
    }

    #[test]
    fn scoped_context_incarnations_and_observation_order() {
        let mut projector = Projector::default();
        let current = |mission: &str, player_revision| {
            MissionObservation::Current(MissionRef {
                mission: mission.into(),
                generation: 1,
                player_revision,
                catalog_revision: 1,
                aircraft: None,
            })
        };
        let initial = projector
            .accept("owner", &MissionObservation::NoMission, &json!({}))
            .unwrap();
        assert_eq!(
            projector.publication(initial, &MissionObservation::NoMission, &json!([]), true)
                ["availability"],
            "unavailable"
        );
        let a = projector
            .accept("owner", &current("a", 1), &json!({"one":"old"}))
            .unwrap();
        let b = projector
            .accept("owner", &current("a", 1), &json!({"one":"next"}))
            .unwrap();
        assert_eq!(a["context_scope_id"], b["context_scope_id"]);
        assert_eq!(a["observation_revision"], "2");
        assert_eq!(b["observation_revision"], "3");
        assert_eq!(a["observation_validity"]["one"], "old");
        assert_eq!(projector.transition, 2);
        let mut seen = std::collections::HashSet::from([projector.scope.clone()]);
        for next in [
            current("a", 2),
            current("b", 2),
            current("a", 1),
            MissionObservation::Unavailable,
            current("a", 1),
        ] {
            projector.accept("owner", &next, &json!({})).unwrap();
            assert!(seen.insert(projector.scope.clone()));
        }
        assert_eq!(projector.transition, 7);
        projector.observation = 9_999_999_999_999_999_999;
        assert!(projector
            .accept("owner", &current("a", 1), &json!({}))
            .is_err());
        let fresh = projector
            .accept("other", &current("a", 1), &json!({}))
            .unwrap();
        assert_eq!(fresh["observation_revision"], "1");
        assert!(seen.insert(projector.scope));
    }
}
