//! One coalescer per publication. Only the serialized relay owner advances it.
use super::{MissionRef, PublicationRef};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    time::{Duration, Instant},
};

#[path = "world_model/clock.rs"]
mod clock;
#[path = "world_model/conditions.rs"]
mod conditions;
#[path = "world_model/dcs.rs"]
mod dcs;
const DCS_HZ: f64 = 10.0;
const MAX_VERSION: u64 = (1 << 53) - 1;
type Key = (String, Option<String>);
#[derive(Clone)]
struct Sample {
    value: Value,
    at: u64,
    proof: String,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum CompletionRefresh {
    #[default]
    Idle,
    Staged,
    Draining,
}

pub(super) struct Publisher {
    pub(super) completion_refresh: CompletionRefresh,
    revision: String,
    interval: Duration,
    last_delta: Option<Instant>,
    pending_delta: Option<u64>,
    // A completion spanning several lines owns its captured rows until the
    // last fragment is submitted. Each line still needs its predecessor.
    pub(super) completion_tail: bool,
    version: u64,
    snapshot: bool,
    current: BTreeMap<Key, Sample>,
    sent: BTreeMap<Key, Sample>,
    mapped_clock: bool,
    force_anchor: bool,
    breaks: BTreeSet<Key>,
    deleted: BTreeSet<Key>,
    baseline_deleted: BTreeSet<Key>,
    incarnations: BTreeMap<String, u64>,
    radio_incarnations: BTreeMap<usize, u64>,
}

impl Publisher {
    pub(super) fn register(frame: &mut Value, mission: &MissionRef) -> io::Result<Self> {
        frame["world_model"] = json!({
          "mission":mission.mission,"generation":mission.generation.to_string(),"player":mission.player_revision.to_string(),
          "context":["aircraft","seat","power","wow"],"channel_roster":dcs::RADIO,
          "max_delta_hz":DCS_HZ,"fields":[{"name":"flight","children":[
            {"name":"altitude","kind":"number","unit":"ft","description":"Current altitude","targeted":false}
          ]},clock::definition(),
            {"name":"fuel","kind":"number","unit":"lb","description":"Total fuel","targeted":false,"source":"DCS Lua"},
            {"name":"selected","kind":"string","unit":"unitless","description":"Selected destination ID","targeted":false,"source":"DCS-BIOS"},
            {"name":"destination","children":[
                {"name":"complete","kind":"boolean","unit":"unitless","description":"Complete reference family","targeted":true,"source":"DCS navigation"},
                {"name":"name","kind":"string","unit":"unitless","description":"Destination label","targeted":true,"source":"DCS navigation"},
                {"name":"eta","kind":"number","unit":"min","description":"Time to destination","targeted":true,"source":"DCS navigation and ownship"}
            ]},
            {"name":"warning","kind":"boolean","unit":"unitless","description":"Warning active","targeted":true,"source":"DCS-BIOS"}]
        });
        frame["world_model"]["fields"]
            .as_array_mut()
            .unwrap()
            .extend(dcs::definitions());
        let mapped = frame["capabilities"].as_array().is_some_and(|tools| {
            tools.iter().any(|d| {
                d["id"] == "query_mission_time"
                    && d["readOnly"] == true
                    && d["purpose"] == "mission_time"
            })
        });
        if mapped {
            frame["world_model"]["fields"]
                .as_array_mut()
                .unwrap()
                .push(clock::query_definition());
        }
        let mut publisher = Self::new(
            frame["activity_definition"]["definition_revision"]
                .as_str()
                .ok_or(io::ErrorKind::InvalidData)?
                .into(),
            frame["world_model"]["max_delta_hz"].as_f64(),
        )?;
        publisher.mapped_clock = mapped;
        Ok(publisher)
    }
    fn new(revision: String, hz: Option<f64>) -> io::Result<Self> {
        let hz = hz
            .filter(|n| n.is_finite() && *n > 0.)
            .ok_or(io::ErrorKind::InvalidData)?;
        let interval =
            Duration::try_from_secs_f64(1. / hz).map_err(|_| io::ErrorKind::InvalidData)?;
        if interval.is_zero() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Self {
            revision,
            interval,
            last_delta: None,
            pending_delta: None,
            completion_tail: false,
            completion_refresh: CompletionRefresh::Idle,
            version: 0,
            snapshot: true,
            current: BTreeMap::new(),
            sent: BTreeMap::new(),
            mapped_clock: false,
            force_anchor: false,
            breaks: BTreeSet::new(),
            deleted: BTreeSet::new(),
            baseline_deleted: BTreeSet::new(),
            incarnations: BTreeMap::new(),
            radio_incarnations: BTreeMap::new(),
        })
    }
    pub(super) fn resync(&mut self, r: &PublicationRef, m: &Value) {
        if m["provider_id"] == r.provider
            && m["publication_id"] == r.publication
            && m["definition_revision"] == self.revision
        {
            self.snapshot = true;
        }
    }
    pub(super) fn capture_observation(&mut self, current: &super::Observation) {
        // Account for mapped clock rows before budgeting whole channel rosters.
        self.capture_query(current.query_clock, &current.validity);
        self.capture(current.lua, &current.conditions, &current.dcs);
    }

    pub(super) fn capture(
        &mut self,
        lua: Option<kiki_api::world_model::LuaSamples>,
        conditions: &kiki_api::world_model::ConditionSamples,
        dcs: &kiki_api::world_model::DcsSamples,
    ) {
        let (value, at, proof) = match lua {
            Some(samples) => {
                let field = samples.altitude_ft;
                (
                    field.value,
                    field.observed_at_ms,
                    format!("lua:{}:{}", samples.source_generation, field.continuity),
                )
            }
            None => (None, 0, "lua:unavailable".into()),
        };
        self.altitude(value, at, proof);
        self.capture_clock(lua);
        self.capture_conditions(conditions, lua);
        self.capture_dcs(dcs, lua);
    }

