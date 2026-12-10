//! Integration's activity definition and projection of the verified Core snapshot.
use serde_json::{json, Value};

use super::core_relay_write::MissionRef;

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

pub(crate) fn publication(
    instance: &str,
    observation: &MissionObservation,
    catalog: &Value,
    registered: bool,
) -> Value {
    let (state, context, capabilities) = match observation {
        MissionObservation::Unavailable => (json!({"status":"unavailable"}), json!({}), json!([])),
        MissionObservation::NoMission => (json!({"status":"no_mission"}), json!({}), json!([])),
        MissionObservation::Current(mission) => (
            json!({"status":"current", "binding":{
                "core_instance_id":instance,"mission_id":mission.mission,
                "generation":mission.generation,"player_revision":mission.player_revision
            }}),
            mission
                .aircraft
                .as_ref()
                .map_or_else(|| json!({}), |aircraft| json!({"aircraft":aircraft})),
            catalog.clone(),
        ),
    };
    let mut publication = json!({
        "core_instance_id": instance,
        "mission_state": state,
        "context": context,
        "capabilities": capabilities
    });
    if registered {
        publication["activity_definition"] = json!({
            "activity_id": "dcs",
            "definition_revision": "00000000000000000000000000000001",
            "instructions": "Use the simulator clock for mission time and for time without a qualifier. Use qualified ownship state for flight status and for status without a qualifier when the source is offered. If the source is unavailable, report that the readings are unavailable."
        });
    }
    publication
}
