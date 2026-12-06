//! Protected relay transport with a local runtime source supplied by Integration.

use std::{
    io,
    sync::Arc,
    time::{Duration, Instant},
};

use serde_json::{json, Value};

use crate::application::integration::core_relay_write::{
    CoreRelayWriteGate, Invocation, LocalCoreWriter, MissionRef, PublicationRef,
    VerifiedPublication, Withdrawal,
};

pub(crate) const FEATURE: &str = "dcs-core-relay/2";

type Write = dyn Fn(&str, &MissionRef, &[u8]) -> io::Result<Value> + Send + Sync;
struct PinnedWriter(Box<Write>);

impl LocalCoreWriter for PinnedWriter {
    type Output = Value;

    fn try_submit(
        &self,
        instance: &str,
        mission: &MissionRef,
        request: &[u8],
    ) -> io::Result<Value> {
        (self.0)(instance, mission, request)
    }
}

#[derive(Clone)]
struct VerifiedLocalCore {
    instance: String,
    mission: MissionObservation,
    capabilities: Value,
    writer: Arc<PinnedWriter>,
}

#[derive(Clone, PartialEq, Eq)]
enum MissionObservation {
    Unavailable,
    NoMission,
    Current(MissionRef),
}

impl MissionObservation {
    fn binding(&self) -> Option<&MissionRef> {
        match self {
            Self::Current(binding) => Some(binding),
            Self::Unavailable | Self::NoMission => None,
        }
    }
}

impl VerifiedLocalCore {
    fn same_runtime(&self, other: &Self) -> bool {
        self.instance == other.instance && Arc::ptr_eq(&self.writer, &other.writer)
    }

    fn unchanged(&self, other: &Self) -> bool {
        self.same_runtime(other)
            && self.mission == other.mission
            && self.capabilities == other.capabilities
    }
}

/// Offers Integration's local Core on a protected connection. Rio's enrollment
/// grant independently authorizes publication during feature negotiation.
pub struct VerifiedCoreRelay {
    local: Box<dyn Fn() -> Option<VerifiedLocalCore> + Send>,
    gate: CoreRelayWriteGate<PinnedWriter>,
    phase: Phase,
}

enum Phase {
    Disabled,
    Idle {
        previous: Option<PublicationRef>,
    },
    Publishing {
        request: u32,
        previous: Option<PublicationRef>,
        local: VerifiedLocalCore,
        deadline: Instant,
    },
    Active {
        reference: PublicationRef,
        local: VerifiedLocalCore,
    },
    Withdrawing {
        withdrawal: Withdrawal,
        deadline: Instant,
    },
}

