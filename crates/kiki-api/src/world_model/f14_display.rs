use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use kiki_core::context_v2::ControlValue;
use kiki_core::f14_display::{
    classify_tid, classify_wcs, Availability, TidClassification, TidContext, Timed, WcsIndication,
};
use kiki_core::mission_context::Binding;
use serde::Serialize;

use super::observations::ObservationTime;
use super::{WorldModel, SOURCE_DCS_BIOS, SOURCE_DCS_LUA};

const MAX_FIELD_AGE: Duration = Duration::from_secs(15);
const MAX_STREAM_GAP: Duration = Duration::from_secs(2);
const STABLE_FOR: Duration = Duration::from_millis(500);
const SETTLE_AFTER: Duration = Duration::from_millis(100);
const MAX_PENDING: usize = 64;
const WCS_LAMPS: [&str; 7] = [
    "RIO_DDD_LIGHT_RWS_2",
    "RIO_DDD_LIGHT_TWS_AUTO_2",
    "RIO_DDD_LIGHT_TWS_MAN_2",
    "RIO_DDD_LIGHT_PSEARCH_2",
    "RIO_DDD_LIGHT_PDSEARCH_2",
    "RIO_DDD_LIGHT_PSTT_2",
    "RIO_DDD_LIGHT_PDSTT_2",
];

#[derive(Debug, Clone)]
struct BiosField {
    continuity: u64,
    value: u16,
    raw: ControlValue,
    at: ObservationTime,
    changed: Instant,
}

#[derive(Debug, Clone)]
struct Stores {
    registration: String,
    binding: Binding,
    at: Instant,
    stations: Option<Vec<kiki_core::context_v2::WeaponStation>>,
    shells: Option<u16>,
}

#[derive(Debug, Clone)]
struct TidObservation {
    classification: TidClassification,
    at: ObservationTime,
    capture_sequence: u64,
    capture_stream: String,
    registration: String,
    game_time: Option<kiki_core::world_model_types::GameTime>,
    bios_observed_at_ms: Option<u64>,
    sample: kiki_core::f14_display::TidSample,
}

#[derive(Debug, Clone, Default)]
pub(super) struct F14DisplayState {
    stores: Option<Stores>,
    pub(super) cap_revision: u64,
    pub(super) selected: super::Observed<()>,
    distance_target: Option<super::f14_steering::DistanceTarget>,
    pub(super) distance_revision: u64,
    next_continuity: u64,
    binding: Option<Binding>,
    last_bios_receipt: Option<Instant>,
    bios: HashMap<String, BiosField>,
    tid: Option<TidObservation>,
    azimuth: Option<(kiki_core::f14_display::AzimuthSample, Instant, String)>,
    pending: VecDeque<TidObservation>,
    settled: VecDeque<TidObservation>,
}

