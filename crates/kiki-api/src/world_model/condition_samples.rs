//! Read-only, player-qualified evidence for the current World Model publication.
use super::{ControlValue, WorldModel, SOURCE_DCS_BIOS};
use kiki_core::navigation::ReferenceSource;
use std::time::Instant;

#[derive(Clone, Debug, Default)]
pub struct ConditionSamples {
    pub selected: Option<String>,
    pub selected_at_ms: u64,
    pub panel_generation: u64,
    pub eta_continuity: u64,
    pub cap_speed_revision: Option<u64>,
    pub destinations: Vec<DestinationSample>,
    /// Only these namespaces attest absence. Missing coverage never proves deletion.
    pub complete_families: Vec<(ReferenceSource, u64, u64)>,
    pub warnings: Vec<WarningSample>,
}

#[derive(Clone, Debug)]
pub struct DestinationSample {
    pub id: String,
    pub label: String,
    pub eta_minutes: Option<f64>,
    pub at_ms: u64,
    pub eta_at_ms: u64,
    pub coordinate: Option<(&'static str, u64)>,
    pub generation: u64,
    pub incarnation: u64,
}

#[derive(Clone, Debug)]
pub struct WarningSample {
    pub id: String,
    pub active: Option<bool>,
    pub at_ms: u64,
    pub continuity: u64,
}

pub(super) fn warning_value(raw: &ControlValue) -> Option<bool> {
    match raw {
        ControlValue::Bool(value) => Some(*value),
        ControlValue::Integer(0) => Some(false),
        ControlValue::Integer(1) => Some(true),
        _ => None,
    }
}

impl WorldModel {
    pub(super) fn sample_ms(&self, at: Instant) -> u64 {
        self.sampling_started.map_or(0, |start| {
            at.saturating_duration_since(start).as_millis() as u64
        })
    }

    /// Read the same navigation calculations as the condition tools, bypassing
    /// their one-second cache. A truncated family cannot replace membership.
    pub fn condition_samples(&self) -> ConditionSamples {
        if !self.context.player_available() || !self.producer_context_enabled {
            return ConditionSamples::default();
        }
        let steering = self.f14_steering_status();
        let (selected, destinations, _) = self.destinations(&steering);
        let panel_generation = self
            .source_continuity
            .get(SOURCE_DCS_BIOS)
            .copied()
            .unwrap_or_default();
        let receipt = |name: &str| {
            self.f14_bios_control(name)
                .map_or(0, |(_, at, _)| self.sample_ms(at.instant))
        };
        let mut selected_at_ms = receipt("PLT_STEER_MODE");
        if steering["source"] == "tacan" {
            let prefix = if steering["tacan"]["authority"] == "pilot" {
                "PLT"
            } else {
                "RIO"
            };
            selected_at_ms = selected_at_ms
                .max(receipt("PLT_TACAN_COMAND_PLT"))
                .max(receipt("PLT_TACAN_COMAND_NFO"));
            for suffix in ["DIAL_TENS", "DIAL_ONES", "CHANNEL", "MODE"] {
                selected_at_ms = selected_at_ms.max(receipt(&format!("{prefix}_TACAN_{suffix}")));
            }
        } else if steering["source"] == "dest" {
            selected_at_ms = selected_at_ms.max(receipt("RIO_TID_MODE_DEST"));
        }
        let mut samples = ConditionSamples {
            selected,
            selected_at_ms,
            panel_generation,
            eta_continuity: self.f14_steering.eta_continuity,
            cap_speed_revision: (steering["gs"]["source"] == "tid_cap")
                .then_some(self.f14_display.cap_revision),
            warnings: self.warning_samples(),
            ..Default::default()
        };
        let lua = self.lua_samples();
        let lua_ms = lua.map_or(0, |s| s.elapsed_s.observed_at_ms);
        for source in [
            ReferenceSource::OwnshipRoute,
            ReferenceSource::TerrainAirfield,
        ] {
            let Some((members, at, generation)) = self.reference_members(source) else {
                continue;
            };
            let rows = destinations.iter().filter(|d| members.contains_key(&d.id));
            if rows.clone().count() != members.len() {
                continue;
            }
            let at_ms = self.sample_ms(at);
            samples.complete_families.push((source, at_ms, generation));
            samples.destinations.extend(rows.map(|d| DestinationSample {
                id: d.id.clone(),
                label: d.label.clone(),
                eta_minutes: lua.and(d.eta_minutes),
                at_ms,
                eta_at_ms: at_ms.max(lua_ms),
                coordinate: None,
                generation,
                incarnation: members[&d.id],
            }));
        }
        // Steering slots and tuned channels have no authoritative removal list.
        // Losing their evidence invalidates them independently of route membership.
        for d in destinations
            .into_iter()
            .filter(|d| d.id.starts_with("steer:") || d.id.starts_with("tacan:"))
        {
            let point = if d.id.starts_with("tacan:")
                && steering["tacan"]["inferred_fixed_station"].is_string()
            {
                self.plan_evidence(&d.id)
            } else {
                d.id.strip_prefix("steer:")
                    .and_then(|slot| self.slot_evidence(slot))
            };
            let point_ms = point.map_or(0, |(_, _, at)| at);
            let at_ms = if samples.selected.as_ref() == Some(&d.id) {
                selected_at_ms
            } else {
                point_ms
            };
            samples.destinations.push(DestinationSample {
                id: d.id,
                label: d.label,
                eta_minutes: lua.and(d.eta_minutes),
                at_ms,
                eta_at_ms: at_ms.max(lua_ms).max(point_ms),
                coordinate: point.map(|(source, revision, _)| (source, revision)),
                generation: panel_generation,
                incarnation: 0,
            });
        }
        samples
    }
}