impl VerifiedCoreRelay {
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn retire_local(&mut self) {
        self.local = Box::new(|| None);
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn local_retirement_complete(&self) -> bool {
        matches!(self.phase, Phase::Idle { .. } | Phase::Disabled)
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn replace_local(&mut self, mut replacement: Self) -> io::Result<()> {
        if !self.local_retirement_complete() {
            return Err(unavailable());
        }
        std::mem::swap(&mut self.local, &mut replacement.local);
        Ok(())
    }

    pub(crate) fn from_local_runtime(
        instance: String,
        world: &Arc<tokio::sync::RwLock<kiki_api::world_model::WorldModel>>,
        runtime: &Arc<tokio::sync::RwLock<crate::runtime::CoreRuntime>>,
    ) -> Self {
        let world = Arc::downgrade(world);
        let runtime = Arc::downgrade(runtime);
        let writer_world = world.clone();
        let writer_runtime = runtime.clone();
        let writer = Arc::new(PinnedWriter(Box::new(move |instance, mission, request| {
            let (Some(world), Some(runtime)) = (writer_world.upgrade(), writer_runtime.upgrade())
            else {
                return Ok(Value::Null);
            };
            let request: Value = serde_json::from_slice(request)?;
            if retryable_read(&request) {
                let (Ok(world), Ok(runtime)) = (world.try_read(), runtime.try_read()) else {
                    return Err(io::ErrorKind::WouldBlock.into());
                };
                if !owns_world(&runtime, &world)
                    || mission_ref(&world, instance).as_ref() != Some(mission)
                {
                    return Ok(Value::Null);
                }
                if request["capability_id"] == "query_mission_time" {
                    return Ok(match world.mission_clock_seconds() {
                        Ok(seconds) => {
                            json!({"status":"current","display":format!("{:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)})
                        }
                        Err(status) => json!({"status":status}),
                    });
                }
                if !world.context.player_available() {
                    return Ok(Value::Null);
                }
                return match request["capability_id"].as_str() {
                    Some("query_flight_state") => Ok(flight_status(&world)),
                    Some("query_f14_display_status") => {
                        Ok(serde_json::to_value(world.f14_display_status())?)
                    }
                    Some("list_f14_navigation_points") => {
                        Ok(serde_json::to_value(world.f14_navigation_points())?)
                    }
                    Some("query_f14_navigation_status") => Ok(world.f14_navigation_status()),
                    _ => unreachable!(),
                };
            }
            let (Ok(world), Ok(mut runtime)) = (world.try_read(), runtime.try_write()) else {
                return Ok(Value::Null);
            };
            let binding = world.context.lifecycle.binding();
            if !owns_world(&runtime, &world)
                || mission_ref(&world, instance).as_ref() != Some(mission)
            {
                return Ok(Value::Null);
            }
            let args = request["arguments"].as_object();
            if !world.context.player_available() {
                return Ok(Value::Null);
            }
            match request["capability_id"].as_str() {
                Some("execute_checklist") if request["read_only"] == false => {
                    let Some(args) = args.filter(|args| args.len() == 2) else {
                        return Ok(Value::Null);
                    };
                    let (Some(intent), Some(action @ ("start" | "advance" | "abort"))) = (
                        args.get("intent").and_then(Value::as_str),
                        args.get("action").and_then(Value::as_str),
                    ) else {
                        return Ok(Value::Null);
                    };
                    use kiki_core::contracts::{ToolRequest, CHECKLIST_INTENTS, CONTRACT_VERSION};
                    if !CHECKLIST_INTENTS.contains(&intent) {
                        return Ok(Value::Null);
                    }
                    let tool = ToolRequest {
                        version: CONTRACT_VERSION.into(),
                        intent: intent.into(),
                        context_id: "rio-context-v1".into(),
                        expected_context: Some(binding),
                        payload: Some(json!({"action": action})),
                        trace_id: None,
                        timestamp: None,
                    };
                    if crate::runtime::dcs_attachment::rejection_reason(&tool).is_some() {
                        return Ok(Value::Null);
                    }
                    let validation = world.validation_context();
                    // Keep the observed catalog pinned through the synchronous local action.
                    let response = runtime.process_tool_request(&validation, tool);
                    if response.executed {
                        Ok(serde_json::to_value(response)?)
                    } else {
                        Ok(Value::Null)
                    }
                }
                _ => Ok(Value::Null),
            }
        })));
        let last_mission = parking_lot::Mutex::new(None);
        Self {
            local: Box::new(move || {
                let (world, runtime) = (world.upgrade()?, runtime.upgrade()?);
                let mut mission = last_mission.lock();
                if let (Ok(current), Ok(runtime)) = (world.try_read(), runtime.try_read()) {
                    if !owns_world(&runtime, &current)
                        || current.context.lifecycle.core_instance_id != instance
                    {
                        *mission = None;
                        return None;
                    }
                    use kiki_core::mission_context::LifecycleStatus;
                    *mission = Some(match current.context.lifecycle.status {
                        LifecycleStatus::Ended if current.context.observation_is_current() => {
                            MissionObservation::NoMission
                        }
                        _ => mission_ref(&current, &instance)
                            .map_or(MissionObservation::Unavailable, MissionObservation::Current),
                    });
                }
                Some(VerifiedLocalCore {
                    instance: instance.clone(),
                    mission: mission.clone()?,
                    capabilities: relay_capabilities(mission.as_ref()?.binding()),
                    writer: writer.clone(),
                })
            }),
            gate: CoreRelayWriteGate::default(),
            phase: Phase::Idle { previous: None },
        }
    }

    pub(crate) fn is_server_frame(message: &Value) -> bool {
        matches!(
            message["type"].as_str(),
            Some("core_relay_publish_reply" | "core_relay_withdraw_reply" | "core_relay_invoke")
        )
    }

    pub(crate) fn refresh(
        &mut self,
        conversation: &str,
        reserve: impl FnOnce() -> Option<u32>,
    ) -> io::Result<Option<Value>> {
        self.gate.set_conversation(conversation.to_owned());
        let previous = match &self.phase {
            Phase::Disabled => return Ok(None),
            Phase::Idle { previous } => previous.clone(),
            Phase::Active { reference, local } => match (self.local)() {
                Some(current) if current.unchanged(local) => return Ok(None),
                Some(current) if current.same_runtime(local) => {
                    return self.publish(current, Some(reference.clone()), reserve)
                }
                _ => {
                    let withdrawal = Withdrawal {
                        request_id: reserve().ok_or_else(unavailable)?,
                        publication: reference.clone(),
                    };
                    if !self.gate.begin_withdrawal(withdrawal.clone()) {
                        return Err(unavailable());
                    }
                    let frame = json!({"type":"core_relay_withdraw", "request_id":withdrawal.request_id,
                        "provider_id":withdrawal.publication.provider, "publication_id":withdrawal.publication.publication});
                    self.phase = Phase::Withdrawing {
                        withdrawal,
                        deadline: deadline(),
                    };
                    return Ok(Some(frame));
                }
            },
            Phase::Publishing { deadline, .. } | Phase::Withdrawing { deadline, .. } => {
                return if Instant::now() >= *deadline {
                    Err(unavailable())
                } else {
                    Ok(None)
                };
            }
        };
        // An observation outage updates an existing publication of this runtime.
        // A new runtime waits for its first qualified observation.
        if let Some(current) =
            (self.local)().filter(|local| local.mission != MissionObservation::Unavailable)
        {
            self.publish(current, previous, reserve)
        } else {
            Ok(None)
        }
    }

    fn publish(
        &mut self,
        local: VerifiedLocalCore,
        previous: Option<PublicationRef>,
        reserve: impl FnOnce() -> Option<u32>,
    ) -> io::Result<Option<Value>> {
        let request = reserve().ok_or_else(unavailable)?;
        let state = match &local.mission {
            MissionObservation::Unavailable => json!({"status":"unavailable"}),
            MissionObservation::NoMission => json!({"status":"no_mission"}),
            MissionObservation::Current(mission) => {
                json!({"status":"current", "binding":{"core_instance_id":local.instance,"mission_id":mission.mission,
                "generation":mission.generation,"player_revision":mission.player_revision}})
            }
        };
        let capabilities = if !matches!(local.mission, MissionObservation::Current(_)) {
            json!([])
        } else {
            local.capabilities.clone()
        };
        let mut frame = json!({"type":"core_relay_publish_v2","request_id":request,"core_instance_id":local.instance,
            "context":local.mission.binding().and_then(|m| m.aircraft.as_ref()).map_or_else(|| json!({}), |aircraft| json!({"aircraft":aircraft})), "capabilities":capabilities,"mission_state":state});
        if let Some(previous) = &previous {
            frame["previous_publication_id"] = json!(previous.publication);
        }
        self.phase = Phase::Publishing {
            request,
            previous,
            local,
            deadline: deadline(),
        };
        Ok(Some(frame))
    }

    pub(crate) fn receive(
        &mut self,
        conversation: &str,
        message: &Value,
    ) -> io::Result<Option<Value>> {
        self.gate.set_conversation(conversation.to_owned());
        match message["type"].as_str() {
            Some("core_relay_publish_reply") => {
                let Phase::Publishing {
                    request,
                    previous,
                    local,
                    ..
                } = &self.phase
                else {
                    return Ok(None);
                };
                if message["request_id"] != *request {
                    return Ok(None);
                }
                if message["result"] == "unavailable" {
                    self.gate.detach();
                    self.phase = Phase::Disabled;
                    return Ok(None);
                }
                if message["result"] != "ok" {
                    return Err(unavailable());
                }
                let reference = reference(message)?;
                let publication = VerifiedPublication {
                    instance: local.instance.clone(),
                    reference: reference.clone(),
                    mission: local.mission.binding().cloned(),
                    owned_writer: local.writer.clone(),
                };
                if !self.gate.publish(publication, previous.as_ref()) {
                    return Err(unavailable());
                }
                self.phase = Phase::Active {
                    reference,
                    local: local.clone(),
                };
                Ok(None)
            }
            Some("core_relay_withdraw_reply") => {
                let Phase::Withdrawing { withdrawal, .. } = &self.phase else {
                    return Ok(None);
                };
                if message["request_id"] != withdrawal.request_id {
                    return Ok(None);
                }
                if message["result"] == "unavailable"
                    && reference(message)? == withdrawal.publication
                {
                    self.gate.detach();
                    self.phase = Phase::Disabled;
                    return Ok(None);
                }
                if message["result"] != "settled"
                    || reference(message)? != withdrawal.publication
                    || !self.gate.settled(withdrawal)
                {
                    return Err(unavailable());
                }
                self.phase = Phase::Idle {
                    previous: Some(withdrawal.publication.clone()),
                };
                Ok(None)
            }
            Some("core_relay_invoke") => self.invoke(conversation, message).map(Some),
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }

    pub(crate) fn reject_expired_read(
        &self,
        conversation: &str,
        message: &Value,
    ) -> io::Result<Option<Value>> {
        if message["type"] != "core_relay_invoke" || !retryable_read(message) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let reference = reference(message)?;
        let call = message["call_id"]
            .as_str()
            .ok_or(io::ErrorKind::InvalidData)?;
        let invocation_conversation = message["conversation_id"]
            .as_str()
            .ok_or(io::ErrorKind::InvalidData)?;
        let call_id = call.parse().map_err(|_| io::ErrorKind::InvalidData)?;
        if invocation_conversation == conversation {
            let _ = self.gate.reject(&Invocation {
                conversation,
                publication: &reference,
                call_id,
                request: &[],
            });
        }
        Ok(Some(
            json!({"type":"core_relay_result","provider_id":reference.provider,
            "publication_id":reference.publication,"conversation_id":invocation_conversation,
            "call_id":call,"result":"rejected"}),
        ))
    }

    fn invoke(&self, conversation: &str, message: &Value) -> io::Result<Value> {
        let reference = reference(message)?;
        let call = message["call_id"]
            .as_str()
            .ok_or(io::ErrorKind::InvalidData)?;
        let invocation_conversation = message["conversation_id"]
            .as_str()
            .ok_or(io::ErrorKind::InvalidData)?;
        let mut reply = json!({"type":"core_relay_result","provider_id":reference.provider,"publication_id":reference.publication,
            "conversation_id":invocation_conversation,"call_id":call,"result":"rejected"});
        let Phase::Active { local, .. } = &self.phase else {
            return Ok(reply);
        };
        if invocation_conversation != conversation
            || local.mission.binding().is_none()
            || !((self.local)().is_some_and(|current| current.unchanged(local)))
            || !allows_invocation(local, message)
        {
            return Ok(reply);
        }
        let request = serde_json::to_vec(message)?;
        let invocation = Invocation {
            conversation,
            publication: &reference,
            call_id: call.parse().map_err(|_| io::ErrorKind::InvalidData)?,
            request: &request,
        };
        if let Ok(submission) = self
            .gate
            .try_write_retryable(&invocation, retryable_read(message))
        {
            // An error after admission cannot prove that the Core did not act.
            // Closing the attachment lets Rio settle the write as unknown.
            let output = submission?;
            if output.is_null() {
                return Ok(reply);
            }
            if !output.is_object() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            reply["result"] = json!("executed");
            reply["output"] = output;
        }
        Ok(reply)
    }
}

fn relay_capabilities(mission: Option<&MissionRef>) -> Value {
    let Some(mission) = mission else {
        return json!([]);
    };
    let mut capabilities = vec![
        json!({"id":"query_mission_time","readOnly":true,"purpose":"mission_time","tool":{"type":"function","name":"query_mission_time",
                "description":"Read the current simulator clock.","parameters":{"type":"object","properties":{},"required":[],"additionalProperties":false}}}),
    ];
    if let Some(aircraft) = &mission.aircraft {
        capabilities.push(json!({"id":"query_flight_state","readOnly":true,"purpose":"flight_status","tool":{"type":"function","name":"query_flight_state",
                "description":"Read current qualified ownship state.","parameters":{"type":"object","properties":{},"required":[],"additionalProperties":false}}}));
        if kiki_core::aircraft::AircraftDefinition::available()
            .iter()
            .any(|profile| profile.id == "F-14" && profile.matches_variant(aircraft))
        {
            capabilities.push(json!({"id":"query_f14_display_status","readOnly":true,"tool":{"type":"function","name":"query_f14_display_status",
                "description":"Read the indicated F-14 WCS mode and current TID readout context.","parameters":{"type":"object","properties":{},"required":[],"additionalProperties":false}}}));
            capabilities.push(json!({"id":"list_f14_navigation_points","readOnly":true,"tool":{"type":"function","name":"list_f14_navigation_points",
                "description":"List F-14 navigation slots with mission initial values and last confirmed cockpit readings.",
                "parameters":{"type":"object","properties":{},"required":[],"additionalProperties":false}}}));
            capabilities.push(json!({"id":"query_f14_navigation_status","readOnly":true,"tool":{"type":"function","name":"query_f14_navigation_status",
                "description":"Read F-14 INS and navigation entry status, steering, speed, wind and estimated arrival.",
                "parameters":{"type":"object","properties":{},"required":[],"additionalProperties":false}}}));
            capabilities.push(json!({"id":"execute_checklist","readOnly":false,"tool":{"type":"function","name":"execute_checklist",
                "description":"On an explicit pilot request, start, advance, or abort CHK.STARTUP, CHK.TAKEOFF, CHK.LANDING, or CHK.REFUEL.",
                "parameters":{"type":"object","properties":{"intent":{"type":"string"},"action":{"type":"string"}},
                    "required":["intent","action"],"additionalProperties":false}}}));
        }
    }
    Value::Array(capabilities)
}

fn mission_ref(world: &kiki_api::world_model::WorldModel, instance: &str) -> Option<MissionRef> {
    let lifecycle = &world.context.lifecycle;
    if lifecycle.core_instance_id != instance
        || lifecycle.status != kiki_core::mission_context::LifecycleStatus::Active
        || !world.context.observation_is_current()
    {
        return None;
    }
    let (catalog_revision, aircraft) = world.relay_aircraft_scope();
    Some(MissionRef {
        catalog_revision,
        aircraft: aircraft.map(str::to_owned),
        mission: lifecycle.mission_id.clone()?,
        generation: lifecycle.generation,
        player_revision: lifecycle.player_revision,
    })
}

fn owns_world(
    runtime: &crate::runtime::CoreRuntime,
    world: &kiki_api::world_model::WorldModel,
) -> bool {
    runtime
        .context_fence
        .as_ref()
        .is_some_and(|fence| Arc::ptr_eq(fence, &world.context.dispatch_fence))
}

fn flight_status(world: &kiki_api::world_model::WorldModel) -> Value {
    use kiki_core::world_model_types::SOURCE_DCS_LUA;

    let mut readings = serde_json::Map::new();
    if world
        .sources
        .get(SOURCE_DCS_LUA)
        .is_some_and(|source| source.connected && !source.stale && !source.realtime_stale())
    {
        let lua = &world.get_snapshot_v2().lua;
        for (key, reading) in [
            ("altitude_ft", lua.altitude_ft),
            ("ias_kts", lua.ias_kts),
            ("fuel_internal_kg", lua.fuel_internal_kg),
            ("fuel_external_kg", lua.fuel_external_kg),
        ] {
            if let Some(value) = reading.filter(|value| value.is_finite()) {
                readings.insert(key.to_owned(), json!(value));
            }
        }
    }
    let status = if readings.is_empty() {
        "unavailable"
    } else {
        "current"
    };
    json!({"status": status, "readings": readings})
}

impl Drop for VerifiedCoreRelay {
    fn drop(&mut self) {
        self.gate.detach();
    }
}

fn retryable_read(message: &Value) -> bool {
    message["read_only"] == true
        && message["arguments"]
            .as_object()
            .is_some_and(|args| args.is_empty())
        && matches!(
            message["capability_id"].as_str(),
            Some(
                "query_mission_time"
                    | "query_flight_state"
                    | "query_f14_display_status"
                    | "list_f14_navigation_points"
                    | "query_f14_navigation_status"
            )
        )
}

// Allows for observed Windows scheduling delays while bounding event-loop latency.
const READ_RETRY_WINDOW: Duration = Duration::from_millis(250);

/// Retry only the local read contention signalled before a call is consumed.
/// Each attempt repeats attachment admission and the relay's binding checks.
pub(crate) async fn retry_relay_read<T>(
    mut attempt: impl FnMut(bool) -> io::Result<T>,
) -> io::Result<T> {
    let expires = tokio::time::Instant::now() + READ_RETRY_WINDOW;
    let mut first = true;
    loop {
        if !first && tokio::time::Instant::now() >= expires {
            return attempt(true);
        }
        first = false;
        match attempt(false) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                tokio::time::sleep_until(
                    (tokio::time::Instant::now() + Duration::from_millis(2)).min(expires),
                )
                .await;
            }
            result => return result,
        }
    }
}

fn allows_invocation(local: &VerifiedLocalCore, message: &Value) -> bool {
    local.capabilities.as_array().is_some_and(|capabilities| {
        capabilities.iter().any(|definition| {
            definition["id"] == message["capability_id"]
                && message["read_only"] == definition["readOnly"]
        })
    })
}

fn reference(message: &Value) -> io::Result<PublicationRef> {
    Ok(PublicationRef {
        provider: message["provider_id"]
            .as_str()
            .ok_or(io::ErrorKind::InvalidData)?
            .to_owned(),
        publication: message["publication_id"]
            .as_str()
            .ok_or(io::ErrorKind::InvalidData)?
            .to_owned(),
    })
}

fn unavailable() -> io::Error {
    io::Error::new(
        io::ErrorKind::NotConnected,
        "verified Core relay unavailable",
    )
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(2)
}

#[cfg(test)]
pub(crate) fn relay_fixture(
    instance: &'static str,
    writes: Arc<std::sync::atomic::AtomicUsize>,
) -> VerifiedCoreRelay {
    let local = fixture_runtime(instance, writes);
    VerifiedCoreRelay {
        local: Box::new(move || Some(local.clone())),
        gate: CoreRelayWriteGate::default(),
        phase: Phase::Idle { previous: None },
    }
}

#[cfg(test)]
fn fixture_runtime(
    instance: &'static str,
    writes: Arc<std::sync::atomic::AtomicUsize>,
) -> VerifiedLocalCore {
    VerifiedLocalCore {
        instance: instance.into(),
        mission: MissionObservation::Current(MissionRef {
            mission: "fixture-mission".into(),
            generation: 1,
            player_revision: 0,
            catalog_revision: 0,
            aircraft: None,
        }),
        capabilities: json!([{"id":"flight_state","readOnly":true,"tool":{"type":"function","name":"query_flight_state",
            "description":"Fixture state","parameters":{"type":"object","properties":{},"required":[],"additionalProperties":false}}}]),
        writer: Arc::new(PinnedWriter(Box::new(move |expected, _, request| {
            assert_eq!(expected, instance);
            assert!(!request.is_empty());
            writes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(json!({"fixture":instance}))
        }))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    };

    #[test]
    fn f14_display_tool_is_only_published_for_the_f14_profile() {
        let mut mission = MissionRef {
            mission: "mission".into(),
            generation: 1,
            player_revision: 1,
            catalog_revision: 1,
            aircraft: None,
        };
        for aircraft in [None, Some("Trainer"), Some("F-14B"), Some("F-14A-135-GR")] {
            mission.aircraft = aircraft.map(str::to_owned);
            let tools = relay_capabilities(Some(&mission));
            let tool = tools
                .as_array()
                .unwrap()
                .iter()
                .find(|tool| tool["id"] == "query_f14_display_status");
            if aircraft.is_some_and(|aircraft| aircraft.starts_with("F-14")) {
                let tool = tool.expect("F-14 display tool");
                assert_eq!(tool["readOnly"], true);
                assert_eq!(tool["tool"]["parameters"]["additionalProperties"], false);
            } else {
                assert!(tool.is_none());
            }
        }
    }

    #[test]
    fn f14_display_query_is_read_only_and_bound_to_current_player() {
        use tokio::sync::{broadcast, mpsc, RwLock};

        let (commands, _command_rx) = mpsc::channel(4);
        let (overlay, _) = broadcast::channel(4);
        let mut model = kiki_api::world_model::WorldModel::default();
        model.context.active("mission-source", Some("player-one"));
        model.producer_context_enabled = true;
        model.update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
            aircraft_type: Some("F-14B".into()),
            ..Default::default()
        });
        let mut runtime =
            crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
        runtime.context_fence = Some(model.context.dispatch_fence.clone());
        let instance = model.context.lifecycle.core_instance_id.clone();
        let world = Arc::new(RwLock::new(model));
        let runtime = Arc::new(RwLock::new(runtime));
        let relay = VerifiedCoreRelay::from_local_runtime(instance.clone(), &world, &runtime);
        let local = (relay.local)().unwrap();
        let mission = local.mission.binding().unwrap();
        let request = |capability, read_only, arguments| {
            json!({
                "capability_id":capability,
                "read_only":read_only,
                "arguments":arguments
            })
        };
        let submit = |value: Value| {
            local
                .writer
                .try_submit(&instance, mission, &serde_json::to_vec(&value).unwrap())
                .unwrap()
        };

        let capabilities = [
            "query_f14_display_status",
            "list_f14_navigation_points",
            "query_f14_navigation_status",
        ];
        for capability in capabilities {
            assert!(submit(request(capability, true, json!({}))).is_object());
            assert!(submit(request(capability, false, json!({}))).is_null());
            assert!(submit(request(capability, true, json!({"unexpected":true}))).is_null());
        }
        world
            .try_write()
            .unwrap()
            .context
            .player_changed(Some("player-two"));
        for capability in capabilities {
            assert!(submit(request(capability, true, json!({}))).is_null());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn waiting_reads_revalidate_mission_and_player() {
        use std::task::Poll;
        use tokio::sync::{broadcast, mpsc, RwLock};

        for scenario in ["world", "runtime", "player", "mission"] {
            let (commands, _) = mpsc::channel(4);
            let (overlay, _) = broadcast::channel(4);
            let mut model = kiki_api::world_model::WorldModel::default();
            model.context.active("mission-one", Some("player-one"));
            model.producer_context_enabled = true;
            model.update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
                aircraft_type: Some("F-14B".into()),
                ..Default::default()
            });
            let mut core =
                crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
            core.context_fence = Some(model.context.dispatch_fence.clone());
            let instance = model.context.lifecycle.core_instance_id.clone();
            let world = Arc::new(RwLock::new(model));
            let runtime = Arc::new(RwLock::new(core));
            let mut relay = VerifiedCoreRelay::from_local_runtime(instance, &world, &runtime);
            relay.refresh("conversation", || Some(1)).unwrap().unwrap();
            relay
                .receive(
                    "conversation",
                    &json!({"type":"core_relay_publish_reply",
                "request_id":1,"result":"ok","provider_id":"local","publication_id":"p1"}),
                )
                .unwrap();
            let message = json!({"type":"core_relay_invoke","conversation_id":"conversation",
                "provider_id":"local","publication_id":"p1","call_id":"1",
                "capability_id":"query_f14_display_status","read_only":true,"arguments":{}});
            let mut world_guard = if scenario != "runtime" {
                Some(world.write().await)
            } else {
                None
            };
            let runtime_guard = if scenario == "runtime" {
                Some(runtime.write().await)
            } else {
                None
            };
            let result = {
                let retry = retry_relay_read(|expired| {
                    if expired {
                        relay.reject_expired_read("conversation", &message)
                    } else {
                        relay.receive("conversation", &message)
                    }
                });
                tokio::pin!(retry);
                assert!(
                    matches!(futures_util::poll!(retry.as_mut()), Poll::Pending),
                    "{scenario}"
                );
                if scenario == "player" {
                    world_guard
                        .as_mut()
                        .unwrap()
                        .context
                        .player_changed(Some("player-two"));
                } else if scenario == "mission" {
                    world_guard
                        .as_mut()
                        .unwrap()
                        .context
                        .active("mission-two", Some("player-one"));
                }
                drop(world_guard);
                drop(runtime_guard);
                retry.await.unwrap().unwrap()
            };
            let expected = if scenario == "player" || scenario == "mission" {
                "rejected"
            } else {
                "executed"
            };
            assert_eq!(result["result"], expected, "{scenario}");
            assert_eq!(
                relay.receive("conversation", &message).unwrap().unwrap()["result"],
                "rejected",
                "{scenario} replay"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn expired_busy_read_is_rejected_and_consumes_call_id() {
        use tokio::sync::{broadcast, mpsc, RwLock};
        let (commands, _) = mpsc::channel(4);
        let (overlay, _) = broadcast::channel(4);
        let mut model = kiki_api::world_model::WorldModel::default();
        model.context.active("mission-one", Some("player-one"));
        model.producer_context_enabled = true;
        model.update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
            aircraft_type: Some("F-14B".into()),
            ..Default::default()
        });
        let mut core = crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
        core.context_fence = Some(model.context.dispatch_fence.clone());
        let instance = model.context.lifecycle.core_instance_id.clone();
        let world = Arc::new(RwLock::new(model));
        let runtime = Arc::new(RwLock::new(core));
        let mut relay = VerifiedCoreRelay::from_local_runtime(instance, &world, &runtime);
        relay.refresh("conversation", || Some(1)).unwrap().unwrap();
        relay
            .receive(
                "conversation",
                &json!({"type":"core_relay_publish_reply",
            "request_id":1,"result":"ok","provider_id":"local","publication_id":"p1"}),
            )
            .unwrap();
        let message = json!({"type":"core_relay_invoke","conversation_id":"conversation",
            "provider_id":"local","publication_id":"p1","call_id":"1",
            "capability_id":"query_f14_display_status","read_only":true,"arguments":{}});
        let guard = world.write().await;
        let started = tokio::time::Instant::now();
        let result = retry_relay_read(|expired| {
            if expired {
                relay.reject_expired_read("conversation", &message)
            } else {
                relay.receive("conversation", &message)
            }
        })
        .await
        .unwrap()
        .unwrap();
        assert!(started.elapsed() >= READ_RETRY_WINDOW);
        assert_eq!(result["result"], "rejected");
        drop(guard);
        assert_eq!(
            relay.receive("conversation", &message).unwrap().unwrap()["result"],
            "rejected"
        );
        let mut next = message;
        next["call_id"] = json!("2");
        assert_eq!(
            relay.receive("conversation", &next).unwrap().unwrap()["result"],
            "executed"
        );
    }

    #[test]
    fn flight_status_reports_current_readings_without_inventing_missing_values() {
        let mut world = kiki_api::world_model::WorldModel::default();
        assert_eq!(flight_status(&world)["status"], "unavailable");
        world.update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
            altitude_ft: Some(12_000.0),
            ias_kts: Some(240.0),
            ..Default::default()
        });
        assert_eq!(
            flight_status(&world),
            json!({"status":"current","readings":{"altitude_ft":12000.0,"ias_kts":240.0}})
        );
    }

    #[test]
    fn partial_sample_replaces_readings_without_changing_catalog() {
        use kiki_core::context_v2::LuaSnapshot;
        let mut world = kiki_api::world_model::WorldModel::default();
        world.context.active("mission", Some("seat"));
        world.producer_context_enabled = true;
        let mut sample = LuaSnapshot {
            aircraft_type: Some("F-14B".into()),
            fuel_internal_kg: Some(42.0),
            ..Default::default()
        };
        world.update_from_associated_lua(&sample);
        let generation = world.relay_aircraft_scope().0;
        sample.fuel_internal_kg = None;
        sample.ias_kts = Some(240.0);
        world.update_from_associated_lua(&sample);
        assert_eq!(flight_status(&world)["readings"], json!({"ias_kts":240.0}));
        sample.fuel_internal_kg = Some(0.0);
        world.update_from_associated_lua(&sample);
        assert_eq!(flight_status(&world)["readings"]["fuel_internal_kg"], 0.0);
        assert_eq!(world.relay_aircraft_scope().0, generation);
    }

    #[test]
    fn core_relay_uses_the_owned_runtime_and_fences_a_changed_player() {
        use tokio::sync::{broadcast, mpsc, RwLock};
        let (commands, _command_rx) = mpsc::channel(4);
        let (overlay, mut feedback) = broadcast::channel(16);
        let world = kiki_api::world_model::WorldModel::default();
        let mut core = crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
        core.context_fence = Some(world.context.dispatch_fence.clone());
        let instance = world.context.lifecycle.core_instance_id.clone();
        let world = Arc::new(RwLock::new(world));
        let core = Arc::new(RwLock::new(core));
        let mut relay = VerifiedCoreRelay::from_local_runtime(instance.clone(), &world, &core);
        let conversation = "conversation";
        assert!(relay.refresh(conversation, || Some(1)).unwrap().is_none());
        world
            .try_write()
            .unwrap()
            .context
            .active("mission-source", Some("player-one"));
        {
            let mut model = world.try_write().unwrap();
            model.producer_context_enabled = true;
            model.update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
                aircraft_type: Some("F-14B".into()),
                ..Default::default()
            });
        }
        let published = relay.refresh(conversation, || Some(1)).unwrap().unwrap();
        assert_eq!(published["core_instance_id"], instance);
        assert_eq!(published["mission_state"]["status"], "current");
        relay
            .receive(
                conversation,
                &json!({"type":"core_relay_publish_reply","request_id":1,"result":"ok",
            "provider_id":"provider","publication_id":"p1"}),
            )
            .unwrap();
        let request = |call, action| {
            json!({"type":"core_relay_invoke","conversation_id":conversation,
            "provider_id":"provider","publication_id":"p1","call_id":call,"capability_id":"execute_checklist",
            "arguments":{"intent":"CHK.LANDING","action":action},"read_only":false})
        };
        let got = relay
            .receive(conversation, &request("1", "start"))
            .unwrap()
            .unwrap();
        assert_eq!(got["result"], "executed", "{got}");
        assert_eq!(got["output"]["executed"], true);
        assert!(feedback.try_recv().is_ok());
        assert_eq!(
            relay
                .receive(conversation, &request("1", "start"))
                .unwrap()
                .unwrap()["result"],
            "rejected"
        );

        // Split admission from actual local submission. A -> B -> A between
        // these steps keeps the wire mission binding and identical final tools.
        let Phase::Active {
            local: admitted, ..
        } = &relay.phase
        else {
            panic!("missing publication")
        };
        for aircraft in ["Trainer", "F-14B"] {
            world.try_write().unwrap().update_from_associated_lua(
                &kiki_core::context_v2::LuaSnapshot {
                    aircraft_type: Some(aircraft.into()),
                    ..Default::default()
                },
            );
        }
        let prior = admitted.mission.binding().unwrap();
        let result = admitted
            .writer
            .try_submit(
                &instance,
                prior,
                &serde_json::to_vec(&request("2", "advance")).unwrap(),
            )
            .unwrap();
        assert!(result.is_null());
        assert!(feedback.try_recv().is_err());
        world
            .try_write()
            .unwrap()
            .context
            .unknown(kiki_core::mission_context::LifecycleReason::SourceLost);
        assert_eq!(
            relay
                .receive(conversation, &request("2", "abort"))
                .unwrap()
                .unwrap()["result"],
            "rejected"
        );
        let outage = relay.refresh(conversation, || Some(2)).unwrap().unwrap();
        assert_eq!(outage["type"], "core_relay_publish_v2");
        assert_eq!(outage["core_instance_id"], instance);
        assert_eq!(outage["mission_state"], json!({"status":"unavailable"}));
        assert_eq!(outage["capabilities"], json!([]));
        assert_eq!(outage["previous_publication_id"], "p1");
        relay
            .receive(
                conversation,
                &json!({"type":"core_relay_publish_reply","request_id":2,"result":"ok",
            "provider_id":"provider","publication_id":"p2"}),
            )
            .unwrap();
        assert!(relay.refresh(conversation, || Some(3)).unwrap().is_none());

        world
            .try_write()
            .unwrap()
            .context
            .active("mission-source", Some("player-two"));
        assert_eq!(
            relay
                .receive(conversation, &request("2", "abort"))
                .unwrap()
                .unwrap()["result"],
            "rejected"
        );
        {
            let mut model = world.try_write().unwrap();
            model.producer_context_enabled = true;
            model.update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
                aircraft_type: Some("F-14B".into()),
                ..Default::default()
            });
        }
        let republish = relay.refresh(conversation, || Some(3)).unwrap().unwrap();
        assert_eq!(republish["previous_publication_id"], "p2");
        assert_eq!(republish["core_instance_id"], instance);
        assert_eq!(republish["mission_state"]["status"], "current");
        assert_eq!(republish["capabilities"], published["capabilities"]);
        relay
            .receive(
                conversation,
                &json!({"type":"core_relay_publish_reply","request_id":3,"result":"ok",
            "provider_id":"provider","publication_id":"p3"}),
            )
            .unwrap();
        assert_eq!(
            relay
                .receive(conversation, &request("2", "abort"))
                .unwrap()
                .unwrap()["result"],
            "rejected"
        );
        let mut fresh = request("3", "advance");
        fresh["publication_id"] = json!("p3");
        assert_eq!(
            relay.receive(conversation, &fresh).unwrap().unwrap()["result"],
            "executed"
        );
        assert!(relay.refresh(conversation, || Some(4)).unwrap().is_none());

        let (other_commands, _other_rx) = mpsc::channel(4);
        let (other_overlay, _other_feedback) = broadcast::channel(4);
        let other_world = kiki_api::world_model::WorldModel::default();
        let mut other_core = crate::runtime::CoreRuntime::new(
            other_commands,
            false,
            other_overlay,
            None,
            None,
            None,
        );
        other_core.context_fence = Some(other_world.context.dispatch_fence.clone());
        let other_core = Arc::new(RwLock::new(other_core));
        let mut wrong = VerifiedCoreRelay::from_local_runtime(instance, &world, &other_core);
        assert!(wrong.refresh(conversation, || Some(1)).unwrap().is_none());
    }

    #[test]
    fn relay_bridge_requires_receipt_and_never_sends_delayed_calls_to_new_core() {
        let original = Arc::new(AtomicUsize::new(0));
        let replacement = Arc::new(AtomicUsize::new(0));
        let runtime = Arc::new(Mutex::new(Some(fixture_runtime(
            "original",
            original.clone(),
        ))));
        let source = runtime.clone();
        let mut relay = VerifiedCoreRelay {
            local: Box::new(move || source.lock().unwrap().clone()),
            gate: CoreRelayWriteGate::default(),
            phase: Phase::Idle { previous: None },
        };
        let publish = relay.refresh("conversation", || Some(1)).unwrap().unwrap();
        assert_eq!(publish["core_instance_id"], "original");
        relay
            .receive(
                "conversation",
                &json!({"type":"core_relay_publish_reply","request_id":1,"result":"ok",
            "provider_id":"provider","publication_id":"p1"}),
            )
            .unwrap();

        let invoke = |publication, call_id| {
            json!({"type":"core_relay_invoke", "conversation_id":"conversation",
            "provider_id":"provider", "publication_id":publication, "call_id":call_id, "capability_id":"flight_state",
            "read_only":true,"arguments":{}})
        };
        assert_eq!(
            relay
                .receive("conversation", &invoke("p1", "1"))
                .unwrap()
                .unwrap()["result"],
            "executed"
        );
        *runtime.lock().unwrap() = Some(fixture_runtime("replacement", replacement.clone()));
        assert_eq!(
            relay
                .receive("conversation", &invoke("p1", "2"))
                .unwrap()
                .unwrap()["result"],
            "rejected"
        );
        let withdraw = relay.refresh("conversation", || Some(2)).unwrap().unwrap();
        assert_eq!(withdraw["type"], "core_relay_withdraw");
        assert!(relay.refresh("conversation", || Some(3)).unwrap().is_none());
        relay
            .receive(
                "conversation",
                &json!({"type":"core_relay_withdraw_reply", "request_id":1,"result":"settled",
            "provider_id":"provider","publication_id":"p1"}),
            )
            .unwrap();
        assert!(relay.refresh("conversation", || Some(3)).unwrap().is_none());
        relay
            .receive(
                "conversation",
                &json!({"type":"core_relay_withdraw_reply", "request_id":2,"result":"settled",
            "provider_id":"provider","publication_id":"p1"}),
            )
            .unwrap();
        assert_eq!(
            relay.refresh("conversation", || Some(3)).unwrap().unwrap()["previous_publication_id"],
            "p1"
        );
        relay
            .receive(
                "conversation",
                &json!({"type":"core_relay_publish_reply", "request_id":3,"result":"ok",
            "provider_id":"provider","publication_id":"p2"}),
            )
            .unwrap();
        assert_eq!(
            relay
                .receive("conversation", &invoke("p1", "2"))
                .unwrap()
                .unwrap()["result"],
            "rejected"
        );
        let fresh = invoke("p2", "3");
        assert_eq!(
            relay.receive("conversation", &fresh).unwrap().unwrap()["output"]["fixture"],
            "replacement"
        );
        assert_eq!(
            relay.receive("conversation", &fresh).unwrap().unwrap()["result"],
            "rejected"
        );
        assert_eq!(original.load(Ordering::SeqCst), 1);
        assert_eq!(replacement.load(Ordering::SeqCst), 1);
    }
}