    fn altitude(&mut self, value: Option<f32>, at: u64, proof: String) {
        self.observe(
            ("flight.altitude".into(), None),
            Some((json!(value), at, proof)),
        );
    }
    fn observe(&mut self, key: Key, sample: Option<(Value, u64, String)>) {
        let Some((value, at, proof)) = sample else {
            self.current.remove(&key);
            self.deleted.insert(key);
            return;
        };
        if let Some(old) = self.current.get_mut(&key) {
            if key.0 == clock::ELAPSED && old.value.get(1) != value.get(1) {
                // A pause followed by resume can coalesce back to the original rate.
                self.force_anchor = true;
            }
            if old.value == value && old.proof == proof {
                old.at = at; // Keep fresh capture time locally for recovery snapshots.
                return;
            }
            if old.value.is_null() || value.is_null() || old.proof != proof {
                self.breaks.insert(key.clone());
            }
        }
        self.current.insert(key, Sample { value, at, proof });
    }
    // The socket may retain one encoded frame across many relay ticks.
    // Only its successful submission starts the next real-time interval.
    pub(super) fn submitted(&mut self, frame: &Value, now: Instant) {
        if frame["type"] == "world_delta"
            && frame["definition_revision"] == self.revision
            && self.pending_delta.is_some_and(|v| frame["version"] == v)
        {
            self.pending_delta = None;
            self.last_delta = Some(now);
        }
    }
    pub(super) fn flush(&mut self, r: &PublicationRef, now: Instant) -> io::Result<Option<Value>> {
        self.flush_changes(r, Some(now))
    }

    // Completion skips only the ordinary timer. Recovery still owns Snapshots
    // and a queued Delta must have reached the socket before its successor.
    #[cfg(any(
        test,
        all(any(windows, target_os = "macos"), feature = "audio-hardware")
    ))]
    pub(super) fn complete_input(&mut self, r: &PublicationRef) -> io::Result<Option<Value>> {
        self.flush_changes(r, None)
    }

    fn flush_changes(
        &mut self,
        r: &PublicationRef,
        tick: Option<Instant>,
    ) -> io::Result<Option<Value>> {
        if self.pending_delta.is_some() {
            return Ok(None);
        }
        self.completion_tail = false;
        if !self.snapshot
            && self
                .last_delta
                .zip(tick)
                .is_some_and(|(last, now)| now.duration_since(last) < self.interval)
        {
            return Ok(None);
        }
        // Rio retains distinct deletion keys until the next baseline.
        if !self.baseline_deleted.is_empty()
            && self
                .baseline_deleted
                .union(&self.deleted)
                .take(1025)
                .count()
                > 1024
        {
            self.snapshot = true;
        }
        if self.snapshot && tick.is_none() {
            return Ok(None);
        }
        // A Snapshot cannot encode tombstones. Withdraw affected families
        // until the following paced Delta can attest deletion and return.
        let defer_destinations = self.snapshot
            && self
                .deleted
                .iter()
                .any(|key| key.0.starts_with("destination."));
        let mut rows = Vec::new();
        let mut emitted = Vec::new();
        // A query assessment and its five values form one indivisible cut.
        let query_changed = self.mapped_clock
            && self.current.iter().any(|(key, s)| {
                key.0.starts_with(clock::QUERY)
                    && (self.breaks.contains(key)
                        || self.sent.get(key).is_none_or(|old| {
                            // A new measurement renews a paused cut and can correct
                            // a moving one. Re-reading the same capture does neither.
                            old.value != s.value || old.proof != s.proof || old.at != s.at
                        }))
            });
        for (key, s) in &self.current {
            if self.snapshot && key.0 == dcs::RADIO && self.deleted.contains(key) {
                continue;
            }
            if defer_destinations && key.0.starts_with("destination.") {
                if key.0 == "destination.complete" {
                    rows.push(json!([key.0, key.1, false, 0, "replacing", true]));
                }
                continue;
            }
            let broken = self.breaks.contains(key) || self.deleted.contains(key);
            if !self.snapshot
                && !(query_changed && key.0.starts_with(clock::QUERY))
                && !broken
                && self.sent.get(key).is_some_and(|prev| {
                    prev.proof == s.proof
                        && if key.0 == clock::ELAPSED {
                            !self.force_anchor && clock::within_tolerance(prev, s)
                        } else {
                            prev.value == s.value
                        }
                })
            {
                continue;
            }
            emitted.push((key.clone(), s.clone()));
            rows.push(json!([key.0, key.1, s.value, s.at, s.proof, broken]));
        }
        if !self.snapshot && rows.is_empty() && self.deleted.is_empty() {
            return Ok(None);
        }
        if self.version >= MAX_VERSION {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut frame = json!({"provider_id":r.provider,"publication_id":r.publication,"definition_revision":self.revision,"version":self.version+1,"rows":rows});
        if self.snapshot {
            frame["type"] = json!("world_snapshot");
            frame["complete"] = json!(true);
            self.baseline_deleted.clear();
            self.sent.clear();
            self.snapshot = false;
        } else {
            frame["type"] = json!("world_delta");
            frame["base"] = json!(self.version);
            frame["deleted"] = json!(self.deleted);
            // Keep deletion evidence even when tombstones and replacements
            // cannot share a line. The normal submission gate paces both.
            if self.deleted.len() > 1024 || serde_json::to_vec(&frame)?.len() >= 65_536 {
                let before = self.deleted.len();
                let fragment = self.flush_deletions(frame);
                if tick.is_none() && before == self.deleted.len() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "world Delta cannot fit a line",
                    ));
                }
                self.completion_tail = tick.is_none();
                return Ok(Some(fragment));
            }
            self.pending_delta = Some(self.version + 1);
            self.baseline_deleted.append(&mut self.deleted);
        }
        self.version += 1;
        // An unrelated Delta must never move a suppressed clock anchor.
        self.sent.retain(|key, _| self.current.contains_key(key));
        self.sent.extend(emitted);
        self.force_anchor = false;
        self.breaks
            .retain(|key| defer_destinations && key.0.starts_with("destination."));
        Ok(Some(frame))
    }

    fn flush_deletions(&mut self, mut frame: Value) -> Value {
        // Never split the two leaves of one destination across frames.
        let ids: BTreeSet<_> = self
            .deleted
            .iter()
            .filter(|k| k.0.starts_with("destination."))
            .filter_map(|k| k.1.clone())
            .collect();
        let mut deleted = Vec::new();
        let mut bytes = 0;
        let mut families = BTreeSet::new();
        for id in ids {
            let keys = ["destination.name", "destination.eta"]
                .map(|field| (field.to_owned(), Some(id.clone())));
            bytes += serde_json::to_vec(&keys).expect("destination keys").len();
            if bytes > 60 * 1024 || deleted.len() >= 1024 {
                break;
            }
            for key in keys {
                if self.deleted.remove(&key) {
                    self.baseline_deleted.insert(key.clone());
                    self.sent.remove(&key);
                    if self.current.contains_key(&key) {
                        self.breaks.insert(key.clone());
                    }
                    deleted.push(key);
                }
            }
            families.insert(if id.starts_with("route:") {
                "ownship_route"
            } else {
                "terrain_airfield"
            });
        }
        for key in self
            .deleted
            .clone()
            .into_iter()
            .filter(|key| key.0 == dcs::RADIO)
        {
            if deleted.len() >= 1024 || bytes + 64 > 60 * 1024 {
                break;
            }
            bytes += 64;
            self.deleted.remove(&key);
            self.baseline_deleted.insert(key.clone());
            self.sent.remove(&key);
            if self.current.contains_key(&key) {
                self.breaks.insert(key.clone());
            }
            deleted.push(key);
        }
        let mut rows = Vec::new();
        for family in families {
            let key = ("destination.complete".to_owned(), Some(family.to_owned()));
            self.sent.remove(&key);
            rows.push(json!([key.0, key.1, false, 0, "replacing", true]));
        }
        frame["rows"] = json!(rows);
        frame["deleted"] = json!(deleted);
        self.version += 1;
        self.pending_delta = Some(self.version);
        frame
    }
}

