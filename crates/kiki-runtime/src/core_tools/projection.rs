//! Public query results. Transport evidence stays on the enclosing observed read.
use kiki_api::world_model::{LuaSamples, NavigationEvidence, NavigationQualification};
use kiki_core::mission_context::QueryResult;
use serde_json::{json, Value};

fn prune(value: &mut Value) -> bool {
    match value {
        Value::Null => false,
        Value::Object(fields) => {
            fields.retain(|_, v| prune(v));
            !fields.is_empty()
        }
        Value::Array(items) => {
            items.retain_mut(prune);
            true
        }
        _ => true,
    }
}

pub(super) fn result(mut data: Value, complete: bool, expired: bool) -> Value {
    let status = if !prune(&mut data) {
        return json!({"status":if expired {"stale"} else {"unavailable"},"data":{}});
    } else if complete {
        "current"
    } else {
        "partial"
    };
    json!({"status":status,"data":data})
}

pub(super) fn clock(sample: Result<LuaSamples, &str>) -> Value {
    let s = match sample {
        Ok(s) => s,
        Err(reason) => return result(json!({}), false, reason == "stale"),
    };
    let data = json!({"elapsed":s.elapsed_s.value,"local_date":s.local_date.value,
        "local":s.local_time.value,"zulu_date":s.utc_date.value,"zulu":s.utc_time.value});
    let complete = data.as_object().unwrap().values().all(|v| !v.is_null());
    result(data, complete, false)
}

pub(super) fn page(
    page: QueryResult,
    args: &Value,
    verified_empty: bool,
    expired: bool,
    truncated_current: bool,
) -> Option<Value> {
    if page.error.is_some() {
        return None;
    }
    let partial_geometry = page.status == "unavailable"
        && args["select"] == "relative_geometry"
        && page
            .data
            .as_ref()
            .is_some_and(|data| data["kind"] == "navigation");
    match page.status.as_str() {
        "unavailable" if partial_geometry => {}
        "unavailable" | "stale" => {
            return Some(result(json!({}), false, expired || page.status == "stale"))
        }
        "ok" | "partial" | "no_match" => {}
        _ => return None,
    }
    let mut data = page.data?;
    let mut complete = !partial_geometry
        && page.status != "partial"
        && page.omitted_count == 0
        && page.next_cursor.is_none();
    if data["kind"] == "navigation"
        && matches!(
            args["select"].as_str(),
            Some("references" | "relative_geometry")
        )
        && !verified_empty
        && data["references"].as_array().is_some_and(Vec::is_empty)
    {
        data.as_object_mut()?.remove("references");
        if data["geometry"].as_array().is_some_and(Vec::is_empty) {
            data.as_object_mut()?.remove("geometry");
        }
        let ownship = args["select"] == "relative_geometry"
            && (data["ownship"]["position"].is_object()
                || data["ownship"]["magnetic_heading_deg"].is_number());
        let geometry = data["geometry"].as_array().is_some_and(|v| !v.is_empty());
        if !ownship && !geometry && !truncated_current {
            return Some(result(json!({}), false, expired));
        }
        complete = false;
    }
    match data["kind"].as_str()? {
        "mission" if data["section"] == "summary" => {
            complete &= ["title", "theatre", "multiplayer"]
                .iter()
                .all(|k| !data[*k].is_null());
        }
        "navigation" if partial_geometry => {
            // The producer qualifies these independently of the requested calculation.
            let own = &data["ownship"];
            let observed = own["position"].is_object() || own["magnetic_heading_deg"].is_number();
            let references = data["references"]
                .as_array()
                .filter(|rows| verified_empty || !rows.is_empty());
            if !observed && references.is_none() && !truncated_current {
                return Some(result(json!({}), false, expired));
            }
            data = json!({"kind":"navigation", "references":references,
                "ownship":observed.then_some(own)});
        }
        "navigation" if args["select"] == "ownship" => {
            let own = &data["ownship"];
            data = json!({"kind":"navigation","ownship":{"position":own["position"],"magnetic_heading_deg":own["magnetic_heading_deg"]}});
        }
        "navigation" if args["select"] == "references" => {
            data.as_object_mut()?.remove("geometry");
        }
        "radio"
            if data["records"].as_array().is_some_and(Vec::is_empty)
                && data["coverage"].as_array().is_some_and(|v| !v.is_empty()) =>
        {
            return Some(result(json!({}), false, false));
        }
        "cockpit" => {
            let rows = data["readings"].as_array()?;
            if !rows.is_empty() && rows.iter().all(|r| r["value"].is_null()) {
                return Some(result(json!({}), false, false));
            }
            complete &= rows.iter().all(|r| !r["value"].is_null());
        }
        _ => {}
    }
    data["limitations"] = json!(page.limitations);
    data["omitted_count"] = json!(page.omitted_count);
    data["next_cursor"] = json!(page.next_cursor);
    Some(result(data, complete, false))
}

