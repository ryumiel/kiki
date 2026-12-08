use std::time::{Duration, Instant};

use kiki_core::context_v2::ControlValue;
use kiki_core::mission_context::{LandingObservation, NoteObservation};
use kiki_core::world_model_types::{SOURCE_DCS_BIOS, SOURCE_STALE_AFTER_SECS};

use super::WorldModel;

#[derive(Debug, Clone, Copy)]
struct FuelSample {
    fuel_lb: f64,
    mission_elapsed_seconds: Option<f64>,
    received_at: Instant,
}

#[derive(Debug, Clone)]
struct PendingLanding {
    event_id: String,
    detected_at: Instant,
    fuel: Option<FuelSample>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct NotesState {
    sortie: Option<String>,
    elapsed: Option<(f64, Instant)>,
    fuel: Option<FuelSample>,
    airborne: Option<bool>,
    airborne_at: Option<Instant>,
    landing: Option<LandingObservation>,
    pending_landing: Option<PendingLanding>,
}

impl WorldModel {
    fn current_note_sortie(&self) -> Option<String> {
        if !self.context.player_available() {
            return None;
        }
        Some(format!(
            "{}:{}",
            self.context.lifecycle.mission_id.as_deref()?,
            self.context.player_epoch()?
        ))
    }

    fn sync_notes_sortie(&mut self) -> bool {
        let Some(sortie) = self.current_note_sortie() else {
            return false;
        };
        if self.notes_state.sortie.as_deref() != Some(&sortie) {
            self.notes_state = NotesState {
                sortie: Some(sortie),
                ..Default::default()
            };
        }
        true
    }

    pub fn observe_note_lua(&mut self, elapsed: Option<f64>) {
        if !self.sync_notes_sortie() {
            return;
        }
        let now = Instant::now();
        let elapsed = elapsed.filter(|v| v.is_finite() && *v >= 0.0);
        if let Some(pending) = self.notes_state.pending_landing.take() {
            let age = Duration::from_secs(SOURCE_STALE_AFTER_SECS);
            let event_time = elapsed.filter(|_| now.duration_since(pending.detected_at) <= age);
            let fuel = pending.fuel.filter(|sample| {
                now.duration_since(sample.received_at) <= age
                    && sample.mission_elapsed_seconds.zip(event_time).is_some_and(
                        |(sample_time, event)| {
                            sample_time <= event && event - sample_time <= age.as_secs_f64()
                        },
                    )
            });
            self.notes_state.landing = Some(LandingObservation {
                event_id: pending.event_id,
                elapsed_seconds: event_time,
                time_basis: "first_post_wow_sample".into(),
                fuel_lb: fuel.map(|sample| sample.fuel_lb),
                fuel_sample_elapsed_seconds: fuel.and_then(|sample| sample.mission_elapsed_seconds),
            });
        }
        self.notes_state.elapsed = elapsed.map(|v| (v, now));
        let lua = &self.snapshot_v2.lua;
        self.notes_state.fuel = lua
            .fuel_internal_kg
            .zip(lua.fuel_external_kg)
            .filter(|(internal, external)| {
                internal.is_finite() && external.is_finite() && *internal >= 0.0 && *external >= 0.0
            })
            .map(|(internal, external)| FuelSample {
                fuel_lb: (f64::from(internal) + f64::from(external)) * 2.204_622_621_85,
                mission_elapsed_seconds: elapsed,
                received_at: now,
            });
    }

    fn note_airborne(&self) -> Option<bool> {
        let source = self.sources.get(SOURCE_DCS_BIOS)?;
        if !source.connected || source.stale || source.realtime_stale() {
            return None;
        }
        let value = |name| match self.f14_bios_control(name)?.0 {
            ControlValue::Bool(value) => Some(value),
            ControlValue::Integer(0) => Some(false),
            ControlValue::Integer(1) => Some(true),
            _ => None,
        };
        let nose = value("EXT_WOW_NOSE")?;
        let left = value("EXT_WOW_LEFT")?;
        let right = value("EXT_WOW_RIGHT")?;
        Some(!(nose || left || right))
    }

    pub fn observe_note_bios(&mut self) {
        if !self.sync_notes_sortie() {
            return;
        }
        let airborne = self.note_airborne();
        let prior_fresh = self
            .notes_state
            .airborne_at
            .is_some_and(|at| at.elapsed() <= Duration::from_secs(SOURCE_STALE_AFTER_SECS));
        if prior_fresh && self.notes_state.airborne == Some(true) && airborne == Some(false) {
            self.notes_state.pending_landing = Some(PendingLanding {
                event_id: uuid::Uuid::new_v4().to_string(),
                detected_at: Instant::now(),
                fuel: self.notes_state.fuel,
            });
        }
        self.notes_state.airborne = airborne;
        self.notes_state.airborne_at = airborne.map(|_| Instant::now());
    }

    pub(super) fn withdraw_note_sources(&mut self) {
        self.notes_state.airborne = None;
        self.notes_state.airborne_at = None;
        self.notes_state.elapsed = None;
        self.notes_state.fuel = None;
        self.notes_state.pending_landing = None;
    }

