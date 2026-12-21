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
        descriptor("execute_jester", "JESTER.", "One explicit F-14 Jester action. ARC-182: channel 1-30. Clarify unclear ranges or steerpoints. Crew check uses intercom. Lock ahead only on explicit forward intent; preserve enemy/friendly, never substitute for a named target. RWS/TWS MAN: RADAR_ELEVATION_DEGREES absolute -74..54; RADAR_AZIMUTH_DEGREES takes degrees (right positive, RWS ±55, TWS MAN ±45) OR clock_hour (11,12,1 only). Never clamp, infer a relative move or switch modes implicitly.", json!({
            "clock_hour":{"type":"integer","enum":[11,12,1]},
            "degrees":{"type":"integer","minimum":-74,"maximum":55},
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
        "JESTER.RADAR_AZIMUTH_DEGREES" => {
            args.len() == 1
                && args
                    .get("degrees")
                    .and_then(Value::as_i64)
                    .is_some_and(|d| (-55..=55).contains(&d))
        }
        "JESTER.RADAR_ELEVATION_DEGREES" => {
            args.len() == 1
                && args
                    .get("degrees")
                    .and_then(Value::as_i64)
                    .is_some_and(|d| {
                        kiki_dcs::vaicom::jester::tuning::ELEVATION_DEGREES.contains(&d)
                    })
        }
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
fn clock_requests_are_exclusive_and_nose_relative() {
    let mut world = WorldModel::default();
    world.context.active("mission", Some("pilot"));
    let call = |hour| json!({"capability_id":"execute_jester","arguments":{"intent":"JESTER.RADAR_AZIMUTH_DEGREES","clock_hour":hour}});
    for (hour, expected) in [(11, -30), (12, 0), (1, 30)] {
        let req = request(&world, &call(hour)).unwrap();
        assert_eq!(
            req.payload.unwrap(),
            json!({"input":"ics","degrees":expected})
        );
    }
    for hour in [0, 2, 6, 10, 13] {
        assert!(request(&world, &call(hour)).is_none());
    }
    let mut mixed = call(1);
    mixed["arguments"]["degrees"] = json!(30);
    assert!(request(&world, &mixed).is_none());
}

#[cfg(test)]
#[test]
fn jester_rejects_unqualified_scan_angles_and_raw_overrides() {
    let world = WorldModel::default();
    for arguments in [
        json!({"intent":"JESTER.RADAR_AZIMUTH","clock":10}),
        json!({"intent":"JESTER.RADAR_ELEVATION","degrees":5}),
        json!({"intent":"JESTER.RADAR_ELEVATION_DEGREES"}),
        json!({"intent":"JESTER.RADAR_ELEVATION_DEGREES","degrees":-75}),
        json!({"intent":"JESTER.RADAR_ELEVATION_DEGREES","degrees":55}),
        json!({"intent":"JESTER.RADAR_ELEVATION_DEGREES","degrees":1.5}),
        json!({"intent":"JESTER.RADAR_ELEVATION_DEGREES","degrees":"5"}),
        json!({"intent":"JESTER.RADAR_ELEVATION_DEGREES","degrees":5,"relative":true}),
        json!({"intent":"JESTER.RADAR_AZIMUTH_CENTER","clock":10}),
        json!({"intent":"JESTER.RADAR_ELEVATION_POSITIVE_20_PERCENT","value":0.5}),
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
    if intent == "JESTER.RADAR_AZIMUTH_DEGREES" && args.contains_key("clock_hour") {
        if args.len() != 1 {
            return None;
        }
        let degrees = match args.remove("clock_hour")?.as_u64()? {
            11 => -30,
            12 => 0,
            1 => 30,
            _ => return None,
        };
        args.insert("degrees".into(), json!(degrees));
    }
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
