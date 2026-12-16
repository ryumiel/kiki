use kiki_api::world_model::LuaSamples;
use serde_json::{json, Value};

pub(super) const TOLERANCE_S: f64 = 1.0;

pub(super) const ELAPSED: &str = "mission.elapsed_s";

pub(super) fn within_tolerance(previous: &super::Sample, next: &super::Sample) -> bool {
    let Some(rate) = previous.value[1].as_f64() else {
        return previous.value == next.value;
    };
    let (Some(anchor), Some(actual), Some(ms)) = (
        previous.value[0].as_f64(),
        next.value[0].as_f64(),
        next.at.checked_sub(previous.at),
    ) else {
        return false;
    };
    next.value[1].as_f64() == Some(rate)
        && (actual - (anchor + rate * (ms as f64 / 1000.))).abs() <= TOLERANCE_S
}

pub(super) fn definition() -> Value {
    let zone = |name, label| {
        json!({"name":name,"children":[
            {"name":"date","kind":"string","unit":"YYYY-MM-DD","description":format!("{label} date"),"targeted":false,"source":"DCS mission calendar"},
            {"name":"time","kind":"string","unit":"HH:MM:SS","description":format!("{label} time"),"targeted":false,"source":"DCS mission calendar"}
        ]})
    };
    json!({"name":"mission","children":[
        {"name":"elapsed_s","kind":"clock","unit":"s","description":"Mission elapsed seconds","targeted":false,"source":"DCS model time","tolerance":TOLERANCE_S},
        zone("local","Juliet"),zone("utc","Zulu")
    ]})
}

impl super::Publisher {
    pub(super) fn capture_clock(&mut self, lua: Option<LuaSamples>) {
        let s = lua.unwrap_or_default();
        let at = s.elapsed_s.observed_at_ms;
        let proof = if lua.is_some() {
            format!("lua:{}:{}", s.source_generation, s.elapsed_s.continuity)
        } else {
            "lua:unavailable".into()
        };
        let value = s
            .elapsed_s
            .value
            .map(|seconds| json!([seconds, s.rate.value]))
            .unwrap_or_default();
        let anchor_proof = if s.elapsed_s.value.is_some() {
            format!("{proof}:{}", s.rate.continuity)
        } else {
            proof.clone()
        };
        self.observe((ELAPSED.into(), None), Some((value, at, anchor_proof)));
        for (field, value, continuity) in [
            (
                "mission.local.date",
                s.local_date.value.map(|v| v.to_string()),
                s.local_date.continuity,
            ),
            (
                "mission.local.time",
                s.local_time.value.map(|v| v.to_string()),
                s.local_time.continuity,
            ),
            (
                "mission.utc.date",
                s.utc_date.value.map(|v| v.to_string()),
                s.utc_date.continuity,
            ),
            (
                "mission.utc.time",
                s.utc_time.value.map(|v| v.to_string()),
                s.utc_time.continuity,
            ),
        ] {
            let token = if lua.is_some() {
                format!("lua:{}:{}", s.source_generation, continuity)
            } else {
                proof.clone()
            };
            self.observe((field.into(), None), Some((json!(value), at, token)));
        }
    }
}

pub(super) const QUERY: &str = "query_mission_time.";

// Registration is private to the Activity. The leaf name selects the output
// key and source names the qualified observation, never a model argument.
pub(super) fn query_definition() -> Value {
    let leaf = |name, kind, unit, source| {
        json!({"name":name,"kind":kind,"unit":unit,
        "source":source,"description":"Mission clock query sample","targeted":false})
    };
    let mut elapsed = leaf("elapsed", "clock", "s", ELAPSED);
    // Unlike the general anchor the query cut suppresses no corrections.
    elapsed["tolerance"] = json!(0);
    json!({"name":"query_mission_time","children":[elapsed,
        leaf("local","string","HH:MM:SS","mission.local.time"),
        leaf("local_date","string","YYYY-MM-DD","mission.local.date"),
        leaf("zulu","string","HH:MM:SS","mission.utc.time"),
        leaf("zulu_date","string","YYYY-MM-DD","mission.utc.date"),
        leaf("phase","number","s","mission.local.time"),
        leaf("coverage","string","unitless","mission_clock")
    ]})
}

