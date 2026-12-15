use chrono::{Days, NaiveDate, NaiveTime};
use kiki_api::world_model::LuaSamples;
use serde_json::{json, Value};

pub(super) const TOLERANCE_S: f64 = 1.0;

/// Verified components from one sample. Never fill a gap from the last run.
#[derive(Default, Debug, Clone, Copy)]
struct Calendar {
    pub start_date: Option<NaiveDate>,
    pub local_start_s: Option<f64>,
    pub local_minus_utc_s: Option<i32>,
}

impl Calendar {
    fn split(self, elapsed: f64, utc: bool) -> (Option<String>, Option<String>) {
        let Some(start) = self.local_start_s.filter(|s| (0.0..86400.0).contains(s)) else {
            return (None, None);
        };
        let offset = if utc { self.local_minus_utc_s } else { Some(0) };
        let Some(offset) = offset.filter(|v| v.unsigned_abs() < 86400) else {
            return (None, None);
        };
        if !(0.0..(1u64 << 53) as f64).contains(&elapsed) {
            return (None, None);
        }
        let total = (start + elapsed).floor() as i64 - i64::from(offset);
        let days = total.div_euclid(86400);
        let date = self.start_date.and_then(|date| {
            let carry = Days::new(days.unsigned_abs());
            if days < 0 {
                date.checked_sub_days(carry)
            } else {
                date.checked_add_days(carry)
            }
        });
        let time = NaiveTime::from_num_seconds_from_midnight_opt(total.rem_euclid(86400) as u32, 0);
        (date.map(|d| d.to_string()), time.map(|t| t.to_string()))
    }
}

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
        let calendar = Calendar {
            start_date: s
                .start_date
                .value
                .filter(|(year, _, _)| (1..=9999).contains(year))
                .and_then(|(y, m, d)| NaiveDate::from_ymd_opt(y, m, d)),
            local_start_s: s.local_start_s.value,
            local_minus_utc_s: s.local_minus_utc_s.value,
        };
        self.calendar(calendar, s.elapsed_s.value, at, &proof, &s);
    }

    fn calendar(
        &mut self,
        calendar: Calendar,
        elapsed: Option<f64>,
        at: u64,
        proof: &str,
        s: &LuaSamples,
    ) {
        for (zone, utc) in [("local", false), ("utc", true)] {
            let (date, time) = elapsed.map(|s| calendar.split(s, utc)).unwrap_or_default();
            for (component, value) in [("date", date), ("time", time)] {
                let mut token = proof.to_owned();
                if value.is_some() {
                    token.push_str(&format!(":{}", s.local_start_s.continuity));
                    if utc {
                        token.push_str(&format!(":{}", s.local_minus_utc_s.continuity));
                    }
                    if component == "date" {
                        token.push_str(&format!(":{}", s.start_date.continuity));
                    }
                }
                self.observe(
                    (format!("mission.{zone}.{component}"), None),
                    Some((json!(value), at, token)),
                );
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_calendar_and_signed_day_carry() {
        let mut c = Calendar {
            start_date: NaiveDate::from_ymd_opt(2024, 2, 28),
            local_start_s: Some(84600.),
            local_minus_utc_s: Some(0),
        };
        assert_eq!(c.split(3600., true), c.split(3600., false));
        assert_eq!(c.split(3600., true).0.as_deref(), Some("2024-02-29"));
        assert_eq!(c.split(176400., true).0.as_deref(), Some("2024-03-02"));
        c.local_minus_utc_s = None;
        assert_eq!(c.split(3600., true), (None, None));
        c.start_date = None;
        c.local_minus_utc_s = Some(10800);
        assert_eq!(c.split(3600., true), (None, Some("21:30:00".into())));
        c.start_date = NaiveDate::from_ymd_opt(2025, 1, 1);
        c.local_start_s = Some(0.5);
        assert_eq!(
            c.split(0.5, true),
            (Some("2024-12-31".into()), Some("21:00:01".into()))
        );
        assert_eq!(Calendar::default().split(0., false), (None, None));
    }

    #[test]
    fn calendar_only_changes_do_not_publish_a_clock_anchor() {
        use super::super::{PublicationRef, Publisher};
        use serde_json::json;
        use std::time::{Duration, Instant};
        let mut p = Publisher::new("r".into(), Some(10.)).unwrap();
        let r = PublicationRef {
            provider: "p".into(),
            publication: "1".into(),
        };
        let start = Instant::now();
        p.observe(
            (ELAPSED.into(), None),
            Some((json!([3600., 0.]), 0, "run".into())),
        );
        let mut change = |calendar, ms| {
            let now = start + Duration::from_millis(ms);
            p.calendar(calendar, Some(3600.), ms, "run", &LuaSamples::default());
            let frame = p.flush(&r, now).unwrap().unwrap();
            p.submitted(&frame, now);
            frame["rows"].clone()
        };
        let full = Calendar {
            start_date: NaiveDate::from_ymd_opt(2024, 12, 31),
            local_start_s: Some(84600.),
            local_minus_utc_s: Some(10800),
        };
        let snapshot = change(full, 0);
        assert_eq!(snapshot[1][2], "2025-01-01");
        assert_eq!(snapshot[3][2], "2024-12-31");
        let no_offset = Calendar {
            local_minus_utc_s: None,
            ..full
        };
        let lost = change(no_offset, 100);
        assert_eq!(lost.as_array().unwrap().len(), 2);
        assert_eq!(lost[0][0], "mission.utc.date");
        assert_eq!(lost[1][0], "mission.utc.time");
        assert!(lost[0][2].is_null() && lost[1][2].is_null());
        let no_date = change(
            Calendar {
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