#[cfg(test)]
pub(super) fn display(data: Value) -> Value {
    use kiki_api::world_model::{DisplayEvidence, DisplayQualification};
    display_qualified(
        data,
        DisplayQualification {
            wcs: DisplayEvidence::Current,
            tid: DisplayEvidence::Current,
        },
    )
}

pub(super) fn display_qualified(
    mut data: Value,
    qualification: kiki_api::world_model::DisplayQualification,
) -> Value {
    use kiki_api::world_model::DisplayEvidence;
    let expired = qualification.wcs == DisplayEvidence::Expired
        || qualification.tid == DisplayEvidence::Expired;
    for (name, evidence) in [("wcs", qualification.wcs), ("tid", qualification.tid)] {
        if matches!(
            evidence,
            DisplayEvidence::Expired | DisplayEvidence::Disqualified
        ) {
            data.as_object_mut().unwrap().remove(name);
        }
    }
    let available = |group: &Value| {
        matches!(
            group["availability"].as_str(),
            Some("available" | "all_off")
        )
    };
    let count = data
        .as_object()
        .unwrap()
        .values()
        .filter(|g| available(g))
        .count();
    let observed_failure = data["tid"]["availability"] == "unavailable"
        && data["tid"]["capture_sequence"].is_u64()
        && data["tid"]["observed_at_ms"].is_u64();
    if count == 0
        && !observed_failure
        && !data
            .as_object()
            .unwrap()
            .values()
            .any(|g| g["availability"] == "conflicting")
    {
        return result(json!({}), false, expired);
    }
    let complete = count == 2
        && matches!(data["tid"]["context"].as_str(), Some(context) if context != "unknown");
    result(data, complete, false)
}

pub(super) fn points(data: Value) -> Value {
    if data["availability"] != "available" {
        return result(json!({}), false, false);
    }
    let complete = data["cockpit_readout_availability"] == "available"
        && data["slots"].as_array().is_some_and(|slots| {
            slots.iter().all(|s| {
                matches!(
                    s["mission"]["availability"].as_str(),
                    Some("available" | "absent")
                ) && s["cockpit"]["state_observed_at_ms"].is_u64()
                    && (s["cockpit"]["state"] == "blank" || s["cockpit"]["coordinate"].is_object())
            })
        });
    result(data, complete, false)
}

