//! Qualified observation values for read-only relay projections.
use super::{WorldModel, SOURCE_DCS_LUA};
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
    fn record(&mut self, value: Option<T>, elapsed: Duration) {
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

/// All fields here share one qualified Lua capture and source generation.
#[derive(Clone, Copy, Debug, Default)]
pub struct LuaSamples {
    pub source_generation: u64,
    pub altitude_ft: Observed<f32>,
}

#[derive(Debug, Clone)]
pub(super) struct LuaCapture {
    receipt: super::SourceStatus,
    binding: Binding,
    marker: u64,
    connection: u64,
    samples: LuaSamples,
}

impl WorldModel {
    pub(super) fn capture_lua_samples(&mut self, altitude: Option<f32>, at: Instant) {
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
            .altitude_ft
            .record(altitude.filter(|v| v.is_finite()), elapsed);
        self.lua_capture = Some(LuaCapture {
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
    use super::*;
    use std::time::Duration;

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
        model.capture_lua_samples(Some(1200.), at + Duration::from_millis(50));
        let second = model.lua_samples().unwrap().altitude_ft;
        assert_eq!(second.observed_at_ms, first.observed_at_ms + 50);
        assert_eq!(second.continuity, first.continuity);
        assert_eq!(model.lua_samples().unwrap().altitude_ft, second);
        model.context.player_changed(Some("replacement"));
        assert!(model.lua_samples().is_none());
    }
}