    pub(super) fn note_observation(&self) -> Option<NoteObservation> {
        let sortie = self.current_note_sortie()?;
        if self.notes_state.sortie.as_deref() != Some(&sortie) {
            return None;
        }
        let fresh = |at: Instant| at.elapsed() <= Duration::from_secs(SOURCE_STALE_AFTER_SECS);
        let lua_current = self.ownship_source_current();
        Some(NoteObservation {
            sortie_id: sortie,
            elapsed_seconds: self
                .notes_state
                .elapsed
                .filter(|(_, at)| fresh(*at))
                .map(|(value, _)| value),
            altitude_ft: lua_current
                .then_some(self.snapshot_v2.lua.altitude_ft)
                .flatten()
                .map(f64::from)
                .filter(|v| v.is_finite()),
            fuel_lb: lua_current
                .then_some(self.notes_state.fuel)
                .flatten()
                .filter(|sample| fresh(sample.received_at))
                .map(|sample| sample.fuel_lb),
            airborne: self.note_airborne(),
            landing: self.notes_state.landing.clone(),
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_model::observations::ObservationTime;
    use kiki_core::context_v2::LuaSnapshot;
    use kiki_core::mission_context::LifecycleReason;
    use std::collections::HashMap;

    fn model() -> WorldModel {
        let mut world = WorldModel {
            producer_context_enabled: true,
            ..Default::default()
        };
        world.context.active("mission", Some("player"));
        world.touch_source(SOURCE_DCS_BIOS);
        world
    }

    fn lua(world: &mut WorldModel, seconds: f64) {
        world.update_from_associated_lua(&LuaSnapshot {
            altitude_ft: Some(2000.0),
            fuel_internal_kg: Some(1000.0),
            fuel_external_kg: Some(0.0),
            ..Default::default()
        });
        world.observe_note_lua(Some(seconds));
    }

    fn wow(world: &mut WorldModel, on_ground: bool) {
        let fields = ["EXT_WOW_NOSE", "EXT_WOW_LEFT", "EXT_WOW_RIGHT"];
        let values: HashMap<_, _> = fields
            .iter()
            .map(|name| ((*name).to_string(), ControlValue::Bool(on_ground)))
            .collect();
        let names: Vec<_> = fields.iter().map(|name| (*name).to_string()).collect();
        world.observe_f14_bios(&values, &names, ObservationTime::now());
        world.observe_note_bios();
    }

    #[test]
    fn touchdown_uses_independent_post_contact_time_and_nearby_fuel() {
        let mut world = model();
        lua(&mut world, 100.0);
        wow(&mut world, false);
        wow(&mut world, true);
        assert!(world.note_observation().unwrap().landing.is_none());
        lua(&mut world, 101.0);
        let first = world.note_observation().unwrap();
        let landing = first.landing.unwrap();
        assert_eq!(landing.elapsed_seconds, Some(101.0));
        assert_eq!(landing.fuel_sample_elapsed_seconds, Some(100.0));
        assert_eq!(landing.time_basis, "first_post_wow_sample");
        assert!((landing.fuel_lb.unwrap() - 2204.6226).abs() < 0.001);
        let id = landing.event_id;
        lua(&mut world, 102.0);
        wow(&mut world, true);
        assert_eq!(
            world.note_observation().unwrap().landing.unwrap().event_id,
            id
        );
    }

    #[test]
    fn source_gap_does_not_infer_landing_and_reconnect_keeps_sortie() {
        let mut world = model();
        lua(&mut world, 100.0);
        wow(&mut world, false);
        let sortie = world.note_observation().unwrap().sortie_id;
        world.context.unknown(LifecycleReason::SourceLost);
        world.withdraw_note_sources();
        world.context.active("mission", Some("player"));
        lua(&mut world, 105.0);
        wow(&mut world, true);
        let observed = world.note_observation().unwrap();
        assert_eq!(observed.sortie_id, sortie);
        assert!(observed.landing.is_none());
        world.context.active("other-mission", Some("player"));
        lua(&mut world, 1.0);
        assert_ne!(world.note_observation().unwrap().sortie_id, sortie);
    }

    #[test]
    fn incomparable_or_old_fuel_is_not_recorded_as_touchdown_fuel() {
        let mut world = model();
        lua(&mut world, 100.0);
        wow(&mut world, false);
        world.notes_state.fuel.as_mut().unwrap().received_at -=
            Duration::from_secs(SOURCE_STALE_AFTER_SECS + 1);
        wow(&mut world, true);
        lua(&mut world, 101.0);
        let landing = world.note_observation().unwrap().landing.unwrap();
        assert!(landing.fuel_lb.is_none());
        assert!(landing.fuel_sample_elapsed_seconds.is_none());

        lua(&mut world, 200.0);
        wow(&mut world, false);
        wow(&mut world, true);
        lua(&mut world, 210.0);
        assert!(world
            .note_observation()
            .unwrap()
            .landing
            .unwrap()
            .fuel_lb
            .is_none());
    }
    #[test]
    fn old_airborne_sample_does_not_establish_a_landing() {
        let mut world = model();
        lua(&mut world, 100.0);
        wow(&mut world, false);
        *world.notes_state.airborne_at.as_mut().unwrap() -=
            Duration::from_secs(SOURCE_STALE_AFTER_SECS + 1);
        wow(&mut world, true);
        lua(&mut world, 101.0);
        assert!(world.note_observation().unwrap().landing.is_none());
    }
}