impl super::Publisher {
    pub(in super::super) fn capture_query(
        &mut self,
        clock: Option<Result<LuaSamples, &str>>,
        validity: &Value,
    ) {
        if !self.mapped_clock {
            return;
        }
        let token = validity["mission_clock"].as_str().unwrap_or("unproven");
        let s = clock.and_then(Result::ok).unwrap_or_default();
        let elapsed = s.elapsed_s.value;
        let phase = elapsed
            .zip(s.local_start_s.value)
            .map(|(e, start)| (start + e).fract());
        let values = [
            (
                "elapsed",
                elapsed
                    .map(|e| json!([e, s.rate.value]))
                    .unwrap_or_default(),
            ),
            ("local", json!(s.local_time.value)),
            ("local_date", json!(s.local_date.value)),
            ("zulu", json!(s.utc_time.value)),
            ("zulu_date", json!(s.utc_date.value)),
        ];
        let coverage = match clock {
            None => Value::Null,
            Some(Err("stale")) => json!("xxxxx"),
            Some(_) => json!(values
                .iter()
                .map(|(_, v)| if v.is_null() { '-' } else { '+' })
                .collect::<String>()),
        };
        for (name, value) in values
            .into_iter()
            .chain([("phase", json!(phase)), ("coverage", coverage)])
        {
            self.observe(
                (format!("{QUERY}{name}"), None),
                Some((value, s.elapsed_s.observed_at_ms, token.into())),
            );
        }
    }
}

#[cfg(test)]
pub(super) fn replay_queries(
    runtime: &crate::runtime::CoreRuntime,
    send: &mut impl FnMut(Value),
    read: &mut impl FnMut() -> Value,
) {
    use super::{PublicationRef, Publisher};
    use chrono::Datelike;
    use kiki_api::world_model::{MissionClockInput, WorldModel};
    use std::time::{Duration, Instant};

    let cases: Vec<Value> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../test-data/core-query-clock.json"
    )))
    .unwrap();
    let request = json!({"capability_id":"query_mission_time","read_only":true,"arguments":{}});
    let reference = PublicationRef {
        provider: "p".into(),
        publication: "1".into(),
    };
    let midnight = [1800.,12600.].map(|elapsed|json!({"elapsed":elapsed,"date":"2024-12-31","local_start":84600,"offset":10800,"rate":1.0}));
    for row in cases.into_iter().chain(midnight) {
        let mut world = WorldModel::default();
        world.producer_context_enabled = true;
        world.context.active("mission", Some("seat"));
        let mut lua = kiki_core::context_v2::LuaSnapshot::default();
        if row["expired"] == true {
            lua.updated_at = Some(Instant::now() - Duration::from_secs(30));
        }
        world.update_from_associated_lua_with_clock(
            &lua,
            MissionClockInput {
                elapsed_s: row["elapsed"]
                    .as_f64()
                    .or_else(|| (row["expired"] == true).then_some(1.)),
                local_start_s: row["local_start"].as_f64(),
                start_date: row["date"].as_str().map(|s| {
                    let d = s.parse::<chrono::NaiveDate>().unwrap();
                    (d.year(), d.month(), d.day())
                }),
                local_minus_utc_s: row["offset"].as_i64().map(|v| v as i32),
                rate: row["rate"].as_f64(),
            },
        );
        let direct = crate::core_tools::run_read(runtime, &world, &request).unwrap();
        if let Some(expected) = row.get("result") {
            assert_eq!(&direct, expected);
        }
        let validity = serde_json::to_value(world.context_snapshot().observation_validity).unwrap();
        let mut publisher = Publisher::new("r".into(), Some(10.)).unwrap();
        publisher.mapped_clock = true;
        publisher.capture_query(Some(world.query_clock_sample()), &validity);
        let frame = publisher
            .flush(&reference, Instant::now())
            .unwrap()
            .unwrap();
        send(json!({"type":"clock_case","direct":direct,
                    "rows":frame["rows"],"proof":validity["mission_clock"]}));
        let call = read();
        assert_eq!(call["type"], "core_relay_invoke");
        let delegated = crate::core_tools::run_read(runtime, &world, &call).unwrap();
        send(json!({"type":"clock_answer","call_id":call["call_id"],"result":delegated}));
    }
}