#[cfg(test)]
pub(super) fn replay(
    initial: &Value,
    send: &mut impl FnMut(Value),
    read: &mut impl FnMut() -> Value,
) {
    use std::sync::Arc;
    use tokio::sync::{broadcast, mpsc, RwLock};
    let (commands, mut requests) = mpsc::channel(4);
    let (overlay, mut feedback) = broadcast::channel(16);
    let mut model = kiki_api::world_model::WorldModel::default();
    model.context.active("mission", Some("seat"));
    model.producer_context_enabled = true;
    use kiki_api::world_model::{observations::ObservationTime, SOURCE_DCS_LUA};
    model.observations.ready(
        SOURCE_DCS_LUA,
        "export",
        model.context.lifecycle.mission_id.as_deref(),
        ObservationTime::now(),
    );
    let mut runtime = crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
    if initial["query_cases"] == true {
        clock::replay_queries(&runtime, send, read);
        return;
    }
    runtime.context_fence = Some(model.context.dispatch_fence.clone());
    let instance = model.context.lifecycle.core_instance_id.clone();
    let world = Arc::new(RwLock::new(model));
    let runtime = Arc::new(RwLock::new(runtime));
    use kiki_api::world_model::MissionClockInput;
    let base = Instant::now() - Duration::from_millis(300);
    let update = |altitude_ft_fallback, ms, clock| {
        let mut lua =
            kiki_dcs::dcs_lua::lua_payload_to_snapshot(&kiki_dcs::dcs_lua::TelemetryPayload {
                aircraft_type: Some("F-14B".into()),
                altitude_ft_fallback,
                ..Default::default()
            });
        lua.updated_at = Some(base + Duration::from_millis(ms));
        lua.fuel_internal_kg = Some(if ms == 200 { 1000. } else { 0. });
        lua.fuel_external_kg = (ms != 100).then_some(0.);
        lua.ownship_position =
            (ms != 50 && ms != 200).then_some(kiki_core::context_v2::OwnshipPosition {
                latitude_deg: 0.,
                longitude_deg: 0.,
                altitude_m: None,
            });
        world
            .try_write()
            .unwrap()
            .update_from_export(&lua, clock, Some(0));
    };
    let full = MissionClockInput {
        elapsed_s: Some(3600.),
        rate: Some(2.),
        local_start_s: Some(84600.),
        start_date: Some((2024, 12, 31)),
        local_minus_utc_s: Some(10800),
    };
    update(Some(1200.), 0, full);
    let mut displays = kiki_core::f14_nav_display::F14NavDisplays::default();
    displays.hsd.available = true;
    displays.hsd.gs = Some("300".into());
    world.try_write().unwrap().observe_f14_nav_displays(
        &displays,
        "export",
        ObservationTime::now(),
    );
    let panel = |warning, destination| {
        use kiki_core::context_v2::ControlValue::Integer;
        let values = std::collections::HashMap::from([
            ("PLT_GUN_RATE_HIGH".to_owned(), Integer(warning)),
            ("PLT_GUN_RATE_LOW".to_owned(), Integer(0)),
            ("EXT_WOW_NOSE".to_owned(), Integer(warning)),
            ("EXT_WOW_LEFT".to_owned(), Integer(0)),
            ("EXT_WOW_RIGHT".to_owned(), Integer(0)),
            ("PLT_WARN_A".to_owned(), Integer(warning)),
            ("PLT_WARN_B".to_owned(), Integer(0)),
            ("PLT_STEER_MODE".to_owned(), Integer(2)),
            ("RIO_TID_MODE_DEST".to_owned(), Integer(destination)),
        ]);
        let mut model = world.try_write().unwrap();
        let binding = model.context.lifecycle.binding();
        assert!(model.update_from_bound_reconstructed_telemetry(
            &binding,
            &values,
            Default::default()
        ));
        model.observe_f14_bios(
            &values,
            &values.keys().cloned().collect::<Vec<_>>(),
            kiki_api::world_model::observations::ObservationTime::now(),
        );
    };
    let airfields = |ids: &[&str], omitted| {
        let publication = kiki_core::navigation::ReferencePublication::decode(json!({
            "source":"terrain_airfield","available":true,"omitted_count":omitted,"limitations":[],
            "references":ids.iter().map(|id| json!({
                "id":format!("airfield:{id}"),"label":"Port","kind":"airfield","meaning":"fixed_reference",
                "position":{"latitude_deg":0.0,"longitude_deg":1.0,"altitude_m":null}
            })).collect::<Vec<_>>()
        })).unwrap();
        assert!(world
            .try_write()
            .unwrap()
            .update_navigation_references(publication, "nav"));
    };
    world
        .try_write()
        .unwrap()
        .issue_navigation_registration("nav".into());
    let radio = |first: &str, second: &str, primary: &str| {
        let state: kiki_dcs::vaicom::state::VaicomState = serde_json::from_value(json!({
            "chunk2":{"id":"F-14B","radios":[{"name":"one","freq":251.0},{"name":"two","freq":252.0}]},
            "chunk4":{"availablerecipients":{"crew":[
                {"id_":1,"callsign":first,"freq":251.0},
                {"id_":2,"callsign":second,"freq":251.0},
                {"id_":3,"callsign":"D","freq":primary,"altfreq":[252000000]}]}},
            "chunk5":{"availablerecipients":{}}, "chunk6":{"availablerecipients":{}},
            "chunk7":{"availablerecipients":{}}, "chunk8":{"availablerecipients":{},"roster_count":3}
        })).unwrap();
        let snapshot = kiki_dcs::vaicom::vaicom_state_to_snapshot(&state);
        world.try_write().unwrap().update_from_panel(
            &snapshot,
            state.roster_count(),
            Instant::now(),
        );
    };
    radio("A", "B", "252000000");
    airfields(&["A", "B"], 0);
    panel(0, 0);
    let mut relay =
        super::VerifiedCoreRelay::from_local_runtime(instance.clone(), &world, &runtime);
    relay.negotiate_with_store(initial, || None);
    let conversation = initial["conversation_id"].as_str().unwrap();
    send(relay.refresh(conversation, || Some(1)).unwrap().unwrap());
    relay.receive(conversation, &read()).unwrap();
    if !relay.world_enabled {
        assert!(relay.refresh(conversation, || None).unwrap().is_none());
        return;
    }
    let next = |relay: &mut super::VerifiedCoreRelay| {
        for _ in 0..6 {
            if let Some(frame) = relay.refresh(conversation, || None).unwrap() {
                if frame["type"] != "core_relay_observation_validity" {
                    return frame;
                }
            }
        }
        panic!("missing world frame")
    };
    send(next(&mut relay));
    radio("B", "C", "252000000");
    panel(2, 0);
    panel(1, 1);
    airfields(&["B"], 0);
    airfields(&["A", "B"], 0);
    update(Some(1200.), 50, full);
    update(
        None,
        100,
        MissionClockInput {
            elapsed_s: Some(3600.2),
            local_minus_utc_s: None,
            ..full
        },
    );
    // Synthetic text completion uses the same verified capture as PTT.
    let delta = relay.complete_input().unwrap().pop().unwrap();
    assert_eq!(delta["type"], "world_delta");
    send(delta.clone());
    relay.world_submitted(&delta);

    // The alternate keeps D on channel 2. A gap in D's primary makes
    // channel 1 uncertain even though B and C never change.
    radio("B", "C", "0");
    radio("B", "C", "252000000");
    let p = relay.world.as_mut().unwrap();
    let tick = p.last_delta.unwrap() + Duration::from_millis(50);
    {
        let m = world.try_read().unwrap();
        p.capture_dcs(&m.dcs_samples(), m.lua_samples().copied());
    }
    assert!(p
        .flush(&super::reference(&delta).unwrap(), tick)
        .unwrap()
        .is_none());
    let restored = p
        .complete_input(&super::reference(&delta).unwrap())
        .unwrap()
        .unwrap();
    p.submitted(&restored, tick);
    send(restored);
    relay.receive(conversation, &read()).unwrap();
    update(
        Some(0.),
        200,
        MissionClockInput {
            elapsed_s: Some(3600.4),
            rate: None,
            local_minus_utc_s: Some(0),
            ..full
        },
    );
    send(next(&mut relay));
    airfields(&["B"], 1);
    relay.receive(conversation, &read()).unwrap();
    send(next(&mut relay));
    drop(relay);
    world
        .try_write()
        .unwrap()
        .context
        .active("mission", Some("second-seat"));
    let hello = read();
    let conversation = hello["conversation_id"].as_str().unwrap();
    let mut fresh = super::VerifiedCoreRelay::from_local_runtime(instance, &world, &runtime);
    fresh.negotiate_with_store(&hello, || None);
    send(fresh.refresh(conversation, || Some(1)).unwrap().unwrap());
    let accepted = read();
    fresh.receive(conversation, &accepted).unwrap();
    send(fresh.refresh(conversation, || None).unwrap().unwrap());
    let publisher = fresh.world.as_mut().unwrap();
    let reference = super::PublicationRef {
        provider: accepted["provider_id"].as_str().unwrap().into(),
        publication: accepted["publication_id"].as_str().unwrap().into(),
    };
    update(None, 260, full);
    panel(0, 0);
    replay_eta_inputs(&mut world.try_write().unwrap(), publisher, &reference, send);
    replay_large_replacement(publisher, &reference, send);
    replay_limits(publisher, &reference, send, false);
    replay_limits(publisher, &reference, send, true);
    assert!(requests.try_recv().is_err() && feedback.try_recv().is_err());
}

