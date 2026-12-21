use serde_json::{json, Value};
use std::sync::Arc;
mod actions;
mod projection;
mod structured_reads;

fn structured_tools() -> &'static [Value] {
    static SCHEMAS: std::sync::OnceLock<Vec<Value>> = std::sync::OnceLock::new();
    SCHEMAS.get_or_init(|| {
        serde_json::from_str(include_str!(
            "../../../kiki-rio/internal/coremodule/dcs_query_tools.json"
        ))
        .expect("embedded DCS query schemas")
    })
}
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) struct MissionRef {
    pub(crate) mission: String,
    pub(crate) generation: u64,
    pub(crate) player_revision: u64,
    pub(crate) catalog_revision: u64,
    pub(crate) aircraft: Option<String>,
}
pub(crate) fn relay_capabilities(mission: Option<&MissionRef>) -> Value {
    let Some(mission) = mission else {
        return json!([]);
    };
    let mut capabilities = vec![
        json!({"id":"query_mission_time","readOnly":true,"purpose":"mission_time","tool":{"type":"function","name":"query_mission_time",
                "description":"Read the current simulator clock.","parameters":{"type":"object","properties":{},"required":[],"additionalProperties":false}}}),
    ];
    capabilities.extend([
        json!({"id":"start_mission_timer","readOnly":false,"tool":{"type":"function","name":"start_mission_timer","description":"Start a timer using the active mission's elapsed simulation time. Include the pilot's reminder when specified.","parameters":{"type":"object","properties":{"duration_seconds":{"type":"integer","minimum":1},"reminder":{"type":"string","maxLength":256}},"required":["duration_seconds"],"additionalProperties":false}}}),
        json!({"id":"cancel_mission_timer","readOnly":false,"tool":{"type":"function","name":"cancel_mission_timer","description":"Cancel an active mission timer by its ID.","parameters":{"type":"object","properties":{"timer_id":{"type":"string","minLength":1,"maxLength":128}},"required":["timer_id"],"additionalProperties":false}}}),
    ]);
    if let Some(aircraft) = &mission.aircraft {
        capabilities.extend(structured_tools().iter().map(|tool| {
            json!({
                "id":tool["name"],"readOnly":true,"tool":tool
            })
        }));
        capabilities.push(actions::comm_descriptor());
        capabilities.push(json!({"id":"query_flight_state","readOnly":true,"purpose":"flight_status","tool":{"type":"function","name":"query_flight_state",
                "description":"Read current qualified ownship state.","parameters":{"type":"object","properties":{},"required":[],"additionalProperties":false}}}));
        if kiki_core::aircraft::AircraftDefinition::available()
            .iter()
            .any(|profile| profile.id == "F-14" && profile.matches_variant(aircraft))
        {
            capabilities.push(json!({"id":"query_f14_display_status","readOnly":true,"tool":{"type":"function","name":"query_f14_display_status",
                "description":"Read F-14 WCS mode, TID context, stable scan selectors and estimated pattern. Knobs do not confirm antenna direction.","parameters":{"type":"object","properties":{},"required":[],"additionalProperties":false}}}));
            capabilities.push(json!({"id":"query_f14_stores","readOnly":true,"tool":{"type":"function","name":"query_f14_stores",
                "description":"Read current F-14 occupied stations and cannon shells. Include tanks as stores; never infer missing quantities.","parameters":{"type":"object","properties":{},"required":[],"additionalProperties":false}}}));
            capabilities.push(json!({"id":"list_f14_navigation_points","readOnly":true,"tool":{"type":"function","name":"list_f14_navigation_points",
                "description":"List F-14 navigation slots with mission initial values and last confirmed cockpit readings.",
                "parameters":{"type":"object","properties":{},"required":[],"additionalProperties":false}}}));
            capabilities.push(json!({"id":"query_f14_navigation_status","readOnly":true,"tool":{"type":"function","name":"query_f14_navigation_status",
                "description":"Read F-14 INS and navigation entry status, steering, speed, wind and estimated arrival.",
                "parameters":{"type":"object","properties":{},"required":[],"additionalProperties":false}}}));
            capabilities.push(json!({"id":"query_checklist_status","readOnly":true,"tool":{"type":"function","name":"query_checklist_status",
                "description":"Read the current checklist session and incomplete item.","parameters":{"type":"object","properties":{},"required":[],"additionalProperties":false}}}));
            capabilities.extend(actions::catalog());
        }
    }
    Value::Array(capabilities)
}

