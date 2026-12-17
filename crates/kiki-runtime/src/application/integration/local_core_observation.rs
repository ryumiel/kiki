//! Nonblocking observation of one local Core. Each source owns its own cache.

use std::{
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

use kiki_api::world_model::{LuaSamples, WorldModel};
use kiki_core::mission_context::LifecycleStatus;
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::sync::RwLock;

use crate::{
    application::integration::activity::MissionObservation,
    core_tools::{mission_ref, owns_world, MissionRef},
    runtime::CoreRuntime,
};

pub(super) struct LocalCoreObserver {
    instance: String,
    world: Weak<RwLock<WorldModel>>,
    runtime: Weak<RwLock<CoreRuntime>>,
    cache: Mutex<Cache>,
}

#[derive(Clone)]
pub(super) struct Observation {
    pub(super) instance: String,
    pub(super) mission: MissionObservation,
    pub(super) validity: Value,
    pub(super) freshly_verified: bool,
    pub(super) query_clock: Option<Result<LuaSamples, &'static str>>,
    pub(super) player_available: bool,
    pub(super) lua: Option<LuaSamples>,
    pub(super) dcs: kiki_api::world_model::DcsSamples,
    pub(super) conditions: kiki_api::world_model::ConditionSamples,
    pub(super) timer_completions: Vec<(u64, String)>,
    pub(super) record_sample: Value,
}

#[derive(Default)]
struct Cache {
    last: Option<(MissionObservation, Value, bool)>,
    record_sample: Option<RecordSample>,
}

struct RecordSample {
    binding: Option<MissionRef>,
    sampled_at: Instant,
    value: Value,
}

impl Cache {
    fn sample_record(
        &mut self,
        binding: Option<&MissionRef>,
        now: Instant,
        sample: impl FnOnce() -> Value,
    ) -> Value {
        if let Some(record_sample) = &self.record_sample {
            if record_sample.binding.as_ref() == binding
                && now.duration_since(record_sample.sampled_at) < Duration::from_secs(1)
            {
                return record_sample.value.clone();
            }
        }
        let value = sample();
        self.record_sample = Some(RecordSample {
            binding: binding.cloned(),
            sampled_at: now,
            value: value.clone(),
        });
        value
    }
}

#[cfg(test)]
std::thread_local! {
    pub(super) static FULL_READS: std::cell::Cell<u64> = const {std::cell::Cell::new(0)};
}

impl LocalCoreObserver {
    pub(super) fn new(
        instance: String,
        world: &Arc<RwLock<WorldModel>>,
        runtime: &Arc<RwLock<CoreRuntime>>,
    ) -> Self {
        Self {
            instance,
            world: Arc::downgrade(world),
            runtime: Arc::downgrade(runtime),
            cache: Mutex::default(),
        }
    }

    #[cfg(test)]
    fn observe(&self) -> Option<Observation> {
        self.observe_unless_frozen(None)
    }

    pub(super) fn observe_unless_frozen(
        &self,
        frozen: Option<&MissionObservation>,
    ) -> Option<Observation> {
        let world = self.world.upgrade()?;
        let runtime = self.runtime.upgrade()?;
        let mut cache = self.cache.lock();
        let (Ok(world), Ok(runtime)) = (world.try_read(), runtime.try_read()) else {
            // Contention preserves the binding, but cannot replay events or attest freshness.
            let (mission, validity, player_available) = cache.last.clone()?;
            return Some(Observation {
                instance: self.instance.clone(),
                mission,
                validity,
                freshly_verified: false,
                query_clock: None,
                player_available,
                lua: None,
                dcs: Default::default(),
                conditions: Default::default(),
                timer_completions: Vec::new(),
                record_sample: Value::Null,
            });
        };
        if !owns_world(&runtime, &world)
            || world.context.lifecycle.core_instance_id != self.instance
        {
            cache.last = None;
            return None;
        }
        let mission = match world.context.lifecycle.status {
            LifecycleStatus::Ended if world.context.observation_is_current() => {
                MissionObservation::NoMission
            }
            _ => mission_ref(&world, &self.instance)
                .map_or(MissionObservation::Unavailable, MissionObservation::Current),
        };
        let record_sample = cache.sample_record(
            mission.binding(),
            Instant::now(),
            || json!({"note_observation":world.pilot_alert_observation().note_observation}),
        );
        let player_available = world.context.player_available();
        // A split or final batch already owns its observations. Still
        // verify the binding and collect independent records, but do not
        // read or advance source evidence for that same binding.
        if frozen == Some(&mission) {
            return Some(Observation {
                instance: self.instance.clone(),
                mission,
                validity: Value::Null,
                freshly_verified: false,
                query_clock: None,
                player_available,
                lua: None,
                dcs: Default::default(),
                conditions: Default::default(),
                timer_completions: Vec::new(),
                record_sample,
            });
        }
        #[cfg(test)]
        FULL_READS.with(|reads| reads.set(reads.get() + 1));
        let timer_completions = world.mission_timer_completions();
        let lua = world.lua_samples().copied();
        let clock = world.query_clock_sample();
        let validity = serde_json::to_value(world.context_snapshot().observation_validity)
            .unwrap_or_else(|_| json!({}));
        cache.last = Some((mission.clone(), validity.clone(), player_available));
        Some(Observation {
            instance: self.instance.clone(),
            mission,
            validity,
            freshly_verified: true,
            // A read lock freezes updates, but expiry can cross the validity read.
            query_clock: (clock.is_ok() == world.query_clock_sample().is_ok()).then_some(clock),
            player_available,
            lua,
            dcs: world.dcs_samples(),
            conditions: world.condition_samples(),
            timer_completions,
            record_sample,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::{broadcast, mpsc};

    fn fixture() -> (
        LocalCoreObserver,
        Arc<RwLock<WorldModel>>,
        Arc<RwLock<CoreRuntime>>,
    ) {
        let world = WorldModel::default();
        let instance = world.context.lifecycle.core_instance_id.clone();
        let (commands, _) = mpsc::channel(4);
        let (overlay, _) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(commands, false, overlay, None, None, None);
        runtime.context_fence = Some(world.context.dispatch_fence.clone());
        let world = Arc::new(RwLock::new(world));
        let runtime = Arc::new(RwLock::new(runtime));
        (
            LocalCoreObserver::new(instance, &world, &runtime),
            world,
            runtime,
        )
    }

    fn altitude_fixture() -> (
        LocalCoreObserver,
        Arc<RwLock<WorldModel>>,
        Arc<RwLock<CoreRuntime>>,
    ) {
        use kiki_api::world_model::{observations::ObservationTime, SOURCE_DCS_LUA};
        let (observer, world, runtime) = fixture();
        {
            let mut model = world.try_write().unwrap();
            model.context.active("mission", Some("seat"));
            model.producer_context_enabled = true;
            let mission = model.context.lifecycle.mission_id.clone();
            model.observations.ready(
                SOURCE_DCS_LUA,
                "reg",
                mission.as_deref(),
                ObservationTime::now(),
            );
            model
                .observations
                .sequence(SOURCE_DCS_LUA, "reg", 1, ObservationTime::now());
            model.update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
                altitude_ft: Some(1200.),
                fuel_internal_kg: Some(10.),
                ..Default::default()
            });
        }
        (observer, world, runtime)
    }

    #[test]
    fn world_model_altitude_does_not_borrow_later_proof() {
        use kiki_api::world_model::{observations::ObservationTime, SOURCE_DCS_LUA};
        let (observer, world, _runtime) = altitude_fixture();
        let before = observer.observe().unwrap();
        assert_eq!(before.lua.unwrap().altitude_ft.value, Some(1200.));
        world.try_write().unwrap().observations.sequence(
            SOURCE_DCS_LUA,
            "reg",
            3,
            ObservationTime::now(),
        );
        let after = observer.observe().unwrap();
        assert_ne!(before.validity["dcs_lua"], after.validity["dcs_lua"]);
        assert!(after.lua.is_none());
        world.try_write().unwrap().update_from_associated_lua(
            &kiki_core::context_v2::LuaSnapshot {
                altitude_ft: Some(1200.),
                ..Default::default()
            },
        );
        let recovered = observer.observe().unwrap().lua.unwrap();
        assert_eq!(recovered.altitude_ft.value, Some(1200.));
        assert_ne!(
            before.lua.unwrap().source_generation,
            recovered.source_generation
        );
    }

    #[test]
    fn world_model_altitude_ignores_fuel_preserves_field_loss() {
        use super::super::{world_model::Publisher, PublicationRef};
        let (observer, world, _runtime) = altitude_fixture();
        let sample = |p: &mut Publisher| {
            let obs = observer.observe().unwrap();
            p.capture(obs.lua, &obs.conditions, &obs.dcs);
            p.flush(
                &PublicationRef {
                    provider: "p".into(),
                    publication: "a".into(),
                },
                Instant::now(),
            )
            .unwrap()
        };
        let mut p = Publisher::register(
            &mut json!({"activity_definition":{"definition_revision":"r"}}),
            observer.observe().unwrap().mission.binding().unwrap(),
        )
        .unwrap();
        let initial = sample(&mut p).unwrap();
        let altitude = initial["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row[0] == "flight.altitude")
            .unwrap();
        assert_eq!(altitude[2], 1200.);
        let update = |direct, altitude_ft_fallback| {
            let mut lua =
                kiki_dcs::dcs_lua::lua_payload_to_snapshot(&kiki_dcs::dcs_lua::TelemetryPayload {
                    altitude_ft_fallback,
                    ..Default::default()
                });
            lua.altitude_ft = direct;
            world.try_write().unwrap().update_from_associated_lua(&lua);
        };
        let original = observer.observe().unwrap().lua.unwrap().altitude_ft;
        assert_eq!(
            observer.observe().unwrap().lua.unwrap().altitude_ft,
            original
        );
        update(Some(1200.), Some(900.));
        assert!(sample(&mut p).is_none(), "fuel loss changed altitude");
        update(None, Some(1200.));
        assert!(sample(&mut p).is_none(), "fallback changed altitude");
        update(None, None);
        assert_eq!(
            observer.observe().unwrap().lua.unwrap().altitude_ft.value,
            None
        );
        update(None, Some(1200.));
        let recovered = sample(&mut p).unwrap();
        assert_eq!(recovered["rows"].as_array().unwrap().len(), 1);
        assert_eq!(recovered["rows"][0][0], "flight.altitude");
        assert_eq!(recovered["rows"][0][2], 1200.);
        assert_eq!(recovered["rows"][0][5], true);
    }

    #[test]
    fn frozen_binding_still_samples_records_and_detects_replacement() {
        let (observer, world, _runtime) = fixture();
        world
            .try_write()
            .unwrap()
            .context
            .active("mission", Some("one"));
        let binding = observer.observe().unwrap().mission;
        observer.cache.lock().record_sample = None;
        let before = FULL_READS.with(std::cell::Cell::get);
        let frozen = observer.observe_unless_frozen(Some(&binding)).unwrap();
        assert_eq!(before, FULL_READS.with(std::cell::Cell::get));
        assert!(frozen.record_sample.is_object());
        assert!(!frozen.freshly_verified && frozen.validity.is_null());
        world
            .try_write()
            .unwrap()
            .context
            .active("replacement", Some("two"));
        let replacement = observer.observe_unless_frozen(Some(&binding)).unwrap();
        assert!(replacement.freshly_verified);
        assert!(replacement.mission != binding);
    }

    #[test]
    fn contention_reuses_only_the_last_verified_binding_and_validity() {
        let (observer, world, runtime) = fixture();
        let timer = {
            let mut world = world.try_write().unwrap();
            assert!(observer.observe().is_none());
            world.context.active("mission", Some("one"));
            world.observe_mission_clock(Some(0.0), Some(100.0));
            let timer = world.start_mission_timer(1).unwrap();
            world.observe_mission_clock(Some(0.0), Some(101.0));
            timer
        };
        let fresh = observer.observe().unwrap();
        assert!(fresh.freshly_verified && fresh.record_sample.is_object());
        assert_eq!(fresh.timer_completions, vec![(1, timer)]);
        let assert_cached = || {
            let cached = observer.observe().unwrap();
            assert!(!cached.freshly_verified);
            assert_eq!(cached.mission.binding(), fresh.mission.binding());
            assert_eq!(cached.validity, fresh.validity);
            assert!(cached.record_sample.is_null() && cached.timer_completions.is_empty());
        };
        {
            let mut world = world.try_write().unwrap();
            world.context.player_changed(Some("two"));
            assert_cached();
        }
        {
            let _busy = runtime.try_write().unwrap();
            assert_cached();
        }
        let next = observer.observe().unwrap();
        assert!(next.freshly_verified);
        assert_ne!(
            next.mission.binding().unwrap().player_revision,
            fresh.mission.binding().unwrap().player_revision
        );
        assert_eq!(next.timer_completions, fresh.timer_completions);
    }

    #[test]
    fn unavailable_and_ended_missions_are_distinct_from_losing_the_core() {
        let (observer, world, runtime) = fixture();
        let initial = observer.observe().unwrap();
        assert!(
            initial.freshly_verified && matches!(initial.mission, MissionObservation::Unavailable)
        );
        {
            let mut world = world.try_write().unwrap();
            world.context.active("mission", Some("one"));
            world.context.end("mission");
        }
        assert!(matches!(
            observer.observe().unwrap().mission,
            MissionObservation::NoMission
        ));
        runtime.try_write().unwrap().context_fence = None;
        assert!(observer.observe().is_none());
        let _busy = world.try_write().unwrap();
        assert!(observer.observe().is_none());
    }

    #[test]
    fn a_cached_observation_cannot_outlive_either_owner() {
        let (observer, world, _runtime) = fixture();
        assert!(observer.observe().is_some());
        drop(world);
        assert!(observer.observe().is_none());

        let (observer, _world, runtime) = fixture();
        assert!(observer.observe().is_some());
        drop(runtime);
        assert!(observer.observe().is_none());
    }

    #[test]
    fn records_resample_at_one_second_or_on_binding_change() {
        let mut cache = Cache::default();
        let mut world = WorldModel::default();
        world.context.active("mission", Some("one"));
        let binding = mission_ref(&world, &world.context.lifecycle.core_instance_id).unwrap();
        let start = Instant::now();
        assert_eq!(cache.sample_record(Some(&binding), start, || json!(1)), 1);
        assert_eq!(
            cache.sample_record(
                Some(&binding),
                start + Duration::from_millis(999),
                || panic!("sampled early")
            ),
            1
        );
        let due = start + Duration::from_secs(1);
        assert_eq!(cache.sample_record(Some(&binding), due, || json!(2)), 2);
        let changed = MissionRef {
            player_revision: binding.player_revision + 1,
            ..binding
        };
        assert_eq!(cache.sample_record(Some(&changed), due, || json!(3)), 3);
        assert_eq!(cache.sample_record(None, due, || json!(4)), 4);
    }
}