#[cfg(test)]
fn replay_eta_inputs(
    model: &mut kiki_api::world_model::WorldModel,
    p: &mut Publisher,
    r: &PublicationRef,
    send: &mut impl FnMut(Value),
) {
    use kiki_api::world_model::observations::ObservationTime;
    use kiki_core::{
        context_v2::ControlValue::Integer, f14_display::TidSample, f14_nav_display::F14NavDisplays,
    };
    let now = ObservationTime::now();
    let at = |ms| ObservationTime {
        wall: now.wall - Duration::from_millis(2200 - ms),
        instant: now.instant - Duration::from_millis(2200 - ms),
    };
    let mut values = std::collections::HashMap::from([
        ("PLT_HUD_MODE".to_owned(), Integer(2)),
        ("PLT_STEER_MODE".into(), Integer(1)),
        ("PLT_TACAN_COMAND_PLT".into(), Integer(1)),
        ("PLT_TACAN_COMAND_NFO".into(), Integer(0)),
        ("PLT_TACAN_DIAL_TENS".into(), Integer(7)),
        ("PLT_TACAN_DIAL_ONES".into(), Integer(4)),
        ("PLT_TACAN_CHANNEL".into(), Integer(0)),
        ("PLT_TACAN_MODE".into(), Integer(2)),
        ("RIO_CAP_CATRGORY".into(), Integer(3)),
        ("RIO_TID_SRC_ROLLER".into(), Integer(16383)),
    ]);
    for i in 1..=10 {
        values.insert(format!("RIO_CAP_LIGHT_BTN{i}"), Integer(u16::from(i == 1)));
    }
    let keys = values.keys().cloned().collect::<Vec<_>>();
    let bios =
        |m: &mut kiki_api::world_model::WorldModel, ms| m.observe_f14_bios(&values, &keys, at(ms));
    let point = |m: &mut kiki_api::world_model::WorldModel, ms, blank| {
        let sample = TidSample {
            available: true,
            input: Some(String::new()),
            left: Some(if blank { "" } else { "LN 00@30.0'" }.into()),
            right: Some(if blank { "" } else { "LE 000@00.0'" }.into()),
            extra_left: Some(String::new()),
            extra_right: Some(String::new()),
            track_br: false,
            track_aspect: false,
        };
        m.observe_f14_tid(&sample, ms, "export", Some("export"), None, at(ms));
    };
    let display = |m: &mut kiki_api::world_model::WorldModel, ms, valid: bool| {
        let mut d = F14NavDisplays::default();
        d.hsd.available = true;
        d.hsd.gs = Some("300".into());
        d.hsd.distance = valid.then(|| "3.0".into());
        d.hsd.distance_source = valid.then(|| "tacan".into());
        m.observe_f14_nav_displays(&d, "export", at(ms));
    };
    let mut emit = |m: &kiki_api::world_model::WorldModel, ms| {
        let tick = now.instant + Duration::from_millis(ms);
        p.capture(
            m.lua_samples().copied(),
            &m.condition_samples(),
            &m.dcs_samples(),
        );
        let frame = p
            .flush(r, tick)
            .unwrap()
            .unwrap_or_else(|| panic!("missing ETA/selection replay Delta at {ms}"));
        p.submitted(&frame, tick);
        send(frame);
    };
    bios(model, 0);
    point(model, 550, false);
    display(model, 550, true);
    bios(model, 660);
    emit(model, 750);
    // REC retains the selected channel but withdraws the distance qualification.
    model.observe_f14_bios(
        &std::collections::HashMap::from([("PLT_TACAN_MODE".into(), Integer(1))]),
        &["PLT_TACAN_MODE".into()],
        at(680),
    );
    let rec = model.condition_samples();
    assert_eq!(rec.selected.as_deref(), Some("tacan:74X"));
    assert!(rec
        .destinations
        .iter()
        .find(|d| d.id == "tacan:74X")
        .unwrap()
        .eta_minutes
        .is_none());
    bios(model, 690);
    display(model, 1200, true);
    bios(model, 1310);
    emit(model, 1420);
    // A different channel briefly owns the distance between relay reads.
    model.observe_f14_bios(
        &std::collections::HashMap::from([("PLT_TACAN_DIAL_ONES".into(), Integer(5))]),
        &["PLT_TACAN_DIAL_ONES".into()],
        at(1320),
    );
    bios(model, 1330);
    display(model, 1840, true);
    bios(model, 1950);
    emit(model, 1800);
    display(model, 1960, false);
    display(model, 1970, true);
    point(model, 1990, true);
    point(model, 2000, false);
    bios(model, 2080);
    emit(model, 1950);
    bios(model, 2105);
    emit(model, 2100);
    let select = |m: &mut kiki_api::world_model::WorldModel, index, ms| {
        let controls = std::collections::HashMap::from([
            ("PLT_STEER_MODE".to_owned(), Integer(2)),
            ("RIO_TID_MODE_DEST".to_owned(), Integer(index)),
        ]);
        m.observe_f14_bios(
            &controls,
            &controls.keys().cloned().collect::<Vec<_>>(),
            at(ms),
        );
    };
    select(model, 0, 2110);
    emit(model, 2210);
    select(model, 7, 2120);
    assert!(model.condition_samples().selected.is_none());
    select(model, 0, 2130);
    emit(model, 2320);
    let mut fallback = F14NavDisplays::default();
    fallback.ecmd.available = true;
    fallback.ecmd.gs = Some("300".into());
    model.observe_f14_nav_displays(&fallback, "export", at(2150));
    display(model, 2190, true);
    emit(model, 2430);
}

