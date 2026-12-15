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

#[cfg(test)]
mod tests {
    use kiki_api::world_model::{MissionClockInput, WorldModel};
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
