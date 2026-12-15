//! Read-only F-14 steering observations and direct-to estimates.

use serde::Serialize;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use kiki_core::context_v2::{ControlValue, OwnshipPosition};
use kiki_core::f14_nav_display::{F14NavDisplay, F14NavDisplays};
use kiki_core::mission_context::Binding;

use super::observations::ObservationTime;
use super::{WorldModel, SOURCE_DCS_LUA};

#[derive(Clone, Debug)]
struct DisplayObservation {
    display: F14NavDisplay,
    at: ObservationTime,
    registration: String,
}

#[derive(Clone, Debug, Default)]
pub(super) struct F14SteeringState {
    speed: super::Observed<&'static str>,
    distance: [super::Observed<()>; 2],
    binding: Option<Binding>,
    hsd: Option<DisplayObservation>,
    ecmd: Option<DisplayObservation>,
    hsd_history: VecDeque<DisplayObservation>,
    ecmd_history: VecDeque<DisplayObservation>,
}

/// The inputs selected by the steering calculation, before rendering its public view.
#[derive(Default)]
pub(super) struct EstimateInputs {
    pub speed: Option<(&'static str, u64, u64)>,
    pub distance: Option<(&'static str, u64, u64)>,
    pub uses_beacon: bool,
    pub overhead: bool,
}

fn integer(value: &ControlValue) -> Option<u16> {
    match value {
        ControlValue::Integer(value) => Some(*value),
        ControlValue::Bool(value) => Some(u16::from(*value)),
        ControlValue::Str(value) => value.trim().parse().ok(),
        ControlValue::Float(value)
            if value.is_finite()
                && *value >= 0.0
                && value.fract() == 0.0
                && *value <= u16::MAX as f32 =>
        {
            Some(*value as u16)
        }
        _ => None,
    }
}

fn number(value: Option<&str>) -> Option<f64> {
    let result = value?.trim().parse::<f64>().ok()?;
    (result.is_finite() && result >= 0.0).then_some(result)
}

pub(super) fn cap_speed(left: Option<&str>) -> Option<f64> {
    number(left?.strip_prefix("GS "))
}

fn display_half_step(value: &str) -> f64 {
    let decimals = value
        .trim()
        .split_once('.')
        .map_or(0, |(_, digits)| digits.len());
    0.5 * 10_f64.powi(-(decimals as i32)) + 1e-6
}

fn reading(
    value: Option<f64>,
    source: &'static str,
    units: &'static str,
    at: &DisplayObservation,
) -> Value {
    match value {
        Some(value) => {
            json!({"value":value,"unit":units,"source":source,"observed_at_ms":at.at.unix_ms(),"sample_elapsed_s":at.display.sample_elapsed_s})
        }
        None => Value::Null,
    }
}

fn qualified_display<'a>(
    world: &WorldModel,
    observation: &'a Option<DisplayObservation>,
    current: bool,
    now: ObservationTime,
) -> Option<&'a DisplayObservation> {
    observation.as_ref().filter(|obs| {
        current
            && obs.display.available
            && world.observations.registration(SOURCE_DCS_LUA) == Some(obs.registration.as_str())
            && now
                .instant
                .checked_duration_since(obs.at.instant)
                .is_some_and(|age| age <= Duration::from_secs(2))
    })
}

fn display_distance<'a>(
    observation: Option<&'a DisplayObservation>,
    source: Option<&str>,
    threshold: Option<Instant>,
    watermark: Option<Instant>,
) -> Option<(f64, &'a DisplayObservation)> {
    observation
        .filter(|obs| {
            source.is_some()
                && obs.display.distance_source.as_deref() == source
                && watermark.is_some_and(|mark| {
                    mark.checked_duration_since(obs.at.instant)
                        .is_some_and(|age| age >= Duration::from_millis(100))
                })
                && threshold.is_some_and(|changed| {
                    obs.at
                        .instant
                        .checked_duration_since(changed)
                        .is_some_and(|age| age >= Duration::from_millis(500))
                })
        })
        .and_then(|obs| number(obs.display.distance.as_deref()).map(|value| (value, obs)))
}

fn settled_distance<'a>(
    world: &WorldModel,
    history: &'a VecDeque<DisplayObservation>,
    current: bool,
    now: ObservationTime,
    source: Option<&str>,
    threshold: Option<Instant>,
    watermark: Option<Instant>,
) -> Option<(f64, &'a DisplayObservation)> {
    if history
        .back()
        .and_then(|obs| obs.display.distance_source.as_deref())
        != source
    {
        return None;
    }
    history
        .iter()
        .rev()
        .filter(|obs| {
            current
                && obs.display.available
                && world.observations.registration(SOURCE_DCS_LUA)
                    == Some(obs.registration.as_str())
                && now
                    .instant
                    .checked_duration_since(obs.at.instant)
                    .is_some_and(|age| age <= Duration::from_secs(2))
        })
        .find_map(|obs| display_distance(Some(obs), source, threshold, watermark))
}

pub(super) const STEERING_SLOTS: [&str; 7] =
    ["WAY PT 1", "WAY PT 2", "WAY PT 3", "FP", "IP", "ST", "HB"];

pub(super) fn distance_nm(
    from: OwnshipPosition,
    latitude_deg: f64,
    longitude_deg: f64,
) -> Option<f64> {
    use kiki_core::navigation::{
        Reference, ReferenceInput, ReferenceKind, ReferenceMeaning, ReferenceSource,
    };
    let point = Reference {
        point: ReferenceInput {
            id: "destination".into(),
            label: "destination".into(),
            kind: ReferenceKind::Waypoint,
            meaning: ReferenceMeaning::PlannedLocation,
            position: OwnshipPosition {
                latitude_deg,
                longitude_deg,
                altitude_m: None,
            },
        },
        provenance: ReferenceSource::OwnshipRoute,
        reference_revision: 0,
    };
    Some(kiki_core::navigation::relative_geometry(from, &point, "current")?.distance_nm)
}

