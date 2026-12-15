use kiki_api::world_model::WorldModel;
use kiki_core::mission_context::{validate_query_request, QueryRequest};
use serde_json::{json, Map, Value};

/// Translate the public tool arguments into the same bounded query used by the
/// supervised context endpoint. The current world supplies binding and profile.
pub(super) fn read(world: &WorldModel, name: &str, arguments: &Value) -> Option<Value> {
    let args = arguments.as_object()?;
    let mut query = match name {
        "query_cockpit" => {
            if args.len() != 1 {
                return None;
            }
            let aircraft = world.context_snapshot().aircraft?;
            Map::from_iter([
                ("kind".into(), json!("cockpit")),
                ("aircraft_id".into(), json!(aircraft.id)),
                ("profile_revision".into(), json!(aircraft.profile_revision)),
                ("select".into(), args.get("select")?.clone()),
            ])
        }
        "query_navigation" => {
            if args.len() != 2 {
                return None;
            }
            Map::from_iter([
                ("kind".into(), json!("navigation")),
                ("select".into(), args.get("select")?.clone()),
                ("reference_ids".into(), args.get("reference_ids")?.clone()),
            ])
        }
        "query_radio_history" => Map::from_iter([
            ("kind".into(), json!("radio")),
            ("scope".into(), json!({"current": true})),
            ("sender_id".into(), Value::Null),
            ("receiver_id".into(), Value::Null),
            ("after_sequence".into(), Value::Null),
            ("before_sequence".into(), Value::Null),
            ("cursor".into(), Value::Null),
        ]),
        "query_mission" => {
            if args.len() != 2 {
                return None;
            }
            Map::from_iter([
                ("kind".into(), json!("mission")),
                ("section".into(), args.get("section")?.clone()),
                ("cursor".into(), args.get("cursor")?.clone()),
            ])
        }
        _ => return None,
    };
    if name == "query_radio_history" {
        for (key, value) in args {
            if key == "kind" || !query.contains_key(key) {
                return None;
            }
            query.insert(key.clone(), value.clone());
        }
    }
    let request = json!({
        "version": 1,
        "call_id": uuid::Uuid::new_v4().to_string(),
        "binding": world.context_snapshot().binding,
        "query": query,
    });
    if !validate_query_request(&request) {
        return None;
    }
    let request: QueryRequest = serde_json::from_value(request).ok()?;
    let (page, evidence) = kiki_api::server::query_context_qualified(world, request);
    super::projection::page(page, arguments, evidence.verified_empty, evidence.expired)
}
#[cfg(test)]
mod tests {
    use super::*;
    use kiki_core::navigation::ReferencePublication;

    #[test]
    fn incomplete_empty_references_do_not_prove_a_current_value() {
        let mut world = WorldModel::default();
        world.producer_context_enabled = true;
        world.context.active("mission", Some("pilot"));
        world.issue_navigation_registration("fixture".into());
        let publication = ReferencePublication::decode(json!({
            "source":"terrain_airfield", "available":true,
            "omitted_count":1, "limitations":[], "references":[]
        }))
        .unwrap();
        assert!(world.update_navigation_references(publication, "fixture"));
        let result = read(
            &world,
            "query_navigation",
            &json!({
                "select":"references", "reference_ids":["airfield:999999"]
            }),
        )
        .unwrap();
        assert_eq!(result, json!({"status":"unavailable", "data":{}}));
    }

    #[test]
    fn query_navigation_ownship_expiry_and_disconnect_have_distinct_proofs() {
        let mut world = WorldModel::default();
        world.producer_context_enabled = true;
        world.context.active("mission", Some("pilot"));
        let args = json!({"select":"ownship", "reference_ids":[]});
        let query = |world: &WorldModel| read(world, "query_navigation", &args).unwrap();
        assert_eq!(query(&world)["status"], "unavailable");
        world.update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
            magnetic_heading_deg: Some(0.0),
            ..Default::default()
        });
        assert_eq!(query(&world)["status"], "partial");
        let source = world
            .sources
            .get_mut(kiki_api::world_model::SOURCE_DCS_LUA)
            .unwrap();
        source.last_seen_at = None;
        assert_eq!(query(&world), json!({"status":"unavailable", "data":{}}));
        let source = world
            .sources
            .get_mut(kiki_api::world_model::SOURCE_DCS_LUA)
            .unwrap();
        source.last_seen_at = Some(std::time::Instant::now() - std::time::Duration::from_secs(60));
        assert_eq!(query(&world), json!({"status":"stale", "data":{}}));
        let expired = world.context_snapshot().observation_validity["dcs_lua"].clone();
        world
            .sources
            .get_mut(kiki_api::world_model::SOURCE_DCS_LUA)
            .unwrap()
            .connected = false;
        assert_eq!(query(&world), json!({"status":"unavailable", "data":{}}));
        assert_ne!(
            expired,
            world.context_snapshot().observation_validity["dcs_lua"]
        );
    }

    #[test]
    fn query_regression_empty_references_need_complete_selected_sources() {
        let mut world = WorldModel::default();
        world.producer_context_enabled = true;
        world.context.active("mission", Some("pilot"));
        world.issue_navigation_registration("fixture".into());
        let query = |world: &WorldModel, ids: Value| {
            read(
                world,
                "query_navigation",
                &json!({
                    "select":"relative_geometry","reference_ids":ids
                }),
            )
            .unwrap()
        };
        let chosen = json!(["airfield:999999"]);
        assert_eq!(query(&world, chosen.clone())["status"], "unavailable");
        for (available, count) in [(false, 0), (true, 1), (true, 0)] {
            let publication = ReferencePublication::decode(json!({
                "source":"terrain_airfield","available":available,
                "omitted_count":count,"limitations":[],"references":[]
            }))
            .unwrap();
            assert!(world.update_navigation_references(publication, "fixture"));
            let output = query(&world, chosen.clone());
            if available && count == 0 {
                assert_eq!(output["status"], "partial");
                assert_eq!(output["data"]["references"], json!([]));
                assert!(output["data"].get("geometry").is_none());
            } else {
                assert_eq!(output["status"], "unavailable");
            }
        }
        for ids in [
            json!([]),
            json!(["airfield:999999", "route:000"]),
            json!(["airfield:999999", "unknown:1"]),
            json!(["unknown:1"]),
        ] {
            assert_eq!(query(&world, ids)["status"], "unavailable");
        }
        world.revoke_navigation_registration("fixture");
        assert_eq!(query(&world, chosen)["status"], "unavailable");
    }
}