pub(crate) fn mission_ref(
    world: &kiki_api::world_model::WorldModel,
    instance: &str,
) -> Option<MissionRef> {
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

pub(crate) fn owns_world(
    runtime: &crate::runtime::CoreRuntime,
    world: &kiki_api::world_model::WorldModel,
) -> bool {
    runtime
        .context_fence
        .as_ref()
        .is_some_and(|fence| Arc::ptr_eq(fence, &world.context.dispatch_fence))
}

pub(crate) fn flight_status(world: &kiki_api::world_model::WorldModel) -> Value {
    use kiki_core::context_v2::{wow_from_bios, PowerState};
    use kiki_core::world_model_types::{SOURCE_DCS_BIOS, SOURCE_DCS_LUA, SOURCE_VAICOM_STATE};

    let mut readings = serde_json::Map::new();
    let snapshot = world.get_snapshot_v2();
    let lua = &snapshot.lua;
    let lua_fields = [
        ("altitude_ft", lua.altitude_ft),
        ("ias_kts", lua.ias_kts),
        ("fuel_internal_kg", lua.fuel_internal_kg),
        ("fuel_external_kg", lua.fuel_external_kg),
    ];
    let heading = lua.magnetic_heading_deg.filter(|v| v.is_finite());
    let wow = wow_from_bios(&snapshot.bios);
    let radios = world.observed_radios();
    let airborne_report = world.comms.as_ref().and_then(|c| c.player.airborne);
    // A heartbeat without any requested field cannot establish expiry.
    let mut expired = false;
    let mut fresh = |name: &str, observed: bool| {
        let (current, source_expired) = world.source_observation_qualification(name, observed);
        expired |= source_expired;
        current
    };
    let has_lua = fresh(
        SOURCE_DCS_LUA,
        heading.is_some()
            || lua_fields
                .iter()
                .any(|(_, v)| v.is_some_and(f32::is_finite)),
    );
    let has_bios = fresh(
        SOURCE_DCS_BIOS,
        wow.is_some() || snapshot.derived.power_state != PowerState::Unknown,
    );
    let has_vaicom = fresh(
        SOURCE_VAICOM_STATE,
        radios.is_some() || airborne_report.is_some(),
    );
    if has_lua {
        for (key, reading) in lua_fields {
            if let Some(value) = reading.filter(|value| value.is_finite()) {
                readings.insert(key.to_owned(), json!(value));
            }
        }
        if let Some(heading) = heading {
            readings.insert("magnetic_heading_deg".into(), json!(heading));
        }
    }
    if let Some(list) = radios.filter(|_| has_vaicom) {
        let radios: Vec<_> = list.iter().take(8).map(|r| {
            let frequency = r.frequency_mhz;
            json!({"name":r.name,"frequency_mhz":(frequency.is_finite() && frequency > 0.0).then_some(frequency)})
        }).collect();
        readings.insert("radios".into(), json!(radios));
    }
    let power = has_bios
        .then_some(snapshot.derived.power_state)
        .filter(|p| *p != PowerState::Unknown);
    let airborne = airborne_report
        .filter(|_| has_vaicom)
        .or(wow.filter(|_| has_bios).map(|on_ground| !on_ground));
    // Only classify with current inputs. A default snapshot alone yields a heuristic phase.
    let phase = if power.is_some() || (has_lua && snapshot.lua.ias_kts.is_some_and(f32::is_finite))
    {
        let mut current = snapshot.clone();
        if !has_bios {
            current.bios.clear();
            current.gauges = Default::default();
            current.derived.power_state = PowerState::Unknown;
        }
        if !has_lua {
            current.lua = Default::default();
        }
        Some(kiki_core::context_v2::update_phase_v2(&current))
    } else {
        None
    };
    let complete = readings.len() == 6
        && power.is_some()
        && airborne.is_some()
        && phase.is_some()
        && readings["radios"]
            .as_array()
            .is_some_and(|rows| rows.iter().all(|r| r["frequency_mhz"].is_number()))
        && radios.is_some_and(|list| list.len() <= 8);
    projection::result(
        json!({"readings": readings, "summary":{
            "power_state":power, "airborne":airborne, "phase":phase.map(|(p,_)|p),
            "phase_confidence":phase.map(|(_,confidence)|confidence)
        }}),
        complete,
        expired,
    )
}

pub(crate) fn run_read(
    runtime: &crate::runtime::CoreRuntime,
    world: &kiki_api::world_model::WorldModel,
    request: &Value,
) -> std::io::Result<Value> {
    let name = request["capability_id"].as_str().unwrap_or_default();
    if request["read_only"] != true || !request["arguments"].is_object() {
        return Ok(Value::Null);
    }
    if structured_tools().iter().any(|tool| tool["name"] == name) {
        return Ok(
            structured_reads::read(world, name, &request["arguments"]).unwrap_or(Value::Null)
        );
    }
    if !request["arguments"]
        .as_object()
        .is_some_and(|args| args.is_empty())
    {
        return Ok(Value::Null);
    }
    if request["capability_id"] == "query_mission_time" {
        // The legacy start clock has no verified time zone.
        return Ok(projection::clock(world.query_clock_sample()));
    }
    if !world.context.player_available() {
        return Ok(Value::Null);
    }
    match request["capability_id"].as_str() {
        Some("query_checklist_status") => {
            let data = runtime.checklist_readout(&world.context.lifecycle.binding());
            let complete = data["status"] != "active" || !data["current_step"].is_null();
            Ok(projection::result(data, complete, false))
        }
        Some("query_flight_state") => Ok(flight_status(world)),
        Some("query_f14_display_status") => {
            let (display, qualification) = world.f14_display_qualified();
            let scan = display.wcs.mode.and_then(|mode| world.f14_scan(mode));
            let mut result =
                projection::display_qualified(serde_json::to_value(display)?, qualification);
            if let Some(scan) = scan.filter(|_| result["data"]["wcs"]["mode"].is_string()) {
                result["data"]["scan"] = scan;
            }
            Ok(result)
        }
        Some("query_f14_stores") => {
            let (data, complete) = world.f14_stores().unwrap_or((json!({}), false));
            let expired = data.is_null();
            Ok(projection::result(data, complete, expired))
        }
        Some("list_f14_navigation_points") => Ok(projection::points(serde_json::to_value(
            world.f14_navigation_points(),
        )?)),
        Some("query_f14_navigation_status") => {
            let (data, qualification) = world.f14_navigation_qualified();
            Ok(projection::navigation(data, qualification))
        }
        _ => Ok(Value::Null),
    }
}
/// Return the result together with Core's validity proof from the same world lock.
pub(crate) fn run_observed_read(
    runtime: &crate::runtime::CoreRuntime,
    world: &kiki_api::world_model::WorldModel,
    request: &Value,
) -> std::io::Result<Value> {
    run_observed_read_impl(runtime, world, request, false)
}

pub(crate) fn run_observed_read_with_validity(
    runtime: &crate::runtime::CoreRuntime,
    world: &kiki_api::world_model::WorldModel,
    request: &Value,
) -> std::io::Result<Value> {
    run_observed_read_impl(runtime, world, request, true)
}

fn run_observed_read_impl(
    runtime: &crate::runtime::CoreRuntime,
    world: &kiki_api::world_model::WorldModel,
    request: &Value,
    include_validity: bool,
) -> std::io::Result<Value> {
    let before = world.context_snapshot();
    let data = run_read(runtime, world, request)?;
    if data.is_null() {
        return Ok(data);
    }
    let name = request["capability_id"].as_str().unwrap_or_default();
    let snapshot = world.context_snapshot();
    let mut scope_names: Vec<&str> = match name {
        "query_mission_time" => vec!["mission_clock"],
        "query_checklist_status" => vec!["checklist"],
        "query_cockpit" => vec!["profile", "dcs_bios"],
        "query_radio_history" => vec!["vaicom_events"],
        "query_mission" => vec!["vaicom_state", "references"],
        "query_navigation" => Vec::new(),
        "query_f14_display_status" => vec!["dcs_bios", "dcs_lua", "f14_display"],
        "query_f14_stores" => vec!["dcs_lua", "f14_stores"],
        "query_flight_state" => vec!["dcs_bios", "dcs_lua", "vaicom_state", "flight_fields"],
        "list_f14_navigation_points" => vec!["dcs_bios", "dcs_lua", "vaicom_state", "f14_points"],
        "query_f14_navigation_status" => {
            vec![
                "dcs_bios",
                "dcs_lua",
                "vaicom_state",
                "f14_navigation",
                "ownship_fields",
                "f14_points",
                "mission_clock",
            ]
        }
        _ => return Ok(Value::Null),
    };
    if name == "query_navigation" {
        let selection = request["arguments"]["select"].as_str().unwrap_or_default();
        if matches!(selection, "ownship" | "relative_geometry") {
            scope_names.extend(["dcs_lua", "ownship_fields"]);
        }
        if selection != "ownship" {
            scope_names.push("references");
            let references = request["arguments"]["reference_ids"].as_array();
            for (prefix, scope) in [
                ("route:", "ownship_route"),
                ("bullseye:", "own_coalition_bullseye"),
                ("airfield:", "terrain_airfield"),
            ] {
                if references.is_none_or(|rows| {
                    rows.is_empty()
                        || rows
                            .iter()
                            .any(|row| row.as_str().is_some_and(|id| id.starts_with(prefix)))
                }) {
                    scope_names.push(scope);
                }
            }
        }
    }
    let mut scopes = std::collections::BTreeMap::new();
    for scope in scope_names {
        let Some(token) = snapshot.observation_validity.get(scope) else {
            return Ok(Value::Null);
        };
        if before.observation_validity.get(scope) != Some(token) {
            return Ok(Value::Null);
        }
        scopes.insert(scope.to_owned(), token.clone());
    }
    let mut result =
        json!({"data":data, "observation":{"binding":snapshot.binding,"scopes":scopes}});
    if include_validity {
        result["observation_validity"] = serde_json::to_value(snapshot.observation_validity)?;
    }
    Ok(result)
}

pub(crate) fn run_mutation(
    world: &kiki_api::world_model::WorldModel,
    runtime: &mut crate::runtime::CoreRuntime,
    request: &Value,
) -> std::io::Result<Value> {
    if request["read_only"] != false {
        return Ok(Value::Null);
    }
    let name = request["capability_id"].as_str().unwrap_or_default();
    if matches!(name, "start_mission_timer" | "cancel_mission_timer") {
        let Some(args) = request["arguments"].as_object() else {
            return Ok(Value::Null);
        };
        let trace = request["trace_id"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let response = match name {
            "start_mission_timer" => {
                if args
                    .keys()
                    .any(|key| key != "duration_seconds" && key != "reminder")
                    || args.get("reminder").is_some_and(|reminder| {
                        reminder
                            .as_str()
                            .is_none_or(|text| text.chars().count() > 256)
                    })
                {
                    return Ok(Value::Null);
                }
                let Some(seconds) = args
                    .get("duration_seconds")
                    .and_then(Value::as_u64)
                    .filter(|value| *value > 0)
                else {
                    return Ok(Value::Null);
                };
                match world.start_mission_timer(seconds) {
                    Some(id) => {
                        json!({"status":"started","timer_id":id,"executed":true,"outcome":"executed","trace_id":trace})
                    }
                    None => {
                        json!({"status":"unavailable","executed":false,"outcome":"blocked","trace_id":trace})
                    }
                }
            }
            _ => {
                if args.len() != 1 {
                    return Ok(Value::Null);
                }
                let Some(id) = args
                    .get("timer_id")
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty() && value.len() <= 128)
                else {
                    return Ok(Value::Null);
                };
                if world.cancel_mission_timer(id) {
                    json!({"status":"cancelled","timer_id":id,"executed":true,"outcome":"executed","trace_id":trace})
                } else {
                    json!({"status":"not_found","timer_id":id,"executed":false,"outcome":"blocked","trace_id":trace})
                }
            }
        };
        if let Some(outcome) = response
            .get("outcome")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
        {
            runtime.publish_result(crate::live_feedback::ResultFact::Action {
                intent: name,
                outcome,
                reason: response["status"].as_str(),
                trace: response["trace_id"].as_str(),
            });
        }
        return Ok(response);
    }
    if !world.context.player_available() {
        return Ok(Value::Null);
    }
    let Some(tool) = actions::request(world, request) else {
        return Ok(Value::Null);
    };
    let radar_block = if name == "execute_jester"
        && kiki_core::aircraft::AircraftCommands::load_f14()
            .lookup_by_intent_id(&tool.intent)
            .and_then(|entry| entry.device_id.zip(entry.command_id))
            .is_some_and(|(device, command)| {
                crate::runtime::dcs_attachment::is_radar_knob(device, command)
            })
        && !crate::runtime::dcs_attachment::radar_knobs_available(
            world.f14_display_status().wcs.mode,
        ) {
        Some("RWS_OR_TWS_MAN_REQUIRED")
    } else if tool.intent == "JESTER.RADAR_AZIMUTH_DEGREES" {
        let mode = world.f14_display_status().wcs.mode;
        let degrees = tool.payload.as_ref().and_then(|p| p["degrees"].as_i64());
        match (mode, degrees, world.f14_azimuth()) {
            (Some(m), Some(d), _) if !m.permits_azimuth(d) => Some("AZIMUTH_OUTSIDE_MODE_LIMIT"),
            (Some(m), Some(_), Some((s, _, _)))
                if s.wheel == kiki_core::f14_display::Wheel::Closed =>
            {
                m.scan_half_width(s.half_width)
                    .is_none()
                    .then_some("UNVERIFIED_SCAN_WIDTH")
            }
            _ => Some("AZIMUTH_PILOT_SAMPLE_OR_CLOSED_WHEEL_REQUIRED"),
        }
    } else {
        None
    };
    if let Some(reason) = radar_block {
        use kiki_core::contracts::{ToolOutcome, ToolResponse};
        runtime.publish_result(crate::live_feedback::ResultFact::Action {
            intent: &tool.intent,
            outcome: ToolOutcome::Blocked,
            reason: Some(reason),
            trace: tool.trace_id.as_deref(),
        });
        return Ok(serde_json::to_value(ToolResponse {
            outcome: Some(ToolOutcome::Blocked),
            version: tool.version,
            executed: false,
            blocked_reason: Some(reason.into()),
            suggestions: None,
            trace_id: tool.trace_id,
            timestamp: None,
        })?);
    }
    let response = runtime.process_tool_request(&world.validation_context(), tool);
    let mut result = serde_json::to_value(response)?;
    if request["capability_id"] == "execute_checklist" && result["executed"] == true {
        result["checklist"] = runtime.checklist_readout(&world.context.lifecycle.binding());
    }
    Ok(result)
}

pub(crate) fn local_catalog(
    runtime: &crate::runtime::CoreRuntime,
    world: &kiki_api::world_model::WorldModel,
) -> Value {
    let instance = &world.context.lifecycle.core_instance_id;
    let mission = if owns_world(runtime, world) {
        mission_ref(world, instance)
    } else {
        None
    };
    let binding = mission
        .as_ref()
        .map(|m| json!({"instance": instance, "mission": m}));
    json!({"tools": relay_capabilities(mission.as_ref()), "binding": binding})
}

pub(crate) fn local_read(
    runtime: &crate::runtime::CoreRuntime,
    world: &kiki_api::world_model::WorldModel,
    name: &str,
    arguments: &Value,
    binding: &Value,
) -> Option<Value> {
    let catalog = local_catalog(runtime, world);
    if catalog["binding"].is_null() || &catalog["binding"] != binding {
        return None;
    }
    let tool = catalog["tools"]
        .as_array()?
        .iter()
        .find(|t| t["id"] == name)?;
    if tool["readOnly"] != true || !arguments.is_object() {
        return None;
    }
    let result = run_read(
        runtime,
        world,
        &json!({"capability_id":name, "read_only":true, "arguments":arguments}),
    )
    .ok()?;
    if result.is_null() {
        None
    } else {
        Some(result)
    }
}

pub(crate) fn local_observed_read(
    runtime: &crate::runtime::CoreRuntime,
    world: &kiki_api::world_model::WorldModel,
    name: &str,
    arguments: &Value,
    binding: &Value,
) -> Option<Value> {
    let catalog = local_catalog(runtime, world);
    if catalog["binding"].is_null() || &catalog["binding"] != binding {
        return None;
    }
    let tool = catalog["tools"]
        .as_array()?
        .iter()
        .find(|tool| tool["id"] == name)?;
    if tool["readOnly"] != true || !arguments.is_object() {
        return None;
    }
    let result = run_observed_read(
        runtime,
        world,
        &json!({
            "capability_id": name, "read_only": true, "arguments": arguments
        }),
    )
    .ok()?;
    (!result.is_null()).then_some(result)
}

pub(crate) fn local_call(
    runtime: &mut crate::runtime::CoreRuntime,
    world: &kiki_api::world_model::WorldModel,
    name: &str,
    arguments: &Value,
    binding: &Value,
    trace_id: Option<&str>,
) -> Option<Value> {
    let catalog = local_catalog(runtime, world);
    if catalog["binding"].is_null() || &catalog["binding"] != binding {
        return None;
    }
    let tool = catalog["tools"]
        .as_array()?
        .iter()
        .find(|t| t["id"] == name)?;
    let readonly = tool["readOnly"].as_bool()?;
    let request = json!({"capability_id":name, "read_only":readonly, "arguments":arguments,"trace_id":trace_id});
    if readonly {
        return None;
    }
    let result = run_mutation(world, runtime, &request).ok()?;
    if result.is_null() {
        None
    } else {
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::{broadcast, mpsc};

    #[test]
    fn navigation_observed_read_retires_selected_expiry_revocation_and_recovery() {
        use kiki_core::navigation::ReferencePublication;
        let (commands, _) = mpsc::channel(4);
        let (overlay, _) = broadcast::channel(4);
        let runtime = crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
        let mut world = kiki_api::world_model::WorldModel::default();
        world.producer_context_enabled = true;
        world.context.active("mission", Some("pilot"));
        world.issue_navigation_registration("fixture".into());
        let publication = ReferencePublication::decode(json!({"source":"terrain_airfield",
            "available":true,"omitted_count":0,"limitations":[],"references":[]}))
        .unwrap();
        assert!(world.update_navigation_references(publication.clone(), "fixture"));
        let request = json!({"capability_id":"query_navigation","read_only":true,
            "arguments":{"select":"references","reference_ids":["airfield:999999"]}});
        let read = |world: &kiki_api::world_model::WorldModel| {
            let before = world.context_snapshot().observation_validity;
            let result = run_observed_read(&runtime, world, &request).unwrap();
            let after = world.context_snapshot().observation_validity;
            let scopes = result["observation"]["scopes"].as_object().unwrap();
            for (name, token) in scopes {
                assert_eq!(token.as_str(), before.get(name).map(String::as_str));
                assert_eq!(token.as_str(), after.get(name).map(String::as_str));
            }
            result
        };
        let current = read(&world);
        assert_eq!(current["data"]["status"], "current");
        let lua = world
            .sources
            .get_mut(kiki_api::world_model::SOURCE_DCS_LUA)
            .unwrap();
        lua.connected = true;
        lua.stale = false;
        lua.last_seen_at = Some(std::time::Instant::now() - std::time::Duration::from_secs(60));
        assert_eq!(
            current["observation"]["scopes"],
            read(&world)["observation"]["scopes"]
        );
        std::thread::sleep(std::time::Duration::from_millis(3100));
        let expired = read(&world);
        assert_eq!(expired["data"], json!({"status":"stale","data":{}}));
        world.update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
            magnetic_heading_deg: Some(0.0),
            ..Default::default()
        });
        let mixed = structured_reads::read(
            &world,
            "query_navigation",
            &json!({
                "select":"relative_geometry", "reference_ids":["airfield:999999"]
            }),
        )
        .unwrap();
        assert_eq!(mixed["status"], "partial");
        assert_eq!(mixed["data"]["ownship"]["magnetic_heading_deg"], 0.0);
        assert!(mixed["data"].get("references").is_none());
        assert_ne!(
            current["observation"]["scopes"]["terrain_airfield"],
            expired["observation"]["scopes"]["terrain_airfield"]
        );
        world.revoke_navigation_registration("fixture");
        let revoked = read(&world);
        assert_eq!(revoked["data"]["status"], "unavailable");
        assert_ne!(
            expired["observation"]["scopes"]["terrain_airfield"],
            revoked["observation"]["scopes"]["terrain_airfield"]
        );
        world.issue_navigation_registration("replacement".into());
        assert!(world.update_navigation_references(publication, "replacement"));
        let recovered = read(&world);
        assert_eq!(recovered["data"]["status"], "current");
        assert_ne!(
            revoked["observation"]["scopes"]["terrain_airfield"],
            recovered["observation"]["scopes"]["terrain_airfield"]
        );
        assert_ne!(
            current["observation"]["scopes"]["terrain_airfield"],
            recovered["observation"]["scopes"]["terrain_airfield"]
        );
    }

    #[test]
    fn ownship_and_flight_proofs_follow_field_availability() {
        use kiki_core::context_v2::{LuaSnapshot, OwnshipPosition};
        let (commands, _) = mpsc::channel(4);
        let (overlay, _) = broadcast::channel(4);
        let runtime = crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
        let mut world = kiki_api::world_model::WorldModel::default();
        world.context.active("mission-one", Some("player-one"));
        world.producer_context_enabled = true;
        let sample = LuaSnapshot {
            ownship_position: Some(OwnshipPosition {
                latitude_deg: 36.0,
                longitude_deg: -115.0,
                altitude_m: None,
            }),
            magnetic_heading_deg: Some(90.0),
            ias_kts: Some(300.0),
            ..Default::default()
        };
        world.update_from_associated_lua(&sample);
        let read = |world: &kiki_api::world_model::WorldModel, name, arguments| {
            run_observed_read(
                &runtime,
                world,
                &json!({"capability_id":name,"read_only":true,"arguments":arguments}),
            )
            .unwrap()
        };
        let ownship = read(
            &world,
            "query_navigation",
            json!({"select":"ownship","reference_ids":[]}),
        );
        assert_eq!(ownship["data"]["status"], "current");
        let mut without_heading = world.clone();
        without_heading.update_from_associated_lua(&LuaSnapshot {
            magnetic_heading_deg: None,
            ..sample.clone()
        });
        let position_only = read(
            &without_heading,
            "query_navigation",
            json!({"select":"ownship","reference_ids":[]}),
        );
        assert_eq!(position_only["data"]["status"], "partial");
        assert_eq!(
            position_only["data"]["data"]["ownship"]
                .as_object()
                .unwrap()
                .len(),
            1
        );
        assert!(position_only["data"]["data"]["ownship"]["position"].is_object());
        let geometry = read(
            &world,
            "query_navigation",
            json!({"select":"relative_geometry","reference_ids":[]}),
        );
        let status_scopes = |world: &kiki_api::world_model::WorldModel| {
            read(world, "query_f14_navigation_status", json!({}))["observation"]["scopes"].clone()
        };
        let initial_status = status_scopes(&world);
        assert!(initial_status["f14_points"].is_string());
        assert!(initial_status["ownship_fields"].is_string());
        let flight = read(&world, "query_flight_state", json!({}));
        assert!(ownship["observation"]["scopes"]["ownship_fields"].is_string());
        assert_eq!(
            ownship["observation"]["scopes"]["ownship_fields"],
            geometry["observation"]["scopes"]["ownship_fields"]
        );
        assert!(flight["observation"]["scopes"]["flight_fields"].is_string());

        let mut missing = sample.clone();
        missing.ownship_position = None;
        missing.ias_kts = None;
        world.update_from_associated_lua(&missing);
        let unavailable = read(
            &world,
            "query_navigation",
            json!({"select":"ownship","reference_ids":[]}),
        );
        let missing_status = status_scopes(&world);
        assert_ne!(
            initial_status["ownship_fields"],
            missing_status["ownship_fields"]
        );
        let flight_missing = read(&world, "query_flight_state", json!({}));
        assert_ne!(
            ownship["observation"]["scopes"]["ownship_fields"],
            unavailable["observation"]["scopes"]["ownship_fields"]
        );
        assert_ne!(
            flight["observation"]["scopes"]["flight_fields"],
            flight_missing["observation"]["scopes"]["flight_fields"]
        );
        world.update_from_associated_lua(&sample);
        let restored_status = status_scopes(&world);
        assert_ne!(
            restored_status["ownship_fields"],
            missing_status["ownship_fields"]
        );
        assert_ne!(
            restored_status["ownship_fields"],
            initial_status["ownship_fields"]
        );
        let restored = read(
            &world,
            "query_navigation",
            json!({"select":"ownship","reference_ids":[]}),
        );
        assert_ne!(
            ownship["observation"]["scopes"]["ownship_fields"],
            restored["observation"]["scopes"]["ownship_fields"]
        );
    }

    #[test]
    fn display_observed_read_qualifies_each_source_independently() {
        use kiki_api::world_model::{
            observations::ObservationTime, SOURCE_DCS_BIOS, SOURCE_DCS_LUA,
        };
        use kiki_core::{context_v2::ControlValue, f14_display::TidSample};
        use std::{collections::HashMap, time::Duration};
        let (commands, _) = mpsc::channel(4);
        let (overlay, _) = broadcast::channel(4);
        let runtime = crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
        let mut world = kiki_api::world_model::WorldModel::default();
        world.context.active("mission", Some("pilot"));
        let now = ObservationTime::now();
        world.bios_receiver_ready("receiver", now);
        world
            .observations
            .ready(SOURCE_DCS_LUA, "export", Some("mission"), now);
        for source in [SOURCE_DCS_BIOS, SOURCE_DCS_LUA] {
            let s = world.sources.get_mut(source).unwrap();
            s.connected = true;
            s.stale = false;
            s.last_seen_at = Some(now.instant);
        }
        let request =
            json!({"capability_id":"query_f14_display_status","read_only":true,"arguments":{}});
        let read = |world: &kiki_api::world_model::WorldModel| {
            run_observed_read(&runtime, world, &request).unwrap()["data"].clone()
        };
        assert_eq!(read(&world), json!({"status":"unavailable","data":{}}));
        let sample = TidSample {
            available: false,
            input: None,
            left: None,
            right: None,
            extra_left: None,
            extra_right: None,
            track_br: false,
            track_aspect: false,
        };
        let old = ObservationTime {
            instant: now.instant - Duration::from_secs(3),
            wall: now.wall,
        };
        let positive = TidSample {
            available: true,
            ..sample.clone()
        };
        world.observe_f14_tid(&positive, 1, "stream", Some("export"), None, old);
        assert_eq!(read(&world), json!({"status":"stale","data":{}}));
        world.observe_f14_tid(&sample, 2, "stream", Some("export"), None, old);
        assert_eq!(read(&world), json!({"status":"stale","data":{}}));
        let names = [
            "RIO_DDD_LIGHT_RWS_2",
            "RIO_DDD_LIGHT_TWS_AUTO_2",
            "RIO_DDD_LIGHT_TWS_MAN_2",
            "RIO_DDD_LIGHT_PSEARCH_2",
            "RIO_DDD_LIGHT_PDSEARCH_2",
            "RIO_DDD_LIGHT_PSTT_2",
            "RIO_DDD_LIGHT_PDSTT_2",
        ];
        let lamps = names
            .iter()
            .map(|n| (n.to_string(), ControlValue::Bool(false)))
            .collect::<HashMap<_, _>>();
        world.observe_f14_bios(
            &lamps,
            &names.iter().map(|n| n.to_string()).collect::<Vec<_>>(),
            now,
        );
        let mixed = read(&world);
        assert_eq!(mixed["status"], "partial");
        assert_eq!(
            mixed["data"]
                .as_object()
                .unwrap()
                .keys()
                .collect::<Vec<_>>(),
            vec!["wcs"]
        );
        world.sources.get_mut(SOURCE_DCS_LUA).unwrap().connected = false;
        assert_eq!(read(&world)["data"], mixed["data"]);
        world.sources.get_mut(SOURCE_DCS_BIOS).unwrap().connected = false;
        assert_eq!(read(&world), json!({"status":"unavailable","data":{}}));
        world.sources.get_mut(SOURCE_DCS_LUA).unwrap().connected = true;
        world.observe_f14_tid(&sample, 3, "stream", Some("export"), None, now);
        let failure = read(&world);
        assert_eq!(failure["status"], "partial");
        assert_eq!(
            failure["data"]
                .as_object()
                .unwrap()
                .keys()
                .collect::<Vec<_>>(),
            vec!["tid"]
        );
        world.sources.get_mut(SOURCE_DCS_BIOS).unwrap().connected = true;
        let before_bios_loss = read(&world);
        assert_eq!(before_bios_loss["status"], "partial");
        assert_eq!(before_bios_loss["data"]["tid"], failure["data"]["tid"]);
        world.sources.get_mut(SOURCE_DCS_BIOS).unwrap().connected = false;
        assert_eq!(read(&world)["data"]["tid"], before_bios_loss["data"]["tid"]);
        world.observations.close(SOURCE_DCS_LUA, now);
        assert_eq!(read(&world), json!({"status":"unavailable", "data":{}}));
        let mut registration_only = kiki_api::world_model::WorldModel::default();
        registration_only.context.active("mission", Some("pilot"));
        registration_only.bios_receiver_ready("receiver", now);
        registration_only
            .observations
            .ready(SOURCE_DCS_LUA, "export", Some("mission"), now);
        for source in [SOURCE_DCS_BIOS, SOURCE_DCS_LUA] {
            let s = registration_only.sources.get_mut(source).unwrap();
            s.connected = true;
            s.stale = false;
            s.last_seen_at = Some(now.instant);
        }
        registration_only.observe_f14_tid(&sample, 1, "stream", Some("export"), None, now);
        assert_eq!(read(&registration_only)["status"], "partial");
        registration_only.observations.close(SOURCE_DCS_LUA, now);
        assert_eq!(
            read(&registration_only),
            json!({"status":"unavailable", "data":{}})
        );
        world.context.active("mission", None);
        assert!(run_observed_read(&runtime, &world, &request)
            .unwrap()
            .is_null());
    }

    #[test]
    fn f14_display_proof_ignores_unrelated_radio_source_changes() {
        let (commands, _) = mpsc::channel(4);
        let (overlay, _) = broadcast::channel(4);
        let runtime = crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
        let mut world = kiki_api::world_model::WorldModel::default();
        world.context.active("mission-one", Some("player-one"));
        let request =
            json!({"capability_id":"query_f14_display_status","read_only":true,"arguments":{}});
        let result = run_observed_read(&runtime, &world, &request).unwrap();
        let scopes = result["observation"]["scopes"].as_object().unwrap();
        assert!(scopes.contains_key("dcs_bios"));
        assert!(scopes.contains_key("dcs_lua"));
        assert!(!scopes.contains_key("vaicom_state"));
        world.sources.get_mut("vaicom_state").unwrap().connected = true;
        assert_eq!(
            result["observation"]["scopes"]["dcs_bios"],
            world.context_snapshot().observation_validity["dcs_bios"]
        );
        assert_eq!(
            result["observation"]["scopes"]["dcs_lua"],
            world.context_snapshot().observation_validity["dcs_lua"]
        );
    }

    #[test]
    fn navigation_status_proof_tracks_clock_loss_and_recovery_with_live_sources() {
        let (commands, _) = mpsc::channel(4);
        let (overlay, _) = broadcast::channel(4);
        let runtime = crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
        let mut world = kiki_api::world_model::WorldModel::default();
        world.context.active("mission-one", Some("player-one"));
        world.update_from_telemetry(&Default::default());
        world.update_from_associated_lua(&Default::default());
        let read = |world: &kiki_api::world_model::WorldModel| {
            let request = json!({"capability_id":"query_f14_navigation_status","read_only":true,"arguments":{}});
            run_observed_read(&runtime, world, &request).unwrap()["observation"]["scopes"].clone()
        };
        world.observe_mission_clock(Some(0.0), Some(120.0));
        let current = read(&world);
        assert!(current["mission_clock"].is_string());
        world.observe_mission_clock(None, None);
        let lost = read(&world);
        world.observe_mission_clock(Some(0.0), Some(121.0));
        let recovered = read(&world);
        assert_ne!(current["mission_clock"], lost["mission_clock"]);
        assert_ne!(lost["mission_clock"], recovered["mission_clock"]);
        assert_ne!(current["mission_clock"], recovered["mission_clock"]);
        for source in ["dcs_bios", "dcs_lua"] {
            assert!(world.sources[source].connected);
            assert_eq!(current[source], lost[source]);
            assert_eq!(current[source], recovered[source]);
        }
    }

    #[test]
    fn observed_clock_read_preserves_value_and_distinguishes_recovery() {
        let (commands, _) = mpsc::channel(4);
        let (overlay, _) = broadcast::channel(4);
        let runtime = crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
        let mut world = kiki_api::world_model::WorldModel::default();
        world.context.active("mission-one", Some("player-one"));
        let request = json!({"capability_id":"query_mission_time","read_only":true,"arguments":{}});
        let missing = run_observed_read(&runtime, &world, &request).unwrap();
        assert_eq!(missing["data"]["status"], "unavailable");
        assert_eq!(
            missing["observation"]["binding"],
            serde_json::to_value(world.context.lifecycle.binding()).unwrap()
        );
        assert!(missing["observation"]["scopes"]["mission_clock"].is_string());
        world.observe_mission_clock_at(
            None,
            Some(3.5),
            std::time::Instant::now() - std::time::Duration::from_secs(30),
        );
        let stale = run_observed_read(&runtime, &world, &request).unwrap();
        assert_eq!(stale["data"], json!({"status":"stale","data":{}}));
        assert_ne!(
            stale["observation"]["scopes"],
            missing["observation"]["scopes"]
        );
        world.observe_mission_clock(None, Some(0.0));
        assert_eq!(
            run_read(&runtime, &world, &request).unwrap(),
            json!({"status":"partial","data":{"elapsed":0.0}})
        );
        world.observe_mission_clock(Some(0.0), Some(120.0));
        let current = run_observed_read(&runtime, &world, &request).unwrap();
        assert_eq!(
            current["data"],
            run_read(&runtime, &world, &request).unwrap()
        );
        assert_ne!(
            current["observation"]["scopes"]["mission_clock"],
            missing["observation"]["scopes"]["mission_clock"]
        );
    }

    #[test]
    fn mission_timer_tools_bind_clock_and_return_action_outcomes() {
        let (commands, _) = mpsc::channel(4);
        let (overlay, mut cards) = broadcast::channel(4);
        let mut world = kiki_api::world_model::WorldModel::default();
        world.context.active("mission-one", Some("player-one"));
        world.observe_mission_clock(Some(0.0), Some(1200.0));
        let mut runtime =
            crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
        let plays = crate::live_feedback::record(&mut runtime, true);
        let start = json!({"capability_id":"start_mission_timer", "read_only":false,
            "arguments":{"duration_seconds":300, "reminder":"check fuel"}, "trace_id":"trace"});
        let result = run_mutation(&world, &mut runtime, &start).unwrap();
        assert_eq!(result["status"], "started");
        assert_eq!(result["outcome"], "executed");
        assert_eq!(result["trace_id"], "trace");
        assert!(result.get("reminder").is_none());
        let id = result["timer_id"].as_str().unwrap().to_owned();
        world.observe_mission_clock(Some(0.0), Some(1499.0));
        assert!(world.pending_mission_timer_events.is_empty());
        world.observe_mission_clock(Some(0.0), Some(1503.0));
        assert_eq!(world.pending_mission_timer_events, vec![id.clone()]);
        world.observe_mission_clock(Some(0.0), Some(1504.0));
        assert_eq!(world.pending_mission_timer_events.len(), 1);
        let cancel = json!({"capability_id":"cancel_mission_timer", "read_only":false,
            "arguments":{"timer_id":id}, "trace_id":"trace"});
        assert_eq!(
            run_mutation(&world, &mut runtime, &cancel).unwrap()["status"],
            "not_found"
        );
        use crate::audio::SfxId;
        use kiki_core::contracts::{OverlayPayload, OverlayStatus};
        assert!(matches!(cards.try_recv(), Ok(OverlayPayload::CommsCard {
            intent, status: OverlayStatus::Executed, trace_id: Some(trace), ..
        }) if intent == "start_mission_timer" && trace == "trace"));
        assert!(matches!(cards.try_recv(), Ok(OverlayPayload::CommsCard {
            intent, status: OverlayStatus::Blocked, blocked_reason: Some(reason), ..
        }) if intent == "cancel_mission_timer" && reason == "not_found"));
        assert!(cards.try_recv().is_err());
        assert_eq!(
            *plays.lock(),
            [SfxId::EarconConfirmed, SfxId::EarconBlocked]
        );
    }

    #[test]
    fn flight_radio_presence_survives_conversion_and_withdrawal() {
        use kiki_dcs::vaicom::{vaicom_state_to_snapshot, VaicomState};
        let mut world = kiki_api::world_model::WorldModel::default();
        world.producer_context_enabled = true;
        world.context.active("mission", Some("pilot"));
        let mut capture = |chunk: Value| {
            let state: VaicomState = serde_json::from_value(json!({"chunk2":chunk})).unwrap();
            world.update_from_associated_vaicom(&vaicom_state_to_snapshot(&state));
            let comms = world.comms.as_ref().unwrap();
            let wire = serde_json::to_value(comms).unwrap();
            let value = flight_status(&world);
            let proof = world.context_snapshot().observation_validity["flight_fields"].clone();
            (value, wire, proof)
        };
        let (absent, original, first) = capture(json!({}));
        assert_eq!(absent, json!({"status":"unavailable","data":{}}));
        assert_eq!(original["radios"], json!([]));
        assert!(original.get("radios_observed").is_none());
        let (empty, wire, observed) = capture(json!({"radios":[]}));
        assert_eq!(wire, original);
        assert_eq!(empty["status"], "partial");
        assert_eq!(empty["data"]["readings"]["radios"], json!([]));
        assert_ne!(first, observed);
        let (full, wire, _) = capture(json!({"radios":[{"name":"sample","freq":1.0}]}));
        assert_eq!(
            full["data"]["readings"]["radios"],
            json!([{"name":"sample","frequency_mhz":1.0}])
        );
        assert_eq!(wire["radios"][0]["name"], "sample");
        let (missing, wire, withdrawn) = capture(json!({}));
        assert_eq!(missing, absent);
        assert_eq!(wire, original);
        assert_ne!(observed, withdrawn);
        let (_, _, restored) = capture(json!({"radios":[]}));
        assert_ne!(observed, restored);
        let (partial, _, _) = capture(json!({"airborne":false}));
        assert_eq!(partial["data"]["summary"]["airborne"], false);
        assert!(partial["data"]["readings"].get("radios").is_none());
        capture(json!({"radios":[]}));
        assert_eq!(world.observed_radios().unwrap().len(), 0);
        world
            .sources
            .get_mut(kiki_core::world_model_types::SOURCE_VAICOM_STATE)
            .unwrap()
            .stale = true;
        assert_eq!(flight_status(&world), json!({"status":"stale","data":{}}));
        world.withdraw_context(false);
        assert!(world.observed_radios().is_none());
    }

    #[test]
    fn airborne_inverts_current_wow_unless_vaicom_reports_it() {
        use kiki_core::world_model_types::SOURCE_DCS_BIOS;
        for on_ground in [true, false] {
            let mut world = kiki_api::world_model::WorldModel::default();
            let source = world.sources.get_mut(SOURCE_DCS_BIOS).unwrap();
            source.connected = true;
            source.stale = false;
            source.last_seen_at = Some(std::time::Instant::now());
            for key in ["EXT_WOW_NOSE", "EXT_WOW_LEFT", "EXT_WOW_RIGHT"] {
                world.snapshot_v2.bios.insert(
                    key.into(),
                    kiki_core::context_v2::ControlValue::Bool(on_ground),
                );
            }
            assert_eq!(
                flight_status(&world)["data"]["summary"]["airborne"],
                !on_ground
            );
            let mut snapshot = kiki_core::comms::VaicomSnapshot::default();
            snapshot.player.airborne = Some(on_ground);
            world.update_from_vaicom(&snapshot);
            assert_eq!(
                flight_status(&world)["data"]["summary"]["airborne"],
                on_ground
            );
        }
    }

    #[test]
    fn flight_disconnected_expired_source_is_unavailable() {
        use kiki_core::world_model_types::SOURCE_DCS_LUA;
        let mut world = kiki_api::world_model::WorldModel::default();
        world.snapshot_v2.lua.ias_kts = Some(0.0);
        let source = world.sources.get_mut(SOURCE_DCS_LUA).unwrap();
        source.connected = false;
        source.stale = true;
        source.last_seen_at = Some(std::time::Instant::now() - std::time::Duration::from_secs(60));
        assert_eq!(
            flight_status(&world),
            json!({"status":"unavailable","data":{}})
        );
    }

    #[test]
    fn cockpit_observed_read_retires_only_qualified_proof() {
        use kiki_core::control_catalog::ControlCatalog;
        use kiki_core::world_model_types::SOURCE_DCS_BIOS;
        let root = std::env::current_dir()
            .unwrap()
            .join("../../third_party/dcs-bios/Scripts/DCS-BIOS/doc/json");
        let controls = kiki_dcs::dcs_bios::load_aircraft_controls("F-14B", &root).unwrap();
        let catalog = kiki_dcs::dcs_bios::DcsControlCatalog::for_aircraft("F-14B", controls);
        let mut world = kiki_api::world_model::WorldModel::default();
        world.producer_context_enabled = true;
        world.context.active("mission", Some("pilot"));
        world.update_from_associated_vaicom(&kiki_core::comms::VaicomSnapshot {
            aircraft_id: Some("F-14B".into()),
            ..Default::default()
        });
        world.set_context_catalog(Some(catalog.cockpit_metadata().unwrap()));
        world.update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
            aircraft_type: Some("F-14B".into()),
            ..Default::default()
        });
        let gauges = serde_json::from_value(json!({
            "source":{"profile_fingerprint":"test","expected_aircraft":"F-14B","expected_dcs_version":"test","expected_sources":{},"observed_fingerprints":{},"exporter_matches":true,"aircraft_matches":true},"unavailable_reason":null,"outputs":[{
                "identifier":"PLT_WARN_LGEN","component_id":"test","output_index":0,"output_spec":{},"role":"lamp","role_status":"verified","raw":1,"export_fraction":null,"draw_argument":null,"argument_number":null,"reading":null,"categorical_state":"lamp_lit","units":null,"status":"source-derived-categorical","reason":"test"
            }]
        })).unwrap();
        assert!(world.update_from_bound_reconstructed_telemetry(
            &world.context.lifecycle.binding(),
            &Default::default(),
            gauges
        ));
        let (commands, _) = mpsc::channel(4);
        let (overlay, _) = broadcast::channel(4);
        let mut runtime =
            crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
        runtime.context_fence = Some(world.context.dispatch_fence.clone());
        let args = json!({"select":{"controls":[{"id":"PLT_WARN_LGEN","output_index":0}]}});
        let request = json!({"capability_id":"query_cockpit","read_only":true,"arguments":args});
        let read = |world: &kiki_api::world_model::WorldModel| {
            run_observed_read_with_validity(&runtime, world, &request).unwrap()
        };
        let fresh = read(&world);
        assert_eq!(fresh["data"]["status"], "current");
        assert_eq!(fresh["data"]["data"]["readings"][0]["value"], true);
        assert_eq!(fresh["observation"]["scopes"].as_object().unwrap().len(), 2);
        let binding = local_catalog(&runtime, &world)["binding"].clone();
        assert!(local_read(&runtime, &world, "query_cockpit", &args, &json!({})).is_none());
        assert!(local_read(&runtime, &world, "query_cockpit", &args, &binding).is_some());
        world.sources.get_mut(SOURCE_DCS_BIOS).unwrap().last_seen_at =
            Some(std::time::Instant::now() - std::time::Duration::from_secs(60));
        let expired = read(&world);
        assert_eq!(expired["data"], json!({"status":"stale","data":{}}));
        assert_ne!(
            fresh["observation"]["scopes"][SOURCE_DCS_BIOS],
            expired["observation"]["scopes"][SOURCE_DCS_BIOS]
        );
        world.expire_gauges();
        let cleared = read(&world);
        assert_eq!(cleared["data"], json!({"status":"unavailable","data":{}}));
        assert_ne!(
            expired["observation"]["scopes"]["profile"],
            cleared["observation"]["scopes"]["profile"]
        );
        assert_eq!(
            expired["observation"]["scopes"][SOURCE_DCS_BIOS],
            cleared["observation"]["scopes"][SOURCE_DCS_BIOS]
        );
    }

    #[test]
    fn flight_observed_proof_tracks_expiry_disconnect_and_recovery() {
        use kiki_core::world_model_types::SOURCE_VAICOM_STATE;
        let (commands, _) = mpsc::channel(4);
        let (overlay, _) = broadcast::channel(4);
        let mut world = kiki_api::world_model::WorldModel::default();
        world.context.active("mission", Some("pilot"));
        let capture = kiki_core::comms::VaicomSnapshot {
            radios_observed: true,
            ..Default::default()
        };
        world.update_from_vaicom(&capture);
        let runtime = crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
        let request = json!({"capability_id":"query_flight_state","read_only":true,"arguments":{}});
        let read = |world: &kiki_api::world_model::WorldModel| {
            run_observed_read_with_validity(&runtime, world, &request).unwrap()
        };
        let fresh = read(&world);
        assert_eq!(fresh["data"]["status"], "partial");
        assert_eq!(fresh["data"]["data"]["readings"]["radios"], json!([]));
        let scopes = fresh["observation"]["scopes"].as_object().unwrap();
        assert_eq!(scopes.len(), 4);
        for name in ["dcs_bios", "dcs_lua", "vaicom_state", "flight_fields"] {
            assert!(scopes.contains_key(name));
        }
        world
            .sources
            .get_mut(SOURCE_VAICOM_STATE)
            .unwrap()
            .last_seen_at = Some(std::time::Instant::now() - std::time::Duration::from_secs(60));
        let stale = read(&world);
        assert_eq!(stale["data"], json!({"status":"stale","data":{}}));
        assert_ne!(
            fresh["observation"]["scopes"][SOURCE_VAICOM_STATE],
            stale["observation"]["scopes"][SOURCE_VAICOM_STATE]
        );
        world
            .sources
            .get_mut(SOURCE_VAICOM_STATE)
            .unwrap()
            .connected = false;
        let disconnected = read(&world);
        assert_eq!(
            disconnected["data"],
            json!({"status":"unavailable","data":{}})
        );
        assert_ne!(
            stale["observation"]["scopes"][SOURCE_VAICOM_STATE],
            disconnected["observation"]["scopes"][SOURCE_VAICOM_STATE]
        );
        world.update_from_vaicom(&capture);
        let recovered = read(&world);
        assert_eq!(recovered["data"]["status"], "partial");
        assert_ne!(
            disconnected["observation"]["scopes"][SOURCE_VAICOM_STATE],
            recovered["observation"]["scopes"][SOURCE_VAICOM_STATE]
        );
        world.update_from_vaicom(&capture);
        assert_eq!(
            recovered["observation"]["scopes"],
            read(&world)["observation"]["scopes"]
        );
    }

    #[test]
    fn flight_radio_frequency_validity_retires_actual_read_proof() {
        use kiki_core::context_v2::ControlValue;
        use kiki_core::world_model_types::SOURCE_DCS_LUA;
        let mut world = kiki_api::world_model::WorldModel::default();
        world.context.active("mission", Some("pilot"));
        world.update_from_telemetry(&std::collections::HashMap::from([(
            "PLT_GUN_RATE_HIGH".into(),
            ControlValue::Bool(true),
        )]));
        let lua = &mut world.snapshot_v2.lua;
        lua.altitude_ft = Some(1.0);
        lua.ias_kts = Some(2.0);
        lua.fuel_internal_kg = Some(3.0);
        lua.fuel_external_kg = Some(4.0);
        lua.magnetic_heading_deg = Some(5.0);
        let source = world.sources.get_mut(SOURCE_DCS_LUA).unwrap();
        source.connected = true;
        source.stale = false;
        source.last_seen_at = Some(std::time::Instant::now());
        let mut capture = kiki_core::comms::VaicomSnapshot {
            radios_observed: true,
            radios: vec![kiki_core::comms::CommsRadio {
                name: "UHF".into(),
                frequency_mhz: 250.0,
                modulation: None,
                volume: None,
                guard: None,
                intercom: None,
                device_id: None,
            }],
            ..Default::default()
        };
        capture.player.airborne = Some(false);
        world.update_from_vaicom(&capture);
        let (commands, _) = mpsc::channel(4);
        let (overlay, _) = broadcast::channel(4);
        let runtime = crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
        let request = json!({"capability_id":"query_flight_state","read_only":true,"arguments":{}});
        let read = |world: &kiki_api::world_model::WorldModel| {
            run_observed_read_with_validity(&runtime, world, &request).unwrap()
        };
        let current = read(&world);
        assert_eq!(current["data"]["status"], "current");
        capture.radios[0].frequency_mhz = 0.0;
        world.update_from_vaicom(&capture);
        let partial = read(&world);
        assert_eq!(partial["data"]["status"], "partial");
        assert!(partial["data"]["data"]["readings"]["radios"][0]
            .get("frequency_mhz")
            .is_none());
        assert_ne!(
            current["observation"]["scopes"]["flight_fields"],
            partial["observation"]["scopes"]["flight_fields"]
        );
        capture.radios[0].frequency_mhz = 250.0;
        world.update_from_vaicom(&capture);
        let recovered = read(&world);
        assert_eq!(recovered["data"]["status"], "current");
        assert_ne!(
            partial["observation"]["scopes"]["flight_fields"],
            recovered["observation"]["scopes"]["flight_fields"]
        );
    }

    #[test]
    fn flight_expiry_requires_observed_fields() {
        use kiki_core::world_model_types::{SOURCE_DCS_BIOS, SOURCE_DCS_LUA, SOURCE_VAICOM_STATE};
        let mut world = kiki_api::world_model::WorldModel::default();
        world.update_from_vaicom(&Default::default());
        for id in [SOURCE_VAICOM_STATE, SOURCE_DCS_LUA, SOURCE_DCS_BIOS] {
            let source = world.sources.get_mut(id).unwrap();
            source.connected = true;
            source.last_seen_at =
                Some(std::time::Instant::now() - std::time::Duration::from_secs(60));
            assert_eq!(flight_status(&world)["status"], "unavailable", "{id}");
        }
        world.snapshot_v2.lua.ias_kts = Some(0.0);
        assert_eq!(flight_status(&world)["status"], "stale");
        world.snapshot_v2.lua.ias_kts = None;
        for key in ["EXT_WOW_NOSE", "EXT_WOW_LEFT", "EXT_WOW_RIGHT"] {
            world
                .snapshot_v2
                .bios
                .insert(key.into(), kiki_core::context_v2::ControlValue::Bool(true));
        }
        assert_eq!(flight_status(&world)["status"], "stale");
        world.snapshot_v2.bios.clear();
        let mut snapshot = kiki_core::comms::VaicomSnapshot::default();
        snapshot.player.airborne = Some(false);
        world.update_from_vaicom(&snapshot);
        world.sources.get_mut(SOURCE_VAICOM_STATE).unwrap().stale = true;
        assert_eq!(flight_status(&world)["status"], "stale");
        world.update_from_vaicom(&Default::default());
        world.sources.get_mut(SOURCE_VAICOM_STATE).unwrap().stale = true;
        assert_eq!(flight_status(&world)["status"], "unavailable");
    }

    #[test]
    fn flight_summary_distinguishes_valid_zero_false_and_stale_sources() {
        use kiki_core::world_model_types::{SOURCE_DCS_LUA, SOURCE_VAICOM_STATE};
        let mut world = kiki_api::world_model::WorldModel::default();
        let mut comms = kiki_api::world_model::CommsState::default();
        comms.player.airborne = Some(false);
        world.comms = Some(comms);
        world.snapshot_v2.lua.magnetic_heading_deg = Some(0.0);
        world.snapshot_v2.lua.ias_kts = Some(0.0);
        let missing = flight_status(&world);
        assert_eq!(missing["status"], "unavailable");
        assert!(missing["data"]["summary"]["phase"].is_null());
        for id in [SOURCE_DCS_LUA, SOURCE_VAICOM_STATE] {
            let source = world.sources.get_mut(id).unwrap();
            source.connected = true;
            source.stale = false;
            source.last_seen_at = Some(std::time::Instant::now());
        }
        let current = flight_status(&world);
        assert_eq!(current["data"]["summary"]["airborne"], false);
        assert_eq!(current["data"]["readings"]["magnetic_heading_deg"], 0.0);
        assert_eq!(current["data"]["readings"]["ias_kts"], 0.0);
        assert!(current["data"]["summary"]["power_state"].is_null());
    }

    #[test]
    fn local_catalog_and_invocations_share_binding_and_aircraft_guards() {
        let (commands, _) = mpsc::channel(4);
        let (overlay, _) = broadcast::channel(4);
        let mut world = kiki_api::world_model::WorldModel::default();
        world.context.active("mission-one", Some("player-one"));
        world.producer_context_enabled = true;
        world.update_from_associated_vaicom(&kiki_core::comms::VaicomSnapshot {
            aircraft_id: Some("F-14B".into()),
            ..Default::default()
        });
        world.set_context_catalog(Some(Arc::new(
            kiki_core::cockpit_metadata::CockpitCatalog::new("F-14B".into(), "test".into(), vec![])
                .unwrap(),
        )));
        world.update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
            aircraft_type: Some("F-14B".into()),
            ..Default::default()
        });
        let mut runtime =
            crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
        runtime.context_fence = Some(world.context.dispatch_fence.clone());
        let catalog = local_catalog(&runtime, &world);
        assert_eq!(catalog["tools"].as_array().unwrap().len(), 16);
        let binding = &catalog["binding"];
        let reads: Vec<_> = catalog["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["readOnly"] == true)
            .collect();
        assert_eq!(reads.len(), 11);
        let fixture: Value =
            serde_json::from_str(include_str!("../../../test-data/core-clock-replay.json"))
                .unwrap();
        for tool in reads {
            let name = tool["id"].as_str().unwrap();
            let published = fixture["publication"]["capabilities"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["id"] == name)
                .unwrap();
            assert_eq!(tool["tool"]["parameters"], published["tool"]["parameters"]);
            let args = match name {
                "query_cockpit" => json!({"select":{"search":"sample","seat":null}}),
                "query_navigation" => json!({"select":"ownship","reference_ids":[]}),
                "query_mission" => json!({"section":"summary","cursor":null}),
                "query_radio_history"
                | "query_mission_time"
                | "query_flight_state"
                | "query_checklist_status"
                | "query_f14_display_status"
                | "query_f14_stores"
                | "list_f14_navigation_points"
                | "query_f14_navigation_status" => json!({}),
                _ => panic!("unmapped read {name}"),
            };
            let shared = run_observed_read_with_validity(
                &runtime,
                &world,
                &json!({"capability_id":name,"read_only":true,"arguments":args}),
            )
            .unwrap();
            let direct = local_read(&runtime, &world, name, &args, binding);
            let supervised = local_observed_read(&runtime, &world, name, &args, binding);
            assert_eq!(
                direct.as_ref(),
                supervised.as_ref().map(|v| &v["data"]),
                "{name}"
            );
            assert_eq!(direct.as_ref(), shared.get("data"), "{name}");
            if let Some(value) = direct {
                assert_eq!(value.as_object().unwrap().len(), 2, "{name}");
                assert!(value["data"].is_object());
                assert_eq!(shared["observation"], supervised.unwrap()["observation"]);
            } else {
                panic!("unexpected call failure for {name}");
            }
            assert!(local_read(&runtime, &world, name, &json!({"extra":1}), binding).is_none());
        }
        for name in [
            "query_f14_display_status",
            "query_f14_stores",
            "list_f14_navigation_points",
            "query_f14_navigation_status",
        ] {
            assert!(catalog["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["id"] == name));
            assert!(local_read(&runtime, &world, name, &json!({}), binding).is_some());
            assert!(local_read(&runtime, &world, name, &json!({"extra":1}), binding).is_none());
        }
        assert!(local_call(
            &mut runtime,
            &world,
            "query_f14_display_status",
            &json!({}),
            binding,
            None
        )
        .is_none());
        assert!(local_read(&runtime, &world, "execute_checklist", &json!({}), binding).is_none());
        assert!(local_call(
            &mut runtime,
            &world,
            "execute_checklist",
            &json!({"intent":"CHK.STARTUP","action":"invalid"}),
            binding,
            None
        )
        .is_none());
        world.context.player_changed(Some("player-two"));
        assert!(local_read(
            &runtime,
            &world,
            "query_f14_display_status",
            &json!({}),
            binding
        )
        .is_none());
        let updated = local_catalog(&runtime, &world);
        world.context.active("mission-two", Some("player-two"));
        assert!(local_read(
            &runtime,
            &world,
            "query_f14_display_status",
            &json!({}),
            &updated["binding"]
        )
        .is_none());
    }
    async fn request(
        addr: std::net::SocketAddr,
        method: &str,
        path: &str,
        payload: Value,
    ) -> (u16, Value) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpStream;
        let mut socket = TcpStream::connect(addr).await.unwrap();
        let body = if method == "GET" {
            String::new()
        } else {
            payload.to_string()
        };
        socket.write_all(format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer fixture-secret\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).await.unwrap();
        let status = response[9..12].parse().unwrap();
        let body = response.split_once("\r\n\r\n").unwrap().1;
        (status, serde_json::from_str(body).unwrap())
    }

    fn observe_steering(world: &mut kiki_api::world_model::WorldModel, selector: u16) {
        use kiki_api::world_model::{observations::ObservationTime, SOURCE_DCS_BIOS};
        use kiki_core::context_v2::ControlValue;
        use std::collections::HashMap;
        let time = ObservationTime::now();
        let source = world.sources.get_mut(SOURCE_DCS_BIOS).unwrap();
        source.connected = true;
        source.stale = false;
        source.last_seen_at = Some(time.instant);
        let values = HashMap::from([
            ("PLT_HUD_MODE".into(), ControlValue::Str("2".into())),
            ("PLT_STEER_MODE".into(), ControlValue::Str("2".into())),
            ("RIO_TID_MODE_DEST".into(), ControlValue::Integer(selector)),
        ]);
        let names: Vec<String> = values.keys().cloned().collect();
        world.observe_f14_bios(&values, &names, time);
    }

    async fn check_steering_and_checklist(
        addr: std::net::SocketAddr,
        world: &tokio::sync::RwLock<kiki_api::world_model::WorldModel>,
        binding: &Value,
        queued_commands: &mut mpsc::Receiver<kiki_dcs::dcs_lua::protocol::DcsCommand>,
        feedback: &mut broadcast::Receiver<kiki_core::contracts::OverlayPayload>,
    ) {
        async fn tool_call(
            binary: Option<&str>,
            addr: std::net::SocketAddr,
            binding: &Value,
            name: &str,
            args: Value,
        ) -> Value {
            let Some(binary) = binary else {
                let (status, result) = request(
                    addr,
                    "POST",
                    "/v1/tools/call",
                    json!({"name":name, "arguments":args, "binding":binding}),
                )
                .await;
                assert_eq!(status, 200, "{name}: {result}");
                return result;
            };
            let binary = binary.to_owned();
            let name = name.to_owned();
            let output = tokio::task::spawn_blocking(move || {
                std::process::Command::new(binary)
                    .env("KIKI_IPC_TOKEN", "fixture-secret")
                    .args([
                        "--port",
                        &addr.port().to_string(),
                        "tool",
                        "call",
                        &name,
                        "--args",
                        &args.to_string(),
                    ])
                    .output()
                    .unwrap()
            })
            .await
            .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            serde_json::from_slice(&output.stdout).unwrap()
        }
        let cli_binary = std::env::var("KIKI_TEST_CLI_BINARY").ok();
        let mut clients = vec![None];
        if let Some(path) = cli_binary.as_deref() {
            clients.push(Some(path));
        }
        for binary in clients {
            observe_steering(&mut *world.write().await, 0);
            let before = tool_call(
                binary,
                addr,
                binding,
                "query_f14_navigation_status",
                json!({}),
            )
            .await;
            assert_eq!(before["data"]["steering"]["destination"], "WAY PT 1");
            assert!(
                queued_commands.try_recv().is_err(),
                "read must not send a command"
            );
            let action = tool_call(
                binary,
                addr,
                binding,
                "execute_jester",
                json!({"intent":"JESTER.NAV_WPT_NEXT"}),
            )
            .await;
            assert_eq!(action["outcome"], "queued");
            assert_eq!(action["executed"], true);
            let command = queued_commands
                .try_recv()
                .expect("explicit change dispatches once");
            let kiki_dcs::dcs_lua::protocol::DcsCommand::Bound {
                expected_context,
                command,
            } = command
            else {
                panic!("expected a player-bound DCS command");
            };
            assert_eq!(
                expected_context,
                world.read().await.context.lifecycle.binding()
            );
            let kiki_dcs::dcs_lua::protocol::DcsCommand::JesterCommand { payload, .. } = *command
            else {
                panic!("expected the Jester waypoint command");
            };
            assert_eq!(payload.intent_id.as_deref(), Some("JESTER.NAV_WPT_NEXT"));
            assert!(
                queued_commands.try_recv().is_err(),
                "one explicit request produces one command"
            );
            let before_observation = tool_call(
                binary,
                addr,
                binding,
                "query_f14_navigation_status",
                json!({}),
            )
            .await;
            assert_eq!(
                before_observation["data"]["steering"]["destination"], "WAY PT 1",
                "queue receipt must not change observation"
            );
            observe_steering(&mut *world.write().await, 1);
            let after = tool_call(
                binary,
                addr,
                binding,
                "query_f14_navigation_status",
                json!({}),
            )
            .await;
            assert_eq!(after["data"]["steering"]["destination"], "WAY PT 2");
            for action in ["start", "abort"] {
                let result = tool_call(
                    binary,
                    addr,
                    binding,
                    "execute_checklist",
                    json!({"intent":"CHK.STARTUP","action":action}),
                )
                .await;
                assert_eq!(result["executed"], true, "{action}: {result}");
                assert!(feedback.try_recv().is_ok());
            }
            while feedback.try_recv().is_ok() {}
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn http_fixture_serves_f14_tools_and_preserves_mutation_guards() {
        use tokio::net::TcpListener;
        use tokio::sync::RwLock;
        let (commands, mut queued_commands) = mpsc::channel(4);
        let (overlay, mut feedback) = broadcast::channel(16);
        let mut model = kiki_api::world_model::WorldModel::default();
        model.context.active("mission-one", Some("player-one"));
        model.producer_context_enabled = true;
        model.update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
            aircraft_type: Some("F-14B".into()),
            ..Default::default()
        });
        observe_steering(&mut model, 0);
        let mut core = crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
        core.context_fence = Some(model.context.dispatch_fence.clone());
        let world = Arc::new(RwLock::new(model));
        let runtime = Arc::new(RwLock::new(core));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (shutdown, stop) = broadcast::channel(1);
        let server = tokio::spawn(kiki_api::server::serve_http_listener(
            listener,
            runtime,
            world.clone(),
            kiki_api::StreamBroadcaster::new(
                Box::new(kiki_dcs::dcs_bios::DcsBiosParser::new()),
                "F-14B".into(),
                Box::new(kiki_dcs::dcs_bios::DcsControlCatalog::new(
                    Default::default(),
                )),
            ),
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
            stop,
            Some(Arc::from("fixture-secret")),
        ));
        let (status, catalog) = request(addr, "GET", "/v1/tools", json!(null)).await;
        assert_eq!(status, 200);
        let binding = catalog["binding"].clone();
        check_steering_and_checklist(addr, &world, &binding, &mut queued_commands, &mut feedback)
            .await;
        for name in [
            "query_f14_display_status",
            "list_f14_navigation_points",
            "query_f14_navigation_status",
        ] {
            assert!(catalog["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["id"] == name));
            let (status, result) = request(
                addr,
                "POST",
                "/v1/tools/call",
                json!({"name":name,"arguments":{},"binding":binding}),
            )
            .await;
            assert_eq!(status, 200, "{name}: {result}");
            assert!(result.is_object());
        }
        let guard = world.write().await;
        let pending_binding = binding.clone();
        let pending = tokio::spawn(async move {
            request(
                addr,
                "POST",
                "/v1/tools/call",
                json!({"name":"query_f14_display_status","arguments":{},"binding":pending_binding}),
            )
            .await
        });
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        assert!(!pending.is_finished());
        drop(guard);
        assert_eq!(pending.await.unwrap().0, 200);
        let initial_checklist_token =
            world.read().await.context_snapshot().observation_validity["checklist"].clone();
        let (status, result) = request(addr,"POST","/v1/tools/call",json!({"name":"execute_checklist","arguments":{"intent":"CHK.LANDING","action":"start"},"binding":binding})).await;
        assert_eq!(status, 200, "{result}");
        assert_eq!(result["executed"], true);
        assert_eq!(result["checklist"]["current_step"], "Fuel state — CHECK");
        assert_eq!(result["checklist"]["step_index"], 0);
        assert!(result["checklist"]["session_id"].is_string());
        let (read_status, readout) = request(
            addr,
            "POST",
            "/v1/tools/call",
            json!({"name":"query_checklist_status","arguments":{},"binding":binding}),
        )
        .await;
        assert_eq!(read_status, 200);
        assert_eq!(
            readout["data"]["current_step"],
            result["checklist"]["current_step"]
        );
        assert_eq!(
            readout["data"]["step_index"],
            result["checklist"]["step_index"]
        );
        assert_eq!(
            readout["data"]["session_id"],
            result["checklist"]["session_id"]
        );
        let (status, observed) = request(addr, "POST", "/v1/tools/call",
            json!({"name":"query_checklist_status","arguments":{},"binding":binding,"include_observation":true})).await;
        assert_eq!(status, 200);
        let validity = world.read().await.context_snapshot().observation_validity;
        assert_ne!(initial_checklist_token, validity["checklist"]);
        assert_eq!(observed["data"], readout);
        assert_eq!(
            observed["observation"]["scopes"],
            json!({"checklist":validity["checklist"]})
        );

        assert!(feedback.try_recv().is_ok());
        let (status, _) = request(addr,"POST","/v1/tools/call",json!({"name":"execute_checklist","arguments":{"intent":"CHK.LANDING","action":"bad"},"binding":binding})).await;
        assert_eq!(status, 409);
        assert!(feedback.try_recv().is_err());
        let mut guard = world.write().await;
        let pending_binding = binding.clone();
        let pending = tokio::spawn(async move {
            request(addr, "POST", "/v1/tools/call", json!({"name":"execute_checklist","arguments":{"intent":"CHK.LANDING","action":"advance"},"binding":pending_binding})).await
        });
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        assert!(!pending.is_finished());
        guard.context.player_changed(Some("player-two"));
        drop(guard);
        let (status, _) = pending.await.unwrap();
        assert_eq!(status, 409);
        assert!(feedback.try_recv().is_err());
        let (_, catalog) = request(addr, "GET", "/v1/tools", json!(null)).await;
        let (status, readout) = request(
            addr,
            "POST",
            "/v1/tools/call",
            json!({"name":"query_checklist_status","arguments":{},"binding":catalog["binding"]}),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(
            readout,
            json!({"status":"current","data":{"status":"inactive"}})
        );

        world
            .write()
            .await
            .context
            .active("mission-two", Some("player-two"));
        let (status, _) = request(
            addr,
            "POST",
            "/v1/tools/call",
            json!({"name":"query_f14_display_status","arguments":{},"binding":catalog["binding"]}),
        )
        .await;
        assert_eq!(status, 409);
        let _ = shutdown.send(());
        server.await.unwrap();
    }
}
