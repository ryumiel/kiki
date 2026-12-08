//! Core-issued observed mission identity and the short final-dispatch fence.
//!
//! Wire shapes conform to `contracts/context.schema.json`. Producer admission is
//! deliberately outside this module: only challenged owner observations may call
//! the reducer. Titles, packet arrival and cockpit settings never mint identity.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub core_instance_id: String,
    pub generation: u64,
    pub mission_id: Option<String>,
    pub player_revision: u64,
}

impl Binding {
    pub fn mission_matches(&self, other: &Self) -> bool {
        self.mission_id.is_some()
            && self.core_instance_id == other.core_instance_id
            && self.generation == other.generation
            && self.mission_id == other.mission_id
    }

    pub fn player_matches(&self, other: &Self) -> bool {
        self.mission_matches(other) && self.player_revision == other.player_revision
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleStatus {
    Unknown,
    Active,
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleReason {
    Startup,
    Confirmed,
    Ended,
    SourceLost,
    SourceReplaced,
    PlayerChanged,
    ProtocolConflict,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lifecycle {
    pub core_instance_id: String,
    pub generation: u64,
    pub status: LifecycleStatus,
    pub mission_id: Option<String>,
    pub producer_epoch: Option<String>,
    pub reason: LifecycleReason,
    pub player_revision: u64,
    pub reference_revision: u64,
}

impl Lifecycle {
    pub fn binding(&self) -> Binding {
        Binding {
            core_instance_id: self.core_instance_id.clone(),
            generation: self.generation,
            mission_id: self.mission_id.clone(),
            player_revision: self.player_revision,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextSource {
    pub source_id: String,
    pub connected: bool,
    pub stale: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextAircraft {
    pub id: String,
    pub profile_revision: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PilotAlertObservation {
    pub current_destination_id: Option<String>,
    pub destinations: Vec<PilotAlertDestination>,
    pub omitted_count: u64,
    pub fuel_lb: Option<f64>,
    pub warning_states: Option<std::collections::BTreeMap<String, bool>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_observation: Option<NoteObservation>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LandingObservation {
    pub event_id: String,
    pub elapsed_seconds: Option<f64>,
    pub time_basis: String,
    pub fuel_lb: Option<f64>,
    pub fuel_sample_elapsed_seconds: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoteObservation {
    pub sortie_id: String,
    pub elapsed_seconds: Option<f64>,
    pub altitude_ft: Option<f64>,
    pub fuel_lb: Option<f64>,
    pub airborne: Option<bool>,
    pub landing: Option<LandingObservation>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PilotAlertDestination {
    pub id: String,
    pub label: String,
    pub eta_minutes: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextSnapshot {
    pub version: u8,
    pub context_protocol: u8,
    pub lifecycle: Lifecycle,
    pub binding: Binding,
    pub observation_id: String,
    #[serde(default)]
    pub observation_validity: std::collections::BTreeMap<String, String>,
    pub aircraft: Option<ContextAircraft>,
    pub sources: Vec<ContextSource>,
    pub reference_revision: u64,
    #[serde(default)]
    pub mission_timer_completions: Vec<String>,
    #[serde(default)]
    pub pilot_alert_observation: PilotAlertObservation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueryRequest {
    pub version: u8,
    pub call_id: String,
    pub binding: Binding,
    pub query: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueryResult {
    pub version: u8,
    pub call_id: String,
    pub binding: Binding,
    pub observation_id: String,
    pub status: String,
    pub error: Option<String>,
    pub data: Option<serde_json::Value>,
    pub limitations: Vec<String>,
    pub omitted_count: u64,
    pub next_cursor: Option<String>,
}

pub fn validate_query_request(value: &serde_json::Value) -> bool {
    static VALIDATOR: std::sync::LazyLock<jsonschema::JSONSchema> = std::sync::LazyLock::new(
        || {
            let owner: serde_json::Value =
                serde_json::from_str(include_str!("../../../contracts/context.schema.json"))
                    .expect("context schema");
            let schema = serde_json::json!({ "$schema": owner["$schema"], "$defs": owner["$defs"], "$ref": "#/$defs/queryRequest" });
            jsonschema::JSONSchema::options()
                .with_document(
                    "urn:kiki:cockpit-catalog:v1".into(),
                    serde_json::from_str(include_str!(
                        "../../../contracts/cockpit-catalog.schema.json"
                    ))
                    .expect("cockpit catalog schema"),
                )
                .should_validate_formats(true)
                .with_format("kiki-context-identifier", |text| {
                    !text.is_empty() && text.len() <= 128
                })
                .compile(&schema)
                .expect("context query schema")
        },
    );
    VALIDATOR.is_valid(value)
}

/// Hold only around a nonblocking first transport write. Never await while held.
/// A successful first write makes the action already-sent; it cannot be replayed
/// or retracted by a later observed simulator transition.
#[derive(Debug, Clone)]
pub struct DispatchContext {
    pub binding: Binding,
    pub player_available: bool,
    /// Advances when the runtime changes the checklist session, status or current step.
    pub checklist_revision: Arc<std::sync::atomic::AtomicU64>,
    /// Core-local adapter barrier, never a producer registration or wire ID.
    pub observation_revision: u64,
}

impl DispatchContext {
    pub fn withdraw_for_observation(&mut self) -> u64 {
        self.player_available = false;
        self.observation_revision = self
            .observation_revision
            .checked_add(1)
            .filter(|revision| *revision <= 9_007_199_254_740_991)
            .expect("Core context observation sequence exhausted; restart Core");
        self.observation_revision
    }
    pub fn permits(&self, expected: &Binding) -> bool {
        self.player_available && self.binding.player_matches(expected)
    }
}

pub type DispatchFence = Arc<Mutex<DispatchContext>>;

#[derive(Debug, Clone)]
pub struct MissionContextReducer {
    pub lifecycle: Lifecycle,
    player_epoch: Option<String>,
    missions: HashMap<String, String>,
    ended: HashSet<String>,
    pub dispatch_fence: DispatchFence,
    pub checklist_revision: Arc<std::sync::atomic::AtomicU64>,
    pub observation_revision: u64,
}

impl Default for MissionContextReducer {
    fn default() -> Self {
        let lifecycle = Lifecycle {
            core_instance_id: uuid::Uuid::new_v4().to_string(),
            generation: 0,
            status: LifecycleStatus::Unknown,
            mission_id: None,
            producer_epoch: None,
            reason: LifecycleReason::Startup,
            player_revision: 0,
            reference_revision: 0,
        };
        let checklist_revision = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let dispatch_fence = Arc::new(Mutex::new(DispatchContext {
            binding: lifecycle.binding(),
            player_available: false,
            checklist_revision: checklist_revision.clone(),
            observation_revision: 0,
        }));
        Self {
            lifecycle,
            player_epoch: None,
            missions: HashMap::new(),
            ended: HashSet::new(),
            dispatch_fence,
            checklist_revision,
            observation_revision: 0,
        }
    }
}

impl MissionContextReducer {
    pub fn player_available(&self) -> bool {
        self.has_player() && self.observation_is_current()
    }

    fn has_player(&self) -> bool {
        self.lifecycle.status == LifecycleStatus::Active && self.player_epoch.is_some()
    }

    pub fn observation_is_current(&self) -> bool {
        self.dispatch_fence
            .lock()
            .expect("context dispatch fence")
            .observation_revision
            == self.observation_revision
    }

    pub fn player_epoch(&self) -> Option<&str> {
        self.player_epoch.as_deref()
    }

    pub fn accepts_capture(&self, epoch: Option<&str>, player: Option<&str>) -> bool {
        self.player_available()
            && epoch.is_some()
            && epoch == self.lifecycle.producer_epoch.as_deref()
            && player.is_some()
            && player == self.player_epoch()
    }

    /// Called only with the current challenged owner's active association.
    /// Returns whether current projections must be withdrawn before publication.
    pub fn active(&mut self, epoch: &str, player_epoch: Option<&str>) -> bool {
        if self.ended.contains(epoch) {
            return self.unknown(LifecycleReason::ProtocolConflict);
        }
        if self.lifecycle.status == LifecycleStatus::Active
            && self.lifecycle.producer_epoch.as_deref() == Some(epoch)
        {
            return self.player_changed(player_epoch);
        }
        let replaced = self.lifecycle.status == LifecycleStatus::Active;
        if replaced {
            if let Some(previous) = &self.lifecycle.producer_epoch {
                self.ended.insert(previous.clone());
            }
        }
        let mission = self
            .missions
            .entry(epoch.to_string())
            .or_insert_with(|| uuid::Uuid::new_v4().to_string())
            .clone();
        self.lifecycle.generation += 1;
        self.lifecycle.player_revision += 1;
        self.lifecycle.reference_revision += 1;
        self.lifecycle.status = LifecycleStatus::Active;
        self.lifecycle.mission_id = Some(mission);
        self.lifecycle.producer_epoch = Some(epoch.to_string());
        self.lifecycle.reason = if replaced {
            LifecycleReason::SourceReplaced
        } else {
            LifecycleReason::Confirmed
        };
        self.player_epoch = player_epoch.map(str::to_string);
        self.refresh_dispatch();
        true
    }

    pub fn player_changed(&mut self, player_epoch: Option<&str>) -> bool {
        if self.lifecycle.status != LifecycleStatus::Active
            || self.player_epoch.as_deref() == player_epoch
        {
            return false;
        }
        self.player_epoch = player_epoch.map(str::to_string);
        self.lifecycle.player_revision += 1;
        // A player token alone cannot distinguish a seat move from a slot move.
        // Withdraw the public projection now; the next associated reference
        // collection decides whether its authorization/content revision changed.
        self.lifecycle.reason = LifecycleReason::PlayerChanged;
        self.refresh_dispatch();
        true
    }

    pub fn end(&mut self, epoch: &str) -> bool {
        self.ended.insert(epoch.to_string());
        if self.lifecycle.status != LifecycleStatus::Active
            || self.lifecycle.producer_epoch.as_deref() != Some(epoch)
        {
            return false;
        }
        self.lifecycle.status = LifecycleStatus::Ended;
        self.lifecycle.reason = LifecycleReason::Ended;
        self.lifecycle.generation += 1;
        self.lifecycle.player_revision += 1;
        self.lifecycle.reference_revision += 1;
        self.player_epoch = None;
        self.refresh_dispatch();
        true
    }

    pub fn unknown(&mut self, reason: LifecycleReason) -> bool {
        if self.lifecycle.status == LifecycleStatus::Unknown && self.lifecycle.mission_id.is_none()
        {
            return false;
        }
        self.lifecycle.status = LifecycleStatus::Unknown;
        self.lifecycle.reason = reason;
        self.lifecycle.mission_id = None;
        self.lifecycle.producer_epoch = None;
        self.lifecycle.generation += 1;
        self.lifecycle.player_revision += 1;
        self.lifecycle.reference_revision += 1;
        self.player_epoch = None;
        self.refresh_dispatch();
        true
    }

    pub fn refresh_dispatch(&self) {
        // No model lock is acquired by transport code; this short mutex orders
        // invalidation against first-byte sends without a cross-lock cycle.
        let mut current = self.dispatch_fence.lock().expect("context dispatch fence");
        current.binding = self.lifecycle.binding();
        current.player_available =
            self.has_player() && current.observation_revision == self.observation_revision;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ownship_query_rejects_conflicting_reference_ids() {
        let reducer = MissionContextReducer::default();
        let mut request = serde_json::json!({"version":1,"call_id":"ownship",
            "binding":reducer.lifecycle.binding(),"query":{"kind":"navigation",
            "select":"ownship","reference_ids":["route:1"]}});
        assert!(!validate_query_request(&request));
        request["query"]["reference_ids"] = serde_json::json!([]);
        assert!(validate_query_request(&request));
        request["query"]["select"] = "references".into();
        assert!(validate_query_request(&request));
    }

    #[test]
    fn shared_query_schema_rejects_mixed_selectors_unknown_fields_and_utf8_overflow() {
        let reducer = MissionContextReducer::default();
        let mut request = serde_json::json!({"version":1,"call_id":"query","binding":reducer.lifecycle.binding(),
            "query":{"kind":"cockpit","aircraft_id":"F-14B","profile_revision":"profile","select":{"systems":["electrical"]}}});
        assert!(validate_query_request(&request));
        request["query"]["select"]["search"] = serde_json::json!("fuel");
        assert!(!validate_query_request(&request));
        request["query"]["select"]
            .as_object_mut()
            .unwrap()
            .remove("search");
        request["call_id"] = serde_json::json!("é".repeat(65));
        assert!(!validate_query_request(&request));
        request["call_id"] = serde_json::json!("query");
        request["binding"]["generation"] = serde_json::json!(9_007_199_254_740_992_u64);
        assert!(!validate_query_request(&request));
    }

    #[test]
    fn observed_occurrences_reconnect_and_player_fences() {
        let mut reducer = MissionContextReducer::default();
        let startup = reducer.lifecycle.binding();
        assert!(!startup.mission_matches(&startup));
        assert!(reducer.active("E1", Some("pilot")));
        let first = reducer.lifecycle.binding();
        assert!(!reducer.active("E1", Some("pilot")));
        assert!(reducer.player_changed(Some("rio")));
        let seat = reducer.lifecycle.binding();
        assert!(first.mission_matches(&seat));
        assert!(!first.player_matches(&seat));
        assert!(!reducer.dispatch_fence.lock().unwrap().permits(&first));
        assert!(reducer.unknown(LifecycleReason::SourceLost));
        assert!(!reducer.unknown(LifecycleReason::SourceLost));
        assert!(reducer.active("E1", Some("rio")));
        assert_eq!(first.mission_id, reducer.lifecycle.mission_id);
        assert!(!first.mission_matches(&reducer.lifecycle.binding()));
        assert!(reducer.end("E1"));
        assert!(!reducer.end("E1"));
        assert!(reducer.active("E1", Some("pilot")));
        assert_eq!(reducer.lifecycle.status, LifecycleStatus::Unknown);
        assert!(reducer.active("E2", Some("pilot")));
        assert_ne!(first.mission_id, reducer.lifecycle.mission_id);
        let mut restarted = MissionContextReducer::default();
        restarted.active("E2", Some("pilot"));
        assert_ne!(
            restarted.lifecycle.core_instance_id,
            reducer.lifecycle.core_instance_id
        );
        assert_ne!(restarted.lifecycle.mission_id, reducer.lifecycle.mission_id);
    }
}
