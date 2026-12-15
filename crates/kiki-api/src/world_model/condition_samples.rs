//! Read-only, player-qualified evidence for the current World Model publication.
use super::{ControlValue, WorldModel, SOURCE_DCS_BIOS};
use kiki_core::navigation::ReferenceSource;
use std::time::Instant;

#[derive(Clone, Debug, Default)]
pub struct ConditionSamples {
    pub selected: Option<String>,
    pub selected_at_ms: u64,
    pub selected_continuity: u64,
    pub panel_generation: u64,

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
    pub eta_proof: String,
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

/// Time advances with receipts. The proof changes only when dependencies
/// change or their continuity breaks, even if the estimate is unchanged.
struct EtaEvidence {
    at_ms: u64,
    proof: String,
}

impl EtaEvidence {
    fn include(&mut self, input: Option<(&str, u64, u64)>) {
        if let Some((source, revision, at)) = input {
            self.at_ms = self.at_ms.max(at);
            self.proof.push_str(&format!(":{source}:{revision:x}"));
        }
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
        let (steering, inputs) =
            self.steering_with_inputs(super::observations::ObservationTime::now());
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
            selected_continuity: self.f14_display.selected.continuity,
            panel_generation,

            warnings: self.warning_samples(),
            ..Default::default()
        };
        let lua = self.lua_samples();
        let position = lua.and(self.lua_capture.as_ref()).map(|capture| {
            let position = capture.position;
            ("pos", position.continuity, position.observed_at_ms)
        });
        let estimate = |generation: u64, incarnation: u64, at_ms: u64| {
            let mut evidence = EtaEvidence {
                at_ms,
                proof: format!("nav:{generation:x}:{incarnation:x}"),
            };
            if let Some(lua) = lua {
                evidence.include(Some(("lua", lua.source_generation, 0)));
            } else {
                evidence.proof.push_str(":unavailable");
            }
            evidence
        };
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
            samples.destinations.extend(rows.map(|d| {
                let mut eta = estimate(generation, members[&d.id], at_ms);
                eta.include(position);
                eta.include(inputs.speed);
                DestinationSample {
                    id: d.id.clone(),
                    label: d.label.clone(),
                    eta_minutes: lua.and(d.eta_minutes),
                    at_ms,
                    eta_at_ms: eta.at_ms,
                    eta_proof: eta.proof,
                    generation,
                    incarnation: members[&d.id],
                }
            }));
        }
        // Steering slots and tuned channels have no authoritative removal list.
        // Losing their evidence invalidates them independently of route membership.
        for d in destinations
            .into_iter()
            .filter(|d| d.id.starts_with("steer:") || d.id.starts_with("tacan:"))
        {
            let selected = samples.selected.as_ref() == Some(&d.id);
            let point = if selected && inputs.uses_beacon {
                self.plan_evidence(&d.id)
            } else {
                d.id.strip_prefix("steer:")
                    .and_then(|slot| self.slot_evidence(slot))
            };
            let point_ms = point.map_or(0, |(_, _, at)| at);
            let at_ms = if selected { selected_at_ms } else { point_ms };
            // Stored points do not depend on the current panel selection.
            let generation = if selected { panel_generation } else { 0 };
            let mut eta = estimate(generation, 0, at_ms);
            if selected {
                eta.include(inputs.distance);
                if inputs.distance.is_some() {
                    // Selection already accounts for the active controls. Only HUD mode
                    // additionally qualifies the displayed distance.
                    eta.include(Some((
                        "panel",
                        self.f14_display.distance_revision,
                        receipt("PLT_HUD_MODE"),
                    )));
                }
            }
            if !selected || inputs.distance.is_none() || inputs.uses_beacon {
                eta.include(position);
                eta.include(point);
            }
            let overhead = if selected {
                inputs.overhead
            } else {
                d.eta_minutes == Some(0.)
            };
            if !overhead {
                eta.include(inputs.speed);
            }
            samples.destinations.push(DestinationSample {
                id: d.id,
                label: d.label,
                eta_minutes: lua.and(d.eta_minutes),
                at_ms,
                eta_at_ms: eta.at_ms,
                eta_proof: eta.proof,
                generation: panel_generation,
                incarnation: 0,
            });
        }
        samples
    }
}