fn air_reading(
    hsd: Option<&DisplayObservation>,
    ecmd: Option<&DisplayObservation>,
    field: impl Fn(&F14NavDisplay) -> Option<&str>,
    units: &'static str,
) -> (Option<f64>, Value) {
    for (source, observation) in [("hsd", hsd), ("ecmd", ecmd)] {
        if let Some((value, observation)) =
            observation.and_then(|obs| number(field(&obs.display)).map(|value| (value, obs)))
        {
            return (
                Some(value),
                reading(Some(value), source, units, observation),
            );
        }
    }
    (None, Value::Null)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DistanceTarget {
    Slot(&'static str),
    Channel {
        number: u16,
        band: &'static str,
        authority: &'static str,
    },
}

struct Selection {
    source: Option<&'static str>,
    selection: Option<&'static str>,
    tuning: Option<TacanTuning>,
}

struct TacanTuning {
    channel: Option<u16>,
    band: Option<&'static str>,
    mode: Option<&'static str>,
    mode_observed_at_ms: Option<u64>,
    authority: &'static str,
    observed_at_ms: u64,
    changed: Instant,
}

impl WorldModel {
    pub fn observe_f14_nav_displays(
        &mut self,
        sample: &F14NavDisplays,
        registration: &str,
        at: ObservationTime,
    ) {
        if !self.context.player_available()
            || self.observations.registration(SOURCE_DCS_LUA) != Some(registration)
        {
            return;
        }
        if self
            .f14_steering
            .hsd
            .as_ref()
            .is_some_and(|display| display.at.instant.elapsed() > std::time::Duration::from_secs(2))
            || self.f14_steering.ecmd.as_ref().is_some_and(|display| {
                display.at.instant.elapsed() > std::time::Duration::from_secs(2)
            })
        {
            self.context_snapshot();
        }
        let binding = self.context.lifecycle.binding();
        if self.f14_steering.binding.as_ref() != Some(&binding) {
            self.f14_steering = F14SteeringState {
                binding: Some(binding),
                ..Default::default()
            };
        }
        let elapsed = Duration::from_millis(self.sample_ms(at.instant));
        let expired = self.f14_steering.hsd.as_ref().is_some_and(|old| {
            old.registration != registration
                || at.instant.saturating_duration_since(old.at.instant) > Duration::from_secs(2)
        });
        // Follow air_reading's priority, including a zero that blocks fallback.
        let speed = [("hsd", &sample.hsd), ("ecmd", &sample.ecmd)]
            .into_iter()
            .filter(|(_, d)| d.available)
            .find_map(|(source, d)| number(d.gs.as_deref()).map(|v| (source, v)))
            .map(|(source, v)| if v > 0. { source } else { "zero" });
        let state = &mut self.f14_steering;
        if state.speed.value.is_none() && speed.is_some() {
            // The display now supersedes any settled CAP reading, even at zero.
            self.f14_display.cap_revision += 1;
        }
        if expired || state.speed.value != speed {
            state.speed.record(None, elapsed);
        }
        state.speed.record(speed, elapsed);
        for (index, (display, previous)) in [(&sample.hsd, &state.hsd), (&sample.ecmd, &state.ecmd)]
            .into_iter()
            .enumerate()
        {
            let evidence = &mut state.distance[index];
            if expired
                || previous
                    .as_ref()
                    .is_some_and(|old| old.display.distance_source != display.distance_source)
            {
                evidence.record(None, elapsed);
            }
            let valid = display.available
                && display.distance_source.is_some()
                && number(display.distance.as_deref()).is_some();
            evidence.record(valid.then_some(()), elapsed);
        }
        self.f14_steering.hsd = Some(DisplayObservation {
            display: sample.hsd.clone(),
            at,
            registration: registration.to_owned(),
        });
        self.f14_steering.ecmd = Some(DisplayObservation {
            display: sample.ecmd.clone(),
            at,
            registration: registration.to_owned(),
        });
        for (observation, history) in [
            (&self.f14_steering.hsd, &mut self.f14_steering.hsd_history),
            (&self.f14_steering.ecmd, &mut self.f14_steering.ecmd_history),
        ] {
            if let Some(observation) = observation {
                if !observation.display.available || observation.display.distance_source.is_none() {
                    history.clear();
                } else {
                    if history.len() == 16 {
                        history.pop_front();
                    }
                    history.push_back(observation.clone());
                }
            }
        }
    }

    /// A tuned channel can remain selected while its distance is ineligible.
    pub(super) fn panel_eligibility(&self, now: ObservationTime) -> (bool, Option<DistanceTarget>) {
        let selection = self.selection_at(now);
        let slot = selection.selection.filter(|s| *s != "MAN");
        let channel = selection.tuning.and_then(|t| {
            Some((
                t.mode?,
                DistanceTarget::Channel {
                    number: t.channel?,
                    band: t.band?,
                    authority: t.authority,
                },
            ))
        });
        let selected = slot.is_some() || matches!(channel, Some(("rec" | "tr", _)));
        let cruise = self
            .f14_bios_control_at("PLT_HUD_MODE", now)
            .and_then(|(v, _, _)| integer(&v))
            == Some(2);
        let target = match channel {
            Some(("tr", target)) => Some(target),
            _ => slot.map(DistanceTarget::Slot),
        };
        (selected, target.filter(|_| cruise))
    }

    fn selection_at(&self, now: ObservationTime) -> Selection {
        let bios = |name: &str| self.f14_bios_control_at(name, now);
        let steer = bios("PLT_STEER_MODE");
        let dest = bios("RIO_TID_MODE_DEST");
        let mode = steer.as_ref().and_then(|(value, _, _)| integer(value));
        let source = match mode {
            Some(1) => Some("tacan"),
            Some(2) => Some("dest"),
            _ => None,
        };
        // The installed RIO keyboard bindings enumerate these selector poses.
        let selection = if source == Some("dest") {
            dest.as_ref().and_then(|(value, _, _)| {
                let index = integer(value)?;
                if index == 7 {
                    Some("MAN")
                } else {
                    STEERING_SLOTS.get(usize::from(index)).copied()
                }
            })
        } else {
            None
        };
        let tuning = if source == Some("tacan") {
            let pilot = bios("PLT_TACAN_COMAND_PLT");
            let rio = bios("PLT_TACAN_COMAND_NFO");
            match (pilot.as_ref(), rio.as_ref()) {
                (Some((p, _, pc)), Some((r, _, rc)))
                    if integer(p) != integer(r)
                        && matches!(
                            (integer(p), integer(r)),
                            (Some(1), Some(0)) | (Some(0), Some(1))
                        ) =>
                {
                    let (prefix, authority) = if integer(p) == Some(1) {
                        ("PLT", "pilot")
                    } else {
                        ("RIO", "rio")
                    };
                    let tens = bios(&format!("{prefix}_TACAN_DIAL_TENS"));
                    let ones = bios(&format!("{prefix}_TACAN_DIAL_ONES"));
                    let band = bios(&format!("{prefix}_TACAN_CHANNEL"));
                    let tacan_mode = bios(&format!("{prefix}_TACAN_MODE"));
                    let channel = tens
                        .as_ref()
                        .and_then(|(value, _, _)| integer(value).filter(|v| *v <= 12))
                        .zip(
                            ones.as_ref()
                                .and_then(|(value, _, _)| integer(value).filter(|v| *v <= 9)),
                        )
                        .map(|(t, o)| t * 10 + o);
                    let band_value = band
                        .as_ref()
                        .and_then(|(value, _, _)| match integer(value) {
                            Some(0) => Some("X"),
                            Some(1) => Some("Y"),
                            _ => None,
                        });
                    // The installed TACAN bindings enumerate OFF, REC, T/R,
                    // A/A and BCN at selector positions zero through four.
                    let mode_value =
                        tacan_mode
                            .as_ref()
                            .and_then(|(value, _, _)| match integer(value) {
                                Some(0) => Some("off"),
                                Some(1) => Some("rec"),
                                Some(2) => Some("tr"),
                                Some(3) => Some("aa"),
                                Some(4) => Some("bcn"),
                                _ => None,
                            });
                    let mut observed_at_ms = now.unix_ms();
                    let mut changed = (*pc).max(*rc);
                    for (_, observed, field_changed) in [
                        tens.as_ref(),
                        ones.as_ref(),
                        band.as_ref(),
                        tacan_mode.as_ref(),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        observed_at_ms = observed_at_ms.min(observed.unix_ms());
                        changed = changed.max(*field_changed);
                    }
                    Some(TacanTuning {
                        channel,
                        band: band_value,
                        mode: mode_value,
                        mode_observed_at_ms: tacan_mode
                            .as_ref()
                            .map(|(_, observed, _)| observed.unix_ms()),
                        authority,
                        observed_at_ms,
                        changed,
                    })
                }
                _ => None,
            }
        } else {
            None
        };
        Selection {
            source,
            selection,
            tuning,
        }
    }

    pub fn f14_steering_status(&self) -> Value {
        self.f14_steering_status_at(ObservationTime::now())
    }

    fn f14_steering_status_at(&self, now: ObservationTime) -> Value {
        self.steering_with_inputs(now).0
    }

    pub(super) fn steering_with_inputs(&self, now: ObservationTime) -> (Value, EstimateInputs) {
        let current = self.context.player_available()
            && self.sources.get(SOURCE_DCS_LUA).is_some_and(|source| {
                source.connected && !source.stale && !source.realtime_stale()
            });
        let display_current = current
            && self.f14_steering.binding.as_ref() == Some(&self.context.lifecycle.binding());
        let hsd = qualified_display(self, &self.f14_steering.hsd, display_current, now);
        let ecmd = qualified_display(self, &self.f14_steering.ecmd, display_current, now);
        let bios = |name: &str| self.f14_bios_control_at(name, now);
        let steer = bios("PLT_STEER_MODE");
        let hud = bios("PLT_HUD_MODE");
        let dest = bios("RIO_TID_MODE_DEST");
        let cruise = hud.as_ref().and_then(|(value, _, _)| integer(value)) == Some(2);
        let Selection {
            source,
            selection,
            tuning,
        } = self.selection_at(now);
        let slot = selection.filter(|selection| *selection != "MAN");
        let threshold = steer
            .as_ref()
            .map(|row| row.2)
            .zip(hud.as_ref().map(|row| row.2))
            .map(|(left, right)| left.max(right))
            .and_then(|changed| {
                if source == Some("dest") {
                    Some(changed.max(dest.as_ref()?.2))
                } else if source == Some("tacan") {
                    let tuning = tuning.as_ref()?;
                    tuning.channel?;
                    tuning.band?;
                    if !matches!(tuning.mode, Some("tr" | "aa")) {
                        return None;
                    }
                    Some(changed.max(tuning.changed))
                } else {
                    None
                }
            });
        let distance_source = if cruise { source } else { None };
        let watermark = self.f14_bios_watermark();
        let hsd_distance = settled_distance(
            self,
            &self.f14_steering.hsd_history,
            display_current,
            now,
            distance_source,
            threshold,
            watermark,
        );
        let ecmd_distance = settled_distance(
            self,
            &self.f14_steering.ecmd_history,
            display_current,
            now,
            distance_source,
            threshold,
            watermark,
        );
        let selected_distance = hsd_distance
            .map(|(value, obs)| (value, "hsd", obs))
            .or_else(|| ecmd_distance.map(|(value, obs)| (value, "ecmd", obs)));
        let (_, tas) = air_reading(hsd, ecmd, |display| display.tas.as_deref(), "kt");
        let (mut gs_value, mut gs) = air_reading(hsd, ecmd, |display| display.gs.as_deref(), "kt");
        let speed = match gs["source"].as_str() {
            Some("hsd") => hsd.map(|obs| {
                (
                    "hsd",
                    self.f14_steering.speed.continuity,
                    self.sample_ms(obs.at.instant),
                )
            }),
            Some("ecmd") => ecmd.map(|obs| {
                (
                    "ecmd",
                    self.f14_steering.speed.continuity,
                    self.sample_ms(obs.at.instant),
                )
            }),
            _ => None,
        };
        let mut inputs = EstimateInputs {
            speed,
            ..Default::default()
        };
        let (_, mut wind_speed) =
            air_reading(hsd, ecmd, |display| display.wind_speed.as_deref(), "kt");
        let (_, mut wind_direction) = air_reading(
            hsd,
            ecmd,
            |display| display.wind_direction.as_deref(),
            "degrees",
        );
        let current_cap = bios("RIO_CAP_CATRGORY").and_then(|(value, _, _)| integer(&value));
        let current_roller = bios("RIO_TID_SRC_ROLLER").and_then(|(value, _, _)| integer(&value));
        if current && current_cap.is_some() {
            for observation in self.f14_tid_settled_observations().into_iter().rev() {
                if observation.classification.category != current_cap
                    || now.unix_ms().saturating_sub(observation.observed_at_ms) > 2000
                    || self.observations.registration(SOURCE_DCS_LUA)
                        != Some(observation.registration.as_str())
                {
                    continue;
                }
                let Some(sample) = observation.sample else {
                    continue;
                };
                if observation.classification.context
                    == kiki_core::f14_display::TidContext::OwnAircraft
                    && observation.classification.function == Some("groundspeed")
                    && current_roller == Some(57343)
                    && gs_value.is_none()
                {
                    gs_value = cap_speed(sample.left.as_deref());
                    if let Some(value) = gs_value {
                        inputs.speed = self
                            .cap_receipt(
                                &observation.capture_stream,
                                &observation.registration,
                                observation.capture_sequence,
                            )
                            .map(|at| ("cap", self.f14_display.cap_revision, self.sample_ms(at)));
                        gs = json!({"value":value,"unit":"kt","source":"tid_cap","observed_at_ms":observation.observed_at_ms});
                    }
                }
                if observation.classification.category == Some(2)
                    && observation.classification.function == Some("wind")
                    && current_roller == Some(8191)
                {
                    if wind_speed.is_null() {
                        if let Some(value) = sample
                            .left
                            .as_deref()
                            .and_then(|s| number(s.strip_prefix("GS ")))
                        {
                            wind_speed = json!({"value":value,"unit":"kt","source":"tid_cap","observed_at_ms":observation.observed_at_ms});
                        }
                    }
                    if wind_direction.is_null() {
                        if let Some(value) = sample
                            .right
                            .as_deref()
                            .and_then(|s| number(s.strip_prefix("MD ")))
                            .filter(|v| *v <= 360.0)
                        {
                            wind_direction = json!({"value":value,"unit":"degrees_magnetic","source":"tid_cap","observed_at_ms":observation.observed_at_ms});
                        }
                    }
                }
            }
        }
        let ownship = self
            .ownship_source_current()
            .then_some(self.snapshot_v2.lua.ownship_position)
            .flatten()
            .and_then(OwnshipPosition::validated);
        let point = slot.and_then(|slot| self.f14_navigation_coordinate(slot));
        let coordinates = point.as_ref().map(|point| {
            (
                point.value.latitude_deg,
                point.value.longitude_deg,
                point.source,
            )
        });
        let dest_horizontal = ownship
            .zip(coordinates)
            .and_then(|(own, (lat, lon, src))| distance_nm(own, lat, lon).map(|nm| (nm, src)));
        let mut inferred_beacon = None;
        let mut tacan_horizontal = None;
        let mut tacan_geometry = None;
        if let (Some(channel), Some(band), Some(own), Some((dme, _, observation))) = (
            tuning.as_ref().and_then(|t| t.channel),
            tuning.as_ref().and_then(|t| t.band),
            ownship,
            selected_distance,
        ) {
            let mut stations = self.f14_fixed_beacons(channel, band).filter(|_| {
                tuning
                    .as_ref()
                    .is_some_and(|tuning| tuning.mode == Some("tr"))
            });
            if let Some(station) = stations.next().filter(|_| stations.next().is_none()) {
                if let (Some(altitude), Some(antenna), Some(geometry)) = (
                    own.altitude_m,
                    station.antenna_elevation_m,
                    distance_nm(own, station.latitude_deg, station.longitude_deg),
                ) {
                    let expected = geometry.hypot((altitude - antenna).abs() / 1852.0);
                    if (expected - dme).abs()
                        <= display_half_step(observation.display.distance.as_deref().unwrap_or(""))
                    {
                        tacan_horizontal = horizontal_dme(dme, altitude, antenna);
                        tacan_geometry = Some(geometry);
                        inferred_beacon = Some(station.identifier.clone());
                    }
                }
            }
        }
        let horizontal = dest_horizontal
            .or_else(|| tacan_horizontal.map(|distance| (distance, "inferred_fixed_station")));
        // Antenna and ownship coordinates retain horizontal precision even when DME rounds.
        let arrival_distance = dest_horizontal
            .map(|(distance, _)| distance)
            .or(tacan_geometry);
        let arrival = if let Some(distance) = arrival_distance {
            if distance <= 0.05 {
                Some("overhead")
            } else if distance <= 0.5 {
                Some("nearby")
            } else {
                None
            }
        } else if (source != Some("tacan") || tuning.as_ref().is_some_and(|t| t.mode == Some("tr")))
            && selected_distance.is_some_and(|(distance, _, _)| distance == 0.0)
        {
            Some("nearby")
        } else {
            None
        };
        let estimate_distance = horizontal
            .map(|(value, _)| (value, "horizontal"))
            .or_else(|| {
                selected_distance
                    .filter(|_| {
                        source != Some("tacan")
                            || tuning.as_ref().is_some_and(|t| t.mode == Some("tr"))
                    })
                    .map(|(value, _, _)| {
                        (
                            value,
                            if source == Some("tacan") {
                                "dme"
                            } else {
                                "display"
                            },
                        )
                    })
            });
        let eta = if arrival == Some("overhead") {
            None
        } else {
            estimate_distance
                .zip(gs_value)
                .and_then(|((distance, basis), gs)| {
                    estimate(distance, gs, self.mission_clock_seconds().ok(), basis)
                })
        };
        inputs.overhead = arrival == Some("overhead");
        inputs.uses_beacon = inferred_beacon.is_some();
        if dest_horizontal.is_none() {
            inputs.distance = selected_distance.map(|(_, src, obs)| {
                let revision = self.f14_steering.distance[usize::from(src == "ecmd")].continuity;
                (src, revision, self.sample_ms(obs.at.instant))
            });
        }
        let displayed = selected_distance.map_or(Value::Null, |(value, src, obs)| {
            reading(Some(value), src, "nm", obs)
        });
        let display_data = |obs: Option<&DisplayObservation>,
                            distance: Option<(f64, &DisplayObservation)>,
                            name| {
            obs.map_or(Value::Null, |obs| {
            json!({"source":name,"observed_at_ms":obs.at.unix_ms(),"sample_elapsed_s":obs.display.sample_elapsed_s,
                "distance_nm":distance.map(|(value,_)|value),
                "distance_observed_at_ms":distance.map(|(_,sample)|sample.at.unix_ms()),
                "distance_sample_elapsed_s":distance.and_then(|(_,sample)|sample.display.sample_elapsed_s),
                "tas_kts":number(obs.display.tas.as_deref()),"gs_kts":number(obs.display.gs.as_deref()),
                "wind_speed_kts":number(obs.display.wind_speed.as_deref()),
                "wind_direction_deg":number(obs.display.wind_direction.as_deref()).filter(|value| *value<=360.0)})
        })
        };
        (
            json!({"source":source,"source_observed_at_ms":steer.as_ref().map(|row|row.1.unix_ms()),
            "destination":slot,"destination_selector":selection,"destination_observed_at_ms":dest.as_ref().map(|row|row.1.unix_ms()),"distance":displayed,"coordinate_source":horizontal.map(|(_,src)|src),
            "tacan":tuning.as_ref().map(|tuning| json!({"channel":tuning.channel,"band":tuning.band,"mode":tuning.mode,"mode_observed_at_ms":tuning.mode_observed_at_ms,"authority":tuning.authority,"source":"dcs_bios","observed_at_ms":tuning.observed_at_ms,"received_identifier":null,"inferred_fixed_station":inferred_beacon})),
            "horizontal_distance_nm":horizontal.map(|(value,_)|value),"arrival":arrival,"estimate":eta,
            "tas":tas,"gs":gs,"wind_speed":wind_speed,"wind_direction":wind_direction,
            "displays":{"hsd":display_data(hsd,hsd_distance,"hsd"),"ecmd":display_data(ecmd,ecmd_distance,"ecmd")}}),
            inputs,
        )
    }
}

/// The DME is slant range. Elevations must use the same vertical datum.
fn horizontal_dme(dme_nm: f64, aircraft_m: f64, antenna_m: f64) -> Option<f64> {
    if !dme_nm.is_finite() || dme_nm < 0.0 || !aircraft_m.is_finite() || !antenna_m.is_finite() {
        return None;
    }
    let height_nm = (aircraft_m - antenna_m).abs() / 1852.0;
    (dme_nm >= height_nm).then(|| (dme_nm * dme_nm - height_nm * height_nm).max(0.0).sqrt())
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DirectEstimate {
    pub minutes: f64,
    pub arrival_clock: Option<String>,
    pub distance_basis: &'static str,
    pub assumptions: &'static str,
}

fn estimate(
    distance_nm: f64,
    gs_kts: f64,
    clock: Option<u32>,
    basis: &'static str,
) -> Option<DirectEstimate> {
    if !distance_nm.is_finite() || distance_nm < 0.0 || !gs_kts.is_finite() || gs_kts <= 0.0 {
        return None;
    }
    let minutes = 60.0 * distance_nm / gs_kts;
    if !minutes.is_finite() {
        return None;
    }
    let arrival_clock = clock.and_then(|clock| {
        let seconds = (minutes * 60.0).round();
        (seconds <= u32::MAX as f64).then(|| {
            let arrival = ((u64::from(clock) + seconds as u64) % 86_400) as u32;
            format!(
                "{:02}:{:02}:{:02}",
                arrival / 3600,
                arrival / 60 % 60,
                arrival % 60
            )
        })
    });
    Some(DirectEstimate {
        minutes,
        arrival_clock,
        distance_basis: basis,
        assumptions: "direct at constant ground speed",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_core::context_v2::LuaSnapshot;
    use kiki_core::f14_nav_display::F14TidNav;
    use kiki_core::f14_navigation::{F14FixedBeacon, F14MissionPlan};
    use std::collections::HashMap;

    fn setup() -> (WorldModel, ObservationTime) {
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        world.producer_context_enabled = true;
        let now = ObservationTime::now();
        for source in [SOURCE_DCS_LUA, super::super::SOURCE_DCS_BIOS] {
            let state = world.sources.get_mut(source).unwrap();
            state.connected = true;
            state.stale = false;
            state.last_seen_at = Some(now.instant);
        }
        world.observations.ready(
            SOURCE_DCS_LUA,
            "export",
            world.context.lifecycle.mission_id.as_deref(),
            now,
        );
        world.observations.ready(
            super::super::SOURCE_VAICOM_STATE,
            "panel",
            world.context.lifecycle.mission_id.as_deref(),
            now,
        );
        world.update_from_associated_lua(&LuaSnapshot {
            aircraft_type: Some("F-14B".into()),
            ownship_position: Some(OwnshipPosition {
                latitude_deg: 0.0,
                longitude_deg: 0.0,
                altitude_m: Some(5556.0),
            }),
            ..Default::default()
        });
        (world, now)
    }

    fn at(base: ObservationTime, millis: u64) -> ObservationTime {
        ObservationTime {
            wall: base.wall + Duration::from_millis(millis),
            instant: base.instant + Duration::from_millis(millis),
        }
    }

    fn bios(world: &mut WorldModel, time: ObservationTime, mode: u16, destination: u16) {
        let values = HashMap::from([
            ("PLT_HUD_MODE".into(), ControlValue::Str("2".into())),
            ("PLT_STEER_MODE".into(), ControlValue::Str(mode.to_string())),
            (
                "RIO_TID_MODE_DEST".into(),
                ControlValue::Integer(destination),
            ),
            ("PLT_TACAN_COMAND_PLT".into(), ControlValue::Integer(1)),
            ("PLT_TACAN_COMAND_NFO".into(), ControlValue::Integer(0)),
            ("PLT_TACAN_DIAL_TENS".into(), ControlValue::Integer(7)),
            ("PLT_TACAN_DIAL_ONES".into(), ControlValue::Integer(4)),
            ("PLT_TACAN_CHANNEL".into(), ControlValue::Integer(0)),
            ("PLT_TACAN_MODE".into(), ControlValue::Integer(2)),
        ]);
        let names = values.keys().cloned().collect::<Vec<_>>();
        world.observe_f14_bios(&values, &names, time);
    }

    fn displays(distance: &str) -> F14NavDisplays {
        let display = |direction: &str| F14NavDisplay {
            available: true,
            sample_elapsed_s: Some(100.0),
            distance: Some(distance.into()),
            distance_source: Some(
                if distance
                    .trim()
                    .split_once('.')
                    .is_some_and(|(_, decimals)| !decimals.is_empty())
                {
                    "tacan"
                } else {
                    "dest"
                }
                .into(),
            ),
            wind_direction: Some(direction.into()),
            wind_speed: Some("20".into()),
            tas: Some("288".into()),
            gs: Some("296".into()),
        };
        F14NavDisplays {
            tid: F14TidNav::default(),
            hsd: display("140"),
            ecmd: display("142"),
        }
    }

    #[test]
    fn marianas_dest_and_tacan_switches_do_not_reuse_old_distance() {
        let (mut world, now) = setup();
        let base = ObservationTime {
            wall: now.wall - Duration::from_secs(5),
            instant: now.instant - Duration::from_secs(5),
        };
        for (step, mode, selection, distance) in [
            (0, 2, 0, "022."),
            (1, 2, 2, "026."),
            (2, 2, 0, "022."),
            (3, 1, 0, "000.1"),
            (4, 2, 0, "022."),
        ] {
            let start = at(base, step * 1000);
            bios(&mut world, start, mode, selection);
            let before = world.f14_steering_status_at(start);
            assert!(before["distance"].is_null());
            let sampled = at(start, 600);
            world.observe_f14_nav_displays(&displays(distance), "export", sampled);
            assert!(world.f14_steering_status_at(at(start, 650))["distance"].is_null());
            bios(&mut world, at(start, 800), mode, selection);
            let result = world.f14_steering_status_at(at(start, 900));
            assert_eq!(result["source"], if mode == 1 { "tacan" } else { "dest" });
            assert_eq!(
                result["distance"]["value"],
                distance.trim_end_matches('.').parse::<f64>().unwrap()
            );
            assert_eq!(result["displays"]["hsd"]["wind_direction_deg"], 140.0);
            assert_eq!(result["displays"]["ecmd"]["wind_direction_deg"], 142.0);
            assert_eq!(result["gs"]["value"], 296.0);
        }
    }

    #[test]
    fn air_start_recorded_waypoint_one_three_one_distances() {
        use kiki_core::f14_display::{TidClassification, TidContext, TidSample};
        let (mut world, now) = setup();
        let base = ObservationTime {
            wall: now.wall - Duration::from_secs(3),
            instant: now.instant - Duration::from_secs(3),
        };
        // checks345.jsonl: dest1, dest3 and return1. CAP continued to read
        // WAY PT 2 while the recorded DEST selector and displays changed.
        let cap = TidClassification {
            context: TidContext::NavigationSlot,
            slot: Some("WAY PT 2"),
            category: Some(3),
            function: Some("coordinates"),
            observed_at_ms: now.unix_ms(),
        };
        let point = TidSample {
            available: true,
            input: Some(String::new()),
            left: Some("LN 14@12.1'".into()),
            right: Some("LE 145@17.0'".into()),
            extra_left: Some(String::new()),
            extra_right: Some(String::new()),
            track_br: false,
            track_aspect: false,
        };
        world.apply_f14_navigation_readout(&cap, &point, now.unix_ms());
        for (step, selection, raw, hsd_time, ecmd_time) in [
            (0, 0, "035.", 638.224, 293.594),
            (1, 2, "147.", 642.865, 642.876),
            (2, 0, "035.", 647.501, 647.511),
        ] {
            let start = at(base, step * 1000);
            bios(&mut world, start, 2, selection);
            let mut display = displays(raw);
            display.hsd.sample_elapsed_s = Some(hsd_time);
            display.hsd.wind_direction = Some("132".into());
            display.hsd.wind_speed = Some("027".into());
            display.hsd.tas = Some("0295".into());
            display.hsd.gs = Some("0302".into());
            display.ecmd.sample_elapsed_s = Some(ecmd_time);
            display.ecmd.wind_direction = Some("135".into());
            if step == 0 {
                display.ecmd.available = false;
            }
            world.observe_f14_nav_displays(&display, "export", at(start, 600));
            bios(&mut world, at(start, 800), 2, selection);
            let result = world.f14_steering_status_at(at(start, 900));
            assert_eq!(
                result["destination"],
                if selection == 0 {
                    "WAY PT 1"
                } else {
                    "WAY PT 3"
                }
            );
            assert_eq!(
                result["distance"]["value"],
                raw.trim_end_matches('.').parse::<f64>().unwrap()
            );
            assert_eq!(
                result["displays"]["hsd"]["distance_sample_elapsed_s"],
                hsd_time
            );
            let stored = world.f14_navigation_coordinate("WAY PT 2").unwrap();
            assert!((stored.value.latitude_deg - (14.0 + 12.1 / 60.0)).abs() < 1e-9);
        }
    }

    #[test]
    fn speed_fallback_changes_the_proof_even_when_both_speeds_match() {
        let (mut world, now) = setup();
        let mut sample = displays("091.");
        let mut read = |hsd: bool| {
            sample.hsd.gs = hsd.then(|| "296".into());
            world.observe_f14_nav_displays(&sample, "export", now);
            world.steering_with_inputs(now).1.speed.unwrap()
        };
        let first = read(true);
        assert_eq!(read(false).0, "ecmd");
        let last = read(true);
        assert_eq!(first.0, last.0);
        assert_ne!(first.1, last.1);
    }

    #[test]
    fn speed_loss_survives_recovery_between_relay_reads() {
        let (mut world, now) = setup();
        let sample = displays("091.");
        world.observe_f14_nav_displays(&sample, "export", now);
        let first = world.f14_steering.speed.continuity;
        world.observe_f14_nav_displays(&Default::default(), "export", now);
        world.observe_f14_nav_displays(&sample, "export", now);
        assert_ne!(first, world.f14_steering.speed.continuity);
    }

    #[test]
    fn selected_time_tracks_channel_only_retune() {
        let (mut world, mut start) = setup();
        start.instant -= Duration::from_millis(200);
        world.sampling_started = Some(start.instant);
        bios(&mut world, start, 1, 0);
        let before = world.condition_samples();
        assert!(before.selected.as_deref().unwrap().starts_with("tacan:74"));
        let dial = "PLT_TACAN_DIAL_ONES".to_owned();
        world.observe_f14_bios(
            &HashMap::from([(dial.clone(), ControlValue::Integer(5))]),
            &[dial],
            at(start, 100),
        );
        let after = world.condition_samples();
        assert!(after.selected.as_deref().unwrap().starts_with("tacan:75"));
        assert_eq!(after.selected_at_ms, 100);
    }

    #[test]
    fn unrelated_selector_does_not_refresh_display_eta() {
        let (mut world, now) = setup();
        let base = ObservationTime {
            wall: now.wall - Duration::from_millis(1200),
            instant: now.instant - Duration::from_millis(1200),
        };
        world.sampling_started = Some(base.instant);
        bios(&mut world, base, 1, 0);
        world.observe_f14_nav_displays(&displays("3.0"), "export", at(base, 600));
        bios(&mut world, at(base, 750), 1, 0);
        let estimate = |w: &WorldModel| {
            let d = w
                .condition_samples()
                .destinations
                .into_iter()
                .find(|d| d.id == "tacan:74X")
                .unwrap();
            assert!(d.eta_minutes.is_some());
            (d.eta_at_ms, d.eta_proof)
        };
        let before = estimate(&world);
        let key = "RIO_TID_MODE_DEST".to_owned();
        world.observe_f14_bios(
            &HashMap::from([(key.clone(), ControlValue::Integer(1))]),
            &[key],
            at(base, 800),
        );
        assert_eq!(estimate(&world), before);
    }

    #[test]
    fn distance_loss_breaks_only_the_display_estimate() {
        let (mut world, now) = setup();
        let base = ObservationTime {
            wall: now.wall - Duration::from_millis(1400),
            instant: now.instant - Duration::from_millis(1400),
        };
        bios(&mut world, base, 1, 0);
        let valid = displays("3.0");
        let mut missing = valid.clone();
        for display in [&mut missing.hsd, &mut missing.ecmd] {
            display.distance_source = None;
            display.distance = None;
        }
        let mut capture = |ms, sample: &F14NavDisplays| {
            world.observe_f14_nav_displays(sample, "export", at(base, ms));
            bios(&mut world, at(base, ms + 120), 1, 0);
            let samples = world.condition_samples();
            let d = samples
                .destinations
                .iter()
                .find(|d| d.id == "tacan:74X")
                .unwrap();
            (
                d.eta_minutes,
                d.eta_proof.clone(),
                world.f14_steering.speed.continuity,
            )
        };
        let first = capture(600, &valid);
        assert!(first.0.is_some());
        assert_eq!(capture(850, &missing).0, None);
        let last = capture(1100, &valid);
        assert_eq!(first.0, last.0);
        assert_eq!(first.2, last.2);
        assert_ne!(first.1, last.1);
    }

    #[test]
    fn stored_destination_eta_survives_a_selector_change() {
        use kiki_core::f14_display::{TidClassification, TidContext, TidSample};
        let (mut world, now) = setup();
        let readout = TidClassification {
            context: TidContext::NavigationSlot,
            slot: Some("WAY PT 1"),
            category: Some(3),
            function: Some("coordinates"),
            observed_at_ms: now.unix_ms(),
        };
        let point = TidSample {
            available: true,
            left: Some("LN 00@30.0'".into()),
            right: Some("LE 000@00.0'".into()),
            input: Some(String::new()),
            extra_left: None,
            extra_right: None,
            track_br: false,
            track_aspect: false,
        };
        world.apply_f14_navigation_readout(&readout, &point, now.unix_ms());
        for (selection, expected_id) in [(0, "steer:WAY PT 1"), (1, "steer:WAY PT 2")] {
            bios(&mut world, now, 2, selection);
            world.observe_f14_nav_displays(&displays("091."), "export", now);
            let observed = world.pilot_alert_observation();
            assert_eq!(
                observed.current_destination_id.as_deref(),
                Some(expected_id)
            );
            let mut first = observed
                .destinations
                .iter()
                .filter(|point| point.id == "steer:WAY PT 1");
            let minutes = first.next().unwrap().eta_minutes.unwrap();
            assert!((minutes - 30.0 / 296.0 * 60.0).abs() < 0.05);
            assert!(first.next().is_none());
        }
        world.record_slot_receipt("WAY PT 1", now);
        let other = TidClassification {
            slot: Some("WAY PT 2"),
            ..readout.clone()
        };
        world.apply_f14_navigation_readout(&other, &point, now.unix_ms());
        world.record_slot_receipt("WAY PT 2", now);
        let before = world.slot_evidence("WAY PT 1").unwrap();
        let stable = world.slot_evidence("WAY PT 2").unwrap();
        let blank = TidClassification {
            function: Some("blank"),
            ..readout.clone()
        };
        world.apply_f14_navigation_readout(&blank, &point, now.unix_ms());
        world.record_slot_receipt("WAY PT 1", now);
        assert!(world.slot_evidence("WAY PT 1").is_none());
        world.apply_f14_navigation_readout(&readout, &point, now.unix_ms());
        world.record_slot_receipt("WAY PT 1", now);
        assert_ne!(before.1, world.slot_evidence("WAY PT 1").unwrap().1);
        assert_eq!(stable, world.slot_evidence("WAY PT 2").unwrap());
    }

    #[test]
    fn delayed_bios_change_never_assigns_old_distance_to_new_destination() {
        let (mut world, now) = setup();
        let base = ObservationTime {
            wall: now.wall - Duration::from_secs(2),
            instant: now.instant - Duration::from_secs(2),
        };
        bios(&mut world, base, 2, 0);
        world.observe_f14_nav_displays(&displays("022."), "export", at(base, 600));
        assert!(world.f14_steering_status_at(at(base, 650))["distance"].is_null());
        bios(&mut world, at(base, 700), 2, 2);
        let changed = world.f14_steering_status_at(at(base, 800));
        assert_eq!(changed["destination"], "WAY PT 3");
        assert!(changed["distance"].is_null());
        world.observe_f14_nav_displays(&displays("026."), "export", at(base, 1300));
        assert!(world.f14_steering_status_at(at(base, 1350))["distance"].is_null());
        bios(&mut world, at(base, 1450), 2, 2);
        assert_eq!(
            world.f14_steering_status_at(at(base, 1500))["distance"]["value"],
            26.0
        );
        let mut mismatch = displays("26.0");
        mismatch.hsd.distance_source = Some("tacan".into());
        mismatch.ecmd.distance_source = Some("tacan".into());
        world.observe_f14_nav_displays(&mismatch, "export", at(base, 1600));
        bios(&mut world, at(base, 1750), 2, 2);
        assert!(world.f14_steering_status_at(at(base, 1800))["distance"].is_null());
    }

    #[test]
    fn ten_hertz_export_keeps_previous_sample_after_new_capture() {
        let (mut world, now) = setup();
        let base = ObservationTime {
            wall: now.wall - Duration::from_secs(1),
            instant: now.instant - Duration::from_secs(1),
        };
        bios(&mut world, base, 2, 0);
        world.observe_f14_nav_displays(&displays("022."), "export", at(base, 600));
        bios(&mut world, at(base, 700), 2, 0);
        let mut newer = displays("021.");
        newer.hsd.sample_elapsed_s = Some(101.0);
        newer.ecmd.sample_elapsed_s = Some(101.0);
        world.observe_f14_nav_displays(&newer, "export", at(base, 700));
        let result = world.f14_steering_status_at(at(base, 750));
        assert_eq!(result["distance"]["value"], 22.0);
        assert_eq!(
            result["displays"]["hsd"]["observed_at_ms"],
            at(base, 700).unix_ms()
        );
        assert_eq!(
            result["displays"]["hsd"]["distance_observed_at_ms"],
            at(base, 600).unix_ms()
        );
        assert_eq!(
            result["displays"]["hsd"]["distance_sample_elapsed_s"],
            100.0
        );
        assert_eq!(result["displays"]["hsd"]["sample_elapsed_s"], 101.0);
        bios(&mut world, at(base, 800), 2, 0);
        let result = world.f14_steering_status_at(at(base, 850));
        assert_eq!(result["distance"]["value"], 21.0);
    }

    #[test]
    fn unavailable_display_or_withdrawn_export_drops_prior_readings() {
        let (mut world, now) = setup();
        let base = ObservationTime {
            wall: now.wall - Duration::from_secs(1),
            instant: now.instant - Duration::from_secs(1),
        };
        bios(&mut world, base, 2, 0);
        world.observe_f14_nav_displays(&displays("022."), "export", at(base, 600));
        bios(&mut world, at(base, 750), 2, 0);
        assert_eq!(
            world.f14_steering_status_at(at(base, 800))["distance"]["value"],
            22.0
        );
        let mut failed = displays("022.");
        failed.hsd.available = false;
        failed.ecmd.available = false;
        world.observe_f14_nav_displays(&failed, "export", at(base, 810));
        let status = world.f14_steering_status_at(at(base, 850));
        assert!(status["distance"].is_null());
        assert!(status["tas"].is_null());
        world.observe_f14_nav_displays(&displays("022."), "export", at(base, 900));
        world.observations.close(SOURCE_DCS_LUA, at(base, 950));
        let status = world.f14_steering_status_at(at(base, 1000));
        assert!(status["distance"].is_null());
        assert!(status["gs"].is_null());
    }

    #[test]
    fn dest_selector_uses_native_poses_without_inferring_manual_point() {
        let (mut world, now) = setup();
        for (position, label) in [
            "WAY PT 1", "WAY PT 2", "WAY PT 3", "FP", "IP", "ST", "HB", "MAN",
        ]
        .into_iter()
        .enumerate()
        {
            bios(&mut world, now, 2, position as u16);
            let result = world.f14_steering_status_at(now);
            assert_eq!(result["destination_selector"], label);
            if label == "MAN" {
                assert!(result["destination"].is_null());
            } else {
                assert_eq!(result["destination"], label);
            }
        }
    }

    #[test]
    fn cap_speed_and_wind_are_interpreted_in_their_qualified_categories() {
        use kiki_core::f14_display::TidSample;
        let (mut world, now) = setup();
        let base = ObservationTime {
            wall: now.wall - Duration::from_millis(1100),
            instant: now.instant - Duration::from_millis(1100),
        };
        let sample = |left: &str, right: &str| TidSample {
            available: true,
            input: Some(String::new()),
            left: Some(left.into()),
            right: Some(right.into()),
            extra_left: Some(String::new()),
            extra_right: Some(String::new()),
            track_br: false,
            track_aspect: false,
        };
        let controls = |category, own: bool| {
            let mut values = HashMap::from([
                (
                    "RIO_CAP_CATRGORY".to_owned(),
                    ControlValue::Integer(category),
                ),
                (
                    "RIO_TID_SRC_ROLLER".to_owned(),
                    ControlValue::Integer(if own { 57343 } else { 8191 }),
                ),
            ]);
            for button in 1..=10 {
                values.insert(
                    format!("RIO_CAP_LIGHT_BTN{button}"),
                    ControlValue::Bool(if own { button == 1 } else { button == 4 }),
                );
            }
            values
        };
        for (step, category, own, left, right) in [
            (0, 2, true, "GS 303", "MC 33"),
            (1, 2, false, "GS 27", "MD 135"),
        ] {
            let start = at(base, step * 1500);
            let values = controls(category, own);
            let names = values.keys().cloned().collect::<Vec<_>>();
            world.observe_f14_bios(&values, &names, start);
            world.observe_f14_tid(
                &sample(left, right),
                step + 1,
                "export",
                Some("export"),
                None,
                at(start, 600),
            );
            world.observe_f14_bios(&values, &names, at(start, 800));
            let result = world.f14_steering_status_at(at(start, 900));
            if own {
                assert_eq!(result["gs"]["value"], 303.0);
                assert_eq!(result["gs"]["source"], "tid_cap");
                let before = world
                    .steering_with_inputs(at(start, 900))
                    .1
                    .speed
                    .unwrap()
                    .1;
                let roller = ["RIO_TID_SRC_ROLLER".to_owned()];
                world.observe_f14_bios(&controls(category, false), &roller, at(start, 950));
                assert!(world.f14_steering_status_at(at(start, 960))["gs"].is_null());
                world.observe_f14_bios(&values, &roller, at(start, 1000));
                assert_eq!(
                    world.f14_steering_status_at(at(start, 1010))["gs"]["value"],
                    303.
                );
                assert_ne!(
                    before,
                    world
                        .steering_with_inputs(at(start, 1010))
                        .1
                        .speed
                        .unwrap()
                        .1
                );
                let prior = world.steering_with_inputs(at(start, 1010)).1.speed.unwrap();
                world.observe_f14_nav_displays(&displays("091."), "export", at(start, 1020));
                world.observe_f14_nav_displays(&Default::default(), "export", at(start, 1030));
                let resumed = world.steering_with_inputs(at(start, 1040)).1.speed.unwrap();
                assert_eq!(prior.0, resumed.0);
                assert_ne!(prior.1, resumed.1);
                // Restore a settled CAP reading, then keep BIOS alive through
                // expiry without moving the roller again.
                let refresh = |world: &mut WorldModel, ms, seq| {
                    world.observe_f14_tid(
                        &sample(left, right),
                        seq,
                        "export",
                        Some("export"),
                        None,
                        at(start, ms),
                    );
                    world.observe_f14_bios(&values, &names, at(start, ms + 150));
                };
                refresh(&mut world, 1600, 2);
                let revision = world.f14_display.cap_revision;
                world.observe_f14_bios(&values, &names, at(start, 3000));
                assert!(world.f14_steering_status_at(at(start, 3620))["gs"].is_null());
                refresh(&mut world, 3550, 3);
                assert_eq!(
                    world.f14_steering_status_at(at(start, 3750))["gs"]["value"],
                    303.
                );
                assert_ne!(world.f14_display.cap_revision, revision);
            } else {
                assert_eq!(result["wind_speed"]["value"], 27.0);
                assert_eq!(result["wind_direction"]["value"], 135.0);
                assert!(result["gs"].is_null());
            }
        }
    }

    #[test]
    fn fixed_tacan_station_is_inferred_only_when_slant_range_corroborates() {
        let (mut world, now) = setup();
        let base = ObservationTime {
            wall: now.wall - Duration::from_millis(900),
            instant: now.instant - Duration::from_millis(900),
        };
        world.sampling_started = Some(base.instant);
        bios(&mut world, base, 1, 0);
        world.observe_f14_nav_displays(&displays("3.0"), "export", at(base, 600));
        bios(&mut world, at(base, 800), 1, 0);
        let selected = |w: &WorldModel| {
            w.condition_samples()
                .destinations
                .into_iter()
                .find(|d| d.id == "tacan:74X")
                .unwrap()
        };
        assert!(!selected(&world).eta_proof.contains("f14_mission_plan"));
        world.observations.receive(
            super::super::SOURCE_VAICOM_STATE,
            "panel",
            "reference",
            None,
            now,
        );
        assert!(world.update_f14_mission_plan(
            F14MissionPlan {
                source: "f14_mission_plan".into(),
                available: true,
                slots: vec![],
                unknown_slots: vec![],
                fixed_beacons: vec![F14FixedBeacon {
                    channel: 74,
                    band: "X".into(),
                    identifier: "TST".into(),
                    latitude_deg: 0.0,
                    longitude_deg: 0.0,
                    antenna_elevation_m: Some(0.0)
                }]
            },
            "panel",
            now.unix_ms()
        ));
        assert!(selected(&world).eta_proof.contains("f14_mission_plan:1"));
        assert_eq!(selected(&world).eta_at_ms, 900);
        let result = world.f14_steering_status_at(at(base, 850));
        assert_eq!(result["tacan"]["channel"], 74);
        assert_eq!(result["tacan"]["band"], "X");
        assert_eq!(result["tacan"]["inferred_fixed_station"], "TST");
        assert!(result["tacan"]["received_identifier"].is_null());
        assert_eq!(result["arrival"], "overhead");
        assert!(result["estimate"].is_null());
        world.update_from_associated_lua(&LuaSnapshot {
            aircraft_type: Some("F-14B".into()),
            ownship_position: Some(OwnshipPosition {
                latitude_deg: 0.0,
                longitude_deg: 0.0,
                altitude_m: Some(3.04 * 1852.0),
            }),
            ..Default::default()
        });
        let rounded = world.f14_steering_status_at(at(base, 850));
        assert_eq!(rounded["arrival"], "overhead");
        assert!(rounded["horizontal_distance_nm"].is_null());
        world.update_from_associated_lua(&LuaSnapshot {
            aircraft_type: Some("F-14B".into()),
            ownship_position: Some(OwnshipPosition {
                latitude_deg: (0.1_f64 * 1852.0 / 6_371_008.8).to_degrees(),
                longitude_deg: 0.0,
                altitude_m: Some(3.04 * 1852.0),
            }),
            ..Default::default()
        });
        let nearby = world.f14_steering_status_at(at(base, 850));
        assert_eq!(nearby["arrival"], "nearby");
        world.update_from_associated_lua(&LuaSnapshot {
            aircraft_type: Some("F-14B".into()),
            ownship_position: Some(OwnshipPosition {
                latitude_deg: 0.0,
                longitude_deg: 0.0,
                altitude_m: Some(3.96 * 1852.0),
            }),
            ..Default::default()
        });
        world.observe_f14_nav_displays(&displays("004.0"), "export", at(base, 840));
        bios(&mut world, at(base, 950), 1, 0);
        let upward = world.f14_steering_status_at(at(base, 950));
        assert!(upward["horizontal_distance_nm"].as_f64().unwrap() > 0.5);
        assert_eq!(upward["arrival"], "overhead");
        assert!(upward["estimate"].is_null());
        world.observe_f14_nav_displays(&displays("3.4"), "export", at(base, 960));
        bios(&mut world, at(base, 1100), 1, 0);
        let result = world.f14_steering_status_at(at(base, 1100));
        assert!(result["tacan"]["inferred_fixed_station"].is_null());
        assert!(result["horizontal_distance_nm"].is_null());
        assert_eq!(result["estimate"]["distance_basis"], "dme");
    }

    #[test]
    fn tacan_mode_changes_fence_distance_and_only_tr_can_infer_ground_station() {
        let (mut world, now) = setup();
        assert!(world.update_f14_mission_plan(
            F14MissionPlan {
                source: "f14_mission_plan".into(),
                available: true,
                slots: vec![],
                unknown_slots: vec![],
                fixed_beacons: vec![F14FixedBeacon {
                    channel: 74,
                    band: "X".into(),
                    identifier: "TST".into(),
                    latitude_deg: 0.0,
                    longitude_deg: 0.0,
                    antenna_elevation_m: Some(0.0)
                }]
            },
            "panel",
            now.unix_ms()
        ));
        let base = ObservationTime {
            wall: now.wall - Duration::from_secs(3),
            instant: now.instant - Duration::from_secs(3),
        };
        bios(&mut world, base, 1, 0);
        world.observe_f14_nav_displays(&displays("3.0"), "export", at(base, 600));
        world.observe_f14_bios(&HashMap::new(), &[], at(base, 800));
        let tr = world.f14_steering_status_at(at(base, 900));
        assert_eq!(tr["tacan"]["mode"], "tr");
        assert_eq!(tr["tacan"]["inferred_fixed_station"], "TST");
        assert_eq!(tr["tacan"]["mode_observed_at_ms"], base.unix_ms());

        let update = |world: &mut WorldModel, time, value| {
            let values = HashMap::from([("PLT_TACAN_MODE".into(), ControlValue::Integer(value))]);
            world.observe_f14_bios(&values, &["PLT_TACAN_MODE".into()], time);
        };
        update(&mut world, at(base, 1000), 3);
        let switching = world.f14_steering_status_at(at(base, 1100));
        assert_eq!(switching["tacan"]["channel"], 74);
        assert_eq!(switching["tacan"]["band"], "X");
        assert_eq!(switching["tacan"]["mode"], "aa");
        assert!(switching["distance"].is_null());
        assert!(switching["tacan"]["inferred_fixed_station"].is_null());
        world.observe_f14_nav_displays(&displays("3.0"), "export", at(base, 1600));
        world.observe_f14_bios(&HashMap::new(), &[], at(base, 1800));
        let aa = world.f14_steering_status_at(at(base, 1900));
        assert_eq!(aa["distance"]["value"], 3.0);
        assert!(aa["tacan"]["inferred_fixed_station"].is_null());
        assert!(aa["arrival"].is_null());
        assert!(aa["estimate"].is_null());

        update(&mut world, at(base, 2000), 2);
        assert!(world.f14_steering_status_at(at(base, 2100))["distance"].is_null());
        world.observe_f14_nav_displays(&displays("3.0"), "export", at(base, 2600));
        world.observe_f14_bios(&HashMap::new(), &[], at(base, 2800));
        assert_eq!(
            world.f14_steering_status_at(at(base, 2900))["tacan"]["inferred_fixed_station"],
            "TST"
        );
        world.observe_f14_bios(&HashMap::new(), &["PLT_TACAN_MODE".into()], at(base, 2950));
        let missing = world.f14_steering_status_at(at(base, 3000));
        assert_eq!(missing["tacan"]["channel"], 74);
        assert_eq!(missing["tacan"]["band"], "X");
        assert!(missing["tacan"]["mode"].is_null());
        assert!(missing["distance"].is_null());
        assert!(missing["tacan"]["inferred_fixed_station"].is_null());
        for (mode, label) in [(0, "off"), (1, "rec"), (4, "bcn")] {
            update(&mut world, at(base, 3000), mode);
            let result = world.f14_steering_status_at(at(base, 3000));
            assert_eq!(result["tacan"]["mode"], label);
            assert!(result["distance"].is_null());
            assert!(result["tacan"]["inferred_fixed_station"].is_null());
        }
    }

    #[test]
    fn tacan_channel_remains_visible_when_band_is_unavailable() {
        let (mut world, now) = setup();
        let base = ObservationTime {
            wall: now.wall - Duration::from_secs(1),
            instant: now.instant - Duration::from_secs(1),
        };
        bios(&mut world, base, 1, 0);
        world.observe_f14_bios(
            &HashMap::new(),
            &["PLT_TACAN_CHANNEL".into()],
            at(base, 200),
        );
        let result = world.f14_steering_status_at(at(base, 300));
        assert_eq!(result["tacan"]["channel"], 74);
        assert!(result["tacan"]["band"].is_null());
    }

    #[test]
    fn dest_arrival_uses_edited_then_restored_confirmed_coordinate() {
        use kiki_core::f14_display::{TidClassification, TidContext, TidSample};
        use kiki_core::f14_navigation::{F14PlanProvenance, F14PlanSlot};

        let (mut world, now) = setup();
        let latitude = 31.0 + 35.9 / 60.0;
        let longitude = 34.0 + 30.4 / 60.0;
        world.update_from_associated_lua(&LuaSnapshot {
            aircraft_type: Some("F-14B".into()),
            ownship_position: Some(OwnshipPosition {
                latitude_deg: latitude,
                longitude_deg: longitude,
                altitude_m: Some(2000.0),
            }),
            ..Default::default()
        });
        assert!(world.update_f14_mission_plan(
            F14MissionPlan {
                source: "f14_mission_plan".into(),
                available: true,
                unknown_slots: vec![],
                fixed_beacons: vec![],
                slots: vec![F14PlanSlot {
                    slot: "WAY PT 2".into(),
                    latitude_deg: latitude,
                    longitude_deg: longitude,
                    planned_altitude_m: None,
                    provenance: F14PlanProvenance::Route {
                        index: 3,
                        point_type: "Turning Point".into(),
                        alt_type: None
                    }
                }]
            },
            "panel",
            now.unix_ms()
        ));
        let base = ObservationTime {
            wall: now.wall - Duration::from_millis(900),
            instant: now.instant - Duration::from_millis(900),
        };
        bios(&mut world, base, 2, 1);
        world.observe_f14_nav_displays(&displays("1."), "export", at(base, 600));
        bios(&mut world, at(base, 800), 2, 1);
        let classification = TidClassification {
            context: TidContext::NavigationSlot,
            slot: Some("WAY PT 2"),
            category: Some(3),
            function: Some("coordinates"),
            observed_at_ms: now.unix_ms(),
        };
        let read = |left: &str| TidSample {
            available: true,
            input: Some(String::new()),
            left: Some(left.into()),
            right: Some("LE 34@30.4'".into()),
            extra_left: Some(String::new()),
            extra_right: Some(String::new()),
            track_br: false,
            track_aspect: false,
        };
        world.apply_f14_navigation_readout(&classification, &read("LN 31@35.9'"), now.unix_ms());
        let coordinate_token = |world: &WorldModel| {
            world.context_snapshot().observation_validity["f14_points"].clone()
        };
        let original_token = coordinate_token(&world);
        let edit = TidSample {
            input: Some("LN 31@36'0".into()),
            ..read("LN 31@35.9'")
        };
        world.apply_f14_navigation_readout(&classification, &edit, now.unix_ms());
        let pending = world.f14_steering_status_at(at(base, 850));
        let pending_token = coordinate_token(&world);
        assert_ne!(original_token, pending_token);
        assert!(pending["coordinate_source"].is_null());
        assert!(pending["horizontal_distance_nm"].is_null());
        assert!(pending["arrival"].is_null());
        assert_eq!(pending["estimate"]["distance_basis"], "display");
        world.apply_f14_navigation_readout(&classification, &read("LN 31@36.0'"), now.unix_ms());
        let changed = world.f14_steering_status_at(at(base, 850));
        assert_eq!(changed["coordinate_source"], "tid_cap");
        assert_ne!(changed["arrival"], "overhead");
        world.apply_f14_navigation_readout(
            &classification,
            &read("LN 31@35.9'"),
            now.unix_ms() + 1,
        );
        let restored = world.f14_steering_status_at(at(base, 850));
        let restored_token = coordinate_token(&world);
        assert_ne!(pending_token, restored_token);
        assert_ne!(original_token, restored_token);
        assert_eq!(restored["arrival"], "overhead");
        let points = world.f14_navigation_points();
        let waypoint = points
            .slots
            .iter()
            .find(|point| point.slot == "WAY PT 2")
            .unwrap();
        assert_eq!(
            waypoint.mission.value.as_ref().unwrap().latitude_deg,
            latitude
        );
    }

    #[test]
    fn corrected_tacan_distance_and_arrival_estimate() {
        let distance = horizontal_dme(5.0, 5556.0, 0.0).unwrap();
        assert!((distance - 4.0).abs() < 1e-9);
        let eta = estimate(distance, 240.0, Some(43200), "horizontal").unwrap();
        assert!((eta.minutes - 1.0).abs() < 1e-9);
        assert_eq!(eta.arrival_clock.as_deref(), Some("12:01:00"));
        assert_eq!(horizontal_dme(3.0, 5556.0, 0.0), Some(0.0));
        assert!(horizontal_dme(2.0, 5556.0, 0.0).is_none());
        assert!(estimate(5.0, 0.0, Some(0), "horizontal").is_none());
        let dme = estimate(20.0, 240.0, None, "dme").unwrap();
        assert_eq!(dme.minutes, 5.0);
        assert!(dme.arrival_clock.is_none());
    }
}
