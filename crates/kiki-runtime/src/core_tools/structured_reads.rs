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
    super::projection::page(kiki_api::server::query_context(world, request), arguments)
}
