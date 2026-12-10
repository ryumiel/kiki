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
        let policy = CORE_INTERACTION.trim_end().replace("\r\n", "\n");
        let instructions = format!(
            "{policy}\nUse an offered simulator clock for mission or unspecified time and ownship state for flight or unspecified status. For unspecified requests without a mission source, use device time or app status if offered. Report unavailable sources."
        );
        publication["activity_definition"] = json!({
            "activity_id": "dcs",
            "definition_revision": "00000000000000000000000000000002",
            "instructions": instructions
        });
    }
    publication
}