#[cfg(test)]
mod tests {
    use kiki_api::world_model::{MissionClockInput, WorldModel};
    #[test]
    fn query_cut_matches_rio_fixture_and_updates_atomically() {
        use super::super::{PublicationRef, Publisher};
        use serde_json::{json, Value};
        use std::time::{Duration, Instant};
        let cases: Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../contracts/fixtures/rio-shared-conversation-v1.json"
        )))
        .unwrap();
        let case = |id: &str| {
            cases["wire_cases"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["id"] == id)
                .unwrap()["message"]
                .clone()
        };
        assert_eq!(
            super::query_definition(),
            case("clock_query_definition")["world_model"]["fields"][0]
        );
        let mut publisher = Publisher::new("r".into(), Some(10.)).unwrap();
        publisher.mapped_clock = true;
        let reference = PublicationRef {
            provider: "p".into(),
            publication: "1".into(),
        };
        let now = Instant::now();
        let mut world = WorldModel::default();
        let proof = json!({"mission_clock":"clock-v1"});
        for i in 0..2 {
            world.observe_mission_clock(None, Some(2. + f64::from(i)));
            publisher.capture_query(Some(world.query_clock_sample()), &proof);
            let at = now + Duration::from_secs(i as u64);
            let frame = publisher.flush(&reference, at).unwrap().unwrap();
            publisher.submitted(&frame, at);
            let mut rows = case("clock_query_snapshot")["rows"].clone();
            rows[1][2][0] = json!(2. + f64::from(i));
            assert_eq!(frame["rows"], rows);
        }
    }

    #[test]
    fn query_cut_corrects_identical_moving_values_at_a_new_instant() {
        use super::super::{PublicationRef, Publisher};
        use serde_json::json;
        use std::time::{Duration, Instant};
        let reference = PublicationRef {
            provider: "p".into(),
            publication: "1".into(),
        };
        for rate in [Some(0.), None, Some(2.)] {
            let mut publisher = Publisher::new("r".into(), Some(10.)).unwrap();
            publisher.mapped_clock = true;
            let mut sample = super::LuaSamples::default();
            sample.elapsed_s.value = Some(100.);
            sample.rate.value = rate;
            let start = Instant::now();
            for (step, ms) in [0, 0, 1000, 2000, 3000, 3000].into_iter().enumerate() {
                sample.elapsed_s.observed_at_ms = ms;
                publisher.capture_query(Some(Ok(sample)), &json!({"mission_clock":"same"}));
                let at = start + Duration::from_secs(step as u64);
                let frame = publisher.flush(&reference, at).unwrap();
                if matches!(step, 0 | 2..=4) {
                    let frame = frame.expect("fresh capture must replace the query cut");
                    let rows = frame["rows"].as_array().unwrap();
                    assert_eq!(rows.len(), 7);
                    assert!(rows.iter().all(|row| row[3] == ms));
                    publisher.submitted(&frame, at);
                } else {
                    assert!(frame.is_none());
                }
            }
        }
    }

    #[test]
    fn calendar_only_changes_do_not_publish_a_clock_anchor() {
        use super::super::{PublicationRef, Publisher};
        use std::time::{Duration, Instant};
        let mut p = Publisher::new("r".into(), Some(10.)).unwrap();
        let r = PublicationRef {
            provider: "p".into(),
            publication: "1".into(),
        };
        let start = Instant::now();
        let mut model = WorldModel::default();
        model.producer_context_enabled = true;
        model.context.active("run", Some("seat"));
        let start = start - Duration::from_millis(350);
        let mut change = |calendar, ms| {
            let now = start + Duration::from_millis(ms);
            model.update_from_associated_lua_with_clock(
                &kiki_core::context_v2::LuaSnapshot {
                    updated_at: Some(now),
                    ..Default::default()
                },
                calendar,
            );
            p.capture_clock(model.lua_samples().copied());
            let frame = p.flush(&r, now).unwrap().unwrap();
            p.submitted(&frame, now);
            frame["rows"].clone()
        };
        let full = MissionClockInput {
            elapsed_s: Some(3600.),
            rate: Some(0.),
            start_date: Some((2024, 12, 31)),
            local_start_s: Some(84600.),
            local_minus_utc_s: Some(10800),
        };
        let snapshot = change(full, 0);
        assert_eq!(snapshot[1][2], "2025-01-01");
        assert_eq!(snapshot[3][2], "2024-12-31");
        let no_offset = MissionClockInput {
            local_minus_utc_s: None,
            ..full
        };
        let lost = change(no_offset, 100);
        assert_eq!(lost.as_array().unwrap().len(), 2);
        assert_eq!(lost[0][0], "mission.utc.date");
        assert_eq!(lost[1][0], "mission.utc.time");
        assert!(lost[0][2].is_null() && lost[1][2].is_null());
        let no_date = change(
            MissionClockInput {
                start_date: None,
                ..no_offset
            },
            200,
        );
        assert_eq!(no_date.as_array().unwrap().len(), 1);
        assert_eq!(no_date[0][0], "mission.local.date");
        let restored = change(full, 300);
        assert_eq!(restored.as_array().unwrap().len(), 3);
        assert!(restored
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r[5] == true && r[3] == 300));
    }
}
