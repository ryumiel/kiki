use std::collections::HashMap;

use kiki_core::f14_display::{TidClassification, TidContext, TidSample};
use kiki_core::f14_navigation::{F14MissionPlan, F14PlanSlot};
use kiki_core::mission_context::Binding;
use serde::Serialize;

use super::{WorldModel, SOURCE_VAICOM_STATE};

const SLOTS: [&str; 9] = [
    "WAY PT 1", "WAY PT 2", "WAY PT 3", "FP", "IP", "DP", "HA", "ST", "HB",
];

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Coordinate {
    pub latitude_deg: f64,
    pub longitude_deg: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct ObservedCoordinate {
    pub value: Coordinate,
    pub observed_at_ms: u64,
    pub source: &'static str,
}

#[derive(Clone, Debug, Serialize)]
pub struct ObservedAltitude {
    pub feet: i32,
    pub observed_at_ms: u64,
    pub source: &'static str,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum ReadoutState {
    #[default]
    Unobserved,
    Blank,
    Incomplete,
    Confirmed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EntryState {
    Latitude,
    Longitude,
    Reselect,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct CockpitSlot {
    state: ReadoutState,
    pub coordinate: Option<ObservedCoordinate>,
    pub altitude: Option<ObservedAltitude>,
    pub state_observed_at_ms: Option<u64>,
    #[serde(skip)]
    entry: Option<EntryState>,
}

#[derive(Clone, Debug)]
struct PlanObservation {
    instant: Option<std::time::Instant>,
    plan: F14MissionPlan,
    registration: String,
    observed_at_ms: u64,
}

#[derive(Clone, Debug, Default)]
pub(super) struct F14NavigationState {
    revisions: HashMap<String, u64>,
    readouts: HashMap<String, super::Observed<()>>,
    binding: Option<Binding>,
    plan: Option<PlanObservation>,
    cockpit: HashMap<String, CockpitSlot>,
    selected: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct MissionSlot {
    pub availability: &'static str,
    pub value: Option<F14PlanSlot>,
    pub observed_at_ms: Option<u64>,
    pub source: &'static str,
}

#[derive(Clone, Debug, Serialize)]
pub struct NavigationSlot {
    pub slot: &'static str,
    pub mission: MissionSlot,
    pub cockpit: CockpitSlot,
    pub comparison: &'static str,
}

#[derive(Clone, Debug, Serialize)]
pub struct NavigationPoints {
    pub availability: &'static str,
    pub cockpit_readout_availability: kiki_core::f14_display::Availability,
    pub slots: Vec<NavigationSlot>,
}

fn parse_coordinate(value: &str, positive: &str, negative: &str, maximum: f64) -> Option<f64> {
    let (sign, tail) = if let Some(tail) = value.strip_prefix(positive) {
        (1.0, tail)
    } else {
        (-1.0, value.strip_prefix(negative)?)
    };
    let (degrees, minutes) = tail.strip_suffix('\'')?.split_once('@')?;
    let degrees: f64 = degrees.parse().ok()?;
    let minutes: f64 = minutes.parse().ok()?;
    if !degrees.is_finite()
        || !minutes.is_finite()
        || degrees < 0.0
        || minutes < 0.0
        || minutes >= 60.0
    {
        return None;
    }
    let result = degrees + minutes / 60.0;
    (result <= maximum).then_some(sign * result)
}

fn coordinate(sample: &TidSample) -> Option<Coordinate> {
    Some(Coordinate {
        latitude_deg: parse_coordinate(sample.left.as_deref()?, "LN ", "LS ", 90.0)?,
        longitude_deg: parse_coordinate(sample.right.as_deref()?, "LE ", "LW ", 180.0)?,
    })
}

fn rounded_minutes(value: f64) -> i64 {
    (value * 600.0).round() as i64
}

impl WorldModel {
    pub(super) fn withdraw_f14_navigation(&mut self, mission_changed: bool) {
        if mission_changed
            || self.f14_navigation.binding.as_ref() != Some(&self.context.lifecycle.binding())
        {
            self.f14_navigation = F14NavigationState::default();
        } else if self.f14_navigation.plan.as_ref().is_some_and(|plan| {
            self.observations.registration(SOURCE_VAICOM_STATE) != Some(plan.registration.as_str())
        }) {
            self.f14_navigation.plan = None;
        }
    }

    fn ensure_f14_navigation_binding(&mut self) {
        let binding = self.context.lifecycle.binding();
        if self.f14_navigation.binding.as_ref() != Some(&binding) {
            self.f14_navigation = F14NavigationState {
                binding: Some(binding),
                ..Default::default()
            };
        }
    }

    pub fn update_f14_mission_plan(
        &mut self,
        plan: F14MissionPlan,
        registration: &str,
        observed_at_ms: u64,
    ) -> bool {
        if !self.context.player_available()
            || self.observations.registration(SOURCE_VAICOM_STATE) != Some(registration)
            || !plan.valid()
        {
            return false;
        }
        if self
            .f14_navigation
            .plan
            .as_ref()
            .is_some_and(|previous| previous.plan != plan)
        {
            self.context_snapshot();
        }
        self.ensure_f14_navigation_binding();
        let instant = self
            .observations
            .reference_instant(SOURCE_VAICOM_STATE, observed_at_ms);
        if let Some(at) = instant {
            self.sampling_started.get_or_insert(at);
        }
        for slot in SLOTS {
            let previous = self.f14_navigation.plan.as_ref();
            if previous.is_none_or(|old| {
                old.registration != registration
                    || old.plan.available != plan.available
                    || old.plan.slots.iter().find(|s| s.slot == slot)
                        != plan.slots.iter().find(|s| s.slot == slot)
            }) {
                *self
                    .f14_navigation
                    .revisions
                    .entry(slot.into())
                    .or_default() += 1;
            }
        }
        // Channel and band form a bounded key space. Keep revisions across
        // removal so an identical station returning still breaks continuity.
        let old = self.f14_navigation.plan.as_ref();
        let before = old.map_or(&[][..], |o| o.plan.fixed_beacons.as_slice());
        let after = plan.fixed_beacons.as_slice();
        let rebound = old.is_some_and(|o| o.registration != registration);
        if before != after || rebound {
            let channels = before
                .iter()
                .chain(after)
                .map(|s| (s.channel, &s.band))
                .collect::<std::collections::BTreeSet<_>>();
            for (channel, band) in channels {
                let tuned = |s: &&kiki_core::f14_navigation::F14FixedBeacon| {
                    s.channel == channel && &s.band == band
                };
                if rebound || before.iter().filter(tuned).ne(after.iter().filter(tuned)) {
                    *self
                        .f14_navigation
                        .revisions
                        .entry(format!("tacan:{channel}{band}"))
                        .or_default() += 1;
                }
            }
        }
        self.f14_navigation.plan = Some(PlanObservation {
            instant,
            plan,
            registration: registration.to_owned(),
            observed_at_ms,
        });
        true
    }

    pub(super) fn record_slot_receipt(
        &mut self,
        slot: &str,
        at: super::observations::ObservationTime,
    ) {
        if self
            .f14_navigation
            .cockpit
            .get(slot)
            .is_some_and(|s| s.state_observed_at_ms == Some(at.unix_ms()))
        {
            let elapsed = std::time::Duration::from_millis(self.sample_ms(at.instant));
            let valid = self.f14_navigation.cockpit[slot].state == ReadoutState::Confirmed;
            self.f14_navigation
                .readouts
                .entry(slot.into())
                .or_default()
                .record(valid.then_some(()), elapsed);
        }
    }

    pub(super) fn plan_evidence(&self, key: &str) -> Option<(&'static str, u64, u64)> {
        Some((
            "f14_mission_plan",
            *self.f14_navigation.revisions.get(key)?,
            self.sample_ms(self.f14_navigation.plan.as_ref()?.instant?),
        ))
    }

    pub(super) fn slot_evidence(&self, slot: &str) -> Option<(&'static str, u64, u64)> {
        let point = self.f14_navigation_coordinate(slot)?;
        if point.source == "tid_cap" {
            let evidence = self.f14_navigation.readouts.get(slot)?;
            Some((point.source, evidence.continuity, evidence.observed_at_ms))
        } else {
            self.plan_evidence(slot)
        }
    }

    pub(super) fn apply_f14_navigation_readout(
        &mut self,
        context: &TidClassification,
        sample: &TidSample,
        observed_at_ms: u64,
    ) {
        if !self.context.player_available()
            || context.context != TidContext::NavigationSlot
            || !sample.available
        {
            return;
        }
        let Some(slot) = context.slot.filter(|slot| SLOTS.contains(slot)) else {
            return;
        };
        self.ensure_f14_navigation_binding();
        if self
            .f14_navigation
            .selected
            .as_deref()
            .is_some_and(|selected| selected != slot)
        {
            if let Some(previous) = self
                .f14_navigation
                .selected
                .as_ref()
                .and_then(|selected| self.f14_navigation.cockpit.get_mut(selected))
            {
                if previous.entry.is_some() {
                    previous.entry = Some(EntryState::Reselect);
                }
            }
        }
        self.f14_navigation.selected = Some(slot.to_owned());
        let value = self
            .f14_navigation
            .cockpit
            .entry(slot.to_owned())
            .or_default();
        let Some(input) = sample.input.as_deref() else {
            return;
        };
        if !input.is_empty() {
            if input.starts_with("AL") {
                return;
            }
            if input.starts_with("LN") || input.starts_with("LS") {
                value.entry = Some(EntryState::Latitude);
            } else if input.starts_with("LE") || input.starts_with("LW") {
                value.entry = Some(EntryState::Longitude);
            }
            value.state = ReadoutState::Incomplete;
            value.state_observed_at_ms = Some(observed_at_ms);
            return;
        }
        if context.function == Some("coordinates") {
            if let Some(coordinate) = coordinate(sample) {
                if value.entry == Some(EntryState::Latitude)
                    && !value.coordinate.as_ref().is_some_and(|previous| {
                        let old_longitude = rounded_minutes(previous.value.longitude_deg);
                        old_longitude != 0
                            && old_longitude == rounded_minutes(coordinate.longitude_deg)
                    })
                {
                    return;
                }
                value.coordinate = Some(ObservedCoordinate {
                    value: coordinate,
                    observed_at_ms,
                    source: "tid_cap",
                });
                value.entry = None;
                value.state = ReadoutState::Confirmed;
                value.state_observed_at_ms = Some(observed_at_ms);
            }
        } else if context.function == Some("blank") && value.entry.is_none() {
            value.coordinate = None;
            value.state = ReadoutState::Blank;
            value.state_observed_at_ms = Some(observed_at_ms);
        } else if context.function == Some("altitude") {
            if let Some(feet) = sample
                .left
                .as_deref()
                .and_then(|left| left.strip_prefix("AL "))
                .and_then(|altitude| altitude.parse::<i32>().ok())
            {
                value.altitude = Some(ObservedAltitude {
                    feet,
                    observed_at_ms,
                    source: "tid_cap",
                });
            }
        }
    }

    pub(super) fn f14_fixed_beacons<'a>(
        &'a self,
        channel: u16,
        band: &'a str,
    ) -> impl Iterator<Item = &'a kiki_core::f14_navigation::F14FixedBeacon> {
        self.f14_navigation
            .plan
            .iter()
            .filter(|plan| {
                self.context.player_available()
                    && self.f14_navigation.binding.as_ref()
                        == Some(&self.context.lifecycle.binding())
                    && self.observations.registration(SOURCE_VAICOM_STATE)
                        == Some(plan.registration.as_str())
                    && plan.plan.available
            })
            .flat_map(|plan| &plan.plan.fixed_beacons)
            .filter(move |station| station.channel == channel && station.band == band)
    }

    pub fn f14_navigation_points(&self) -> NavigationPoints {
        let current = self.context.player_available()
            && self.f14_navigation.binding.as_ref() == Some(&self.context.lifecycle.binding());
        let observation = self.f14_navigation.plan.as_ref().filter(|plan| {
            current
                && self.observations.registration(SOURCE_VAICOM_STATE)
                    == Some(plan.registration.as_str())
        });
        let plan = observation.filter(|plan| plan.plan.available);
        NavigationPoints {
            availability: if current && (plan.is_some() || !self.f14_navigation.cockpit.is_empty())
            {
                "available"
            } else {
                "unavailable"
            },
            cockpit_readout_availability: self.f14_display_status().tid.availability,
            slots: SLOTS
                .into_iter()
                .map(|slot| {
                    let initial = plan
                        .and_then(|plan| plan.plan.slots.iter().find(|point| point.slot == slot));
                    let cockpit = if current {
                        self.f14_navigation
                            .cockpit
                            .get(slot)
                            .cloned()
                            .unwrap_or_default()
                    } else {
                        CockpitSlot::default()
                    };
                    let comparison = match (initial, cockpit.coordinate.as_ref()) {
                        (Some(plan), Some(observed))
                            if rounded_minutes(plan.latitude_deg)
                                == rounded_minutes(observed.value.latitude_deg)
                                && rounded_minutes(plan.longitude_deg)
                                    == rounded_minutes(observed.value.longitude_deg) =>
                        {
                            "matching"
                        }
                        (Some(_), Some(_)) => "differing",
                        _ => "insufficient",
                    };
                    NavigationSlot {
                        slot,
                        mission: MissionSlot {
                            availability: if initial.is_some() {
                                "available"
                            } else if plan.is_some_and(|plan| {
                                plan.plan
                                    .unknown_slots
                                    .iter()
                                    .any(|unknown| unknown == slot)
                            }) {
                                "unknown"
                            } else if plan.is_some() {
                                "absent"
                            } else {
                                "unavailable"
                            },
                            value: initial.cloned(),
                            observed_at_ms: observation.map(|p| p.observed_at_ms),
                            source: "f14_mission_plan",
                        },
                        cockpit,
                        comparison,
                    }
                })
                .collect(),
        }
    }

    pub fn f14_navigation_coordinate(&self, slot: &str) -> Option<ObservedCoordinate> {
        let entry = self
            .f14_navigation_points()
            .slots
            .into_iter()
            .find(|entry| entry.slot == slot)?;
        match entry.cockpit.state {
            ReadoutState::Confirmed => return entry.cockpit.coordinate,
            ReadoutState::Incomplete | ReadoutState::Blank => return None,
            ReadoutState::Unobserved => {}
        }
        let plan = entry.mission.value?;
        if matches!(
            plan.provenance,
            kiki_core::f14_navigation::F14PlanProvenance::RouteCandidate { .. }
        ) {
            return None;
        }
        Some(ObservedCoordinate {
            value: Coordinate {
                latitude_deg: plan.latitude_deg,
                longitude_deg: plan.longitude_deg,
            },
            observed_at_ms: entry.mission.observed_at_ms?,
            source: "f14_mission_plan",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::observations::ObservationTime;
    use super::*;
    use kiki_core::f14_display::classify_tid;
    use kiki_core::f14_navigation::F14PlanProvenance;

    fn model() -> WorldModel {
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        world.observations.ready(
            SOURCE_VAICOM_STATE,
            "panel",
            world.context.lifecycle.mission_id.as_deref(),
            ObservationTime::now(),
        );
        world
    }

    fn read(
        world: &mut WorldModel,
        slot: usize,
        roller: u16,
        input: &str,
        left: &str,
        right: &str,
        time: u64,
    ) {
        let sample = TidSample {
            available: true,
            input: Some(input.into()),
            left: Some(left.into()),
            right: Some(right.into()),
            extra_left: Some(String::new()),
            extra_right: Some(String::new()),
            track_br: false,
            track_aspect: false,
        };
        let mut buttons = [false; 10];
        buttons[slot] = true;
        let context = classify_tid(&sample, Some(3), Some(roller), &buttons, true, time);
        assert_eq!(context.context, TidContext::NavigationSlot);
        world.apply_f14_navigation_readout(&context, &sample, time);
    }

    fn row<'a>(points: &'a NavigationPoints, slot: &str) -> &'a NavigationSlot {
        points.slots.iter().find(|row| row.slot == slot).unwrap()
    }

    #[test]
    fn elvis54_seven_slots_match_plan_and_unknown_is_distinct_from_absent() {
        let mut world = model();
        let values = [
            (
                "WAY PT 1",
                43.39016186268995,
                40.00763500450561,
                "LN 43@23.4'",
                "LE 40@00.5'",
                0,
                16383,
            ),
            (
                "FP",
                43.15001575699043,
                40.34166748637277,
                "LN 43@09.0'",
                "LE 40@20.5'",
                3,
                32767,
            ),
            (
                "IP",
                42.14860089788805,
                34.935708737907596,
                "LN 42@08.9'",
                "LE 34@56.1'",
                4,
                40959,
            ),
            (
                "ST",
                42.12722263317511,
                34.935695733164046,
                "LN 42@07.6'",
                "LE 34@56.1'",
                8,
                24575,
            ),
            (
                "HB",
                41.44567185859097,
                40.52538563938025,
                "LN 41@26.7'",
                "LE 40@31.5'",
                5,
                49151,
            ),
            (
                "DP",
                42.10350237470956,
                34.933697865198546,
                "LN 42@06.2'",
                "LE 34@56.0'",
                6,
                0,
            ),
            (
                "HA",
                42.07855389592842,
                34.93287640539043,
                "LN 42@04.7'",
                "LE 34@56.0'",
                7,
                0,
            ),
        ];
        let slots = values
            .iter()
            .map(|(name, lat, lon, _, _, _, _)| F14PlanSlot {
                slot: (*name).into(),
                latitude_deg: *lat,
                longitude_deg: *lon,
                planned_altitude_m: None,
                provenance: match *name {
                    "WAY PT 1" => F14PlanProvenance::Route {
                        index: 2,
                        point_type: "Turning Point".into(),
                        alt_type: None,
                    },
                    "HB" => F14PlanProvenance::RouteCandidate {
                        index: 1,
                        point_type: "TakeOffParking".into(),
                        alt_type: None,
                    },
                    _ => F14PlanProvenance::Named {
                        text_comment: (*name).into(),
                    },
                },
            })
            .collect();
        let plan = F14MissionPlan {
            fixed_beacons: Vec::new(),
            source: "f14_mission_plan".into(),
            available: true,
            slots,
            unknown_slots: Vec::new(),
        };
        world.producer_context_enabled = true;
        let mut time = ObservationTime::now();
        world.sampling_started = Some(time.instant);
        let mut revised = plan.clone();
        for expected in [10, 20] {
            time.instant += std::time::Duration::from_millis(10);
            world
                .observations
                .receive(SOURCE_VAICOM_STATE, "panel", "reference", None, time);
            assert!(world.update_f14_mission_plan(revised.clone(), "panel", time.unix_ms()));
            let samples = world.condition_samples();
            let slot = samples
                .destinations
                .iter()
                .find(|d| d.id == "steer:WAY PT 1")
                .unwrap();
            assert_eq!(slot.eta_at_ms, expected);
            assert!(slot
                .eta_proof
                .contains(&format!("f14_mission_plan:{}", expected / 10)));
            revised.slots[0].latitude_deg += 0.01;
        }
        assert!(world.update_f14_mission_plan(plan, "panel", 10));
        assert_eq!(
            world.f14_navigation_coordinate("WAY PT 1").unwrap().source,
            "f14_mission_plan"
        );
        assert!(world.f14_navigation_coordinate("HB").is_none());
        for (_, _, _, left, right, button, roller) in values {
            read(&mut world, button, roller, "", left, right, 11);
        }
        let result = world.f14_navigation_points();
        for name in ["WAY PT 1", "FP", "IP", "ST", "HB", "DP", "HA"] {
            assert_eq!(row(&result, name).comparison, "matching", "{name}");
        }
        assert_eq!(row(&result, "WAY PT 2").mission.availability, "absent");
        assert_eq!(row(&result, "WAY PT 3").mission.availability, "absent");
        assert!(matches!(
            row(&result, "HB")
                .mission
                .value
                .as_ref()
                .unwrap()
                .provenance,
            F14PlanProvenance::RouteCandidate { .. }
        ));
        let unknown = F14MissionPlan {
            fixed_beacons: Vec::new(),
            source: "f14_mission_plan".into(),
            available: true,
            slots: Vec::new(),
            unknown_slots: vec!["HB".into()],
        };
        assert!(world.update_f14_mission_plan(unknown, "panel", 12));
        assert_eq!(
            row(&world.f14_navigation_points(), "HB")
                .mission
                .availability,
            "unknown"
        );
        world
            .observations
            .close(SOURCE_VAICOM_STATE, ObservationTime::now());
        assert_eq!(
            row(&world.f14_navigation_points(), "FP")
                .mission
                .availability,
            "unavailable"
        );
        assert!(row(&world.f14_navigation_points(), "FP")
            .cockpit
            .coordinate
            .is_some());
    }

    #[test]
    fn incomplete_latitude_then_longitude_preserves_confirmed_pair_and_altitude() {
        let mut world = model();
        read(&mut world, 1, 16383, "", "LN 31@35.9'", "LE 34@30.4'", 1);
        read(
            &mut world,
            1,
            16383,
            "LN 31@36'0",
            "LN 31@35.9'",
            "LE 34@30.4'",
            2,
        );
        read(&mut world, 1, 16383, "", "LN 31@36.0'", "LE 0@00.0'", 3);
        let result = world.f14_navigation_points();
        let previous = row(&result, "WAY PT 2")
            .cockpit
            .coordinate
            .as_ref()
            .unwrap();
        assert_eq!(previous.observed_at_ms, 1);
        assert_eq!(
            row(&result, "WAY PT 2").cockpit.state,
            ReadoutState::Incomplete
        );
        read(
            &mut world,
            1,
            16383,
            "LE 034@30'4",
            "LN 31@36.0'",
            "LE 0@00.0'",
            4,
        );
        read(&mut world, 1, 16383, "", "LN 31@36.0'", "LE 34@30.4'", 5);
        assert_eq!(
            row(&world.f14_navigation_points(), "WAY PT 2")
                .cockpit
                .coordinate
                .as_ref()
                .unwrap()
                .observed_at_ms,
            5
        );
        read(&mut world, 1, 16383, "", "AL -0", "", 6);
        assert_eq!(
            row(&world.f14_navigation_points(), "WAY PT 2")
                .cockpit
                .altitude
                .as_ref()
                .unwrap()
                .feet,
            0
        );
        read(
            &mut world,
            1,
            16383,
            "LN 31@35'9",
            "LN 31@36.0'",
            "LE 34@30.4'",
            7,
        );
        read(&mut world, 0, 16383, "", "LN 30@00.0'", "LE 30@00.0'", 8);
        read(&mut world, 1, 16383, "", "LN 31@35.9'", "LE 34@30.4'", 9);
        let restored = world.f14_navigation_points();
        assert_eq!(
            row(&restored, "WAY PT 2")
                .cockpit
                .coordinate
                .as_ref()
                .unwrap()
                .observed_at_ms,
            9
        );
        assert_eq!(
            row(&restored, "WAY PT 2")
                .cockpit
                .altitude
                .as_ref()
                .unwrap()
                .observed_at_ms,
            6
        );
        world.context.player_changed(Some("other"));
        assert_eq!(
            row(&world.f14_navigation_points(), "WAY PT 2")
                .cockpit
                .state,
            ReadoutState::Unobserved
        );
    }

    #[test]
    fn unrelated_readout_does_not_refresh_slot_and_blank_is_a_confirmed_observation() {
        let mut world = model();
        read(&mut world, 1, 16383, "", "LN 31@35.9'", "LE 34@30.4'", 1);
        let track = TidSample {
            available: true,
            input: None,
            left: None,
            right: None,
            extra_left: None,
            extra_right: None,
            track_br: true,
            track_aspect: true,
        };
        let selected_track = classify_tid(&track, Some(3), Some(16383), &[false; 10], true, 2);
        world.apply_f14_navigation_readout(&selected_track, &track, 2);
        let unchanged = world.f14_navigation_points();
        assert_eq!(
            row(&unchanged, "WAY PT 2")
                .cockpit
                .coordinate
                .as_ref()
                .unwrap()
                .observed_at_ms,
            1
        );
        read(&mut world, 3, 32767, "", "", "", 3);
        let result = world.f14_navigation_points();
        assert_eq!(row(&result, "FP").cockpit.state, ReadoutState::Blank);
        assert_eq!(row(&result, "FP").cockpit.state_observed_at_ms, Some(3));
        assert!(row(&result, "FP").cockpit.coordinate.is_none());
        assert_eq!(row(&result, "IP").cockpit.state, ReadoutState::Unobserved);
    }

    #[test]
    fn sinai_cap_and_jester_readback_sequences_keep_initial_plan_and_follow_edits() {
        // Clock offsets in milliseconds from midnight, copied from the two
        // 2026-12-04-741-*-edit-restore.txt probe logs.
        let cap = [
            (46989442, 1, "LN 31@35.9'", "LE 34@30.4'"),
            (47007520, 1, "LN 31@36.0'", "LE 34@30.4'"),
            (47017610, 0, "LN 31@20.1'", "LE 34@14.5'"),
            (47027646, 1, "LN 31@36.0'", "LE 34@30.4'"),
            (47045704, 1, "LN 31@35.9'", "LE 34@30.4'"),
            (47059795, 0, "LN 31@20.1'", "LE 34@14.5'"),
            (47063859, 1, "LN 31@35.9'", "LE 34@30.4'"),
        ];
        let jester = [
            (48341412, 1, "LN 31@35.9'", "LE 34@30.4'"),
            (48347424, 1, "LN 31@36.0'", "LE 34@30.4'"),
            (48391574, 0, "LN 31@13.5'", "LE 34@40.6'"),
            (48393582, 1, "LN 31@36.0'", "LE 34@30.4'"),
            (48399603, 1, "LN 31@35.9'", "LE 34@30.4'"),
        ];
        for rows in [&cap[..], &jester[..]] {
            let mut world = model();
            let plan = F14MissionPlan {
                fixed_beacons: Vec::new(),
                source: "f14_mission_plan".into(),
                available: true,
                slots: vec![F14PlanSlot {
                    slot: "WAY PT 2".into(),
                    latitude_deg: 31.0 + 35.9 / 60.0,
                    longitude_deg: 34.0 + 30.4 / 60.0,
                    planned_altitude_m: None,
                    provenance: F14PlanProvenance::Route {
                        index: 3,
                        point_type: "Turning Point".into(),
                        alt_type: None,
                    },
                }],
                unknown_slots: Vec::new(),
            };
            assert!(world.update_f14_mission_plan(plan, "panel", 1));
            assert_eq!(
                world.f14_navigation_coordinate("WAY PT 2").unwrap().source,
                "f14_mission_plan"
            );
            for &(time, button, lat, lon) in &rows[..4] {
                read(&mut world, button, 16383, "", lat, lon, time);
            }
            assert_eq!(
                row(&world.f14_navigation_points(), "WAY PT 2").comparison,
                "differing"
            );
            for &(time, button, lat, lon) in &rows[4..] {
                read(&mut world, button, 16383, "", lat, lon, time);
            }
            let points = world.f14_navigation_points();
            let point = row(&points, "WAY PT 2");
            assert_eq!(point.comparison, "matching");
            assert_eq!(point.mission.observed_at_ms, Some(1));
            assert_eq!(
                point.cockpit.coordinate.as_ref().unwrap().observed_at_ms,
                rows.last().unwrap().0
            );
        }
    }

    #[test]
    fn settled_tid_sample_updates_slot_without_waiting_for_a_query() {
        use super::super::SOURCE_DCS_LUA;
        use kiki_core::context_v2::ControlValue;
        let mut world = model();
        let start = ObservationTime {
            wall: std::time::SystemTime::now() - std::time::Duration::from_secs(1),
            instant: std::time::Instant::now() - std::time::Duration::from_secs(1),
        };
        let at = |ms| ObservationTime {
            wall: start.wall + std::time::Duration::from_millis(ms),
            instant: start.instant + std::time::Duration::from_millis(ms),
        };
        world.observations.ready(
            SOURCE_DCS_LUA,
            "export",
            world.context.lifecycle.mission_id.as_deref(),
            start,
        );
        let mut values = HashMap::new();
        values.insert("RIO_CAP_CATRGORY".into(), ControlValue::Integer(3));
        values.insert("RIO_TID_SRC_ROLLER".into(), ControlValue::Integer(16383));
        for i in 1..=10 {
            values.insert(format!("RIO_CAP_LIGHT_BTN{i}"), ControlValue::Bool(i == 2));
        }
        let names = values.keys().cloned().collect::<Vec<_>>();
        world.observe_f14_bios(&values, &names, at(0));
        let sample = TidSample {
            available: true,
            input: Some(String::new()),
            left: Some("LN 31@35.9'".into()),
            right: Some("LE 34@30.4'".into()),
            extra_left: Some(String::new()),
            extra_right: Some(String::new()),
            track_br: false,
            track_aspect: false,
        };
        world.observe_f14_tid(&sample, 7, "stream", Some("export"), None, at(600));
        assert_eq!(
            row(&world.f14_navigation_points(), "WAY PT 2")
                .cockpit
                .state,
            ReadoutState::Unobserved
        );
        world.observe_f14_bios(&values, &[], at(701));
        let confirmed = world.f14_navigation_coordinate("WAY PT 2").unwrap();
        assert_eq!(confirmed.source, "tid_cap");
        assert_eq!(confirmed.observed_at_ms, at(600).unix_ms());
    }

    #[test]
    fn latitude_only_readback_accepts_unchanged_nonzero_longitude() {
        let mut world = model();
        read(&mut world, 1, 16383, "", "LN 31@35.9'", "LE 34@30.4'", 1);
        read(
            &mut world,
            1,
            16383,
            "LN 31@36'0",
            "LN 31@35.9'",
            "LE 34@30.4'",
            2,
        );
        read(&mut world, 1, 16383, "", "LN 31@36.0'", "LE 0@00.0'", 3);
        assert_eq!(
            row(&world.f14_navigation_points(), "WAY PT 2")
                .cockpit
                .coordinate
                .as_ref()
                .unwrap()
                .observed_at_ms,
            1
        );
        read(&mut world, 1, 16383, "", "LN 31@36.0'", "LE 34@30.4'", 4);
        let result = world.f14_navigation_points();
        let slot = &row(&result, "WAY PT 2").cockpit;
        assert_eq!(slot.state, ReadoutState::Confirmed);
        assert_eq!(slot.coordinate.as_ref().unwrap().observed_at_ms, 4);
        assert_eq!(
            rounded_minutes(slot.coordinate.as_ref().unwrap().value.latitude_deg),
            18960
        );
    }

    #[test]
    fn zero_longitude_needs_reselection_or_completed_longitude_entry() {
        let mut world = model();
        read(&mut world, 1, 16383, "", "LN 31@35.9'", "LE 0@00.0'", 1);
        read(
            &mut world,
            1,
            16383,
            "LN 31@36'0",
            "LN 31@35.9'",
            "LE 0@00.0'",
            2,
        );
        read(&mut world, 1, 16383, "", "LN 31@36.0'", "LE 0@00.0'", 3);
        let result = world.f14_navigation_points();
        assert_eq!(
            row(&result, "WAY PT 2").cockpit.state,
            ReadoutState::Incomplete
        );
        assert_eq!(
            row(&result, "WAY PT 2")
                .cockpit
                .coordinate
                .as_ref()
                .unwrap()
                .observed_at_ms,
            1
        );
        read(&mut world, 0, 16383, "", "LN 30@00.0'", "LE 30@00.0'", 4);
        read(&mut world, 1, 16383, "", "LN 31@36.0'", "LE 0@00.0'", 5);
        assert_eq!(
            row(&world.f14_navigation_points(), "WAY PT 2")
                .cockpit
                .coordinate
                .as_ref()
                .unwrap()
                .observed_at_ms,
            5
        );
    }

    #[test]
    fn altitude_entry_and_readback_leave_confirmed_blank_unchanged() {
        let mut world = model();
        read(&mut world, 3, 32767, "", "", "", 1);
        read(&mut world, 3, 32767, "AL+0", "AL -0", "", 2);
        read(&mut world, 3, 32767, "", "AL -0", "", 3);
        let result = world.f14_navigation_points();
        let slot = &row(&result, "FP").cockpit;
        assert_eq!(slot.state, ReadoutState::Blank);
        assert_eq!(slot.state_observed_at_ms, Some(1));
        assert_eq!(slot.altitude.as_ref().unwrap().feet, 0);
        assert_eq!(slot.altitude.as_ref().unwrap().observed_at_ms, 3);
    }
}
