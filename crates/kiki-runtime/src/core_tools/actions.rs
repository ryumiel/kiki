use crate::runtime::dcs_attachment::{rejection_reason, SCOPED_INTENTS};
use kiki_api::world_model::WorldModel;
use kiki_core::contracts::{ToolRequest, CONTRACT_VERSION};
use serde_json::{json, Map, Value};

fn descriptor(
    name: &str,
    prefix: &str,
    description: &str,
    mut properties: Value,
    required: &[&str],
) -> Value {
    let intents: Vec<_> = SCOPED_INTENTS
        .iter()
        .filter(|id| id.starts_with(prefix))
        .collect();
    properties["intent"] = json!({"type":"string","enum":intents});
    json!({"id":name,"readOnly":false,"tool":{"type":"function","name":name,"description":description,
        "parameters":{"type":"object","additionalProperties":false,"required":required,"properties":properties}}})
}

pub(super) fn comm_descriptor() -> Value {
    descriptor("execute_comm", "COMMS.", "Send one explicitly requested simulator communication. Omit recipient to use the current radio.", json!({
        "recipient":{"type":"string","maxLength":128},"callsign":{"type":"string","maxLength":128},
        "position":{"type":"string","maxLength":256},"fuel_state":{"type":"string","maxLength":64}
    }), &["intent"])
}

pub(super) fn catalog() -> [Value; 2] {
    [
        descriptor("execute_checklist", "CHK.", "Start, advance, or abort a named checklist on explicit request. Pausing speech does not change the checklist.", json!({"action":{"type":"string","enum":["start","advance","abort"]}}), &["intent","action"]),
        descriptor("execute_jester", "JESTER.", "Perform one explicitly requested F-14 Jester simulator action. For an ARC-182 preset, supply channel (1-30). Use navigation status for a steering read. Ask if the requested radar range or steerpoint is unclear. Crew check is an intercom check. Lock ahead requires an explicit forward request. Preserve enemy or friendly qualifiers. Never substitute it for tracking a named target or bearing.", json!({
            "index":{"type":"integer","minimum":1,"maximum":100},"channel":{"type":"integer","minimum":1,"maximum":126},
            "band":{"type":"string","enum":["X","Y"]},"mode":{"type":"string","enum":["TR","AA"]}
        }), &["intent"])
    ]
}

fn valid_jester(intent: &str, args: &Map<String, Value>) -> bool {
    let in_range = |key: &str, max| {
        args.get(key)
            .and_then(Value::as_u64)
            .is_some_and(|n| (1..=max).contains(&n))
    };
    match intent {
        "JESTER.LANTIRN_TRACK_UNIT" | "JESTER.LANTIRN_TRACK_ZONE" => {
            args.len() == 1 && in_range("index", 100)
        }
        "JESTER.TUNE_ARC182_PRESET" => args.len() == 1 && in_range("channel", 30),
        "JESTER.TUNE_TACAN" => {
            args.len() == 3
                && in_range("channel", 126)
                && matches!(args.get("band").and_then(Value::as_str), Some("X" | "Y"))
                && matches!(args.get("mode").and_then(Value::as_str), Some("TR" | "AA"))
        }
        _ => args.is_empty(),
    }
}

#[cfg(test)]
#[test]
fn jester_rejects_unqualified_scan_angles_and_raw_overrides() {
    let world = WorldModel::default();
    for arguments in [
        json!({"intent":"JESTER.RADAR_AZIMUTH","clock":10}),
        json!({"intent":"JESTER.RADAR_ELEVATION","degrees":5}),
        json!({"intent":"JESTER.RADAR_RANGE_AUTO","azimuth":-60}),
        json!({"intent":"JESTER.RADAR_LOCK_AHEAD","index":1}),
        json!({"intent":"JESTER.RADAR_LOCK_AHEAD_ENEMY","bearing":90}),
        json!({"intent":"JESTER.RADAR_TWS","device":1,"command":10033,"value":-1}),
    ] {
        let call = json!({"capability_id":"execute_jester","arguments":arguments});
        assert!(request(&world, &call).is_none(), "{call}");
    }
}

pub(super) fn request(world: &WorldModel, call: &Value) -> Option<ToolRequest> {
    let mut args = call["arguments"].as_object()?.clone();
    let intent = args.remove("intent")?.as_str()?.to_owned();
    match call["capability_id"].as_str()? {
        "execute_checklist"
            if intent.starts_with("CHK.")
                && args.len() == 1
                && matches!(
                    args.get("action").and_then(Value::as_str),
                    Some("start" | "advance" | "abort")
                ) => {}
        "execute_comm" if intent.starts_with("COMMS.") => {
            for (key, value) in &args {
                let value = value.as_str()?;
                let limit = match key.as_str() {
                    "recipient" if intent != "COMMS.GROUND_POWER_ON" && value.trim().is_empty() => {
                        return None
                    }
                    "recipient" | "callsign" => 128,
                    "position" => 256,
                    "fuel_state" => 64,
                    _ => return None,
                };
                if value.len() > limit {
                    return None;
                }
            }
            args.insert(
                "input".into(),
                json!(if intent == "COMMS.GROUND_POWER_ON" {
                    "ics"
                } else {
                    "radio"
                }),
            );
        }
        "execute_jester" if intent.starts_with("JESTER.") && valid_jester(&intent, &args) => {
            args.insert("input".into(), json!("ics"));
        }
        _ => return None,
    }
    let request = ToolRequest {
        version: CONTRACT_VERSION.into(),
        intent,
        context_id: "rio-context-v1".into(),
        expected_context: Some(world.context.lifecycle.binding()),
        payload: Some(Value::Object(args)),
        trace_id: Some(
            call["trace_id"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        ),
        timestamp: None,
    };
    rejection_reason(&request).is_none().then_some(request)
}
