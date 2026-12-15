//! Nonblocking observation of one local Core. Each source owns its own cache.

use std::{
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

use kiki_api::world_model::WorldModel;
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
    pub(super) altitude: Option<f32>,
    pub(super) at_ms: u64,
    pub(super) timer_completions: Vec<(u64, String)>,
    pub(super) alert: Value,
}

#[derive(Default)]
struct Cache {
    last: Option<(MissionObservation, Value)>,
    alert: Option<AlertSample>,
}

struct AlertSample {
    binding: Option<MissionRef>,
    sampled_at: Instant,
    value: Value,
}

impl Cache {
    fn sample_alert(
        &mut self,
        binding: Option<&MissionRef>,
        now: Instant,
        sample: impl FnOnce() -> Value,
    ) -> Value {
        if let Some(alert) = &self.alert {
            if alert.binding.as_ref() == binding
                && now.duration_since(alert.sampled_at) < Duration::from_secs(1)
            {
                return alert.value.clone();
            }
        }
        let value = sample();
        self.alert = Some(AlertSample {
            binding: binding.cloned(),
            sampled_at: now,
            value: value.clone(),
        });
        value
    }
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

    pub(super) fn observe(&self) -> Option<Observation> {
        let world = self.world.upgrade()?;
        let runtime = self.runtime.upgrade()?;
        let mut cache = self.cache.lock();
        let (Ok(world), Ok(runtime)) = (world.try_read(), runtime.try_read()) else {
            // Contention preserves the binding, but cannot replay events or attest freshness.
            let (mission, validity) = cache.last.clone()?;
            return Some(Observation {
                instance: self.instance.clone(),
                mission,
                validity,
                freshly_verified: false,
                altitude: None,
                at_ms: 0,
                timer_completions: Vec::new(),
                alert: Value::Null,
            });
        };
        if !owns_world(&runtime, &world)
            || world.context.lifecycle.core_instance_id != self.instance
        {
            cache.last = None;
            return None;
        }
        let timer_completions = world.mission_timer_completions();
        static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        let at_ms = EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64;
        let altitude = world
            .context
            .player_available()
            .then_some(world.snapshot_v2.lua.altitude_ft)
            .flatten()
            .filter(|v| {
                v.is_finite()
                    && world
                        .sources
                        .get(kiki_core::world_model_types::SOURCE_DCS_LUA)
                        .is_some_and(|s| s.connected && !s.stale && !s.realtime_stale())
            });
        let validity = serde_json::to_value(world.context_snapshot().observation_validity)
            .unwrap_or_else(|_| json!({}));
        let mission = match world.context.lifecycle.status {
            LifecycleStatus::Ended if world.context.observation_is_current() => {
                MissionObservation::NoMission
            }
            _ => mission_ref(&world, &self.instance)
                .map_or(MissionObservation::Unavailable, MissionObservation::Current),
        };
        let alert = cache.sample_alert(mission.binding(), Instant::now(), || {
            serde_json::to_value(world.pilot_alert_observation()).unwrap_or(Value::Null)
        });
        cache.last = Some((mission.clone(), validity.clone()));
        Some(Observation {
            instance: self.instance.clone(),
            mission,
            validity,
            freshly_verified: true,
            altitude,
            at_ms,
            timer_completions,
            alert,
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
        assert!(fresh.freshly_verified && fresh.alert.is_object());
        assert_eq!(fresh.timer_completions, vec![(1, timer)]);
        let assert_cached = || {
            let cached = observer.observe().unwrap();
            assert!(!cached.freshly_verified);
            assert_eq!(cached.mission.binding(), fresh.mission.binding());
            assert_eq!(cached.validity, fresh.validity);
            assert!(cached.alert.is_null() && cached.timer_completions.is_empty());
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
    fn alerts_resample_at_one_second_or_on_binding_change() {
        let mut cache = Cache::default();
        let mut world = WorldModel::default();
        world.context.active("mission", Some("one"));
        let binding = mission_ref(&world, &world.context.lifecycle.core_instance_id).unwrap();
        let start = Instant::now();
        assert_eq!(cache.sample_alert(Some(&binding), start, || json!(1)), 1);
        assert_eq!(
            cache.sample_alert(
                Some(&binding),
                start + Duration::from_millis(999),
                || panic!("sampled early")
            ),
            1
        );
        let due = start + Duration::from_secs(1);
        assert_eq!(cache.sample_alert(Some(&binding), due, || json!(2)), 2);
        let changed = MissionRef {
            player_revision: binding.player_revision + 1,
            ..binding
        };
        assert_eq!(cache.sample_alert(Some(&changed), due, || json!(3)), 3);
        assert_eq!(cache.sample_alert(None, due, || json!(4)), 4);
    }
}
