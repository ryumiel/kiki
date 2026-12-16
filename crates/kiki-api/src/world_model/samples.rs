//! Qualified observation values for read-only relay projections.
use super::{WorldModel, SOURCE_DCS_LUA};
use chrono::{Datelike, Days, NaiveDate, NaiveTime};
use kiki_core::mission_context::Binding;
use std::time::{Duration, Instant};

/// A missing value is an observed invalidation. Only capture updates the clock.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Observed<T> {
    pub value: Option<T>,
    pub observed_at_ms: u64,
    pub continuity: u64,
}

impl<T> Observed<T> {
    pub(super) fn record(&mut self, value: Option<T>, elapsed: Duration) {
        if self.value.is_some() != value.is_some() {
            self.continuity = self
                .continuity
                .checked_add(1)
                .expect("observation continuity exhausted");
        }
        self.value = value;
        self.observed_at_ms = elapsed.as_millis() as u64;
    }
}

/// Only verified inputs for this run. None means the source cannot attest the value.
#[derive(Clone, Copy, Debug, Default)]
pub struct MissionClockInput {
    pub elapsed_s: Option<f64>,
    pub rate: Option<f64>,
    pub local_start_s: Option<f64>,
    pub start_date: Option<(i32, u32, u32)>,
    pub local_minus_utc_s: Option<i32>,
}

/// All fields here share one qualified Lua capture and source generation.
#[derive(Clone, Copy, Debug, Default)]
pub struct LuaSamples {
    pub source_generation: u64,
    pub altitude_ft: Observed<f32>,
    pub seat: Observed<u64>,
    pub fuel_lb: Observed<f64>,
    pub elapsed_s: Observed<f64>,
    pub rate: Observed<f64>,
    pub local_date: Observed<NaiveDate>,
    pub local_time: Observed<NaiveTime>,
    pub utc_date: Observed<NaiveDate>,
    pub utc_time: Observed<NaiveTime>,
    pub local_start_s: Observed<f64>,
    pub start_date: Observed<(i32, u32, u32)>,
    pub local_minus_utc_s: Observed<i32>,
}

/// Verified components from one sample. Never fill a gap from the last run.
#[derive(Default, Debug, Clone, Copy)]
struct Calendar {
    start_date: Option<NaiveDate>,
    local_start_s: Option<f64>,
    local_minus_utc_s: Option<i32>,
}

impl Calendar {
    fn split(self, elapsed: f64, utc: bool) -> (Option<NaiveDate>, Option<NaiveTime>) {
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
        (date.filter(|d| (1..=9999).contains(&d.year())), time)
    }
}

#[derive(Debug, Clone)]
pub(super) struct LuaCapture {
    receipt: super::SourceStatus,
    binding: Binding,
    marker: u64,
    connection: u64,
    samples: LuaSamples,
    pub(super) position: Observed<()>,
}

/// An associated capture supersedes the mission-only sample, including on expiry.
#[derive(Clone, Debug)]
pub(super) enum QueryClock {
    Mission(Option<(f64, Instant)>),
    Associated,
}

impl Default for QueryClock {
    fn default() -> Self {
        Self::Mission(None)
    }
}