pub(super) fn navigation(mut data: Value, qualification: NavigationQualification) -> Value {
    if qualification.mode != NavigationEvidence::Current {
        if let Some(ins) = data["ins"].as_object_mut() {
            for field in [
                "tid_mode",
                "tid_alignment_visible",
                "tid_mode_source",
                "tid_mode_observed_at",
                "tid_mode_availability",
            ] {
                ins.remove(field);
            }
        }
    }
    if qualification.entry != NavigationEvidence::Current {
        data["jester_entry"] = Value::Null;
    }
    let ins = &data["ins"];
    let numbers = ["selector", "ready", "stby"].map(|k| ins[k]["value"].is_number());
    let entry = data["jester_entry"]["latest_observation"].is_object();
    let steering = &data["steering"];
    let fields = [
        "source_observed_at_ms",
        "distance",
        "tas",
        "gs",
        "wind_speed",
        "wind_direction",
    ]
    .map(|k| !steering[k].is_null());
    let mode = ins["tid_mode_availability"] == "available" && ins["tid_mode"].is_string();
    let tuning = &steering["tacan"];
    let target = match steering["source"].as_str() {
        Some("dest") => {
            steering["destination_observed_at_ms"].is_number()
                && steering["destination_selector"].is_string()
        }
        Some("tacan") => {
            tuning["channel"].is_number()
                && tuning["band"].is_string()
                && tuning["mode"].is_string()
        }
        _ => false,
    };
    let timing = steering["arrival"] == "overhead"
        || steering["gs"]["value"].as_f64() == Some(0.0)
        || (steering["source"] == "tacan" && tuning["mode"] == "aa")
        || steering["estimate"].is_object();
    let alignment = !matches!(ins["selector"]["value"].as_u64(), Some(1 | 2))
        || matches!(
            ins["alignment"].as_str(),
            Some("aligning" | "completion_indicated")
        );
    let complete = numbers.iter().all(|v| *v)
        && alignment
        && mode
        && entry
        && matches!(
            data["jester_entry"]["state"].as_str(),
            Some("not_observed" | "in_progress_inferred" | "procedure_end_inferred")
        )
        && fields.iter().all(|v| *v)
        && target
        && timing;
    if !numbers.contains(&true) && !mode && ins["tid_mode_observed_at"].is_null() {
        data["ins"] = Value::Null;
    }
    if !entry {
        data["jester_entry"] = Value::Null;
    }
    if !fields.contains(&true)
        && ["destination_observed_at_ms", "arrival", "estimate", "tacan"]
            .iter()
            .all(|k| data["steering"][*k].is_null())
    {
        data["steering"] = Value::Null;
    }
    result(
        data,
        complete,
        qualification.mode == NavigationEvidence::Expired
            || qualification.entry == NavigationEvidence::Expired,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn navigation(data: Value) -> Value {
        super::navigation(
            data,
            NavigationQualification {
                mode: NavigationEvidence::Current,
                entry: NavigationEvidence::Current,
            },
        )
    }

    fn page(input: QueryResult, args: &Value) -> Option<Value> {
        super::page(input, args, false, false, false)
    }

    #[test]
    fn navigation_unverified_empty_does_not_mask_expiry_or_leak_arrays() {
        let input = sample(
            "partial",
            json!({"kind":"navigation", "ownship":null,
            "references":[], "geometry":[]}),
        );
        let refs = json!({"select":"references"});
        assert_eq!(
            super::page(input.clone(), &refs, false, false, false).unwrap(),
            json!({"status":"unavailable", "data":{}})
        );
        assert_eq!(
            super::page(input.clone(), &refs, false, true, false).unwrap(),
            json!({"status":"stale", "data":{}})
        );
    }

    #[test]
    fn truncated_current_geometry_without_ownship_retains_partial_evidence() {
        let mut input = sample(
            "unavailable",
            json!({"kind":"navigation", "ownship":null,
            "references":[], "geometry":[]}),
        );
        input.omitted_count = 1;
        input.limitations.push("limit".into());
        let output = super::page(
            input,
            &json!({"select":"relative_geometry"}),
            false,
            false,
            true,
        )
        .unwrap();
        assert_eq!(output["status"], "partial");
        assert_eq!(output["data"]["omitted_count"], 1);
        assert_eq!(output["data"]["limitations"], json!(["limit"]));
        assert!(output["data"].get("references").is_none());
        assert!(output["data"].get("geometry").is_none());
    }

    #[test]
    fn relative_geometry_does_not_expose_unverified_empty_arrays() {
        let mut geometry = sample(
            "partial",
            json!({"kind":"navigation", "ownship":null,
            "references":[], "geometry":[]}),
        );
        geometry.data.as_mut().unwrap()["ownship"] =
            json!({"position":{"latitude_deg":0.0,"longitude_deg":0.0}});
        geometry.omitted_count = 1;
        let output = super::page(
            geometry,
            &json!({"select":"relative_geometry"}),
            false,
            true,
            false,
        )
        .unwrap();
        assert_eq!(output["status"], "partial");
        assert!(output["data"]["ownship"]["position"].is_object());
        assert!(output["data"].get("references").is_none());
        assert!(output["data"].get("geometry").is_none());
        assert_eq!(output["data"]["omitted_count"], 1);
    }

    #[test]
    fn navigation_keeps_verified_empty_and_observed_rows_and_geometry() {
        let args = json!({"select":"relative_geometry"});
        let mut input = sample(
            "partial",
            json!({"kind":"navigation",
            "ownship":{"position":{"latitude_deg":0.0,"longitude_deg":0.0}},
            "references":[],"geometry":[]}),
        );
        let verified = super::page(input.clone(), &args, true, false, false).unwrap();
        assert_eq!(verified["data"]["references"], json!([]));
        assert_eq!(verified["data"]["geometry"], json!([]));
        input.data.as_mut().unwrap()["references"] = json!([{"id":"airfield:1"}]);
        input.data.as_mut().unwrap()["geometry"] = json!([{"id":"airfield:1"}]);
        let observed = super::page(input, &args, false, true, false).unwrap();
        assert_eq!(observed["data"]["references"][0]["id"], "airfield:1");
        assert_eq!(observed["data"]["geometry"][0]["id"], "airfield:1");
    }

    #[test]
    fn navigation_expired_mode_has_no_data() {
        use kiki_api::world_model::{observations::ObservationTime, WorldModel, SOURCE_DCS_LUA};
        use kiki_core::f14_nav_display::F14TidNav;
        use std::time::Duration;
        let now = ObservationTime::now();
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        world.observations.ready(
            SOURCE_DCS_LUA,
            "export",
            world.context.lifecycle.mission_id.as_deref(),
            now,
        );
        world.observe_f14_ins_tid(
            &F14TidNav {
                available: true,
                sample_elapsed_s: Some(100.0),
                mode: Some("IN".into()),
                alignment_visible: Some(false),
            },
            "export",
            ObservationTime {
                wall: now.wall,
                instant: now.instant - Duration::from_secs(3),
            },
        );
        assert_eq!(
            {
                let (data, q) = world.f14_navigation_qualified();
                super::navigation(data, q)
            },
            json!({"status":"stale", "data":{}})
        );
    }

    #[test]
    fn navigation_qualifies_real_world_samples_and_preserves_zero() {
        use kiki_api::world_model::{
            observations::ObservationTime, WorldModel, SOURCE_DCS_BIOS, SOURCE_DCS_LUA,
        };
        use kiki_core::{
            context_v2::ControlValue, f14_display::TidSample, f14_nav_display::F14TidNav,
        };
        use std::{collections::HashMap, time::Duration};
        let now = ObservationTime::now();
        for (mode, entry, expected) in [
            (None, None, "unavailable"),
            (Some(3), None, "stale"),
            (None, Some(3), "stale"),
            (Some(3), Some(3), "stale"),
            (Some(0), Some(3), "partial"),
            (Some(0), None, "partial"),
        ] {
            let mut world = WorldModel::default();
            world.context.active("mission", Some("pilot"));
            world.observations.ready(
                SOURCE_DCS_LUA,
                "export",
                world.context.lifecycle.mission_id.as_deref(),
                now,
            );
            let at = |seconds| ObservationTime {
                wall: now.wall,
                instant: now.instant - Duration::from_secs(seconds),
            };
            if let Some(age) = entry {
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
                world.observe_f14_tid(&sample, 1, "export", Some("export"), None, at(age));
            }
            if let Some(age) = mode {
                world.observe_f14_ins_tid(
                    &F14TidNav {
                        available: true,
                        sample_elapsed_s: Some(100.0),
                        mode: Some("IN".into()),
                        alignment_visible: Some(false),
                    },
                    "export",
                    at(age),
                );
            }
            let (data, q) = world.f14_navigation_qualified();
            let out = super::navigation(data, q);
            assert_eq!(out["status"], expected);
            if expected != "partial" {
                assert_eq!(out["data"], json!({}));
            }
            if mode == Some(0) && entry == Some(3) {
                assert!(out["data"].get("jester_entry").is_none());
            }
        }
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        world.observations.ready(
            SOURCE_DCS_LUA,
            "export",
            world.context.lifecycle.mission_id.as_deref(),
            now,
        );
        world.observe_f14_ins_tid(
            &F14TidNav {
                available: true,
                sample_elapsed_s: Some(100.0),
                mode: Some("IN".into()),
                alignment_visible: Some(false),
            },
            "export",
            ObservationTime {
                wall: now.wall,
                instant: now.instant - Duration::from_secs(3),
            },
        );
        world.observations.close(SOURCE_DCS_LUA, now);
        let (data, q) = world.f14_navigation_qualified();
        assert_eq!(
            super::navigation(data, q),
            json!({"status":"unavailable", "data":{}})
        );
        world.observations.ready(
            SOURCE_DCS_LUA,
            "export",
            world.context.lifecycle.mission_id.as_deref(),
            now,
        );
        let source = world.sources.get_mut(SOURCE_DCS_BIOS).unwrap();
        source.connected = true;
        source.stale = false;
        source.last_seen_at = Some(now.instant);
        let values = HashMap::from([("RIO_TID_MODE_NAV".to_string(), ControlValue::Integer(0))]);
        world.observe_f14_bios(&values, &["RIO_TID_MODE_NAV".into()], now);
        let (data, q) = world.f14_navigation_qualified();
        assert_eq!(q.mode, NavigationEvidence::Expired);
        let out = super::navigation(data, q);
        assert_eq!(out["status"], "partial");
        assert_eq!(out["data"]["ins"]["selector"]["value"], 0);
        for field in [
            "tid_mode",
            "tid_alignment_visible",
            "tid_mode_source",
            "tid_mode_observed_at",
            "tid_mode_availability",
        ] {
            assert!(out["data"]["ins"].get(field).is_none(), "{field}");
        }
    }

    #[test]
    fn query_regression_checks_display_context_coverage() {
        let mut data = json!({
            "wcs":{"availability":"all_off"},
            "tid":{"availability":"available","context":"unknown","observed_at_ms":0}
        });
        assert_eq!(
            display(data.clone()),
            json!({"status":"partial","data":data})
        );
        data["tid"]["context"] = json!("own_aircraft");
        assert_eq!(display(data)["status"], "current");
    }

    #[test]
    fn query_regression_checks_slot_coverage() {
        let mut data = json!({
            "availability":"available","cockpit_readout_availability":"available",
            "slots":[{"mission":{"availability":"absent"},
                "cockpit":{"state":"incomplete","state_observed_at_ms":0}}]
        });
        assert_eq!(
            points(data.clone()),
            json!({"status":"partial","data":data})
        );
        data["slots"][0]["cockpit"]["coordinate"] =
            json!({"observed_at_ms":0,"value":{"latitude_deg":0.0,"longitude_deg":0.0}});
        assert_eq!(points(data.clone())["status"], "current");
        data["slots"][0]["cockpit"] = json!({"state":"blank","state_observed_at_ms":0});
        assert_eq!(points(data)["status"], "current");
    }

    #[test]
    fn query_regression_preserves_conflict() {
        let group = json!({"availability":"conflicting","observed_at_ms":0});
        let value = display(json!({"tid":{"availability":"unavailable"},"other":group}));
        assert_eq!(value["status"], "partial");
        assert_eq!(value["data"]["other"], group);
    }

    #[test]
    fn query_regression_preserves_observed_availability() {
        let mut value =
            json!({"wcs":{"availability":"unavailable"},"tid":{"availability":"unavailable"}});
        assert_eq!(display(value.clone())["status"], "unavailable");
        value["tid"]["capture_sequence"] = json!(1);
        value["tid"]["observed_at_ms"] = json!(0);
        let result = display(value.clone());
        assert_eq!(result["status"], "partial");
        assert_eq!(result["data"]["tid"], value["tid"]);
    }

    #[test]
    fn query_regression_independent_navigation_observations() {
        let args = json!({"select":"relative_geometry"});
        for flags in 0..8 {
            let position = (flags & 1 != 0).then(|| json!({"latitude":0.0,"longitude":0.0}));
            let heading = (flags & 2 != 0).then_some(0.0);
            let rows = if flags & 4 != 0 {
                json!([{"id":"sample"}])
            } else {
                json!([])
            };
            let input = sample(
                "unavailable",
                json!({"kind":"navigation","ownship":{
                "position":position, "magnetic_heading_deg":heading,
                "position_quality": if position.is_some() { "available" } else { "unavailable" },
                "heading_quality": if heading.is_some() { "available" } else { "unavailable" }},
                "references":rows,"geometry":[]}),
            );
            let output = page(input, &args).unwrap();
            let data = &output["data"];
            assert_eq!(
                output["status"],
                if flags == 0 { "unavailable" } else { "partial" },
                "flags={flags}"
            );
            assert_eq!(data["ownship"]["position"], json!(position));
            assert_eq!(data["ownship"]["magnetic_heading_deg"], json!(heading));
            assert_eq!(
                data["references"].as_array().is_some_and(|r| !r.is_empty()),
                flags & 4 != 0
            );
            assert!(data.get("geometry").is_none());
        }
    }

    #[test]
    fn query_regression_preserves_verified_references() {
        let args = json!({"select":"relative_geometry"});
        let mut input = sample(
            "unavailable",
            json!({"kind":"navigation","references":[],"geometry":[]}),
        );
        assert_eq!(page(input.clone(), &args).unwrap()["status"], "unavailable");
        input.limitations.push("missing position".into());
        input.data.as_mut().unwrap()["references"] = json!([{"id":"sample"}]);
        let value = page(input.clone(), &args).unwrap();
        assert_eq!(value["status"], "partial");
        assert_eq!(value["data"]["references"][0]["id"], "sample");
        assert_eq!(value["data"]["limitations"][0], "missing position");
        assert!(value["data"].get("geometry").is_none());
        input.status = "stale".into();
        assert_eq!(page(input, &args).unwrap()["status"], "stale");
    }

    #[test]
    fn query_regression_applies_conditional_fields() {
        let mut data = json!({"ins":{"selector":{"value":0},"ready":{"value":0},"stby":{"value":0}},
            "jester_entry":{"state":"not_observed","latest_observation":{"observed_at_ms":0}},
            "steering":{"source":"dest","source_observed_at_ms":0,"destination_observed_at_ms":0,
                "distance":{"value":0},"tas":{"value":0},"gs":{"value":1},"wind_speed":{"value":0},"wind_direction":{"value":0},"arrival":"overhead"}});
        assert_eq!(navigation(data.clone())["status"], "partial");
        data["ins"]["tid_mode"] = json!("IN");
        data["ins"]["tid_mode_availability"] = json!("available");
        data["steering"]["destination_selector"] = json!("MAN");
        assert_eq!(navigation(data.clone())["status"], "current");
        for selector in [0, 1, 2, 3] {
            let mut sample = data.clone();
            sample["ins"]["selector"]["value"] = json!(selector);
            sample["ins"]["alignment"] = json!("unknown");
            let expected = if matches!(selector, 1 | 2) {
                "partial"
            } else {
                "current"
            };
            assert_eq!(
                navigation(sample.clone()),
                json!({"status":expected,"data":sample})
            );
            if expected == "current" {
                continue;
            }
            for state in ["aligning", "completion_indicated"] {
                sample["ins"]["alignment"] = json!(state);
                assert_eq!(navigation(sample.clone())["status"], "current");
            }
        }
        for state in ["unknown", "history_incomplete"] {
            let mut incomplete = data.clone();
            incomplete["jester_entry"]["state"] = json!(state);
            assert_eq!(
                navigation(incomplete.clone()),
                json!({"status":"partial","data":incomplete})
            );
        }
        data["steering"]["source"] = json!("tacan");
        data["steering"]["destination_observed_at_ms"] = Value::Null;
        assert_eq!(navigation(data.clone())["status"], "partial");
        data["steering"]["tacan"] = json!({"observed_at_ms":0,"channel":1,"band":"X","mode":"tr"});
        assert_eq!(navigation(data.clone())["status"], "current");
        data["steering"]["arrival"] = json!("nearby");
        assert_eq!(navigation(data.clone())["status"], "partial");
        data["steering"]["gs"]["value"] = json!(0);
        assert_eq!(navigation(data.clone())["status"], "current");
        data["steering"]["gs"]["value"] = json!(1);
        data["steering"]["tacan"]["mode"] = json!("aa");
        assert_eq!(navigation(data.clone())["status"], "current");
        data["steering"]["tacan"]["band"] = Value::Null;
        assert_eq!(navigation(data)["status"], "partial");
    }

    #[test]
    fn qualified_clock_examples_match_rio() {
        let rows: Vec<Value> =
            serde_json::from_str(include_str!("../../../../test-data/core-query-clock.json"))
                .unwrap();
        for row in rows {
            use chrono::Datelike;
            let mut world = kiki_api::world_model::WorldModel::default();
            world.producer_context_enabled = true;
            world.context.active("run", Some("seat"));
            let mut lua = kiki_core::context_v2::LuaSnapshot::default();
            if row["expired"] == true {
                lua.updated_at =
                    Some(std::time::Instant::now() - std::time::Duration::from_secs(30));
            }
            let input = kiki_api::world_model::MissionClockInput {
                elapsed_s: row["elapsed"]
                    .as_f64()
                    .or_else(|| (row["expired"] == true).then_some(1.0)),
                local_start_s: row["local_start"].as_f64(),
                start_date: row["date"].as_str().map(|s| {
                    let d = s.parse::<chrono::NaiveDate>().unwrap();
                    (d.year(), d.month(), d.day())
                }),
                local_minus_utc_s: row["offset"].as_i64().map(|v| v as i32),
                ..Default::default()
            };
            world.update_from_associated_lua_with_clock(&lua, input);
            assert_eq!(clock(world.query_clock_sample()), row["result"]);
        }
    }

    fn sample(status: &str, data: Value) -> QueryResult {
        let world = kiki_api::world_model::WorldModel::default();
        QueryResult {
            version: 1,
            call_id: "private".into(),
            binding: world.context.lifecycle.binding(),
            observation_id: "proof".into(),
            status: status.into(),
            error: None,
            data: Some(data),
            limitations: vec![],
            omitted_count: 0,
            next_cursor: None,
        }
    }

    #[test]
    fn selection_and_page_coverage_do_not_depend_on_bookkeeping() {
        let cockpit=page(sample("ok",json!({"kind":"cockpit","readings":[{"value":false},{"value":0},{"value":null,"quality":"unobserved"}],"candidates":[]})),&json!({})).unwrap();
        assert_eq!(
            cockpit,
            json!({"status":"partial","data":{"kind":"cockpit","readings":[{"value":false},{"value":0},{"quality":"unobserved"}],"candidates":[],"limitations":[],"omitted_count":0}})
        );
        let radio = page(
            sample("no_match", json!({"kind":"radio","records":[]})),
            &json!({}),
        )
        .unwrap();
        assert_eq!(radio["status"], "current");
        assert_eq!(radio["data"]["records"], json!([]));
        let mission=page(sample("ok",json!({"kind":"mission","section":"summary","title":null,"theatre":"test","multiplayer":false})),&json!({})).unwrap();
        assert_eq!(mission["status"], "partial");
        assert_eq!(mission["data"]["multiplayer"], false);
        assert!(mission["data"].get("title").is_none());
        let mut text = sample(
            "no_match",
            json!({"kind":"mission","section":"briefing","excerpt":"","byte_offset":0,"excerpt_complete":true}),
        );
        text.limitations.push("absent or empty".into());
        let empty = page(text.clone(), &json!({})).unwrap();
        assert_eq!(empty["status"], "current");
        assert_eq!(empty["data"]["excerpt"], "");
        assert_eq!(empty["data"]["limitations"][0], "absent or empty");
        text.status = "partial".into();
        text.data.as_mut().unwrap()["excerpt_complete"] = json!(false);
        text.next_cursor = Some("next".into());
        text.omitted_count = 1;
        let first = page(text.clone(), &json!({})).unwrap();
        assert_eq!(first["status"], "partial");
        assert_eq!(first["data"]["next_cursor"], "next");
        assert_eq!(first["data"]["excerpt_complete"], false);
        text.error = Some("cursor_expired".into());
        assert!(page(text, &json!({})).is_none());
    }
}