#[cfg(test)]
fn replay_limits(
    p: &mut Publisher,
    r: &PublicationRef,
    send: &mut impl FnMut(Value),
    pressure: bool,
) {
    use kiki_api::world_model::{ConditionSamples, DestinationSample};
    use kiki_core::navigation::ReferenceSource::{OwnshipRoute, TerrainAirfield};
    let mut now = p.last_delta.unwrap_or_else(Instant::now) + Duration::from_millis(110);
    let mut tick = |p: &mut Publisher, kind: &str| {
        let frame = p.flush(r, now).unwrap().unwrap();
        assert_eq!(frame["type"], kind);
        assert!(serde_json::to_vec(&frame).unwrap().len() < 65536);
        p.submitted(&frame, now);
        now += Duration::from_millis(110);
        send(frame);
    };
    let mut batch = ConditionSamples {
        complete_families: vec![(OwnshipRoute, 1, 1), (TerrainAirfield, 1, 1)],
        ..Default::default()
    };
    let row = |id: String| DestinationSample {
        eta_proof: "nav:1:1:lua:0".into(),
        id,
        label: "a".into(),
        eta_minutes: Some(5.),
        at_ms: 1,
        eta_at_ms: 1,
        generation: 1,
        incarnation: 1,
    };
    p.snapshot = true;
    p.current.retain(|k, _| k.1.is_none());
    p.incarnations.clear();
    if !pressure {
        for n in 0..6 {
            batch.destinations = (0..128).map(|i| row(format!("route:{n}-{i}"))).collect();
            p.capture_conditions(&batch, None);
            if n == 0 || n == 5 {
                tick(p, "world_snapshot");
            }
            if n > 0 {
                tick(p, "world_delta");
            }
        }
        for revision in [1, 2] {
            for d in &mut batch.destinations {
                d.eta_proof = format!("nav:1:1:lua:0:cap:{revision}");
            }
            p.capture_conditions(&batch, None);
            tick(p, "world_delta");
        }
        return;
    }
    for i in 0..160 {
        let prefix = if i < 110 { "route:" } else { "airfield:" };
        batch.destinations.push(row(format!(
            "{prefix}{i:03}{}",
            "z".repeat(125 - prefix.len())
        )));
    }
    p.capture_conditions(&batch, None);
    tick(p, "world_snapshot");
    assert!(p
        .sent
        .keys()
        .any(|k| k.1.as_deref().is_some_and(|s| s.starts_with("airfield:"))));
    batch.destinations[0].incarnation += 1;
    for d in &mut batch.destinations[..110] {
        d.label = "y".repeat(48);
    }
    p.capture_conditions(&batch, None);
    tick(p, "world_snapshot");
    assert!(!p.deleted.is_empty());
    tick(p, "world_delta");
    // The airfield disappeared and returned while that family was excluded.
    let airfield = batch.destinations[110].id.clone();
    let mut returning = batch.destinations.remove(110);
    p.capture_conditions(&batch, None);
    returning.incarnation += 1;
    batch.destinations.push(returning);
    for d in &mut batch.destinations[..110] {
        d.label = "a".into();
    }
    p.capture_conditions(&batch, None);
    assert!(p
        .deleted
        .contains(&("destination.name".into(), Some(airfield))));
    tick(p, "world_delta");

    // Rio misses A's deletion. A radio tombstone must not hide the
    // complete B-only navigation baseline during recovery.
    let radio = (dcs::RADIO.into(), Some("1".into()));
    p.observe(radio.clone(), Some((json!([]), 1, "panel:1".into())));
    batch.destinations = vec![row("airfield:A".into()), row("airfield:B".into())];
    p.capture_conditions(&batch, None);
    tick(p, "world_delta");
    batch.destinations.remove(0);
    p.capture_conditions(&batch, None);
    tick(p, "world_delta");
    p.observe(radio, None);
    p.snapshot = true;
    tick(p, "world_snapshot");
    tick(p, "world_delta");
}