impl WorldModel {
    /// Read the qualified clock without substituting processing time or old calendar fields.
    pub fn query_clock_sample(&self) -> Result<LuaSamples, &'static str> {
        match self.query_clock {
            QueryClock::Mission(None) => Err("unavailable"),
            QueryClock::Mission(Some((seconds, at))) => {
                if at.elapsed()
                    > Duration::from_secs(kiki_core::world_model_types::SOURCE_STALE_AFTER_SECS)
                {
                    return Err("stale");
                }
                Ok(LuaSamples {
                    source_generation: self.observations.validity_marker(SOURCE_DCS_LUA),
                    elapsed_s: Observed {
                        value: Some(seconds),
                        ..Default::default()
                    },
                    ..Default::default()
                })
            }
            QueryClock::Associated => {
                let capture = self.lua_capture.as_ref().ok_or("unavailable")?;
                if capture.samples.elapsed_s.value.is_none()
                    || !capture
                        .binding
                        .player_matches(&self.context.lifecycle.binding())
                {
                    return Err("unavailable");
                }
                if capture.receipt.realtime_stale() {
                    return Err("stale");
                }
                self.lua_samples().copied().ok_or("unavailable")
            }
        }
    }

    pub(super) fn query_clock_validity(&self) -> String {
        match self.query_clock_sample() {
            Err(status) => status.into(),
            Ok(s) => format!(
                "{}:{}:{}:{}:{}:{}",
                s.source_generation,
                s.elapsed_s.continuity,
                s.local_date.continuity,
                s.local_time.continuity,
                s.utc_date.continuity,
                s.utc_time.continuity
            ),
        }
    }

    pub(super) fn capture_lua_samples(
        &mut self,
        clock: MissionClockInput,
        seat: Option<u64>,
        altitude: Option<f32>,
        at: Instant,
    ) {
        let binding = self.context.lifecycle.binding();
        let marker = self.observations.validity_marker(SOURCE_DCS_LUA);
        let connection = self
            .source_continuity
            .get(SOURCE_DCS_LUA)
            .copied()
            .unwrap_or_default();

        // Keep adapter age independent of the legacy processing-time heartbeat.
        let mut receipt = self.sources[SOURCE_DCS_LUA].clone();
        receipt.last_seen_at = Some(at);
        let elapsed = at.duration_since(*self.sampling_started.get_or_insert(at));
        let mut position = self
            .lua_capture
            .as_ref()
            .map(|c| c.position)
            .unwrap_or_default();
        position.record(self.snapshot_v2.lua.ownship_position.map(|_| ()), elapsed);
        let mut samples = LuaSamples::default();
        if let Some(prev) = &self.lua_capture {
            samples = prev.samples;
            if prev.receipt.realtime_stale()
                || prev.marker != marker
                || prev.connection != connection
                || !prev.binding.player_matches(&binding)
            {
                samples.source_generation = samples
                    .source_generation
                    .checked_add(1)
                    .expect("Lua generation exhausted");
            }
        }
        samples
            .seat
            .record(seat.filter(|s| *s < (1 << 53)), elapsed);
        samples
            .altitude_ft
            .record(altitude.filter(|v| v.is_finite()), elapsed);
        samples
            .fuel_lb
            .record(super::fuel_lb(&self.snapshot_v2.lua), elapsed);
        let valid = |v: &f64| v.is_finite() && *v >= 0.;
        let rate = clock.rate.filter(valid);
        // Preserve a pause and resume between relay ticks, even at the original rate.
        if rate.is_some() && samples.rate.value.is_some() && rate != samples.rate.value {
            samples.rate.continuity = samples
                .rate
                .continuity
                .checked_add(1)
                .expect("rate continuity exhausted");
        }
        samples
            .elapsed_s
            .record(clock.elapsed_s.filter(valid), elapsed);
        samples.rate.record(rate, elapsed);
        samples.local_start_s.record(
            clock.local_start_s.filter(|s| (0.0..86400.0).contains(s)),
            elapsed,
        );
        samples.start_date.record(clock.start_date, elapsed);
        samples.local_minus_utc_s.record(
            clock.local_minus_utc_s.filter(|s| s.unsigned_abs() < 86400),
            elapsed,
        );
        let calendar = Calendar {
            start_date: samples
                .start_date
                .value
                .filter(|(year, _, _)| (1..=9999).contains(year))
                .and_then(|(y, m, d)| NaiveDate::from_ymd_opt(y, m, d)),
            local_start_s: samples.local_start_s.value,
            local_minus_utc_s: samples.local_minus_utc_s.value,
        };
        let split = |utc| {
            samples
                .elapsed_s
                .value
                .map(|s| calendar.split(s, utc))
                .unwrap_or_default()
        };
        let (date, time) = split(false);
        samples.local_date.record(date, elapsed);
        samples.local_time.record(time, elapsed);
        let (date, time) = split(true);
        samples.utc_date.record(date, elapsed);
        samples.utc_time.record(time, elapsed);
        self.query_clock = QueryClock::Associated;
        self.lua_capture = Some(LuaCapture {
            position,
            receipt,
            binding,
            marker,
            connection,
            samples,
        });
    }

    /// A later receipt can revoke a capture but cannot attest its cached values.
    pub fn lua_samples(&self) -> Option<&LuaSamples> {
        let capture = self.lua_capture.as_ref()?;
        (!capture.receipt.realtime_stale()
            && self.ownship_source_current()
            && capture
                .binding
                .player_matches(&self.context.lifecycle.binding())
            && self
                .source_continuity
                .get(SOURCE_DCS_LUA)
                .copied()
                .unwrap_or_default()
                == capture.connection
            && self.observations.validity_marker(SOURCE_DCS_LUA) == capture.marker)
            .then_some(&capture.samples)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn fuel_requires_both_components_in_the_same_player_capture() {
        use kiki_core::context_v2::LuaSnapshot;
        let mut world = super::WorldModel::default();
        world.context.active("mission", Some("first"));
        world.producer_context_enabled = true;
        let mut sample = LuaSnapshot {
            fuel_internal_kg: Some(0.),
            fuel_external_kg: Some(0.),
            ..Default::default()
        };
        world.update_from_associated_lua(&sample);
        let zero = world.lua_samples().unwrap().fuel_lb;
        assert_eq!(zero.value, Some(0.));
        for invalid in [None, Some(-1.), Some(f32::INFINITY), Some(f32::NAN)] {
            sample.fuel_external_kg = invalid;
            world.update_from_associated_lua(&sample);
            assert_eq!(world.lua_samples().unwrap().fuel_lb.value, None);
        }
        sample.fuel_external_kg = Some(0.);
        world.update_from_associated_lua(&sample);
        let recovered = world.lua_samples().unwrap().fuel_lb;
        assert_eq!(recovered.value, Some(0.));
        assert_ne!(recovered.continuity, zero.continuity);
        world.context.active("mission", Some("other"));
        assert!(world.lua_samples().is_none());
    }
    use super::*;
    use std::time::Duration;

    #[test]
    fn partial_calendar_and_signed_day_carry() {
        let display = |c: Calendar, s, utc| {
            let (d, t) = c.split(s, utc);
            (d.map(|d| d.to_string()), t.map(|t| t.to_string()))
        };
        let mut c = Calendar {
            start_date: NaiveDate::from_ymd_opt(2024, 2, 28),
            local_start_s: Some(84600.),
            local_minus_utc_s: Some(0),
        };
        assert_eq!(display(c, 3600., true), display(c, 3600., false));
        assert_eq!(display(c, 3600., true).0.as_deref(), Some("2024-02-29"));
        assert_eq!(display(c, 176400., true).0.as_deref(), Some("2024-03-02"));
        c.local_minus_utc_s = None;
        assert_eq!(display(c, 3600., true), (None, None));
        c.start_date = None;
        c.local_minus_utc_s = Some(10800);
        assert_eq!(display(c, 3600., true), (None, Some("21:30:00".into())));
        c.start_date = NaiveDate::from_ymd_opt(2025, 1, 1);
        c.local_start_s = Some(0.5);
        assert_eq!(
            display(c, 0.5, true),
            (Some("2024-12-31".into()), Some("21:00:01".into()))
        );
        assert_eq!(Calendar::default().split(0., false), (None, None));
    }

    #[test]
    fn clock_replaces_evidence_and_tracks_coalesced_rate_changes() {
        let mut model = WorldModel {
            producer_context_enabled: true,
            ..WorldModel::default()
        };
        model.context.active("run", Some("seat"));
        let mut capture = |clock| {
            model.update_from_associated_lua_with_clock(&Default::default(), clock);
            *model.lua_samples().unwrap()
        };
        let full = MissionClockInput {
            elapsed_s: Some(0.),
            rate: Some(1.),
            start_date: Some((2024, 1, 1)),
            local_start_s: Some(0.),
            local_minus_utc_s: Some(0),
        };
        let first = capture(full);
        assert_eq!(first.local_minus_utc_s.value, Some(0));
        assert_eq!(first.local_date.value.unwrap().to_string(), "2024-01-01");
        assert_eq!(first.utc_time.value.unwrap().to_string(), "00:00:00");
        capture(MissionClockInput {
            rate: Some(0.),
            ..full
        });
        let resumed = capture(full);
        assert_ne!(first.rate.continuity, resumed.rate.continuity);
        assert_eq!(first.elapsed_s.continuity, resumed.elapsed_s.continuity);
        let bare = capture(MissionClockInput {
            elapsed_s: Some(1.),
            rate: Some(f64::NAN),
            ..Default::default()
        });
        assert_eq!(bare.elapsed_s.value, Some(1.));
        assert_eq!(bare.rate.value, None);
        assert_eq!(bare.start_date.value, None);
        assert_eq!(bare.local_minus_utc_s.value, None);
        assert_eq!(bare.local_start_s.value, None);
        assert_eq!(bare.local_date.value, None);
        assert_eq!(bare.utc_time.value, None);
    }

    #[test]
    fn repeated_observation_refreshes_only_local_capture_time() {
        let mut model = WorldModel {
            producer_context_enabled: true,
            ..WorldModel::default()
        };
        model.context.active("run", Some("seat"));
        model.update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
            altitude_ft: Some(1200.),
            ..Default::default()
        });
        let first = model.lua_samples().unwrap().altitude_ft;
        let at = model.sources[SOURCE_DCS_LUA].last_seen_at.unwrap();
        model.capture_lua_samples(
            MissionClockInput::default(),
            None,
            Some(1200.),
            at + Duration::from_millis(50),
        );
        let second = model.lua_samples().unwrap().altitude_ft;
        assert_eq!(second.observed_at_ms, first.observed_at_ms + 50);
        assert_eq!(second.continuity, first.continuity);
        assert_eq!(model.lua_samples().unwrap().altitude_ft, second);
        model.context.player_changed(Some("replacement"));
        assert!(model.lua_samples().is_none());
    }
}