#[derive(Debug, Serialize)]
pub struct DisplayStatus {
    pub wcs: WcsIndication,
    pub tid: TidStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DisplayEvidence {
    Missing,
    Disqualified,
    Current,
    Expired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DisplayQualification {
    pub wcs: DisplayEvidence,
    pub tid: DisplayEvidence,
}

/// A settled per-capture observation for Core consumers. The bounded history
/// is scoped to the current player binding and must be consumed by capture ID.
#[derive(Debug, Clone, Serialize)]
pub struct SettledTidObservation {
    pub classification: TidClassification,
    pub available: bool,
    pub capture_stream: String,
    pub registration: String,
    pub capture_sequence: u64,
    pub observed_at_ms: u64,
    pub game_time: Option<kiki_core::world_model_types::GameTime>,
    pub bios_observed_at_ms: Option<u64>,
    pub sample: Option<kiki_core::f14_display::TidSample>,
}

#[derive(Debug, Serialize)]
pub struct TidStatus {
    pub source: &'static str,
    pub bios_source: &'static str,
    pub availability: Availability,
    pub context: TidContext,
    pub slot: Option<&'static str>,
    pub category: Option<u16>,
    pub function: Option<&'static str>,
    pub observed_at_ms: Option<u64>,
    pub capture_sequence: Option<u64>,
    pub capture_stream: Option<String>,
    pub game_time: Option<kiki_core::world_model_types::GameTime>,
    pub bios_observed_at_ms: Option<u64>,
    pub input: Option<String>,
    pub left: Option<String>,
    pub right: Option<String>,
    pub extra_left: Option<String>,
    pub extra_right: Option<String>,
}

fn number(value: &ControlValue) -> Option<u16> {
    match value {
        ControlValue::Bool(value) => Some(u16::from(*value)),
        ControlValue::Integer(value) => Some(*value),
        ControlValue::Float(value)
            if *value >= 0.0 && *value <= u16::MAX as f32 && value.fract() == 0.0 =>
        {
            Some(*value as u16)
        }
        _ => None,
    }
}

impl WorldModel {
    pub(super) fn f14_bios_watermark(&self) -> Option<Instant> {
        if !self.context.player_available()
            || self.f14_display.binding.as_ref() != Some(&self.context.lifecycle.binding())
            || !self
                .sources
                .get(SOURCE_DCS_BIOS)
                .is_some_and(|source| source.connected && !source.realtime_stale())
        {
            return None;
        }
        self.f14_display.last_bios_receipt
    }

    pub(super) fn f14_bios_control(
        &self,
        name: &str,
    ) -> Option<(ControlValue, ObservationTime, Instant)> {
        self.f14_bios_control_at(name, ObservationTime::now())
    }

    pub(super) fn f14_bios_control_at(
        &self,
        name: &str,
        at: ObservationTime,
    ) -> Option<(ControlValue, ObservationTime, Instant)> {
        if !self.context.player_available()
            || self.f14_display.binding.as_ref() != Some(&self.context.lifecycle.binding())
            || !self
                .sources
                .get(SOURCE_DCS_BIOS)
                .is_some_and(|source| source.connected && !source.realtime_stale())
        {
            return None;
        }
        let field = self.f14_display.bios.get(name)?;
        if at.instant.checked_duration_since(field.at.instant)? > MAX_FIELD_AGE {
            return None;
        }
        Some((field.raw.clone(), field.at, field.changed))
    }
    pub fn f14_tid_settled_observations(&self) -> Vec<SettledTidObservation> {
        if !self.context.player_available()
            || self.f14_display.binding.as_ref() != Some(&self.context.lifecycle.binding())
        {
            return Vec::new();
        }
        self.f14_display
            .settled
            .iter()
            .map(|entry| SettledTidObservation {
                classification: entry.classification.clone(),
                available: entry.sample.available,
                capture_stream: entry.capture_stream.clone(),
                registration: entry.registration.clone(),
                capture_sequence: entry.capture_sequence,
                observed_at_ms: entry.at.unix_ms(),
                game_time: entry.game_time,
                bios_observed_at_ms: entry.bios_observed_at_ms,
                sample: (matches!(
                    entry.classification.context,
                    TidContext::OwnAircraft | TidContext::NavigationSlot
                ) || (entry.classification.category == Some(2)
                    && entry.classification.function == Some("wind")))
                .then(|| entry.sample.clone()),
            })
            .collect()
    }

    pub(super) fn cap_receipt(
        &self,
        stream: &str,
        registration: &str,
        sequence: u64,
    ) -> Option<Instant> {
        self.f14_display
            .settled
            .iter()
            .rev()
            .find(|o| {
                o.capture_stream == stream
                    && o.registration == registration
                    && o.capture_sequence == sequence
            })
            .map(|o| o.at.instant)
    }

    pub(super) fn withdraw_f14_bios(&mut self) {
        self.f14_display.bios.clear();
        self.f14_display.last_bios_receipt = None;
        // Keep the latest Lua capture for display only. A new receiver cannot
        // settle the old queue or supply evidence for an earlier capture.
        if let Some(latest) = self.f14_display.pending.pop_back() {
            self.f14_display.tid = Some(latest);
        }
        self.f14_display.pending.clear();
        if let Some(tid) = &mut self.f14_display.tid {
            tid.bios_observed_at_ms = None;
            tid.classification = classify_tid(
                &tid.sample,
                None,
                None,
                &[false; 10],
                false,
                tid.at.unix_ms(),
            );
        }
        self.interrupt_f14_bios();
    }

    fn settle_f14_tid(&mut self, watermark: Instant) {
        while self.f14_display.pending.front().is_some_and(|observation| {
            watermark
                .checked_duration_since(observation.at.instant)
                .is_some_and(|age| age >= SETTLE_AFTER)
        }) {
            let mut observation = self.f14_display.pending.pop_front().unwrap();
            if self.observations.registration(SOURCE_DCS_LUA)
                != Some(observation.registration.as_str())
            {
                continue;
            }
            let controls = std::iter::once("RIO_CAP_CATRGORY".to_string())
                .chain(std::iter::once("RIO_TID_SRC_ROLLER".to_string()))
                .chain((1..=10).map(|index| format!("RIO_CAP_LIGHT_BTN{index}")));
            if observation.classification.context != TidContext::SelectedTrack
                && !controls.into_iter().all(|name| {
                    self.f14_display.bios.get(&name).is_some_and(|field| {
                        field.changed <= observation.at.instant
                            && watermark.saturating_duration_since(field.at.instant)
                                <= MAX_FIELD_AGE
                    })
                })
            {
                observation.classification.context = TidContext::Unknown;
                observation.classification.slot = None;
                observation.classification.function = None;
            }
            if self.f14_display.settled.len() == MAX_PENDING {
                self.f14_display.settled.pop_front();
            }
            // Settlement can follow expiry even when capture precedes it.
            let speed = |o: &TidObservation| {
                if o.classification.context == TidContext::OwnAircraft
                    && o.classification.function == Some("groundspeed")
                {
                    super::f14_steering::cap_speed(o.sample.left.as_deref())
                } else {
                    None
                }
            };
            if let Some(value) = speed(&observation) {
                let previous = self.f14_display.settled.iter().rev().find(|old| {
                    old.registration == observation.registration
                        && old.classification.category == observation.classification.category
                        && speed(old).is_some()
                });
                if previous.is_none_or(|old| {
                    watermark.saturating_duration_since(old.at.instant) > Duration::from_secs(2)
                        || (speed(old) == Some(0.)) != (value == 0.)
                }) {
                    self.f14_display.cap_revision += 1;
                }
            }
            self.apply_f14_navigation_readout(
                &observation.classification,
                &observation.sample,
                observation.at.unix_ms(),
            );
            if let Some(slot) = observation.classification.slot {
                self.record_slot_receipt(slot, observation.at);
            }
            self.observe_f14_entry_readout(
                &observation.classification,
                &observation.sample,
                observation.at,
                observation.game_time,
                &observation.registration,
            );
            self.f14_display.settled.push_back(observation.clone());
            self.f14_display.tid = Some(observation);
        }
    }

    /// A newer immediate observation makes preceding unsettled readouts
    /// ambiguous. Publish those first so consumers see capture order.
    fn settle_pending_unknown(&mut self) {
        while let Some(mut observation) = self.f14_display.pending.pop_front() {
            if self.observations.registration(SOURCE_DCS_LUA)
                != Some(observation.registration.as_str())
            {
                continue;
            }
            observation.classification.context = TidContext::Unknown;
            observation.classification.slot = None;
            observation.classification.function = None;
            self.observe_f14_entry_readout(
                &observation.classification,
                &observation.sample,
                observation.at,
                observation.game_time,
                &observation.registration,
            );
            if self.f14_display.settled.len() == MAX_PENDING {
                self.f14_display.settled.pop_front();
            }
            self.f14_display.settled.push_back(observation);
        }
    }

    /// Record only controls whose complete BIOS output arrived in this packet.
    pub fn observe_f14_bios(
        &mut self,
        values: &HashMap<String, ControlValue>,
        updated_controls: &[String],
        at: ObservationTime,
    ) {
        let binding = self.context.lifecycle.binding();
        if !self.context.player_available() {
            return;
        }
        if updated_controls.iter().any(|name| {
            self.f14_display
                .bios
                .get(name)
                .is_some_and(|field| field.at.instant.elapsed() > MAX_FIELD_AGE)
        }) || (updated_controls
            .iter()
            .any(|name| WCS_LAMPS.contains(&name.as_str()))
            && self.f14_display_qualified().1.wcs == DisplayEvidence::Expired)
        {
            // Record expired evidence before the new receipt restores it.
            self.context_snapshot();
        }
        if self.f14_display.binding.as_ref() != Some(&binding) {
            self.f14_display = F14DisplayState {
                binding: Some(binding),
                ..Default::default()
            };
        }
        if self
            .f14_display
            .last_bios_receipt
            .is_some_and(|last| at.instant.saturating_duration_since(last) > MAX_STREAM_GAP)
        {
            self.f14_display.bios.clear();
            self.interrupt_f14_bios();
        }
        let selection_update = updated_controls.iter().any(|name| {
            matches!(
                name.as_str(),
                "PLT_STEER_MODE" | "RIO_TID_MODE_DEST" | "PLT_HUD_MODE"
            ) || name.contains("_TACAN_")
        });
        let elapsed = Duration::from_millis(self.sample_ms(at.instant));
        if selection_update {
            // Recheck the prior controls for expiry before refreshing them.
            self.record_panel_eligibility(at, elapsed);
        }
        self.f14_display.last_bios_receipt = Some(at.instant);
        self.sampling_started.get_or_insert(at.instant);
        for name in updated_controls {
            if matches!(name.as_str(), "RIO_CAP_CATRGORY" | "RIO_TID_SRC_ROLLER")
                && self.f14_display.bios.get(name).is_none_or(|old| {
                    Some(&old.raw) != values.get(name)
                        || at.instant.saturating_duration_since(old.at.instant) > MAX_FIELD_AGE
                })
            {
                self.f14_display.cap_revision += 1;
            }
            if let Some((raw, value)) = values.get(name).and_then(|raw| {
                number(raw)
                    .map(|value| (raw, value))
                    .or_else(|| matches!(raw, ControlValue::Str(_)).then_some((raw, 0)))
            }) {
                let changed = self
                    .f14_display
                    .bios
                    .get(name)
                    .filter(|field| field.raw == *raw)
                    .map_or(at.instant, |field| field.changed);
                let continuity = match self.f14_display.bios.get(name) {
                    Some(old)
                        if at.instant.saturating_duration_since(old.at.instant)
                            <= MAX_FIELD_AGE
                            && super::condition_samples::warning_value(&old.raw).is_some()
                                == super::condition_samples::warning_value(raw).is_some() =>
                    {
                        old.continuity
                    }
                    _ => {
                        self.f14_display.next_continuity += 1;
                        self.f14_display.next_continuity
                    }
                };
                self.f14_display.bios.insert(
                    name.clone(),
                    BiosField {
                        continuity,
                        value,
                        raw: raw.clone(),
                        at,
                        changed,
                    },
                );
            } else {
                self.f14_display.bios.remove(name);
            }
        }
        if selection_update {
            self.record_panel_eligibility(at, elapsed);
        }
        self.observe_f14_ins_bios(at);
        self.settle_f14_tid(at.instant);
    }

    fn record_panel_eligibility(&mut self, at: ObservationTime, elapsed: Duration) {
        let (selected, distance) = self.panel_eligibility(at);
        self.f14_display
            .selected
            .record(selected.then_some(()), elapsed);
        // Switching between two valid targets also interrupts the old distance.
        if self.f14_display.distance_target != distance {
            self.f14_display.distance_target = distance;
            self.f14_display.distance_revision += 1;
        }
    }

    pub(super) fn bios_continuity(&self, name: &str) -> u64 {
        self.f14_display
            .bios
            .get(name)
            .map_or(0, |field| field.continuity)
    }

    pub(super) fn warning_samples(&self) -> Vec<super::WarningSample> {
        let mut samples = Vec::new();
        if self.f14_bios_watermark().is_none() || self.sources[SOURCE_DCS_BIOS].stale {
            return samples;
        }
        for (id, field) in &self.f14_display.bios {
            if !(id.starts_with("PLT_WARN_") || id == "PLT_MASTER_CAUTION") {
                continue;
            }
            if samples.len() >= 128 || id.len() > 128 || id.contains('\0') {
                return Vec::new();
            }
            samples.push(super::WarningSample {
                id: id.clone(),
                active: self
                    .f14_bios_control(id)
                    .and_then(|(raw, _, _)| super::condition_samples::warning_value(&raw)),
                at_ms: self.sample_ms(field.at.instant),
                continuity: field.continuity,
            });
        }
        samples
    }

    pub fn observe_f14_stores(
        &mut self,
        lua: &kiki_core::context_v2::LuaSnapshot,
        stations_present: bool,
        registration: Option<&str>,
        at: Instant,
    ) {
        self.f14_display.stores = registration
            .filter(|id| {
                self.observations.registration(SOURCE_DCS_LUA) == Some(*id)
                    && self.context.player_available()
            })
            .map(|id| {
                let mut stations = lua.weapon_stations.clone();
                stations.sort_by_key(|s| s.index);
                let valid = stations_present
                    && stations.len() <= 32
                    && stations.windows(2).all(|p| p[0].index != p[1].index)
                    && stations.iter().all(|s| {
                        s.count > 0
                            && s.weapon_name.as_ref().is_none_or(|name| {
                                name.len() <= 128 && !name.contains(char::is_control)
                            })
                    });
                Stores {
                    registration: id.into(),
                    binding: self.context.lifecycle.binding(),
                    at,
                    stations: valid.then_some(stations),
                    shells: lua.cannon_shells,
                }
            });
    }

    pub fn f14_stores(&self) -> Option<(serde_json::Value, bool)> {
        let s = self.f14_display.stores.as_ref()?;
        if !self.context.player_available()
            || s.binding != self.context.lifecycle.binding()
            || self.observations.registration(SOURCE_DCS_LUA) != Some(s.registration.as_str())
            || !self
                .sources
                .get(SOURCE_DCS_LUA)
                .is_some_and(|src| src.connected && !src.stale && !src.realtime_stale())
        {
            return None;
        }
        if s.at.elapsed() > MAX_STREAM_GAP {
            return Some((serde_json::Value::Null, false));
        }
        let complete = s.shells.is_some()
            && s.stations.as_ref().is_some_and(|rows| {
                rows.iter().all(|s| {
                    s.weapon_name
                        .as_deref()
                        .is_some_and(|n| !n.trim().is_empty())
                })
            });
        Some((
            serde_json::json!({"stations":s.stations,"cannon_shells":s.shells}),
            complete,
        ))
    }

    pub fn f14_scan(&self, mode: kiki_core::f14_display::WcsMode) -> Option<serde_json::Value> {
        use kiki_core::f14_display::WcsMode;
        let now = ObservationTime::now();
        let read = |name| {
            let (raw, _, changed) = self.f14_bios_control_at(name, now)?;
            if now.instant.saturating_duration_since(changed) < STABLE_FOR {
                return None;
            }
            if let ControlValue::Integer(n) = raw {
                Some(n)
            } else {
                None
            }
        };
        let width = *[10u8, 20, 40, 65].get(usize::from(read("RIO_RADAR_AZI_SCAN")?))?;
        let bars = *[1u8, 2, 4, 8].get(usize::from(read("RIO_RADAR_ELE_BARS")?))?;
        let normalized = |v: u16| f64::from(v) / 32767.5 - 1.0;
        let az = normalized(read("RIO_RADAR_AZI_CENTER")?);
        let el = normalized(read("RIO_RADAR_ELE_CENTER")?);
        let effective = mode.scan_half_width(width)?;
        let effective_bars = match (mode, effective, bars) {
            (WcsMode::Rws, _, b) => Some(b),
            (WcsMode::TwsMan, 20, 2 | 4 | 8) => Some(4),
            (WcsMode::TwsMan, 40, 2 | 4 | 8) => Some(2),
            _ => None,
        };
        Some(
            serde_json::json!({"source":"dcs_bios","selected_half_width_deg":width,
            "selected_bars":bars,"azimuth_knob_deg":(az*650.0).round()/10.0,
            "elevation_knob_deg":(el*if el<0.0 {800.0}else{600.0}).round()/10.0,
            "estimated_half_width_deg":effective,"estimated_bars":effective_bars}),
        )
    }

    pub fn observe_f14_azimuth(
        &mut self,
        sample: Option<kiki_core::f14_display::AzimuthSample>,
        registration: Option<&str>,
        at: Instant,
    ) {
        self.f14_display.azimuth = sample.zip(registration).and_then(|(sample, id)| {
            (self.f14_display.binding.as_ref() == Some(&self.context.lifecycle.binding())
                && self.observations.registration(SOURCE_DCS_LUA) == Some(id)
                && (-1.0..=1.0).contains(&sample.center)
                && matches!(sample.half_width, 10 | 20 | 40 | 65))
            .then(|| (sample, at, id.to_owned()))
        });
    }

    pub fn f14_azimuth(&self) -> Option<(kiki_core::f14_display::AzimuthSample, Instant, &str)> {
        let (sample, at, id) = self.f14_display.azimuth.as_ref()?;
        (self.context.player_available()
            && self.f14_display.binding.as_ref() == Some(&self.context.lifecycle.binding())
            && self.observations.registration(SOURCE_DCS_LUA) == Some(id.as_str())
            && at.elapsed() < Duration::from_millis(500))
        .then_some((*sample, *at, id))
    }

    pub fn observe_f14_tid(
        &mut self,
        sample: &kiki_core::f14_display::TidSample,
        capture_sequence: u64,
        capture_stream: &str,
        registration: Option<&str>,
        game_time: Option<kiki_core::world_model_types::GameTime>,
        at: ObservationTime,
    ) {
        if !self.context.player_available()
            || registration.is_none()
            || self.observations.registration(SOURCE_DCS_LUA) != registration
        {
            return;
        }
        if self
            .f14_display
            .pending
            .back()
            .is_some_and(|pending| pending.at.instant.elapsed() > MAX_STREAM_GAP)
            || self.f14_display.tid.as_ref().is_some_and(|tid| {
                tid.at.instant.elapsed() > MAX_STREAM_GAP
                    || (tid.classification.context == TidContext::NavigationSlot
                        && tid.sample != *sample)
            })
        {
            self.context_snapshot();
        }
        self.f14_display
            .pending
            .retain(|observation| Some(observation.registration.as_str()) == registration);
        let binding = self.context.lifecycle.binding();
        if self.f14_display.binding.as_ref() != Some(&binding) {
            self.f14_display = F14DisplayState {
                binding: Some(binding),
                ..Default::default()
            };
        }
        let field = |name: &str| {
            self.f14_display.bios.get(name).filter(|field| {
                at.instant
                    .checked_duration_since(field.at.instant)
                    .is_some_and(|age| age <= MAX_FIELD_AGE)
                    && at
                        .instant
                        .checked_duration_since(field.changed)
                        .is_some_and(|age| age >= STABLE_FOR)
            })
        };
        let category = field("RIO_CAP_CATRGORY");
        let roller = field("RIO_TID_SRC_ROLLER");
        let mut buttons = [false; 10];
        let mut complete = category.is_some() && roller.is_some();
        for (index, button) in buttons.iter_mut().enumerate() {
            let name = format!("RIO_CAP_LIGHT_BTN{}", index + 1);
            match field(&name) {
                Some(value) if value.value <= 1 => *button = value.value == 1,
                _ => complete = false,
            }
        }
        let classification = classify_tid(
            sample,
            category.map(|v| v.value),
            roller.map(|v| v.value),
            &buttons,
            complete,
            at.unix_ms(),
        );
        let bios_observed_at_ms = if complete {
            std::iter::once("RIO_CAP_CATRGORY".to_string())
                .chain(std::iter::once("RIO_TID_SRC_ROLLER".to_string()))
                .chain((1..=10).map(|index| format!("RIO_CAP_LIGHT_BTN{index}")))
                .filter_map(|name| field(&name).map(|value| value.at.unix_ms()))
                .min()
        } else {
            None
        };
        let observation = TidObservation {
            classification,
            at,
            capture_sequence,
            capture_stream: capture_stream.to_owned(),
            registration: registration.unwrap().to_owned(),
            game_time,
            bios_observed_at_ms,
            sample: sample.clone(),
        };
        if !sample.available || observation.classification.context == TidContext::SelectedTrack {
            self.settle_pending_unknown();
            self.observe_f14_entry_readout(
                &observation.classification,
                &observation.sample,
                observation.at,
                observation.game_time,
                &observation.registration,
            );
            if self.f14_display.settled.len() == MAX_PENDING {
                self.f14_display.settled.pop_front();
            }
            self.f14_display.settled.push_back(observation.clone());
            self.f14_display.tid = Some(observation);
            return;
        }
        if self.f14_display.pending.len() == MAX_PENDING {
            self.f14_display.pending.pop_front();
        }
        self.f14_display.pending.push_back(observation);
        if let Some(watermark) = self.f14_display.last_bios_receipt {
            self.settle_f14_tid(watermark);
        }
    }

    pub fn f14_display_status(&self) -> DisplayStatus {
        self.f14_display_qualified().0
    }

    pub fn f14_display_qualified(&self) -> (DisplayStatus, DisplayQualification) {
        self.f14_display_qualified_at(ObservationTime::now())
    }

    fn f14_display_qualified_at(
        &self,
        now: ObservationTime,
    ) -> (DisplayStatus, DisplayQualification) {
        let current = self.context.player_available()
            && self.f14_display.binding.as_ref() == Some(&self.context.lifecycle.binding());
        let bios_live = current
            && self
                .sources
                .get(SOURCE_DCS_BIOS)
                .is_some_and(|source| source.connected && !source.realtime_stale());
        let lamps = WCS_LAMPS.map(|name| {
            self.f14_display
                .bios
                .get(name)
                .filter(|field| {
                    bios_live
                        && now.instant.saturating_duration_since(field.at.instant) <= MAX_FIELD_AGE
                        && field.value <= 1
                })
                .map(|field| Timed {
                    value: field.value == 1,
                    observed_at_ms: field.at.unix_ms(),
                })
        });
        let wcs = classify_wcs(&lamps, now.unix_ms(), MAX_FIELD_AGE.as_millis() as u64);
        let wcs_evidence = if !bios_live {
            DisplayEvidence::Disqualified
        } else if !WCS_LAMPS.iter().all(|name| {
            self.f14_display
                .bios
                .get(*name)
                .is_some_and(|field| field.value <= 1 && field.at.unix_ms() <= now.unix_ms())
        }) {
            DisplayEvidence::Missing
        } else if wcs.availability == Availability::Unavailable {
            DisplayEvidence::Expired
        } else {
            DisplayEvidence::Current
        };
        let pending = self.f14_display.pending.back().filter(|pending| {
            if self.observations.registration(SOURCE_DCS_LUA) != Some(pending.registration.as_str())
            {
                return false;
            }
            self.f14_display.tid.as_ref().is_none_or(|settled| {
                // A Lua-only capture has no settled BIOS interpretation to
                // preserve. Identical refreshes still advance its timestamp.
                settled.bios_observed_at_ms.is_none()
                    || pending.registration != settled.registration
                    || pending.sample != settled.sample
            })
        });
        let selected = pending.or(self.f14_display.tid.as_ref());
        let lua_live = current
            && self
                .sources
                .get(SOURCE_DCS_LUA)
                .is_some_and(|source| source.connected && !source.realtime_stale());
        let tid_evidence = match selected {
            _ if !lua_live => DisplayEvidence::Disqualified,
            Some(tid)
                if self.observations.registration(SOURCE_DCS_LUA)
                    != Some(tid.registration.as_str()) =>
            {
                DisplayEvidence::Disqualified
            }
            None => DisplayEvidence::Missing,
            Some(tid) if now.instant.saturating_duration_since(tid.at.instant) > MAX_STREAM_GAP => {
                DisplayEvidence::Expired
            }
            Some(_) => DisplayEvidence::Current,
        };
        let sample = if tid_evidence == DisplayEvidence::Current {
            selected
        } else {
            None
        };
        let tid = match sample {
            Some(tid) if tid.sample.available => {
                let controls = std::iter::once("RIO_CAP_CATRGORY".to_string())
                    .chain(std::iter::once("RIO_TID_SRC_ROLLER".to_string()))
                    .chain((1..=10).map(|index| format!("RIO_CAP_LIGHT_BTN{index}")));
                let usable = pending.is_none()
                    && ((bios_live
                        && controls.into_iter().all(|name| {
                            self.f14_display.bios.get(&name).is_some_and(|field| {
                                field.changed <= tid.at.instant
                                    && now.instant.saturating_duration_since(field.at.instant)
                                        <= MAX_FIELD_AGE
                            })
                        }))
                        || tid.classification.context == TidContext::SelectedTrack);
                let expose_fields = usable
                    && matches!(
                        tid.classification.context,
                        TidContext::OwnAircraft | TidContext::NavigationSlot
                    );
                TidStatus {
                    source: "kiki_export",
                    bios_source: "dcs_bios",
                    availability: Availability::Available,
                    context: if usable {
                        tid.classification.context
                    } else {
                        TidContext::Unknown
                    },
                    slot: if usable {
                        tid.classification.slot
                    } else {
                        None
                    },
                    category: if usable {
                        tid.classification.category
                    } else {
                        None
                    },
                    function: if usable {
                        tid.classification.function
                    } else {
                        None
                    },
                    observed_at_ms: Some(tid.at.unix_ms()),
                    capture_sequence: Some(tid.capture_sequence),
                    capture_stream: Some(tid.capture_stream.clone()),
                    game_time: tid.game_time,
                    bios_observed_at_ms: tid.bios_observed_at_ms,
                    input: expose_fields.then(|| tid.sample.input.clone()).flatten(),
                    left: expose_fields.then(|| tid.sample.left.clone()).flatten(),
                    right: expose_fields.then(|| tid.sample.right.clone()).flatten(),
                    extra_left: expose_fields
                        .then(|| tid.sample.extra_left.clone())
                        .flatten(),
                    extra_right: expose_fields
                        .then(|| tid.sample.extra_right.clone())
                        .flatten(),
                }
            }
            _ => TidStatus {
                source: "kiki_export",
                bios_source: "dcs_bios",
                availability: Availability::Unavailable,
                context: TidContext::Unknown,
                slot: None,
                category: None,
                function: None,
                observed_at_ms: sample.map(|s| s.at.unix_ms()),
                capture_sequence: sample.map(|s| s.capture_sequence),
                capture_stream: sample.map(|s| s.capture_stream.clone()),
                game_time: sample.and_then(|s| s.game_time),
                bios_observed_at_ms: sample.and_then(|s| s.bios_observed_at_ms),
                input: None,
                left: None,
                right: None,
                extra_left: None,
                extra_right: None,
            },
        };
        (
            DisplayStatus { wcs, tid },
            DisplayQualification {
                wcs: wcs_evidence,
                tid: tid_evidence,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_core::f14_display::{TidSample, WcsMode};

    #[test]
    fn stores_require_current_binding_and_distinguish_absent_from_empty() {
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        let now = ObservationTime::now();
        world
            .observations
            .ready(SOURCE_DCS_LUA, "export", Some("mission"), now);
        let source = world.sources.get_mut(SOURCE_DCS_LUA).unwrap();
        source.connected = true;
        source.stale = false;
        source.last_seen_at = Some(now.instant);
        let mut lua = kiki_core::context_v2::LuaSnapshot {
            cannon_shells: Some(0),
            ..Default::default()
        };
        world.observe_f14_stores(&lua, true, Some("export"), now.instant);
        assert_eq!(
            world.f14_stores(),
            Some((serde_json::json!({"stations":[],"cannon_shells":0}), true))
        );
        let initial = world.context_snapshot().observation_validity["f14_stores"].clone();
        lua.cannon_shells = None;
        world.observe_f14_stores(&lua, false, Some("export"), now.instant);
        assert_ne!(
            initial,
            world.context_snapshot().observation_validity["f14_stores"]
        );
        assert!(world.f14_stores().unwrap().0["stations"].is_null());
        world.observe_f14_stores(
            &lua,
            true,
            Some("export"),
            now.instant - Duration::from_secs(3),
        );
        assert!(world.f14_stores().unwrap().0.is_null());
        world.context.active("mission", Some("rio"));
        assert!(world.f14_stores().is_none());
    }

    #[test]
    fn scan_readback_separates_tws_pattern_from_knobs() {
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        let now = ObservationTime::now();
        let then = ObservationTime {
            instant: now.instant - Duration::from_secs(1),
            wall: now.wall - Duration::from_secs(1),
        };
        world.bios_receiver_ready("receiver", then);
        let source = world.sources.get_mut(SOURCE_DCS_BIOS).unwrap();
        source.connected = true;
        source.stale = false;
        source.last_seen_at = Some(now.instant);
        let values: HashMap<_, _> = [
            ("RIO_RADAR_AZI_SCAN", 0),
            ("RIO_RADAR_ELE_BARS", 3),
            ("RIO_RADAR_AZI_CENTER", 32767),
            ("RIO_RADAR_ELE_CENTER", 32767),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), ControlValue::Integer(v)))
        .collect();
        world.observe_f14_bios(&values, &values.keys().cloned().collect::<Vec<_>>(), then);
        let scan = world.f14_scan(WcsMode::TwsMan).unwrap();
        assert_eq!(scan["selected_half_width_deg"], 10);
        assert_eq!(scan["estimated_half_width_deg"], 20);
        assert_eq!(scan["estimated_bars"], 4);
        assert_eq!(world.f14_scan(WcsMode::Rws).unwrap()["estimated_bars"], 8);
        assert!(world.f14_scan(WcsMode::TwsAuto).is_none());
        world.withdraw_f14_bios();
        assert!(world.f14_scan(WcsMode::Rws).is_none());
    }

    #[test]
    fn bios_withdrawal_keeps_latest_lua_capture_without_settling_it() {
        for replace in [false, true] {
            for previous in [None, Some(false), Some(true)] {
                let mut world = WorldModel::default();
                world.context.active("mission", Some("pilot"));
                let now = ObservationTime::now();
                let at = |ms| ObservationTime {
                    instant: now.instant - Duration::from_millis(ms),
                    wall: now.wall - Duration::from_millis(ms),
                };
                world.bios_receiver_ready("first", at(1000));
                world
                    .observations
                    .ready(SOURCE_DCS_LUA, "export", Some("mission"), at(1000));
                for key in [SOURCE_DCS_BIOS, SOURCE_DCS_LUA] {
                    let source = world.sources.get_mut(key).unwrap();
                    source.connected = true;
                    source.stale = false;
                    source.last_seen_at = Some(now.instant);
                }
                let mut values = HashMap::new();
                values.insert("RIO_CAP_CATRGORY".into(), ControlValue::Integer(3));
                values.insert("RIO_TID_SRC_ROLLER".into(), ControlValue::Integer(16383));
                for i in 1..=10 {
                    values.insert(format!("RIO_CAP_LIGHT_BTN{i}"), ControlValue::Bool(i == 1));
                }
                let names = values.keys().cloned().collect::<Vec<_>>();
                world.observe_f14_bios(&values, &names, at(1000));
                let mut sample = TidSample {
                    available: true,
                    input: Some(String::new()),
                    left: Some("LN 41@27.6'".into()),
                    right: Some("LE 40@30.1'".into()),
                    extra_left: Some(String::new()),
                    extra_right: Some(String::new()),
                    track_br: false,
                    track_aspect: false,
                };
                if let Some(available) = previous {
                    sample.available = available;
                    world.observe_f14_tid(&sample, 1, "stream", Some("export"), None, at(400));
                    world.observe_f14_bios(&values, &[], at(250));
                    sample.available = true;
                }
                world.observe_f14_tid(&sample, 2, "stream", Some("export"), None, at(50));
                let token = |w: &WorldModel| {
                    w.context_snapshot().observation_validity["f14_display"].clone()
                };
                let before = token(&world);
                if replace {
                    world.bios_receiver_ready("second", now);
                } else {
                    world.bios_receiver_stopped("first", now);
                }
                let (display, evidence) = world.f14_display_qualified_at(now);
                assert_eq!(evidence.wcs, DisplayEvidence::Disqualified);
                assert_eq!(evidence.tid, DisplayEvidence::Current);
                assert_eq!(display.tid.capture_sequence, Some(2));
                assert_eq!(display.tid.observed_at_ms, Some(at(50).unix_ms()));
                assert_eq!(display.tid.context, TidContext::Unknown);
                assert_eq!(display.tid.bios_observed_at_ms, None);
                assert_eq!(display.tid.category, None);
                assert_eq!(display.tid.left, None);
                assert_ne!(before, token(&world));
                let later = ObservationTime {
                    instant: at(50).instant + MAX_STREAM_GAP + Duration::from_millis(1),
                    ..now
                };
                assert_eq!(
                    world.f14_display_qualified_at(later).1.tid,
                    DisplayEvidence::Expired
                );
                // Identical Lua refreshes must still advance while BIOS is absent.
                let withdrawn = token(&world);
                world.observe_f14_tid(&sample, 3, "stream", Some("export"), None, now);
                let (refreshed, evidence) = world.f14_display_qualified_at(later);
                assert_eq!(evidence.tid, DisplayEvidence::Current);
                assert_eq!(refreshed.tid.capture_sequence, Some(3));
                assert_eq!(refreshed.tid.observed_at_ms, Some(now.unix_ms()));
                assert_eq!(withdrawn, token(&world));
                world.bios_receiver_ready("third", now);
                world.observe_bios_records(
                    "third",
                    &world.context.lifecycle.binding(),
                    Default::default(),
                    1,
                    now,
                );
                assert_eq!(
                    world.f14_display_qualified().1.wcs,
                    DisplayEvidence::Missing
                );
                world.observe_f14_bios(
                    &values,
                    &names,
                    ObservationTime {
                        instant: now.instant + SETTLE_AFTER,
                        ..now
                    },
                );
                assert_eq!(
                    world.f14_tid_settled_observations().len(),
                    usize::from(previous.is_some())
                );
                let restored = world.f14_display_status().tid;
                assert_eq!(restored.context, TidContext::Unknown);
                assert_eq!(restored.capture_sequence, Some(3));
                assert_eq!(restored.observed_at_ms, Some(now.unix_ms()));
                let current = token(&world);
                world.observations.close(SOURCE_DCS_LUA, now);
                assert_eq!(
                    world.f14_display_qualified().1.tid,
                    DisplayEvidence::Disqualified
                );
                assert_ne!(current, token(&world));
            }
        }
    }

    #[test]
    fn negative_capture_expiry_changes_proof_even_when_wire_is_unchanged() {
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        let now = ObservationTime::now();
        world
            .observations
            .ready(SOURCE_DCS_LUA, "export", Some("mission"), now);
        let source = world.sources.get_mut(SOURCE_DCS_LUA).unwrap();
        source.connected = true;
        source.stale = false;
        source.last_seen_at = Some(now.instant);
        let missing = serde_json::to_value(world.f14_display_status()).unwrap();
        let before = world.context_snapshot().observation_validity["f14_display"].clone();
        let sample = TidSample {
            available: false,
            input: None,
            left: None,
            right: None,
            extra_left: None,
            extra_right: None,
            track_br: false,
            track_aspect: false,
        };
        let old = ObservationTime {
            wall: now.wall,
            instant: now.instant - Duration::from_secs(3),
        };
        world.observe_f14_tid(&sample, 1, "stream", Some("export"), None, old);
        assert_eq!(
            missing,
            serde_json::to_value(world.f14_display_status()).unwrap()
        );
        assert_ne!(
            before,
            world.context_snapshot().observation_validity["f14_display"]
        );
        world.observe_f14_tid(&sample, 2, "stream", Some("export"), None, now);
        let current = world.context_snapshot().observation_validity["f14_display"].clone();
        world.f14_display.tid.as_mut().unwrap().at.instant -= Duration::from_secs(3);
        world.observe_f14_tid(&sample, 3, "stream", Some("export"), None, now);
        assert_ne!(
            current,
            world.context_snapshot().observation_validity["f14_display"]
        );
    }

    #[test]
    fn qualification_respects_complete_valid_lamps_and_both_clocks() {
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        let now = ObservationTime::now();
        world.bios_receiver_ready("receiver", now);
        world.sources.get_mut(SOURCE_DCS_BIOS).unwrap().last_seen_at = Some(now.instant);
        let lamps = WCS_LAMPS
            .iter()
            .map(|n| (n.to_string(), ControlValue::Bool(false)))
            .collect::<HashMap<_, _>>();
        let names = lamps.keys().cloned().collect::<Vec<_>>();
        world.observe_f14_bios(&lamps, &names, now);
        let qual = |w: &WorldModel, at| w.f14_display_qualified_at(at).1.wcs;
        let at = |instant, wall| ObservationTime { instant, wall };
        assert_eq!(
            qual(
                &world,
                at(now.instant + MAX_FIELD_AGE, now.wall + MAX_FIELD_AGE)
            ),
            DisplayEvidence::Current
        );
        assert_eq!(
            qual(
                &world,
                at(
                    now.instant + MAX_FIELD_AGE + Duration::from_millis(1),
                    now.wall
                )
            ),
            DisplayEvidence::Expired
        );
        assert_eq!(
            qual(
                &world,
                at(
                    now.instant,
                    now.wall + MAX_FIELD_AGE + Duration::from_millis(1)
                )
            ),
            DisplayEvidence::Expired
        );
        for field in world.f14_display.bios.values_mut() {
            field.at.instant -= Duration::from_secs(16);
            field.at.wall -= Duration::from_secs(16);
        }
        let expired_token = world.context_snapshot().observation_validity["f14_display"].clone();
        world.f14_display.bios.remove(WCS_LAMPS[0]);
        assert_ne!(
            expired_token,
            world.context_snapshot().observation_validity["f14_display"]
        );
        assert_eq!(
            qual(
                &world,
                at(
                    now.instant + MAX_FIELD_AGE + Duration::from_secs(1),
                    now.wall
                )
            ),
            DisplayEvidence::Missing
        );
        world.observe_f14_bios(&lamps, &names, now);
        world.f14_display.bios.get_mut(WCS_LAMPS[0]).unwrap().value = 2;
        assert_eq!(
            qual(
                &world,
                at(
                    now.instant + MAX_FIELD_AGE + Duration::from_secs(1),
                    now.wall
                )
            ),
            DisplayEvidence::Missing
        );
        world.sources.get_mut(SOURCE_DCS_BIOS).unwrap().connected = false;
        assert_eq!(
            qual(
                &world,
                at(
                    now.instant + MAX_FIELD_AGE + Duration::from_secs(1),
                    now.wall
                )
            ),
            DisplayEvidence::Disqualified
        );
    }

    #[test]
    fn pending_gap_without_snapshot_retires_proof() {
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        let now = ObservationTime::now();
        world
            .observations
            .ready(SOURCE_DCS_LUA, "export", Some("mission"), now);
        let source = world.sources.get_mut(SOURCE_DCS_LUA).unwrap();
        source.connected = true;
        source.stale = false;
        source.last_seen_at = Some(now.instant);
        let sample = TidSample {
            available: true,
            input: None,
            left: None,
            right: None,
            extra_left: None,
            extra_right: None,
            track_br: false,
            track_aspect: false,
        };
        world.observe_f14_tid(&sample, 1, "stream", Some("export"), None, now);
        let first = world.context_snapshot().observation_validity["f14_display"].clone();
        world.observe_f14_tid(&sample, 2, "stream", Some("export"), None, now);
        assert_eq!(
            first,
            world.context_snapshot().observation_validity["f14_display"]
        );
        for pending in &mut world.f14_display.pending {
            pending.at.instant -= Duration::from_secs(3);
        }
        world.observe_f14_tid(&sample, 3, "stream", Some("export"), None, now);
        assert_ne!(
            first,
            world.context_snapshot().observation_validity["f14_display"]
        );
    }

    #[test]
    fn tid_boundary_registration_and_disconnect() {
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        let now = ObservationTime::now();
        world
            .observations
            .ready(SOURCE_DCS_LUA, "export", Some("mission"), now);
        let source = world.sources.get_mut(SOURCE_DCS_LUA).unwrap();
        source.connected = true;
        source.stale = false;
        source.last_seen_at = Some(now.instant);
        let sample = TidSample {
            available: false,
            input: None,
            left: None,
            right: None,
            extra_left: None,
            extra_right: None,
            track_br: false,
            track_aspect: false,
        };
        world.observe_f14_tid(&sample, 1, "stream", Some("export"), None, now);
        let at = |age| ObservationTime {
            instant: now.instant + age,
            wall: now.wall + age,
        };
        assert_eq!(
            world.f14_display_qualified_at(at(MAX_STREAM_GAP)).1.tid,
            DisplayEvidence::Current
        );
        assert_eq!(
            world
                .f14_display_qualified_at(at(MAX_STREAM_GAP + Duration::from_nanos(1)))
                .1
                .tid,
            DisplayEvidence::Expired
        );
        world.observations.close(SOURCE_DCS_LUA, now);
        assert_eq!(
            world
                .f14_display_qualified_at(at(MAX_STREAM_GAP + Duration::from_secs(1)))
                .1
                .tid,
            DisplayEvidence::Disqualified
        );
        world
            .observations
            .ready(SOURCE_DCS_LUA, "replacement", Some("mission"), now);
        assert_eq!(
            world
                .f14_display_qualified_at(at(MAX_STREAM_GAP + Duration::from_secs(1)))
                .1
                .tid,
            DisplayEvidence::Disqualified
        );
        world.observe_f14_tid(&sample, 2, "stream", Some("replacement"), None, now);
        assert_eq!(
            world.f14_display_qualified_at(now).1.tid,
            DisplayEvidence::Current
        );
        world.sources.get_mut(SOURCE_DCS_LUA).unwrap().connected = false;
        assert_eq!(
            world
                .f14_display_qualified_at(at(MAX_STREAM_GAP + Duration::from_secs(1)))
                .1
                .tid,
            DisplayEvidence::Disqualified
        );
    }

    #[test]
    fn unix_only_lamp_expiry_without_read_retires_proof_on_refresh() {
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        let now = ObservationTime::now();
        world.bios_receiver_ready("receiver", now);
        world.sources.get_mut(SOURCE_DCS_BIOS).unwrap().last_seen_at = Some(now.instant);
        let lamps = WCS_LAMPS
            .iter()
            .map(|name| (name.to_string(), ControlValue::Bool(false)))
            .collect::<HashMap<_, _>>();
        let names = lamps.keys().cloned().collect::<Vec<_>>();
        world.observe_f14_bios(&lamps, &names, now);
        let token = world.context_snapshot().observation_validity["f14_display"].clone();
        for field in world.f14_display.bios.values_mut() {
            field.at.wall -= Duration::from_secs(16);
        }
        world.observe_f14_bios(&lamps, &names, ObservationTime::now());
        assert_ne!(
            token,
            world.context_snapshot().observation_validity["f14_display"]
        );
    }

    #[test]
    fn immediate_track_or_failed_read_fences_older_pending_capture_in_order() {
        for track in [true, false] {
            let mut world = WorldModel::default();
            world.context.active("mission", Some("pilot"));
            let start = ObservationTime {
                wall: std::time::SystemTime::now() - Duration::from_secs(1),
                instant: Instant::now() - Duration::from_secs(1),
            };
            let at = |ms| ObservationTime {
                wall: start.wall + Duration::from_millis(ms),
                instant: start.instant + Duration::from_millis(ms),
            };
            world.observations.ready(
                SOURCE_DCS_LUA,
                "export",
                world.context.lifecycle.mission_id.as_deref(),
                start,
            );
            let source = world.sources.get_mut(SOURCE_DCS_LUA).unwrap();
            source.connected = true;
            source.last_seen_at = Some(at(720).instant);
            let pending = TidSample {
                available: true,
                input: Some(String::new()),
                left: Some("LN 41@27.6'".into()),
                right: Some("LE 40@30.1'".into()),
                extra_left: Some(String::new()),
                extra_right: Some(String::new()),
                track_br: false,
                track_aspect: false,
            };
            world.observe_f14_tid(&pending, 1, "stream", Some("export"), None, at(600));
            let immediate = TidSample {
                available: track,
                input: None,
                left: None,
                right: None,
                extra_left: None,
                extra_right: None,
                track_br: track,
                track_aspect: track,
            };
            world.observe_f14_tid(&immediate, 2, "stream", Some("export"), None, at(650));
            world.observe_f14_bios(&HashMap::new(), &[], at(720));
            let status = world.f14_display_status();
            assert_eq!(status.tid.capture_sequence, Some(2));
            assert_eq!(
                status.tid.context,
                if track {
                    TidContext::SelectedTrack
                } else {
                    TidContext::Unknown
                }
            );
            let settled = world.f14_tid_settled_observations();
            assert_eq!(
                settled
                    .iter()
                    .map(|row| row.capture_sequence)
                    .collect::<Vec<_>>(),
                vec![1, 2]
            );
            assert_eq!(settled[0].classification.context, TidContext::Unknown);
            assert_eq!(settled[1].available, track);
        }
    }

    #[test]
    fn validity_tracks_lamp_expiration_and_mode_changes_without_sample_churn() {
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        let now = ObservationTime::now();
        world.bios_receiver_ready("receiver", now);
        let status = world.sources.get_mut(SOURCE_DCS_BIOS).unwrap();
        status.last_seen_at = Some(now.instant);
        status.stale = false;
        let lamps = WCS_LAMPS
            .iter()
            .map(|name| (name.to_string(), ControlValue::Bool(*name == WCS_LAMPS[0])))
            .collect::<HashMap<_, _>>();
        let names = lamps.keys().cloned().collect::<Vec<_>>();
        world.observe_f14_bios(&lamps, &names, now);
        let first = world.context_snapshot().observation_validity["f14_display"].clone();
        world.observe_f14_bios(&lamps, &names, ObservationTime::now());
        assert_eq!(
            first,
            world.context_snapshot().observation_validity["f14_display"]
        );
        for field in world.f14_display.bios.values_mut() {
            field.at.instant -= Duration::from_secs(16);
            field.at.wall -= Duration::from_secs(16);
        }
        let expired = world.context_snapshot().observation_validity["f14_display"].clone();
        assert_ne!(first, expired);
        // A recovered indication must not revive an earlier proof.
        world.observe_f14_bios(&lamps, &names, ObservationTime::now());
        let recovered = world.context_snapshot().observation_validity["f14_display"].clone();
        assert_ne!(first, recovered);
        assert_ne!(expired, recovered);
        for field in world.f14_display.bios.values_mut() {
            field.at.instant -= Duration::from_secs(16);
            field.at.wall -= Duration::from_secs(16);
        }
        // No stream snapshot occurs while the fields are expired.
        world.observe_f14_bios(&lamps, &names, ObservationTime::now());
        assert_ne!(
            recovered,
            world.context_snapshot().observation_validity["f14_display"]
        );
    }

    #[test]
    fn validity_tracks_tid_expiry_while_export_remains_live() {
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        let now = ObservationTime::now();
        world
            .observations
            .ready(SOURCE_DCS_LUA, "export", Some("mission"), now);
        let source = world.sources.get_mut(SOURCE_DCS_LUA).unwrap();
        source.connected = true;
        source.stale = false;
        source.last_seen_at = Some(now.instant);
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
        world.observe_f14_tid(&track, 1, "stream", Some("export"), None, now);
        let first = world.context_snapshot().observation_validity;
        assert_eq!(
            world.f14_display_status().tid.context,
            TidContext::SelectedTrack
        );
        world.f14_display.tid.as_mut().unwrap().at.instant -= Duration::from_secs(3);
        let expired = world.context_snapshot().observation_validity;
        assert_eq!(first["dcs_lua"], expired["dcs_lua"]);
        assert_ne!(first["f14_display"], expired["f14_display"]);
    }

    #[test]
    fn receiver_restart_invalidates_old_lamps_and_unrelated_records_do_not_restore_them() {
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        world.observations.ready(
            SOURCE_DCS_LUA,
            "export",
            world.context.lifecycle.mission_id.as_deref(),
            ObservationTime::now(),
        );
        let now = ObservationTime::now();
        world.bios_receiver_ready("first", now);
        let lamps = WCS_LAMPS
            .iter()
            .map(|name| (name.to_string(), ControlValue::Bool(*name == WCS_LAMPS[0])))
            .collect::<HashMap<_, _>>();
        let names = lamps.keys().cloned().collect::<Vec<_>>();
        world.observe_f14_bios(&lamps, &names, now);
        world.sources.get_mut(SOURCE_DCS_BIOS).unwrap().last_seen_at = Some(now.instant);
        assert_eq!(world.f14_display_status().wcs.mode, Some(WcsMode::Rws));
        world.bios_receiver_stopped("different", now);
        assert_eq!(world.f14_display_status().wcs.mode, Some(WcsMode::Rws));
        world.bios_receiver_stopped("first", now);
        world.bios_receiver_ready("second", now);
        world.sources.get_mut(SOURCE_DCS_BIOS).unwrap().last_seen_at = Some(now.instant);
        world.observe_f14_bios(&HashMap::new(), &[], now);
        assert_eq!(
            world.f14_display_status().wcs.availability,
            Availability::Unavailable
        );
    }

    #[test]
    fn observations_keep_blank_and_failed_samples_distinct_and_fence_old_bindings() {
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        world.observations.ready(
            SOURCE_DCS_LUA,
            "export",
            world.context.lifecycle.mission_id.as_deref(),
            ObservationTime::now(),
        );
        let start = ObservationTime {
            wall: std::time::SystemTime::now() - Duration::from_secs(1),
            instant: Instant::now() - Duration::from_secs(1),
        };
        let later = ObservationTime {
            wall: start.wall + Duration::from_millis(600),
            instant: start.instant + Duration::from_millis(600),
        };
        for source in [SOURCE_DCS_BIOS, SOURCE_DCS_LUA] {
            let status = world.sources.get_mut(source).unwrap();
            status.connected = true;
            status.last_seen_at = Some(later.instant);
        }
        let mut values = HashMap::new();
        values.insert("RIO_CAP_CATRGORY".into(), ControlValue::Integer(3));
        values.insert("RIO_TID_SRC_ROLLER".into(), ControlValue::Integer(16383));
        for i in 1..=10 {
            values.insert(format!("RIO_CAP_LIGHT_BTN{i}"), ControlValue::Bool(i == 2));
        }
        for name in WCS_LAMPS {
            values.insert(name.into(), ControlValue::Bool(name == WCS_LAMPS[0]));
        }
        let names = values.keys().cloned().collect::<Vec<_>>();
        world.observe_f14_bios(&values, &names, start);
        world.observe_f14_bios(&values, &names, later);
        let blank = TidSample {
            available: true,
            input: Some(String::new()),
            left: Some(String::new()),
            right: Some(String::new()),
            extra_left: Some(String::new()),
            extra_right: Some(String::new()),
            track_br: false,
            track_aspect: false,
        };
        world.observe_f14_tid(&blank, 7, "stream", Some("export"), None, later);
        world.observe_f14_bios(
            &values,
            &[],
            ObservationTime {
                wall: later.wall + Duration::from_millis(101),
                instant: later.instant + Duration::from_millis(101),
            },
        );
        let status = world.f14_display_status();
        assert_eq!(status.wcs.mode, Some(WcsMode::Rws));
        assert_eq!(status.tid.context, TidContext::NavigationSlot);
        assert_eq!(status.tid.slot, Some("WAY PT 2"));
        assert_eq!(status.tid.left.as_deref(), Some(""));
        assert_eq!(status.tid.capture_sequence, Some(7));

        let failed = TidSample {
            available: false,
            ..blank
        };
        world.observe_f14_tid(&failed, 8, "stream", Some("export"), None, later);
        let status = world.f14_display_status();
        assert_eq!(status.tid.availability, Availability::Unavailable);
        assert_eq!(status.tid.capture_sequence, Some(8));
        assert_eq!(status.tid.left, None);
        world.context.player_changed(Some("other"));
        assert_eq!(
            world.f14_display_status().wcs.availability,
            Availability::Unavailable
        );
        assert_eq!(world.f14_display_status().tid.context, TidContext::Unknown);
    }

    #[test]
    fn same_roller_slot_change_during_settlement_stays_unknown() {
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        world.observations.ready(
            SOURCE_DCS_LUA,
            "export",
            world.context.lifecycle.mission_id.as_deref(),
            ObservationTime::now(),
        );
        let start = ObservationTime {
            wall: std::time::SystemTime::now() - Duration::from_secs(1),
            instant: Instant::now() - Duration::from_secs(1),
        };
        let at = |ms| ObservationTime {
            wall: start.wall + Duration::from_millis(ms),
            instant: start.instant + Duration::from_millis(ms),
        };
        for source in [SOURCE_DCS_BIOS, SOURCE_DCS_LUA] {
            let status = world.sources.get_mut(source).unwrap();
            status.connected = true;
            status.last_seen_at = Some(at(800).instant);
        }
        let mut values = HashMap::new();
        values.insert("RIO_CAP_CATRGORY".into(), ControlValue::Integer(3));
        values.insert("RIO_TID_SRC_ROLLER".into(), ControlValue::Integer(16383));
        for i in 1..=10 {
            values.insert(format!("RIO_CAP_LIGHT_BTN{i}"), ControlValue::Bool(i == 1));
        }
        let names = values.keys().cloned().collect::<Vec<_>>();
        world.observe_f14_bios(&values, &names, at(0));
        let sample = TidSample {
            available: true,
            input: Some(String::new()),
            left: Some("LN 41@27.6'".into()),
            right: Some("LE 40@30.1'".into()),
            extra_left: Some(String::new()),
            extra_right: Some(String::new()),
            track_br: false,
            track_aspect: false,
        };
        world.observe_f14_tid(&sample, 1, "stream", Some("export"), None, at(600));
        assert_eq!(world.f14_display_status().tid.context, TidContext::Unknown);
        values.insert("RIO_CAP_LIGHT_BTN1".into(), ControlValue::Bool(false));
        values.insert("RIO_CAP_LIGHT_BTN2".into(), ControlValue::Bool(true));
        world.observe_f14_bios(
            &values,
            &["RIO_CAP_LIGHT_BTN1".into(), "RIO_CAP_LIGHT_BTN2".into()],
            at(650),
        );
        world.observe_f14_bios(&values, &[], at(701));
        assert_eq!(world.f14_display_status().tid.context, TidContext::Unknown);
        // A delayed capture timestamped before the already observed change is also unknown.
        world.observe_f14_tid(&sample, 2, "stream", Some("export"), None, at(600));
        assert_eq!(world.f14_display_status().tid.context, TidContext::Unknown);

        world.observe_f14_tid(&sample, 3, "stream", Some("export"), None, at(800));
        world.observations.close(SOURCE_DCS_LUA, at(810));
        world.observations.ready(
            SOURCE_DCS_LUA,
            "replacement",
            world.context.lifecycle.mission_id.as_deref(),
            at(820),
        );
        world.observe_f14_bios(&values, &[], at(950));
        assert_eq!(world.f14_display_status().tid.context, TidContext::Unknown);
        assert!(world
            .f14_tid_settled_observations()
            .iter()
            .all(|row| row.capture_sequence != 3));
    }
}