#[cfg(test)]
pub(super) fn large_replacement(incarnation: u64) -> kiki_api::world_model::ConditionSamples {
    use kiki_api::world_model::{ConditionSamples, DestinationSample};
    ConditionSamples {
        complete_families: vec![(kiki_core::navigation::ReferenceSource::OwnshipRoute, 1, 1)],
        destinations: (0..128)
            .map(|i| DestinationSample {
                eta_proof: format!("nav:1:{incarnation}:lua:0"),
                id: format!("route:{i:03}{}", "x".repeat(98)),
                label: "y".repeat(120),
                eta_minutes: Some(5.),
                at_ms: 1,
                eta_at_ms: 1,
                generation: 1,
                incarnation,
            })
            .collect(),
        ..Default::default()
    }
}

#[cfg(test)]
fn replay_large_replacement(p: &mut Publisher, r: &PublicationRef, send: &mut impl FnMut(Value)) {
    let start = p.last_delta.unwrap_or_else(Instant::now) + Duration::from_millis(110);
    for (ms, generation) in [(0, 1), (110, 2), (220, 2)] {
        let now = start + Duration::from_millis(ms);
        p.capture_conditions(&large_replacement(generation), None);
        let frame = p.flush(r, now).unwrap().unwrap();
        assert_eq!(frame["type"], "world_delta");
        assert!(serde_json::to_vec(&frame).unwrap().len() < 65_536);
        if ms == 110 {
            assert_eq!(frame["deleted"].as_array().unwrap().len(), 256);
        }
        p.submitted(&frame, now);
        send(frame);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn reference() -> PublicationRef {
        PublicationRef {
            provider: "p".into(),
            publication: "a".into(),
        }
    }
    #[test]
    fn clock_correction_uses_last_sent_sample_across_other_deltas() {
        for sign in [-1., 1.] {
            let mut p = Publisher::new("r".into(), Some(10.)).unwrap();
            let start = Instant::now();
            let mut capture = |ms, elapsed: f64, rate: f64, altitude| {
                let now = start + Duration::from_millis(ms);
                p.observe(
                    (clock::ELAPSED.into(), None),
                    Some((json!([elapsed, rate]), ms, "run".into())),
                );
                p.altitude(Some(altitude), ms, "lua".into());
                let frame = p.flush(&reference(), now).unwrap()?;
                p.submitted(&frame, now);
                Some(frame["rows"].clone())
            };
            assert_eq!(capture(0, 100., 2., 7.).unwrap()[1][2], json!([100., 2.]));
            let rows = capture(1000, 102. + sign, 2., 8.).unwrap();
            assert_eq!(rows.as_array().unwrap().len(), 1);
            assert_eq!(rows[0][0], "flight.altitude");
            let correction = 104. + 1.01 * sign;
            assert_eq!(
                capture(2000, correction, 2., 8.).unwrap()[0][2],
                json!([correction, 2.])
            );
            let paused = correction + 2.;
            assert_eq!(
                capture(3000, paused, 0., 8.).unwrap()[0][2],
                json!([paused, 0.])
            );
            assert_eq!(
                capture(4000, paused, 0.5, 8.).unwrap()[0][2],
                json!([paused, 0.5])
            );
            assert!(capture(4050, paused + 0.025, 0., 8.).is_none());
            assert_eq!(capture(4100, paused + 0.025, 0.5, 8.).unwrap()[0][3], 4100);
        }
    }
    #[test]
    fn world_model_input_completion_bypasses_only_the_interval() {
        let mut p = Publisher::new("r".into(), Some(DCS_HZ)).unwrap();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let r = reference();
        p.altitude(Some(1.), 0, "lua".into());
        assert!(p.complete_input(&r).unwrap().is_none());
        assert_eq!(
            p.flush(&r, start).unwrap().unwrap()["type"],
            "world_snapshot"
        );
        p.altitude(Some(2.), 1, "lua".into());
        let first = p.flush(&r, at(1)).unwrap().unwrap();
        p.altitude(Some(3.), 10, "lua".into());
        assert!(p.complete_input(&r).unwrap().is_none());
        p.submitted(&first, at(20));
        for ms in [30, 50] {
            p.altitude(Some(ms as f32), ms, "lua".into());
            assert!(p.flush(&r, at(ms)).unwrap().is_none());
            let delta = p.complete_input(&r).unwrap().unwrap();
            assert_eq!(delta["type"], "world_delta");
            assert_eq!(delta["rows"][0][3], ms);
            assert_eq!(delta["base"].as_u64().unwrap() + 1, delta["version"]);
            assert!(p.complete_input(&r).unwrap().is_none());
            p.submitted(&delta, at(ms + 5));
            assert!(p.complete_input(&r).unwrap().is_none());
        }
        p.altitude(Some(4.), 60, "lua".into());
        assert!(p.flush(&r, at(154)).unwrap().is_none());
        let next = p.flush(&r, at(155)).unwrap().unwrap();
        p.submitted(&next, at(155));
        p.resync(&r, &next);
        assert!(p.complete_input(&r).unwrap().is_none());
        assert_eq!(
            p.flush(&r, at(156)).unwrap().unwrap()["type"],
            "world_snapshot"
        );
    }

    #[test]
    fn world_model_waits_for_socket_submission() {
        for hz in [10., 5.] {
            let mut p = Publisher::new("r".into(), Some(hz)).unwrap();
            let start = Instant::now();
            p.altitude(Some(1.), 0, "lua".into());
            assert_eq!(
                p.flush(&reference(), start).unwrap().unwrap()["type"],
                "world_snapshot"
            );
            p.altitude(Some(2.), 1, "lua".into());
            let queued = p.flush(&reference(), start).unwrap().unwrap();
            assert_eq!(queued["type"], "world_delta");
            p.altitude(None, 30, "lua".into());
            p.altitude(Some(2.), 90, "lua".into());
            let sent = start + Duration::from_millis(250);
            assert!(
                p.flush(&reference(), sent).unwrap().is_none(),
                "another Delta queued while blocked"
            );
            p.submitted(&queued, sent);
            let due = sent + p.interval;
            assert!(p
                .flush(&reference(), due - Duration::from_millis(1))
                .unwrap()
                .is_none());
            let trailing = p.flush(&reference(), due).unwrap().unwrap();
            assert_eq!(trailing["rows"][0][5], true);
            assert_eq!(trailing["rows"][0][3], 90);
            p.submitted(&trailing, due);
            assert!(p.flush(&reference(), due + p.interval).unwrap().is_none());
        }
    }

    #[test]
    fn family_pressure_preserves_deletions() {
        let mut p = Publisher::new("r".into(), Some(10.)).unwrap();
        replay_limits(&mut p, &reference(), &mut |_| {}, true);
    }
    #[test]
    fn cumulative_deletions_renew_baseline() {
        let mut p = Publisher::new("r".into(), Some(10.)).unwrap();
        replay_limits(&mut p, &reference(), &mut |_| {}, false);
    }
    #[test]
    fn large_replacement_keeps_deletions() {
        let mut p = Publisher::new("r".into(), Some(10.)).unwrap();
        p.capture(None, &Default::default(), &Default::default());
        p.flush(&reference(), Instant::now()).unwrap();
        replay_large_replacement(&mut p, &reference(), &mut |_| {});
    }

    #[test]
    fn oversize_family_cannot_publish_a_partial_target_set() {
        use kiki_api::world_model::{ConditionSamples, DestinationSample};
        let mut p = Publisher::new("r".into(), Some(10.)).unwrap();
        let samples = ConditionSamples {
            complete_families: vec![(kiki_core::navigation::ReferenceSource::OwnshipRoute, 1, 1)],
            destinations: (0..128)
                .map(|i| DestinationSample {
                    eta_proof: "nav:1:1:lua:0".into(),
                    id: format!("route:{i}{}", "x".repeat(110)),
                    label: "\n".repeat(120),
                    eta_minutes: Some(5.),
                    at_ms: 1,
                    eta_at_ms: 1,
                    generation: 1,
                    incarnation: i,
                })
                .collect(),
            ..Default::default()
        };
        let now = Instant::now();
        p.capture(None, &samples, &Default::default());
        let snapshot = p.flush(&reference(), now).unwrap().unwrap();
        assert!(serde_json::to_vec(&snapshot).unwrap().len() < 65_536);
        let rows = snapshot["rows"].as_array().unwrap();
        assert!(rows
            .iter()
            .any(|row| row[1] == "ownship_route" && row[2] == false));
        assert!(!rows.iter().any(|row| row[0] == "destination.name"));
        p.capture(None, &samples, &Default::default());
        assert!(p.flush(&reference(), now).unwrap().is_none());
    }

    #[test]
    fn merged_warning_break_is_local_to_the_affected_target() {
        let mut publisher = Publisher::new("r".into(), Some(10.)).unwrap();
        let start = Instant::now();
        let warning = |id: &str| ("warning".into(), Some(id.into()));
        let sample = |value, ms| Some((value, ms, "panel".into()));
        for id in ["W", "V"] {
            publisher.observe(warning(id), sample(json!(false), 0));
        }
        let initial = publisher.flush(&reference(), start).unwrap().unwrap();
        assert_eq!(initial["type"], "world_snapshot");
        publisher.observe(warning("W"), sample(Value::Null, 20));
        publisher.observe(warning("W"), sample(json!(true), 40));
        publisher.observe(warning("V"), sample(json!(true), 40));
        let delta = publisher
            .flush(&reference(), start + Duration::from_millis(50))
            .unwrap()
            .unwrap();
        assert_eq!(delta["base"], initial["version"]);
        assert_eq!(
            delta["rows"],
            json!([
                ["warning", "V", true, 40, "panel", false],
                ["warning", "W", true, 40, "panel", true]
            ])
        );
    }

    #[test]
    fn world_model_rate_and_coalescing() {
        for hz in [
            None,
            Some(-1.),
            Some(0.),
            Some(f64::NAN),
            Some(f64::INFINITY),
        ] {
            assert!(Publisher::new("r".into(), hz).is_err())
        }
        for (hz, due) in [(10., 100), (5., 200)] {
            let mut p = Publisher::new("r".into(), Some(hz)).unwrap();
            let start = Instant::now();
            let flush = |p: &mut Publisher, ms| {
                let now = start + Duration::from_millis(ms);
                let frame = p.flush(&reference(), now).unwrap();
                if let Some(f) = &frame {
                    p.submitted(f, now);
                }
                frame
            };
            let a = ("destination.name".into(), Some("A".into()));
            let b = ("destination.eta".into(), Some("B".into()));
            let sample = |v: Value, t| Some((v, t, "nav".into()));
            p.observe(a.clone(), sample(json!("Port"), 0));
            p.observe(b.clone(), sample(json!(4), 0));
            assert_eq!(flush(&mut p, 0).unwrap()["type"], "world_snapshot");
            p.altitude(Some(1.), 0, "lua".into());
            assert_eq!(flush(&mut p, 0).unwrap()["type"], "world_delta");
            p.observe(a.clone(), None);
            p.observe(b.clone(), sample(Value::Null, 20));
            for t in [20, 60, 90] {
                p.altitude(Some(t as f32), t, "lua".into());
                assert!(flush(&mut p, t).is_none());
            }
            p.observe(a, sample(json!("Port"), 90));
            p.observe(b, sample(json!(4), 90));
            assert!(flush(&mut p, due - 1).is_none());
            let f = flush(&mut p, due).unwrap();
            assert_eq!(f["deleted"], json!([["destination.name", "A"]]));
            assert_eq!(f["rows"].as_array().unwrap().len(), 3);
            assert_eq!(f["rows"][0][5], true);
            assert_eq!(f["rows"][1][5], true);
            assert_eq!(f["rows"][2][2], 90.);
            p.altitude(Some(90.), 200, "lua".into());
            assert!(flush(&mut p, 200).is_none());
            p.altitude(Some(350.), 350, "lua".into());
            assert_eq!(flush(&mut p, 350).is_some(), hz == 10.);
            if hz == 5. {
                assert!(flush(&mut p, 400).is_some())
            }
            for t in 401..=800 {
                p.altitude(Some(t as f32), t, "lua".into());
                assert_eq!(
                    flush(&mut p, t).is_some(),
                    if hz == 10. {
                        t % 100 == 50
                    } else {
                        t % 200 == 0
                    }
                );
            }
            assert_eq!(flush(&mut p, 1000).is_some(), hz == 10.);
            assert!(flush(&mut p, 1200).is_none());
        }
    }
}
